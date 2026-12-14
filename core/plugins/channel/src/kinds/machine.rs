//! The machine terminal: the person at a guest's machine, and its shell, through the tether.

use std::sync::Arc;

use async_trait::async_trait;
use awm_plugin_sdk::{Call, Level, VerbError};
use serde_json::{json, Value};

use crate::channel::{Channels, Write};
use crate::frame::{param, refuse, Action, Ask, Kind, Param};

const TEXT: Param = param("text", "string", "The message, the command line, or the keys.");
const TASK: Param = param("task", "number", "Machine: which task. Defaults to the newest open one.");

const ACTIONS: &[Action] = &[
    Action {
        verb: "open",
        name: "invite",
        about: "mint a tether session and return the `read_out` for the machine's owner; `os` is `windows` for PowerShell or `unix` for WSL, Linux and Mac, so ask",
        params: &[param("os", "string", "Machine: `windows` or `unix`. Ask the owner; do not guess.")],
        default: true,
        level: Level::Untrusted,
    },
    Action { verb: "close", name: "end", about: "end the session; the owner sees it end", params: &[], default: true, level: Level::Untrusted },
    Action { verb: "close", name: "stop", about: "stop one `task` and keep the session", params: &[TASK], default: false, level: Level::Untrusted },
    Action { verb: "post", name: "say", about: "send `text` to the owner", params: &[TEXT], default: true, level: Level::Untrusted },
    Action {
        verb: "post",
        name: "run",
        about: "run `text` as one command line in the owner's shell, and return its task id at once",
        params: &[TEXT, param("limit_s", "number", "Run: stop the command after this many seconds.")],
        default: false,
        level: Level::Untrusted,
    },
    Action { verb: "post", name: "keys", about: "type `text` as raw keystrokes into a task, such as \\u0003 for Ctrl-C", params: &[TEXT, TASK], default: false, level: Level::Untrusted },
    Action {
        verb: "post",
        name: "terminal",
        about: "open a terminal running `text`, or the owner's shell when empty, for a full-screen program",
        params: &[TEXT, param("cols", "number", "Terminal: width."), param("rows", "number", "Terminal: height.")],
        default: false,
        level: Level::Untrusted,
    },
    Action {
        verb: "post",
        name: "file",
        about: "put `file` in a fresh folder under the owner's temp directory",
        params: &[param("file", "string", "One file on your node, by absolute path.")],
        default: false,
        level: Level::Untrusted,
    },
    Action {
        verb: "get",
        name: "output",
        about: "the terminal output since your last read: each command, what it printed and how it ended; never pushed to you",
        params: &[
            param("wait", "number", "Output: seconds to wait for something to arrive (at most 90)."),
            param("until", "number", "Output: return once this task has ended."),
            TASK,
            param("raw", "boolean", "Output: keep it as base64."),
        ],
        default: true,
        level: Level::Untrusted,
    },
    Action { verb: "get", name: "status", about: "the session's open tasks, its `os` and the tether daemon's state", params: &[], default: false, level: Level::Untrusted },
];

pub struct Machine {
    pub ch: Arc<Channels>,
}

#[async_trait]
impl Kind for Machine {
    fn name(&self) -> &'static str {
        "machine"
    }

    fn about(&self) -> &'static str {
        "a terminal on a guest's machine through the tether; what its owner types arrives in your prompt as one line, and what a command prints you read with get."
    }

    fn actions(&self) -> &'static [Action] {
        ACTIONS
    }

    async fn held(&self, call: &Call) -> Vec<String> {
        let Ok(who) = super::holder(call) else { return vec![] };
        self.ch.store.of_holder(&who.node, &who.session, true).into_iter().filter(|r| r.kind == "machine").map(|r| r.name).collect()
    }

    async fn list(&self, call: &Call) -> Vec<Value> {
        let Ok(who) = super::holder(call) else { return vec![] };
        self.ch.store.of_holder(&who.node, &who.session, true).iter().filter(|r| r.kind == "machine").map(|r| self.ch.public(r)).collect()
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        let who = super::holder(&ask.call)?;
        let name = ask.name.as_deref();
        let shell = |keys, terminal| -> Result<Write, VerbError> {
            Ok(Write { target: "shell".into(), keys, terminal, task: ask.number("task")?, limit_s: ask.number("limit_s")?, cols: ask.number("cols")?, rows: ask.number("rows")? })
        };
        match (ask.verb.as_str(), ask.action.as_str()) {
            ("open", _) => self.ch.open(&who, "machine", ask.opt("os").as_deref(), false).await,
            ("close", "end") => self.ch.close(&who, name, None).await,
            ("close", "stop") => self.ch.close(&who, name, Some(ask.number("task")?.ok_or_else(|| refuse("close stop names the `task`"))?)).await,
            ("post", "say") => self.ch.write(&who, &ask.text("text"), name, Write { target: "say".into(), ..Write::default() }).await,
            ("post", "run") => self.ch.write(&who, &ask.text("text"), name, shell(false, false)?).await,
            ("post", "keys") => self.ch.write(&who, &ask.text("text"), name, shell(true, false)?).await,
            ("post", "terminal") => self.ch.write(&who, &ask.text("text"), name, shell(false, true)?).await,
            ("post", "file") => {
                let file = ask.opt("file").ok_or_else(|| refuse("post file names the `file`"))?;
                self.ch.send(&who, &file, None, &ask.text("text"), name, None).await
            }
            ("get", "output") => {
                let wait = ask.number("wait")?.unwrap_or(0) as f64;
                self.ch.drain(&who, name, wait, ask.number("until")?, ask.number("task")?, ask.yes("raw")).await
            }
            ("get", "status") => {
                let mut out = self.ch.status(&who, name).await?;
                Ok(out["channels"].as_array_mut().and_then(|a| a.pop()).unwrap_or(json!({})))
            }
            (verb, action) => Err(refuse(format!("machine has no {verb} {action}"))),
        }
    }
}
