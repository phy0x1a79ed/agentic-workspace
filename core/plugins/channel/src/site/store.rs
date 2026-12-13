//! Where a binding's files live, and writing them.
//!
//! On the public front nginx serves what needs no gate straight from disk, so it stays up while
//! the service is down: a sealed page at `<pages>/<address>.html`, the format pages wrote, and an
//! open or link folder under `<sites>/<address>/`. Everything else lives in the service's own
//! folder, which only the service reads and serves after its gate.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context};

use super::mask::Mask;
use super::registry::{Access, Binding, Source};
use super::seal;

/// The largest file a site takes, as the mesh carries one file argument.
pub const FILE_MAX: u64 = 24 << 20;
/// The most one site holds.
pub const SITE_MAX: u64 = 256 << 20;

pub struct Store {
    /// nginx's `/pages/` folder, on the public front only.
    pub pages: Option<PathBuf>,
    /// nginx's `/sites/` folder, on the public front only.
    pub sites: Option<PathBuf>,
    /// The service's own folder.
    pub private: PathBuf,
}

/// A binding's files: one sealed page, a tree of files, or none of ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Sealed(PathBuf),
    Tree(PathBuf),
    Elsewhere,
}

/// Whether the page is one sealed file, opened in the browser by its password or a key.
pub fn sealed(b: &Binding) -> bool {
    b.source == Source::Static && matches!(b.access, Access::Link | Access::Password | Access::Room)
}

fn write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes).with_context(|| path.display().to_string())?;
    Ok(std::fs::rename(&tmp, path)?)
}

fn size(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| size(&e.path())).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

fn remove(path: &Path) -> std::io::Result<()> {
    let gone = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match gone {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A relative path inside a folder site: plain segments only, none the mask hides.
pub fn checked(rel: &str, mask: &Mask) -> anyhow::Result<String> {
    let rel = rel.trim_matches('/');
    let ok = |s: &str| !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || "._- @+,=~".contains(c));
    if rel.is_empty() || !rel.split('/').all(ok) {
        bail!("a file in a site is named by plain path segments, not {rel:?}");
    }
    if mask.hides(rel) {
        bail!("{rel:?} looks like a secret, so no site serves it");
    }
    Ok(rel.to_string())
}

impl Store {
    pub fn place(&self, b: &Binding) -> Place {
        let public = b.front == super::PUBLIC;
        match b.source {
            Source::File | Source::Service => Place::Elsewhere,
            _ if sealed(b) => match (&self.pages, public) {
                (Some(pages), true) => Place::Sealed(pages.join(format!("{}.html", b.address))),
                _ => Place::Sealed(self.private.join("sealed").join(format!("{}.html", b.address))),
            },
            _ => match (&self.sites, public && matches!(b.access, Access::Open | Access::Link)) {
                (Some(sites), true) => Place::Tree(sites.join(&b.address)),
                _ => Place::Tree(self.private.join("tree").join(&b.address)),
            },
        }
    }

    /// Whether nginx serves the binding's files itself.
    pub fn on_nginx(&self, b: &Binding) -> bool {
        let inside = |dir: &Option<PathBuf>, p: &Path| dir.as_ref().is_some_and(|d| p.starts_with(d));
        match self.place(b) {
            Place::Sealed(p) => inside(&self.pages, &p),
            Place::Tree(p) => inside(&self.sites, &p),
            Place::Elsewhere => false,
        }
    }

    pub fn bytes(&self, b: &Binding) -> u64 {
        match self.place(b) {
            Place::Sealed(p) | Place::Tree(p) => size(&p),
            Place::Elsewhere => 0,
        }
    }

    /// Put one file into the site: a static page whole, or one file of a folder at `rel`. A
    /// password page takes its password again on every write, so a replace never unlocks it.
    pub fn put(&self, b: &Binding, rel: Option<&str>, bytes: &[u8], password: Option<&str>, mask: &Mask) -> anyhow::Result<()> {
        if bytes.len() as u64 > FILE_MAX {
            bail!("a site's file is at most {} MiB", FILE_MAX >> 20);
        }
        match self.place(b) {
            Place::Elsewhere => bail!("a {} site serves its {} in place, so it takes no upload", b.source.as_str(), b.target),
            Place::Sealed(path) => {
                let html = std::str::from_utf8(bytes).map_err(|_| anyhow::anyhow!("a sealed page is one UTF-8 HTML file"))?;
                let secret = match b.access {
                    Access::Password => password.filter(|p| !p.is_empty()).ok_or_else(|| anyhow::anyhow!("site {} has a password: give it again with `password`, or patch its access to unlock it", b.name))?,
                    Access::Room => b.room.as_deref().context("a room site names its room")?,
                    _ => b.key.as_deref().context("a link site has a key")?,
                };
                write(&path, seal::seal(html, secret)?.as_bytes())
            }
            Place::Tree(dir) => {
                let rel = match (b.source, rel) {
                    (Source::Static, _) => "index.html".to_string(),
                    (_, Some(rel)) => checked(rel, mask)?,
                    (_, None) => bail!("a folder site's file names its `path` inside the site"),
                };
                let path = dir.join(&rel);
                let total = size(&dir) - size(&path) + bytes.len() as u64;
                if total > SITE_MAX {
                    bail!("a site holds at most {} MiB", SITE_MAX >> 20);
                }
                write(&path, bytes)
            }
        }
    }

    /// Take a site's files away at once, so nothing serves a closed site.
    pub fn remove(&self, b: &Binding) -> anyhow::Result<()> {
        match self.place(b) {
            Place::Sealed(p) | Place::Tree(p) => Ok(remove(&p)?),
            Place::Elsewhere => Ok(()),
        }
    }

    /// Move a site's files from where `old` kept them to where `new` keeps them, for a change
    /// that brings no content. A page sealed another way needs its content again, unless it was
    /// stored open, which is sealed here.
    pub fn relocate(&self, old: &Binding, new: &Binding, password: Option<&str>, mask: &Mask) -> anyhow::Result<()> {
        let (from, to) = (self.place(old), self.place(new));
        let same_seal = sealed(old) && old.access == new.access && old.key == new.key && old.room == new.room;
        if sealed(new) && !same_seal {
            let Place::Tree(dir) = &from else { bail!("site {} changes how its page is sealed, so give its content again with `file`", old.name) };
            let raw = std::fs::read(dir.join("index.html")).unwrap_or_default();
            self.put(new, None, &raw, password, mask)?;
            return self.remove(old);
        }
        match (&from, &to) {
            _ if from == to => Ok(()),
            (Place::Sealed(a), Place::Sealed(b)) | (Place::Tree(a), Place::Tree(b)) => moved(a, b),
            (Place::Sealed(_), Place::Tree(_)) => bail!("site {} is no longer sealed, so give its content again with `file`", old.name),
            _ => self.remove(old),
        }
    }

    /// The decoy nginx serves for an address with no page, so a missing page looks like a locked one.
    pub fn write_decoy(&self) -> anyhow::Result<()> {
        match &self.pages {
            Some(pages) => write(&pages.join("decoy.html"), seal::decoy()?.as_bytes()),
            None => Ok(()),
        }
    }
}

fn moved(from: &Path, to: &Path) -> anyhow::Result<()> {
    if !from.exists() {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy(from, to)?;
    Ok(remove(from)?)
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}
