//! The `exhibits` folder of a checkout: one small JSON file for each exhibit and each group, so that branches merge
//! without conflicts. Houston gives the files their meaning, and is the only writer, one change at a time.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{json, Value};

use crate::ops::mtime_ms;
use crate::paths::{Done, Fail, Guard};

const FOLDER: &str = "exhibits";
const FILE_MAX: u64 = 16 * 1024;

/// `x` or `g`, eight hex digits, `.json`.
fn checked(name: &str) -> Done<&str> {
    let ok = name.strip_suffix(".json").and_then(|n| n.strip_prefix(['x', 'g'])).is_some_and(|id| id.len() == 8 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    ok.then_some(name).ok_or_else(|| Fail::new("bad_name", "not the name of an exhibit's file"))
}

fn write(dir: &Path, name: &str, text: &str) -> Done<()> {
    let io = |e: std::io::Error| Fail::io(&e);
    let mut file = tempfile::Builder::new().prefix(".exhibit-").tempfile_in(dir).map_err(io)?;
    file.write_all(text.as_bytes()).map_err(io)?;
    file.as_file().set_permissions(std::fs::Permissions::from_mode(0o644)).map_err(io)?;
    file.persist(dir.join(name)).map(drop).map_err(|e| Fail::io(&e.error))
}

pub fn folder(g: &Guard, root: &str, put: BTreeMap<String, String>, remove: Vec<String>, remote: bool) -> Done<Value> {
    let root = g.open(root, remote)?;
    if !root.is_dir() {
        return Err(Fail::new("not_found", "no such checkout"));
    }
    let dir = root.join(FOLDER);
    for name in put.keys().chain(&remove) {
        checked(name)?;
    }
    if !put.is_empty() {
        std::fs::create_dir_all(&dir).map_err(|e| Fail::io(&e))?;
    }
    for (name, text) in &put {
        write(&dir, name, text)?;
    }
    for name in &remove {
        match std::fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Fail::io(&e)),
            _ => {}
        }
    }
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let small = entry.metadata().is_ok_and(|m| m.is_file() && m.len() <= FILE_MAX);
        if small && checked(&name).is_ok() {
            if let Ok(text) = std::fs::read_to_string(entry.path()) {
                files.insert(name, text);
            }
        }
    }
    Ok(json!({"files": files}))
}

pub fn stat(g: &Guard, sets: &[Vec<String>], remote: bool) -> Value {
    let one = |raw: &String| {
        let path = g.open(raw, remote).ok()?;
        let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
        Some(json!({"path": path.to_string_lossy(), "size": meta.len(), "mtime": mtime_ms(&meta), "private": g.private(&path)}))
    };
    json!({"files": sets.iter().map(|set| set.iter().find_map(one)).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_takes_only_exhibit_files_and_stat_gives_the_first_file_there() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let g = Guard::new(&home, &home.join(".awm"), |p| p.contains("hidden"));
        let put = |name: &str| folder(&g, "~", [(name.to_string(), "{}".to_string())].into(), vec![], false);
        for bad in ["../x00000000.json", "x0000000.json", "xABCDEF01.json", "README.md"] {
            assert_eq!(put(bad).unwrap_err().code, "bad_name", "{bad}");
        }
        assert!(!home.join(FOLDER).exists(), "a refused change makes nothing");
        put("x0123abcd.json").unwrap();
        std::fs::write(home.join("exhibits/README.md"), "x").unwrap();
        assert_eq!(put("g0123abcd.json").unwrap()["files"], json!({"g0123abcd.json": "{}", "x0123abcd.json": "{}"}));
        let left = folder(&g, "~", BTreeMap::new(), vec!["g0123abcd.json".into(), "gffffffff.json".into()], false).unwrap();
        assert_eq!(left["files"], json!({"x0123abcd.json": "{}"}));
        std::fs::create_dir(home.join("hidden")).unwrap();
        std::fs::write(home.join("hidden/a"), "abc").unwrap();
        let sets = [vec!["~/none".to_string(), "~/hidden".into(), "~/hidden/a".into()], vec!["~/none".into()]];
        let found = stat(&g, &sets, false);
        assert_eq!((&found["files"][0]["size"], &found["files"][0]["private"], &found["files"][1]), (&json!(3), &json!(true), &Value::Null));
        assert_eq!(stat(&g, &sets, true)["files"][0], Value::Null, "another node does not see it");
    }
}
