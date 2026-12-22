//! The file operations: each takes paths the caller named and answers a JSON result or a [`Fail`].

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::paths::{name_of, plain_name, Done, Fail, Guard};

pub const TEXT_MAX: u64 = 2 << 20;
pub const PIECE_MAX: u64 = 1 << 20;
pub const UPLOAD_MAX: u64 = 64 << 20;
const LIST_MAX: usize = 2000;
const UPLOADS_OPEN: usize = 8;
const UPLOAD_IDLE: Duration = Duration::from_secs(300);

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.mtime() * 1000 + m.mtime_nsec() / 1_000_000
}

pub fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A regular file opened for reading. A pipe or a device is refused before it can block.
fn open_regular(path: &Path) -> Done<(File, std::fs::Metadata)> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path).map_err(|e| Fail::io(&e))?;
    let meta = file.metadata().map_err(|e| Fail::io(&e))?;
    meta.is_file().then_some((file, meta)).ok_or_else(|| Fail::new("not_file", "not a regular file"))
}

pub fn list(g: &Guard, raw: &str, remote: bool) -> Done<Value> {
    let dir = g.open(raw, remote)?;
    let mut rows = vec![];
    for entry in std::fs::read_dir(&dir).map_err(|e| Fail::io(&e))?.flatten() {
        let path = entry.path();
        if !g.shows(&path, remote) {
            continue;
        }
        let Ok(link) = std::fs::symlink_metadata(&path) else { continue };
        let meta = if link.is_symlink() { std::fs::metadata(&path).unwrap_or(link.clone()) } else { link.clone() };
        rows.push((meta.is_dir(), json!({"name": name_of(&path), "dir": meta.is_dir(), "link": link.is_symlink(), "size": meta.len(), "mtime": mtime_ms(&meta)})));
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1["name"].as_str().cmp(&b.1["name"].as_str())));
    let cut = rows.len() > LIST_MAX;
    let entries: Vec<Value> = rows.into_iter().take(LIST_MAX).map(|r| r.1).collect();
    let parent = dir.parent().filter(|p| g.shows(p, remote)).map(|p| p.to_string_lossy().into_owned());
    Ok(json!({"path": dir.to_string_lossy(), "parent": parent, "entries": entries, "cut": cut}))
}

/// The text of a file: UTF-8, no NUL, up to 2 MB.
pub fn read_text(path: &Path) -> Done<(String, std::fs::Metadata)> {
    let (file, meta) = open_regular(path)?;
    if meta.len() > TEXT_MAX {
        return Err(Fail::new("too_big", "over 2 MB"));
    }
    let mut bytes = vec![];
    file.take(TEXT_MAX + 1).read_to_end(&mut bytes).map_err(|e| Fail::io(&e))?;
    if bytes.len() as u64 > TEXT_MAX {
        return Err(Fail::new("too_big", "over 2 MB"));
    }
    let text = String::from_utf8(bytes).ok().filter(|t| !t.contains('\0')).ok_or_else(|| Fail::new("not_text", "not UTF-8 text"))?;
    Ok((text, meta))
}

pub fn text(g: &Guard, raw: &str, remote: bool) -> Done<Value> {
    let path = g.open(raw, remote)?;
    let (text, meta) = read_text(&path)?;
    let writable = meta.permissions().mode() & 0o222 != 0 && path.parent().is_some_and(|d| std::fs::metadata(d).is_ok_and(|m| m.permissions().mode() & 0o222 != 0));
    Ok(json!({"path": path.to_string_lossy(), "size": meta.len(), "mtime": mtime_ms(&meta), "hash": hash(text.as_bytes()), "writable": writable, "text": text}))
}

/// One piece of a file, from `offset`, at most 1 MB. The first piece also says how big the file is.
pub fn raw(g: &Guard, raw: &str, offset: u64, len: u64, remote: bool) -> Done<Value> {
    let path = g.open(raw, remote)?;
    let (mut file, meta) = open_regular(&path)?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| Fail::io(&e))?;
    let mut piece = vec![];
    file.take(len.clamp(1, PIECE_MAX)).read_to_end(&mut piece).map_err(|e| Fail::io(&e))?;
    let eof = offset + piece.len() as u64 >= meta.len();
    Ok(json!({"name": name_of(&path), "size": meta.len(), "mtime": mtime_ms(&meta), "b64": B64.encode(&piece), "eof": eof}))
}

