//! The posted pages: one `<id>.html` each in the folder the web server reads, and an index of them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};

use crate::seal::{decoy, new_id, new_key, seal};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub title: String,
    pub locked: bool,
    pub posted_at: String,
    /// The key an open page's link carries after `#`. A page with a password has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

pub struct Store {
    root: PathBuf,
    index: PathBuf,
    pages: BTreeMap<String, Page>,
}

fn write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).with_context(|| tmp.display().to_string())?;
    Ok(std::fs::rename(&tmp, path)?)
}

impl Store {
    pub fn open(root: PathBuf, index: PathBuf) -> anyhow::Result<Self> {
        let pages = match std::fs::read(&index) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| index.display().to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { root, index, pages })
    }

    /// Post a page, or replace page `id`. `password` is None when the caller gave none, and empty
    /// to unlock. Every page is encrypted: under its password, or under a key its link carries.
    pub fn post(&mut self, id: Option<&str>, title: &str, html: &str, password: Option<&str>) -> anyhow::Result<String> {
        let (id, old_key) = match id {
            Some(id) => {
                let page = self.page(id)?;
                if page.locked && password.is_none() {
                    bail!("page {id} has a password: give it again, a new one, or an empty one to remove it");
                }
                (id.to_string(), page.key.clone())
            }
            None => (new_id()?, None),
        };
        let password = password.filter(|p| !p.is_empty());
        let key = match password {
            Some(_) => None,
            None => Some(match old_key { Some(k) => k, None => new_key()? }),
        };
        let body = seal(html, password.or(key.as_deref()).expect("a password or a key"))?;
        write(&self.root.join(format!("{id}.html")), body.as_bytes())?;
        self.pages.insert(id.clone(), Page { title: title.into(), locked: password.is_some(), posted_at: chrono::Utc::now().to_rfc3339(), key });
        self.save()?;
        Ok(id)
    }

    /// Write the decoy nginx serves for an id with no page, so a missing page looks like a locked one.
    pub fn write_decoy(&self) -> anyhow::Result<()> {
        write(&self.root.join("decoy.html"), decoy()?.as_bytes())
    }

    pub fn page(&self, id: &str) -> anyhow::Result<&Page> {
        self.pages.get(id).with_context(|| format!("no page {id}"))
    }

    pub fn pages(&self) -> &BTreeMap<String, Page> {
        &self.pages
    }

    pub fn remove(&mut self, id: &str) -> anyhow::Result<()> {
        self.page(id)?;
        match std::fs::remove_file(self.root.join(format!("{id}.html"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        self.pages.remove(id);
        self.save()
    }

    fn save(&self) -> anyhow::Result<()> {
        write(&self.index, &serde_json::to_vec_pretty(&self.pages)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_is_encrypted_and_a_locked_page_stays_locked_until_unlocked_on_purpose() {
        let tmp = tempfile::tempdir().unwrap();
        let open = || Store::open(tmp.path().into(), tmp.path().join("index.json")).unwrap();
        let mut s = open();
        let id = s.post(None, "Report", "<p>zq-plain-1</p>", Some("pw")).unwrap();
        assert!(id.len() == 16 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        let file = tmp.path().join(format!("{id}.html"));
        let read = || std::fs::read_to_string(&file).unwrap();
        assert!(!read().contains("zq-plain") && s.page(&id).unwrap().key.is_none());

        let mut s = { drop(s); open() };
        assert!(s.post(Some(&id), "Report", "<p>zq-plain-2</p>", None).is_err());
        s.post(Some(&id), "Report", "<p>open</p>", Some("")).unwrap();
        let key = s.page(&id).unwrap().key.clone().expect("an open page's link carries a key");
        assert!(key.len() == 8 && !read().contains("<p>open</p>"));
        s.post(Some(&id), "Report", "<p>open 2</p>", None).unwrap();
        assert_eq!(s.page(&id).unwrap().key.as_ref(), Some(&key), "replacing an open page keeps its link");

        assert!(s.post(Some("../../etc/x"), "t", "x", None).is_err(), "only a posted page's id names a file");
        s.remove(&id).unwrap();
        assert!(!file.exists() && s.pages().is_empty());
    }
}
