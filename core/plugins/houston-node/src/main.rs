//! houston-node: the files and the terminal of this node, for the plugin `houston` and no one else.
//!
//! An agent reaches a tool through the gateway, whose calls carry no plugin name, and these verbs are
//! no user verbs. A call from a plugin carries the name its key proves, on this node or across an
//! edge. Each verb and the session check it, so that an agent cannot read a file or open a shell here.

mod git;
mod ops;
mod paths;
mod pty;

use std::sync::Arc;

use awm_plugin_sdk::{Call, Service, Session, VerbError, WsMsg};
use serde_json::{json, Value};

use crate::ops::{PieceArgs, Uploads};
use crate::paths::{Done, Guard};
use crate::pty::{Pty, Tmux};

const TOOL: &str = "houston-node";
const CALLER: &str = "houston";
const FRAME_IN_MAX: usize = 64 * 1024;

fn allowed(plugin: Option<&str>) -> bool {
    plugin == Some(CALLER)
}

fn only_houston(call: &Call) -> Result<(), VerbError> {
    allowed(call.caller_plugin()).then_some(()).ok_or_else(|| VerbError::permission("only Houston may call this"))
}

fn params(names: &[(&str, bool)]) -> Value {
    Value::Array(names.iter().map(|(name, required)| json!({"name": name, "required": required})).collect())
}