/// Replace a file's content. `known` is the hash of the text the caller read, or None to create a file.
pub fn write(g: &Guard, raw: &str, text: &str, known: Option<&str>, remote: bool) -> Done<Value> {
    if text.len() as u64 > TEXT_MAX {
        return Err(Fail::new("too_big", "over 2 MB"));
    }
    let path = g.open(raw, remote)?;
    let dir = path.parent().ok_or_else(|| Fail::new("bad_path", "no folder"))?;
    let current = match std::fs::symlink_metadata(&path) {
        Ok(_) => Some(open_regular(&path)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(Fail::io(&e)),
    };
    let mode = match current {
        Some((mut file, meta)) => {
            let mut bytes = vec![];
            file.read_to_end(&mut bytes).map_err(|e| Fail::io(&e))?;
            if known != Some(hash(&bytes).as_str()) {
                return Err(Fail::new("changed", "the file changed since it was read"));
            }
            meta.permissions().mode() & 0o7777
        }
        None if known.is_some() => return Err(Fail::new("changed", "the file is gone")),
        None => 0o644,
    };
    let mut tmp = tempfile::Builder::new().prefix(".houston-").tempfile_in(dir).map_err(|e| Fail::io(&e))?;
    tmp.write_all(text.as_bytes()).and_then(|_| tmp.as_file().set_permissions(std::fs::Permissions::from_mode(mode))).and_then(|_| tmp.as_file().sync_all()).map_err(|e| Fail::io(&e))?;
    let file = match known {
        Some(_) => tmp.persist(&path).map_err(|e| Fail::io(&e.error))?,
        None => tmp.persist_noclobber(&path).map_err(|e| Fail::new("changed", e.error.to_string()))?,
    };
    let meta = file.metadata().map_err(|e| Fail::io(&e))?;
    Ok(json!({"hash": hash(text.as_bytes()), "mtime": mtime_ms(&meta)}))
}

pub fn mkdir(g: &Guard, raw: &str, parents: bool, remote: bool) -> Done<Value> {
    let path = g.open(raw, remote)?;
    let made = if parents { std::fs::create_dir_all(&path) } else { std::fs::create_dir(&path) };
    made.map_err(|e| Fail::io(&e))?;
    Ok(json!({}))
}

/// Move `from` to `to`, and never over something that is there.
pub fn rename(g: &Guard, from: &str, to: &str, remote: bool) -> Done<Value> {
    let (from, to) = (g.entry(from, remote)?, g.entry(to, remote)?);
    plain_name(&name_of(&to))?;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| Fail::new("bad_path", "a NUL"));
    let (a, b) = (c(&from)?, c(&to)?);
    // SAFETY: both are NUL-ended strings that live through the call.
    let rc = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) };
    if rc != 0 {
        return Err(Fail::io(&std::io::Error::last_os_error()));
    }
    Ok(json!({}))
}

pub fn delete(g: &Guard, raw: &str, remote: bool) -> Done<Value> {
    let path = g.entry(raw, remote)?;
    let meta = std::fs::symlink_metadata(&path).map_err(|e| Fail::io(&e))?;
    let gone = if meta.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    gone.map_err(|e| Fail::io(&e))?;
    Ok(json!({}))
}

struct Pending {
    file: NamedTempFile,
    dir: PathBuf,
    name: String,
    got: u64,
    touched: Instant,
}

/// The uploads that wait for their last piece. A piece that never comes lets its upload go after five minutes.
#[derive(Default)]
pub struct Uploads(Mutex<std::collections::HashMap<String, Pending>>);

fn numbered(name: &str, n: u32) -> String {
    match name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) {
        Some((stem, ext)) => format!("{stem} ({n}).{ext}"),
        None => format!("{name} ({n})"),
    }
}

