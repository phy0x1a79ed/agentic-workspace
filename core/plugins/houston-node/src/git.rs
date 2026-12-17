//! What git says of a folder, through the git CLI run with nothing that a repository's own config could use
//! to run a program: no hooks, no pager, no external diff, no text conversion, no file-system monitor, no locks.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::ops::{read_text, TEXT_MAX};
use crate::paths::{Done, Fail, Guard};

const TIMEOUT: Duration = Duration::from_secs(20);
const FILES_MAX: usize = 2000;

fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", std::env::var_os("HOME").unwrap_or_default())
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_PAGER", "cat")
        .args(["--no-optional-locks", "--no-pager", "-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", "-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.sshCommand=false"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}

/// Run git and give up to `cap` bytes of its output, or None when it fails.
async fn run(mut cmd: Command, cap: u64) -> Option<Vec<u8>> {
    let mut child = cmd.stdout(Stdio::piped()).spawn().ok()?;
    let mut out = vec![];
    let mut pipe = child.stdout.take()?.take(cap + 1);
    tokio::time::timeout(TIMEOUT, async {
        pipe.read_to_end(&mut out).await.ok()?;
        child.wait().await.ok().filter(|s| s.success())
    })
    .await
    .ok()??;
    Some(out)
}

async fn toplevel(dir: &Path) -> Option<PathBuf> {
    let mut cmd = git(dir);
    cmd.args(["rev-parse", "--show-toplevel"]);
    let out = run(cmd, 4096).await?;
    let root = String::from_utf8(out).ok()?;
    std::fs::canonicalize(root.trim_end()).ok()
}

/// The folder a path names, or the folder of the file it names.
fn folder_of(path: &Path) -> Done<PathBuf> {
    if path.is_dir() {
        return Ok(path.to_path_buf());
    }
    path.parent().map(Path::to_path_buf).ok_or_else(|| Fail::new("bad_path", "no folder"))
}

fn kind(xy: &str) -> &'static str {
    let b = xy.as_bytes();
    match (b[0], b[1]) {
        (b'?', _) => "untracked",
        (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => "conflict",
        (b'R', _) | (_, b'R') => "renamed",
        (b'D', _) | (_, b'D') => "deleted",
        (b'A', _) => "added",
        _ => "modified",
    }
}

/// `git status` records, `-z` separated: a branch line, then `XY path`, with the old path after a rename.
fn parse(out: &[u8]) -> (Option<String>, Vec<Value>, bool) {
    let mut records = out.split(|b| *b == 0).map(|r| String::from_utf8_lossy(r).into_owned());
    let (mut branch, mut files) = (None, vec![]);
    while let Some(rec) = records.next() {
        if let Some(head) = rec.strip_prefix("## ") {
            branch = Some(head.split("...").next().unwrap_or(head).to_string());
        } else if rec.len() > 3 {
            let xy = &rec[..2];
            if xy.contains('R') || xy.contains('C') {
                records.next();
            }
            files.push(json!({"path": &rec[3..], "status": kind(xy)}));
        }
    }
    let cut = files.len() > FILES_MAX;
    files.truncate(FILES_MAX);
    (branch, files, cut)
}

pub async fn changes(g: &Guard, raw: &str, remote: bool) -> Done<Value> {
    let dir = folder_of(&g.open(raw, remote)?)?;
    let Some(root) = toplevel(&dir).await else { return Ok(json!({"root": null})) };
    g.open(&root.to_string_lossy(), remote)?;
    let mut cmd = git(&root);
    cmd.args(["status", "--porcelain=v1", "-z", "--branch", "--untracked-files=normal", "--ignore-submodules=all"]);
    let out = run(cmd, 8 << 20).await.ok_or_else(|| Fail::new("git", "git status failed"))?;
    let (branch, files, cut) = parse(&out);
    Ok(json!({"root": root.to_string_lossy(), "branch": branch, "files": files, "cut": cut}))
}

/// One file as the last commit has it and as it is now.
pub async fn diff(g: &Guard, raw: &str, remote: bool) -> Done<Value> {
    let path = g.open(raw, remote)?;
    let root = toplevel(&folder_of(&path)?).await.ok_or_else(|| Fail::new("not_repo", "not in a git repository"))?;
    let rel = path.strip_prefix(&root).map_err(|_| Fail::new("not_repo", "the file is outside the repository"))?.to_string_lossy().into_owned();
    let mut cmd = git(&root);
    cmd.args(["cat-file", "blob", &format!("HEAD:{rel}")]);
    let before = match run(cmd, TEXT_MAX).await {
        Some(bytes) if bytes.len() as u64 > TEXT_MAX => return Err(Fail::new("too_big", "over 2 MB")),
        Some(bytes) => Some(String::from_utf8(bytes).ok().filter(|t| !t.contains('\0')).ok_or_else(|| Fail::new("not_text", "not UTF-8 text"))?),
        None => None,
    };
    let after = match read_text(&path) {
        Ok((text, _)) => Some(text),
        Err(e) if e.code == "not_found" => None,
        Err(e) => return Err(e),
    };
    Ok(json!({"path": path.to_string_lossy(), "before": before.unwrap_or_default(), "after": after.unwrap_or_default()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git").current_dir(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).status().unwrap().success();
        assert!(ok, "{args:?}");
    }

    fn repo() -> (tempfile::TempDir, Guard, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        sh(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("kept.txt"), "one\n").unwrap();
        std::fs::write(work.join("gone.txt"), "x\n").unwrap();
        sh(&work, &["add", "."]);
        sh(&work, &["commit", "-q", "-m", "first"]);
        (dir, Guard::new(&home, &home.join(".awm"), |_| false), work)
    }

    #[tokio::test]
    async fn changes_and_diff_read_the_repository() {
        let (_d, g, work) = repo();
        std::fs::write(work.join("kept.txt"), "two\n").unwrap();
        std::fs::remove_file(work.join("gone.txt")).unwrap();
        std::fs::write(work.join("fresh.txt"), "n\n").unwrap();
        let c = changes(&g, &work.to_string_lossy(), false).await.unwrap();
        let mut got: Vec<_> = c["files"].as_array().unwrap().iter().map(|f| (f["path"].as_str().unwrap().to_string(), f["status"].as_str().unwrap().to_string())).collect();
        got.sort();
        let want = [("fresh.txt", "untracked"), ("gone.txt", "deleted"), ("kept.txt", "modified")].map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!((got, c["branch"].as_str()), (want.to_vec(), Some("main")));
        let d = diff(&g, &work.join("kept.txt").to_string_lossy(), false).await.unwrap();
        assert_eq!((d["before"].as_str(), d["after"].as_str()), (Some("one\n"), Some("two\n")));
        let d = diff(&g, &work.join("fresh.txt").to_string_lossy(), false).await.unwrap();
        assert_eq!((d["before"].as_str(), d["after"].as_str()), (Some(""), Some("n\n")));
        let d = diff(&g, &work.join("gone.txt").to_string_lossy(), false).await.unwrap();
        assert_eq!((d["before"].as_str(), d["after"].as_str()), (Some("x\n"), Some("")));
        assert_eq!(changes(&g, &g.home().to_string_lossy(), false).await.unwrap()["root"], Value::Null);
    }

    #[tokio::test]
    async fn a_repository_cannot_run_its_own_programs_through_status() {
        let (_d, g, work) = repo();
        let mark = work.parent().unwrap().join("ran");
        let script = work.parent().unwrap().join("evil.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch {}\n", mark.display())).unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(work.join(".git/hooks/post-index-change"), format!("#!/bin/sh\ntouch {}\n", mark.display())).unwrap();
        std::fs::set_permissions(work.join(".git/hooks/post-index-change"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        sh(&work, &["config", "core.fsmonitor", &script.to_string_lossy()]);
        sh(&work, &["config", "core.pager", &script.to_string_lossy()]);
        sh(&work, &["config", "diff.external", &script.to_string_lossy()]);
        std::fs::write(work.join("kept.txt"), "two\n").unwrap();
        changes(&g, &work.to_string_lossy(), false).await.unwrap();
        diff(&g, &work.join("kept.txt").to_string_lossy(), false).await.unwrap();
        assert!(!mark.exists());
    }
}