/// A result, or the refusal as `{ok: false, code, detail}`.
fn answer(done: Done<Value>) -> Result<Value, VerbError> {
    Ok(done.unwrap_or_else(|fail| fail.body()))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, VerbError> {
    tokio::task::spawn_blocking(work).await.map_err(|e| VerbError::runtime(e.to_string()))
}

struct Node {
    guard: Guard,
    uploads: Uploads,
    tmux: Tmux,
}

/// One verb: the caller is checked, then `run` gets the node, the call and whether it came from another node.
fn verb<F, Fut>(service: Service, node: &Arc<Node>, name: &str, about: &str, args: &[(&str, bool)], run: F) -> Service
where
    F: Fn(Arc<Node>, Call, bool) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Value, VerbError>> + Send + 'static,
{
    let node = node.clone();
    service.verb(TOOL, name, about, params(args), move |call: Call| {
        let (node, remote) = (node.clone(), call.remote());
        let refused = only_houston(&call);
        let ran = refused.is_ok().then(|| run(node, call, remote));
        async move {
            refused?;
            ran.expect("checked").await
        }
    })
}

fn text_arg(call: &Call, name: &str) -> Result<String, VerbError> {
    call.req::<String>(name)
}

fn build(service: Service, node: Arc<Node>) -> Service {
    let path = [("path", true)];
    let service = verb(service, &node, "list", "A folder's entries.", &path, |n, c, remote| async move {
        let path = text_arg(&c, "path")?;
        answer(blocking(move || ops::list(&n.guard, &path, remote)).await?)
    });
    let service = verb(service, &node, "text", "A file's UTF-8 text, up to 2 MB, with its hash.", &path, |n, c, remote| async move {
        let path = text_arg(&c, "path")?;
        answer(blocking(move || ops::text(&n.guard, &path, remote)).await?)
    });
    let service = verb(service, &node, "raw", "A piece of a file's bytes, at most 1 MB, as base64.", &[("path", true), ("offset", false), ("len", false)], |n, c, remote| async move {
        let (path, offset, len) = (text_arg(&c, "path")?, c.arg::<u64>("offset")?.unwrap_or(0), c.arg::<u64>("len")?.unwrap_or(ops::PIECE_MAX));
        answer(blocking(move || ops::raw(&n.guard, &path, offset, len, remote)).await?)
    });
    let service = verb(service, &node, "changes", "The changed files of the git repository that holds a folder.", &path, |n, c, remote| async move {
        answer(git::changes(&n.guard, &text_arg(&c, "path")?, remote).await)
    });
    let service = verb(service, &node, "diff", "A file as the last commit has it and as it is now.", &path, |n, c, remote| async move {
        answer(git::diff(&n.guard, &text_arg(&c, "path")?, remote).await)
    });
    let service = verb(service, &node, "write", "Replace a file's text if it is still the text with `hash`, or create it when `hash` is null.", &[("path", true), ("text", true), ("hash", false)], |n, c, remote| async move {
        let (path, text, hash) = (text_arg(&c, "path")?, text_arg(&c, "text")?, c.arg::<String>("hash")?);
        answer(blocking(move || ops::write(&n.guard, &path, &text, hash.as_deref(), remote)).await?)
    });
    let service = verb(service, &node, "mkdir", "Make a folder, with its parents when asked.", &[("path", true), ("parents", false)], |n, c, remote| async move {
        let (path, parents) = (text_arg(&c, "path")?, c.arg::<bool>("parents")?.unwrap_or(false));
        answer(blocking(move || ops::mkdir(&n.guard, &path, parents, remote)).await?)
    });
    let service = verb(service, &node, "rename", "Move a file or folder to a name that is free.", &[("path", true), ("to", true)], |n, c, remote| async move {
        let (path, to) = (text_arg(&c, "path")?, text_arg(&c, "to")?);
        answer(blocking(move || ops::rename(&n.guard, &path, &to, remote)).await?)
    });
    let service = verb(service, &node, "delete", "Delete a file, a link, or a folder with what is in it.", &path, |n, c, remote| async move {
        let path = text_arg(&c, "path")?;
        answer(blocking(move || ops::delete(&n.guard, &path, remote)).await?)
    });
    let service = verb(
        service,
        &node,
        "upload",
        "One piece of an upload. The first names `dir` and `name` and gets an `id`; the piece with `last` puts the file in place and gives its `path`.",
        &[("id", false), ("dir", false), ("name", false), ("offset", true), ("b64", true), ("last", false)],
        |n, c, remote| async move {
            let piece = PieceArgs {
                id: c.arg("id")?,
                dir: c.arg("dir")?.unwrap_or_default(),
                name: c.arg("name")?.unwrap_or_default(),
                offset: c.req("offset")?,
                b64: text_arg(&c, "b64")?,
                last: c.arg("last")?.unwrap_or(false),
            };
            answer(blocking(move || n.uploads.piece(&n.guard, &piece, remote)).await?)
        },
    );
    let terminal = node.clone();
    service.session("terminal", move |s: Session| terminal_session(terminal.clone(), s))
}

/// The folder a terminal opens in: the one asked for, else the home folder.
fn start_dir(node: &Node, init: &Value) -> std::path::PathBuf {
    let asked = init["cwd"].as_str().unwrap_or_default();
    let path = match asked.strip_prefix("~/") {
        Some(rest) => node.guard.home().join(rest),
        None if asked == "~" => node.guard.home().to_path_buf(),
        None => asked.into(),
    };
    if path.is_absolute() && path.is_dir() { path } else { node.guard.home().to_path_buf() }
}

fn size(init: &Value, key: &str, default: u16) -> u16 {
    init[key].as_u64().map(|n| n.clamp(1, 1000) as u16).unwrap_or(default)
}

/// Binary frames carry the terminal's bytes both ways, and a text frame from Houston is a resize.
async fn terminal_session(node: Arc<Node>, s: Session) -> anyhow::Result<()> {
    anyhow::ensure!(allowed(Some(&s.plugin)), "{} may not open a terminal", s.plugin);
    let mut bridge = s.open_bridge().await?;
    let (cwd, cols, rows) = (start_dir(&node, &s.init), size(&s.init, "cols", 80), size(&s.init, "rows", 24));
    let tmux = node.tmux.clone();
    let mut pty = match tokio::task::spawn_blocking(move || Pty::attach(&tmux, &cwd, cols, rows)).await? {
        Ok(pty) => pty,
        Err(e) => {
            let _ = bridge.send_json(&json!({"t": "end", "reason": format!("no terminal: {e}")})).await;
            bridge.close().await;
            return Ok(());
        }
    };
    let reason = loop {
        tokio::select! {
            msg = bridge.recv() => match msg {
                Some(WsMsg::Binary(bytes)) if bytes.len() <= FRAME_IN_MAX => {
                    if !pty.write(bytes) {
                        break "overrun";
                    }
                }
                Some(WsMsg::Text(text)) => {
                    let frame: Value = serde_json::from_str(&text).unwrap_or_default();
                    if frame["op"] == "resize" {
                        pty.resize(size(&frame, "cols", cols), size(&frame, "rows", rows));
                    }
                }
                Some(WsMsg::Binary(_)) => break "overrun",
                Some(WsMsg::Close(_)) | None => return Ok(()),
            },
            out = pty.output.recv() => match out {
                Some(bytes) => {
                    if bridge.send(WsMsg::Binary(bytes)).await.is_err() {
                        return Ok(());
                    }
                }
                None => break "exit",
            },
        }
    };
    let _ = bridge.send_json(&json!({"t": "end", "reason": reason})).await;
    bridge.close().await;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    let socket = std::env::var("AWM_HOUSTON_NODE_TMUX_SOCKET").ok().filter(|s| !s.is_empty());
    let guard = Guard::new(&home, &awm_plugin_sdk::config::awm_dir(), awm_plugin_sdk::privacy::hidden_path);
    build(Service::from_env()?, Arc::new(Node { guard, uploads: Uploads::default(), tmux: Tmux { socket } })).run().await
}

#[cfg(test)]
mod tests {
    use awm_plugin_sdk::{Caller, Env, TestService};

    use super::*;

    const VERBS: [(&str, &str); 10] = [
        ("list", r#"{"path": "~"}"#),
        ("text", r#"{"path": "~/a.txt"}"#),
        ("raw", r#"{"path": "~/a.txt"}"#),
        ("changes", r#"{"path": "~"}"#),
        ("diff", r#"{"path": "~/a.txt"}"#),
        ("write", r#"{"path": "~/w.txt", "text": "x"}"#),
        ("mkdir", r#"{"path": "~/d"}"#),
        ("rename", r#"{"path": "~/a.txt", "to": "~/b.txt"}"#),
        ("delete", r#"{"path": "~/a.txt"}"#),
        ("upload", r#"{"offset": 0, "b64": "", "dir": "~", "name": "u", "last": true}"#),
    ];

    async fn rig() -> (tempfile::TempDir, TestService) {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(home.join("a.txt"), "a").unwrap();
        let guard = Guard::new(&home, &home.join(".awm"), |_| false);
        let node = Arc::new(Node { guard, uploads: Uploads::default(), tmux: Tmux::default() });
        let env = Env::new("http://127.0.0.1:1", TOOL, "here", home.to_str().unwrap());
        (dir, build(Service::new(env), node).into_test().await.unwrap())
    }

    #[tokio::test]
    async fn only_the_plugin_houston_gets_an_answer() {
        let (_dir, svc) = rig().await;
        let caller = || Caller { node: "here".into(), ..Caller::default() };
        for (verb, args) in VERBS {
            let args: Value = serde_json::from_str(args).unwrap();
            for plugin in ["gateway", "reflection", "houston-node", "houston2", ""] {
                let e = svc.call_from(plugin, verb, args.clone(), caller(), None).await.unwrap_err();
                assert_eq!(e.error_class, "PermissionError", "{verb} as {plugin:?}");
            }
            assert_eq!(svc.call(verb, args.clone()).await.unwrap_err().error_class, "PermissionError", "{verb} for an agent through the gateway");
            let mut forged = args.clone();
            forged["_caller_plugin"] = json!("houston");
            assert!(svc.call(verb, forged).await.is_err(), "{verb} with a plugin name in its arguments");
            assert!(svc.call_from("houston", verb, args, caller(), None).await.is_ok(), "{verb} for houston");
        }
    }

    #[tokio::test]
    async fn a_refusal_is_an_answer_with_a_code() {
        let (_dir, svc) = rig().await;
        let said = svc.call_from("houston", "text", json!({"path": "~/missing"}), Caller::default(), None).await.unwrap();
        assert_eq!((said["ok"].as_bool(), said["code"].as_str()), (Some(false), Some("not_found")));
        let said = svc.call_from("houston", "text", json!({"path": "~/.ssh/id_ed25519"}), Caller::default(), None).await.unwrap();
        assert_eq!(said["code"].as_str(), Some("denied"));
    }

    #[test]
    fn only_the_name_houston_opens_a_terminal() {
        assert!(allowed(Some("houston")));
        assert!(!allowed(None) && !allowed(Some("gateway")) && !allowed(Some("houston-node")));
    }
}