impl Uploads {
    /// One piece of a file, in order. The first names the folder and the file, and gets an id, and the
    /// piece with `last` puts the file in place under a free name.
    pub fn piece(&self, g: &Guard, a: &PieceArgs, remote: bool) -> Done<Value> {
        let mut open = self.0.lock().unwrap_or_else(|p| p.into_inner());
        open.retain(|_, p| p.touched.elapsed() < UPLOAD_IDLE);
        let bytes = B64.decode(&a.b64).map_err(|_| Fail::new("bad_piece", "not base64"))?;
        let id = match &a.id {
            Some(id) => id.clone(),
            None => {
                if open.len() >= UPLOADS_OPEN {
                    return Err(Fail::new("busy", "too many uploads are open"));
                }
                let dir = g.open(&a.dir, remote)?;
                let name = plain_name(&a.name)?.to_string();
                let file = tempfile::Builder::new().prefix(".houston-upload-").tempfile_in(&dir).map_err(|e| Fail::io(&e))?;
                let id = hash(&rand_bytes());
                open.insert(id.clone(), Pending { file, dir, name, got: 0, touched: Instant::now() });
                id
            }
        };
        let pending = open.get_mut(&id).ok_or_else(|| Fail::new("not_found", "no such upload"))?;
        let step = (|| {
            if a.offset != pending.got {
                return Err(Fail::new("bad_piece", "a piece out of order"));
            }
            if pending.got + bytes.len() as u64 > UPLOAD_MAX {
                return Err(Fail::new("too_big", "over 64 MB"));
            }
            pending.file.write_all(&bytes).map_err(|e| Fail::io(&e))?;
            pending.got += bytes.len() as u64;
            pending.touched = Instant::now();
            Ok(())
        })();
        if let Err(e) = step {
            open.remove(&id);
            return Err(e);
        }
        if !a.last {
            return Ok(json!({"id": id}));
        }
        let Pending { file, dir, name, .. } = open.remove(&id).expect("held above");
        file.as_file().set_permissions(std::fs::Permissions::from_mode(0o644)).map_err(|e| Fail::io(&e))?;
        let mut file = file;
        for n in 0..1000 {
            let target = dir.join(if n == 0 { name.clone() } else { numbered(&name, n) });
            match file.persist_noclobber(&target) {
                Ok(_) => return Ok(json!({"path": target.to_string_lossy()})),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
                Err(e) => return Err(Fail::io(&e.error)),
            }
        }
        Err(Fail::new("exists", "no free name"))
    }
}

pub struct PieceArgs {
    pub id: Option<String>,
    pub dir: String,
    pub name: String,
    pub offset: u64,
    pub b64: String,
    pub last: bool,
}

