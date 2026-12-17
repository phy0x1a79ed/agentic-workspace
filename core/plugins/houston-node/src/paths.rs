//! Which paths a call may touch: the path is expanded and resolved through every link, then checked
//! against the stores of sign-ins and keys, and, for a call from another node, against the private marks.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

/// Why a call did not run, as `{ok: false, code, detail}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub code: &'static str,
    pub detail: String,
}

impl Fail {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Fail {
        Fail { code, detail: detail.into() }
    }

    pub fn io(e: &std::io::Error) -> Fail {
        use std::io::ErrorKind::*;
        let code = match e.kind() {
            NotFound => "not_found",
            PermissionDenied => "denied",
            AlreadyExists => "exists",
            _ => "io",
        };
        Fail::new(code, e.to_string())
    }

    pub fn body(&self) -> Value {
        json!({"ok": false, "code": self.code, "detail": self.detail})
    }
}

pub type Done<T> = Result<T, Fail>;

/// Folders and files under the home folder that hold sign-ins and keys.
const HOME_STORES: [&str; 13] = [
    ".ssh", ".gnupg", ".claude/.credentials.json", ".aws", ".config/gh", ".kube", ".netrc", ".git-credentials", ".docker/config.json",
    ".config/gcloud", ".config/rclone", ".pypirc", ".npmrc",
];
/// The parts of the awm state folder that hold tokens, secrets and keys.
const AWM_STORES: [&str; 5] = ["tokens", "secrets", "keys", "env", "edge.token"];
/// A Codex sign-in, wherever its home is.
const CODEX_AUTH: [&str; 2] = [".codex", "auth.json"];

pub struct Guard {
    home: PathBuf,
    stores: Vec<PathBuf>,
    /// Whether the private marks cover a path, asked for a call from another node.
    hidden: fn(&str) -> bool,
}

