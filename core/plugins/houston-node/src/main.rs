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

use awm_plugin_sdk::{Bridge, Call, Service, Session, VerbError, WsMsg};
use serde_json::{json, Value};

use crate::ops::{PieceArgs, Uploads};
use crate::paths::{Done, Guard};
use crate::pty::{Pty, Tmux};

const HALVES_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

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
    terminals: Terminals,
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

/// A terminal that has its client and waits for its input half.
struct Live {
    pty: Arc<Pty>,
    /// Goes true when either half ends, and ends the other.
    ended: tokio::sync::watch::Sender<bool>,
}

/// The terminals in the making, by the id Houston gave both of its sessions.
#[derive(Default)]
pub struct Terminals {
    live: std::sync::Mutex<std::collections::HashMap<String, Arc<Live>>>,
    arrived: tokio::sync::Notify,
}

impl Terminals {
    fn get(&self, id: &str) -> Option<Arc<Live>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner()).get(id).cloned()
    }

    async fn wait_for(&self, id: &str) -> Option<Arc<Live>> {
        let wait = async {
            loop {
                let arrival = self.arrived.notified();
                if let Some(found) = self.get(id) {
                    return found;
                }
                arrival.await;
            }
        };
        tokio::time::timeout(HALVES_WAIT, wait).await.ok()
    }
}

/// A terminal is two sessions that Houston opens together, because a session's socket cannot be read and
/// written at once from one task: `out` makes the tmux client and sends its bytes, `in` takes the keys and the
/// resizes. Binary frames carry the terminal's bytes, and a text frame from Houston is a resize.
async fn terminal_session(node: Arc<Node>, s: Session) -> anyhow::Result<()> {
    anyhow::ensure!(allowed(Some(&s.plugin)), "{} may not open a terminal", s.plugin);
    let bridge = s.open_bridge().await?;
    let id = s.init["id"].as_str().filter(|id| (8..=64).contains(&id.len())).ok_or_else(|| anyhow::anyhow!("a terminal needs an id"))?.to_string();
    match s.init["half"].as_str() {
        Some("out") => terminal_out(&node, &s.init, id, bridge).await,
        Some("in") => terminal_in(&node, &id, bridge).await,
        _ => anyhow::bail!("a terminal half is in or out"),
    }
}

async fn terminal_out(node: &Node, init: &Value, id: String, mut bridge: Bridge) -> anyhow::Result<()> {
    let (cwd, cols, rows, tmux) = (start_dir(node, init), size(init, "cols", 80), size(init, "rows", 24), node.tmux.clone());
    let (pty, mut output) = match tokio::task::spawn_blocking(move || Pty::attach(&tmux, &cwd, cols, rows)).await? {
        Ok(made) => made,
        Err(e) => {
            let _ = bridge.send_json(&json!({"t": "end", "reason": format!("no terminal: {e}")})).await;
            bridge.close().await;
            return Ok(());
        }
    };
    let live = Arc::new(Live { pty: Arc::new(pty), ended: tokio::sync::watch::channel(false).0 });
    node.terminals.live.lock().unwrap_or_else(|p| p.into_inner()).insert(id.clone(), live.clone());
    node.terminals.arrived.notify_waiters();
    let mut ended = live.ended.subscribe();
    let reason = loop {
        tokio::select! {
            out = output.recv() => match out {
                Some(bytes) => {
                    if bridge.send(WsMsg::Binary(bytes)).await.is_err() {
                        break None;
                    }
                }
                None => break Some("exit"),
            },
            _ = ended.changed() => break None,
        }
    };
    node.terminals.live.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
    live.ended.send_replace(true);
    if let Some(reason) = reason {
        let _ = bridge.send_json(&json!({"t": "end", "reason": reason})).await;
    }
    bridge.close().await;
    Ok(())
}

async fn terminal_in(node: &Node, id: &str, mut bridge: Bridge) -> anyhow::Result<()> {
    let live = node.terminals.wait_for(id).await.ok_or_else(|| anyhow::anyhow!("no terminal {id} came up"))?;
    let mut ended = live.ended.subscribe();
    loop {
        // Cancelling a read can lose the part of a frame already read, which is fine only because the session ends here.
        tokio::select! {
            msg = bridge.recv() => match msg {
                Some(WsMsg::Binary(bytes)) if bytes.len() <= FRAME_IN_MAX => {
                    if !live.pty.write(bytes) {
                        break;
                    }
                }
                Some(WsMsg::Text(text)) => {
                    let frame: Value = serde_json::from_str(&text).unwrap_or_default();
                    if frame["op"] == "resize" {
                        live.pty.resize(size(&frame, "cols", 80), size(&frame, "rows", 24));
                    }
                }
                _ => break,
            },
            _ = ended.changed() => break,
        }
    }
    live.ended.send_replace(true);
    bridge.close().await;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).ok_or_else(|| anyhow::anyhow!("no HOME"))?;
    let socket = std::env::var("AWM_HOUSTON_NODE_TMUX_SOCKET").ok().filter(|s| !s.is_empty());
    let guard = Guard::new(&home, &awm_plugin_sdk::config::awm_dir(), awm_plugin_sdk::privacy::hidden_path);
    build(Service::from_env()?, Arc::new(Node { guard, uploads: Uploads::default(), tmux: Tmux { socket }, terminals: Terminals::default() })).run().await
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
        let node = Arc::new(Node { guard, uploads: Uploads::default(), tmux: Tmux::default(), terminals: Terminals::default() });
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