fn rand_bytes() -> [u8; 16] {
    let mut b = [0u8; 16];
    let mut f = File::open("/dev/urandom").expect("urandom");
    f.read_exact(&mut b).expect("urandom");
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig() -> (tempfile::TempDir, Guard, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        std::fs::create_dir_all(home.join("work")).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let g = Guard::new(&home, &home.join(".awm"), |_| false);
        (dir, g, home.join("work"))
    }

    fn piece(id: Option<&str>, dir: &Path, name: &str, offset: u64, data: &[u8], last: bool) -> PieceArgs {
        PieceArgs { id: id.map(str::to_string), dir: dir.to_string_lossy().into(), name: name.into(), offset, b64: B64.encode(data), last }
    }

    #[test]
    fn a_write_needs_the_hash_of_what_was_read_and_keeps_the_mode() {
        let (_d, g, work) = rig();
        let f = work.join("a.sh");
        let raw = f.to_string_lossy().to_string();
        std::fs::write(&f, "one").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o750)).unwrap();
        let first = text(&g, &raw, false).unwrap();
        let fail = |r: Done<Value>| r.err().map(|e| e.code);
        assert_eq!(fail(write(&g, &raw, "two", Some("stale"), false)), Some("changed"));
        assert_eq!(fail(write(&g, &raw, "two", None, false)), Some("changed"), "a new file may not replace one");
        let done = write(&g, &raw, "two", first["hash"].as_str(), false).unwrap();
        assert_eq!((std::fs::read_to_string(&f).unwrap().as_str(), std::fs::metadata(&f).unwrap().permissions().mode() & 0o777), ("two", 0o750));
        assert_eq!(done["hash"], text(&g, &raw, false).unwrap()["hash"]);
        assert_eq!(fail(write(&g, &raw, "three", first["hash"].as_str(), false)), Some("changed"));
        let fresh = work.join("new.txt").to_string_lossy().to_string();
        write(&g, &fresh, "x", None, false).unwrap();
        assert_eq!(fail(write(&g, &fresh, "y", None, false)), Some("changed"));
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 2, "no temp file is left");
    }

    #[test]
    fn a_write_through_a_link_changes_the_target_and_keeps_the_link() {
        let (_d, g, work) = rig();
        std::fs::write(work.join("real"), "a").unwrap();
        std::os::unix::fs::symlink(work.join("real"), work.join("link")).unwrap();
        let raw = work.join("link").to_string_lossy().to_string();
        let h = text(&g, &raw, false).unwrap()["hash"].as_str().unwrap().to_string();
        write(&g, &raw, "b", Some(&h), false).unwrap();
        assert!(std::fs::symlink_metadata(work.join("link")).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(work.join("real")).unwrap(), "b");
    }

    #[test]
    fn text_refuses_binary_big_and_pipes() {
        let (_d, g, work) = rig();
        std::fs::write(work.join("bin"), [0u8, 159, 146]).unwrap();
        std::fs::write(work.join("big"), vec![b'a'; 2 << 20 | 1]).unwrap();
        let fifo = work.join("pipe");
        assert_eq!(unsafe { libc::mkfifo(std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap().as_ptr(), 0o600) }, 0);
        let code = |n: &str| text(&g, &work.join(n).to_string_lossy(), false).err().map(|e| e.code);
        assert_eq!((code("bin"), code("big"), code("pipe"), code("none")), (Some("not_text"), Some("too_big"), Some("not_file"), Some("not_found")));
    }

    #[test]
    fn raw_comes_in_pieces_to_the_end() {
        let (_d, g, work) = rig();
        std::fs::write(work.join("f"), vec![7u8; 10]).unwrap();
        let p = work.join("f").to_string_lossy().to_string();
        let a = raw(&g, &p, 0, 4, false).unwrap();
        let b = raw(&g, &p, 8, 100, false).unwrap();
        assert_eq!((a["size"].as_u64(), a["eof"].as_bool(), b["eof"].as_bool()), (Some(10), Some(false), Some(true)));
        assert_eq!(B64.decode(b["b64"].as_str().unwrap()).unwrap().len(), 2);
    }

    #[test]
    fn rename_never_replaces_and_delete_takes_folders() {
        let (_d, g, work) = rig();
        let p = |n: &str| work.join(n).to_string_lossy().to_string();
        std::fs::write(work.join("a"), "a").unwrap();
        std::fs::write(work.join("b"), "b").unwrap();
        assert_eq!(rename(&g, &p("a"), &p("b"), false).err().map(|e| e.code), Some("exists"));
        rename(&g, &p("a"), &p("c"), false).unwrap();
        assert_eq!(std::fs::read_to_string(work.join("b")).unwrap(), "b");
        assert_eq!(rename(&g, &p("c"), "~/.ssh/c", false).err().map(|e| e.code), Some("denied"));
        mkdir(&g, &p("d/e"), true, false).unwrap();
        assert_eq!(mkdir(&g, &p("d"), false, false).err().map(|e| e.code), Some("exists"));
        delete(&g, &p("d"), false).unwrap();
        assert!(!work.join("d").exists());
    }

    #[test]
    fn an_upload_lands_whole_under_a_free_name() {
        let (_d, g, work) = rig();
        let up = Uploads::default();
        let id = up.piece(&g, &piece(None, &work, "n.txt", 0, b"he", false), false).unwrap()["id"].as_str().unwrap().to_string();
        assert!(up.piece(&g, &piece(Some(&id), &work, "", 5, b"x", false), false).is_err(), "out of order drops the upload");
        assert!(up.piece(&g, &piece(Some(&id), &work, "", 2, b"llo", true), false).is_err(), "and it is gone");
        for want in ["n.txt", "n (1).txt", "n (2).txt"] {
            let id = up.piece(&g, &piece(None, &work, "n.txt", 0, b"he", false), false).unwrap()["id"].as_str().unwrap().to_string();
            let done = up.piece(&g, &piece(Some(&id), &work, "", 2, b"llo", true), false).unwrap();
            assert_eq!(done["path"].as_str().unwrap(), work.join(want).to_string_lossy());
        }
        assert_eq!(std::fs::read_to_string(work.join("n (1).txt")).unwrap(), "hello");
        assert_eq!(std::fs::read_dir(&work).unwrap().count(), 3, "no temp file is left");
        for name in ["../x", "a/b", "", ".."] {
            assert!(up.piece(&g, &piece(None, &work, name, 0, b"x", true), false).is_err(), "{name:?}");
        }
        assert_eq!(up.piece(&g, &piece(None, Path::new("~/.ssh"), "k", 0, b"x", true), false).err().map(|e| e.code), Some("denied"));
    }

    #[test]
    fn a_listing_puts_folders_first_and_marks_links() {
        let (_d, g, work) = rig();
        std::fs::write(work.join("b.txt"), "1").unwrap();
        std::fs::create_dir(work.join("z")).unwrap();
        std::os::unix::fs::symlink(work.join("b.txt"), work.join("a-link")).unwrap();
        let l = list(&g, &work.to_string_lossy(), false).unwrap();
        let names: Vec<_> = l["entries"].as_array().unwrap().iter().map(|e| (e["name"].as_str().unwrap(), e["link"].as_bool().unwrap())).collect();
        assert_eq!(names, [("z", false), ("a-link", true), ("b.txt", false)]);
    }
}