impl Guard {
    pub fn new(home: &Path, awm_dir: &Path, hidden: fn(&str) -> bool) -> Guard {
        let named = HOME_STORES.iter().map(|s| home.join(s)).chain(AWM_STORES.iter().map(|s| awm_dir.join(s)));
        // A store that is a link is refused under both names.
        let stores = named.flat_map(|s| [std::fs::canonicalize(&s).ok(), Some(s)]).flatten().collect();
        Guard { home: std::fs::canonicalize(home).unwrap_or_else(|_| home.into()), stores, hidden }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// `raw` as an absolute path with `~/` expanded.
    fn expand(&self, raw: &str) -> Done<PathBuf> {
        if raw.is_empty() || raw.contains('\0') {
            return Err(Fail::new("bad_path", "the path is empty or holds a NUL"));
        }
        let path = match raw {
            "~" => self.home.clone(),
            _ => match raw.strip_prefix("~/") {
                Some(rest) => self.home.join(rest),
                None => PathBuf::from(raw),
            },
        };
        path.is_absolute().then_some(path).ok_or_else(|| Fail::new("bad_path", "the path is not absolute"))
    }

    /// The path with every link resolved. A part that does not exist yet stays as written, and may not hold `..`.
    /// With `follow_last` false the last part stays a link: a rename or a delete works on the link itself.
    fn resolve(&self, raw: &str, follow_last: bool) -> Done<PathBuf> {
        let path = self.expand(raw)?;
        let parts: Vec<Component> = path.components().collect();
        let mut at = PathBuf::from("/");
        let mut missing = false;
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            match part {
                Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
                Component::ParentDir if missing => return Err(Fail::new("bad_path", "`..` after a part that does not exist")),
                Component::ParentDir => {
                    at = at.parent().map(Path::to_path_buf).unwrap_or(at);
                }
                Component::Normal(name) => {
                    at.push(name);
                    if missing {
                        continue;
                    }
                    match std::fs::symlink_metadata(&at) {
                        Ok(m) if m.is_symlink() && (follow_last || !last) => {
                            at = std::fs::canonicalize(&at).map_err(|e| Fail::new("denied", format!("a link that leads nowhere: {e}")))?;
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing = true,
                        Err(e) => return Err(Fail::io(&e)),
                    }
                }
            }
        }
        Ok(at)
    }

    fn secret(&self, path: &Path, contains: bool) -> bool {
        let codex = path.ends_with(CODEX_AUTH.iter().collect::<PathBuf>());
        codex || self.stores.iter().any(|s| path.starts_with(s) || (contains && s.starts_with(path)))
    }

    fn check(&self, path: &Path, contains: bool, remote: bool) -> Done<()> {
        if self.secret(path, contains) {
            return Err(Fail::new("denied", "that holds sign-ins or keys"));
        }
        if remote && (self.hidden)(&path.to_string_lossy()) {
            return Err(Fail::new("not_found", "no such path"));
        }
        Ok(())
    }

    /// A path to read, list or write, links followed. A folder that holds a store may be listed.
    pub fn open(&self, raw: &str, remote: bool) -> Done<PathBuf> {
        let path = self.resolve(raw, true)?;
        self.check(&path, false, remote)?;
        Ok(path)
    }

    /// A path to rename, move or delete: the link itself, never its target, and never a folder that holds a store, or the home folder.
    pub fn entry(&self, raw: &str, remote: bool) -> Done<PathBuf> {
        let path = self.resolve(raw, false)?;
        self.check(&path, true, remote)?;
        if self.home.starts_with(&path) {
            return Err(Fail::new("denied", "that holds the home folder"));
        }
        if let Ok(target) = std::fs::canonicalize(&path) {
            self.check(&target, true, remote)?;
        }
        Ok(path)
    }

    /// Whether a listing shows `path` to this caller.
    pub fn shows(&self, path: &Path, remote: bool) -> bool {
        !remote || !(self.hidden)(&path.to_string_lossy())
    }
}

/// A file name that stays in its folder.
pub fn plain_name(name: &str) -> Done<&str> {
    let bad = name.is_empty() || name.len() > 255 || name == "." || name == ".." || name.contains(['/', '\0']);
    (!bad).then_some(name).ok_or_else(|| Fail::new("bad_name", "not a file name"))
}

pub fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or(OsStr::new("/")).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn rig() -> (tempfile::TempDir, Guard) {
        let dir = tempfile::tempdir().unwrap();
        let (home, awm) = (dir.path().join("home"), dir.path().join("awm"));
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join("work/.codex")).unwrap();
        std::fs::create_dir_all(awm.join("tokens")).unwrap();
        std::fs::write(home.join(".ssh/id"), "k").unwrap();
        std::fs::write(home.join("work/note.txt"), "n").unwrap();
        std::fs::write(home.join("work/.codex/auth.json"), "{}").unwrap();
        let guard = Guard::new(&home, &awm, |p| p.contains("/private"));
        (dir, guard)
    }

    fn code(r: Done<PathBuf>) -> &'static str {
        r.err().map(|f| f.code).unwrap_or("ok")
    }

    #[test]
    fn the_stores_are_closed_however_the_path_is_written() {
        let (dir, g) = rig();
        let home = g.home().to_path_buf();
        symlink(home.join(".ssh"), home.join("work/innocent")).unwrap();
        symlink(home.join(".ssh/id"), home.join("work/alias")).unwrap();
        symlink(home.join("work"), home.join("loop")).unwrap();
        for raw in ["~/.ssh", "~/.ssh/id", "~/work/../.ssh/id", "~/work/innocent/id", "~/work/alias", "~/loop/../.ssh/id", "~/work/.codex/auth.json", "~/work/innocent/new-file"] {
            assert_eq!(code(g.open(raw, false)), "denied", "{raw}");
        }
        assert_eq!(code(g.open("~/nope/../work/innocent/id", false)), "bad_path", "no `..` once a part is missing, or a link after it goes unseen");
        let awm = std::fs::canonicalize(dir.path().join("awm")).unwrap();
        assert_eq!(code(g.open(&format!("{}/tokens/x", awm.display()), false)), "denied");
        assert_eq!(code(g.open("~/work/note.txt", false)), "ok");
        assert_eq!(code(g.open("~/work/new.txt", false)), "ok");
        assert_eq!(code(g.open("~/.claude", false)), "ok", "a folder that merely holds a store may be listed");
    }

    #[test]
    fn a_dangling_link_is_not_a_place_to_create_a_file() {
        let (_dir, g) = rig();
        let home = g.home().to_path_buf();
        symlink(home.join(".ssh/authorized_keys"), home.join("work/trap")).unwrap();
        symlink(home.join("nowhere"), home.join("work/dangling")).unwrap();
        assert_eq!(code(g.open("~/work/trap", false)), "denied");
        assert_eq!(code(g.open("~/work/dangling", false)), "denied");
    }

    #[test]
    fn a_rename_or_delete_works_on_the_link_and_spares_the_folders_that_hold_stores() {
        let (_dir, g) = rig();
        let home = g.home().to_path_buf();
        symlink(home.join("work/note.txt"), home.join("work/fine")).unwrap();
        symlink(home.join(".ssh/id"), home.join("work/bad")).unwrap();
        assert_eq!(g.entry("~/work/fine", false).unwrap(), home.join("work/fine"));
        assert_eq!(code(g.entry("~/work/bad", false)), "denied");
        for raw in ["~", "~/.claude", "~/.ssh", "/"] {
            assert_eq!(code(g.entry(raw, false)), "denied", "{raw}");
        }
    }

    #[test]
    fn a_call_from_another_node_does_not_see_the_private_marks() {
        let (_dir, g) = rig();
        std::fs::create_dir_all(g.home().join("private")).unwrap();
        assert_eq!(code(g.open("~/private/x", true)), "not_found");
        assert_eq!(code(g.open("~/private/x", false)), "ok");
        assert!(!g.shows(&g.home().join("private"), true) && g.shows(&g.home().join("private"), false));
    }

    #[test]
    fn paths_must_be_plain_and_absolute() {
        let (_dir, g) = rig();
        for raw in ["", "relative/x", "~x", "/a\0b"] {
            assert_eq!(code(g.open(raw, false)), "bad_path", "{raw:?}");
        }
        assert!(plain_name("a b.txt").is_ok());
        for n in ["", ".", "..", "a/b", "a\0"] {
            assert!(plain_name(n).is_err(), "{n:?}");
        }
    }
}
