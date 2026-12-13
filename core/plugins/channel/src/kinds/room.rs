//! The web room: a chat at the public host's relay, held by this node's sessions as its host.

use std::sync::Arc;

use async_trait::async_trait;
use awm_plugin_sdk::{Call, Level, VerbError};
use serde_json::{json, Value};

use crate::channel::{Channels, Write};
use crate::frame::{param, refuse, Action, Ask, Kind, Param};

const TEXT: Param = param("text", "string", "The message.");
const FILES: Param = param("files", "array", "Files on your node, by absolute path.");
const FILE: Param = param("file", "string", "One file on your node, by absolute path.");
const SEQ: Param = param("seq", "number", "A message's number, as history gives it.");

const ACTIONS: &[Action] = &[
    Action {
        verb: "open",
        name: "new",
        about: "a new room and its link; `persistent` keeps it until you close it, `encrypt` offers end-to-end encryption at once",
        params: &[param("persistent", "boolean", "Room: no idle or age limit."), param("encrypt", "boolean", "Room: offer end-to-end encryption.")],
        default: true,
        level: Level::Untrusted,
    },
    Action { verb: "open", name: "join", about: "join a plain room another of our sessions holds, by `name`", params: &[], default: false, level: Level::Untrusted },
    Action {
        verb: "open",
        name: "encrypt",
        about: "move a room you hold to end-to-end encryption; the answer is a password for Tony to pass on by another route",
        params: &[],
        default: false,
        level: Level::Untrusted,
    },
    Action { verb: "close", name: "leave", about: "leave the room; the last member to leave ends it", params: &[], default: true, level: Level::Untrusted },
    Action { verb: "post", name: "message", about: "send `text`", params: &[TEXT], default: true, level: Level::Untrusted },
    Action { verb: "post", name: "file", about: "upload `files` into the room, with `text` beside them", params: &[FILES, FILE, TEXT], default: false, level: Level::Untrusted },
    Action {
        verb: "get",
        name: "history",
        about: "the room's messages from the relay's record, with each gap in their numbers marked; `after` and `limit` page",
        params: &[param("after", "number", "History: only messages above this number."), param("limit", "number", "History: at most this many.")],
        default: true,
        level: Level::Untrusted,
    },
    Action { verb: "get", name: "files", about: "save the files message `seq` carried on this node", params: &[SEQ], default: false, level: Level::Untrusted },
    Action { verb: "patch", name: "clear", about: "empty the room's history, files and numbering, keeping its link", params: &[], default: false, level: Level::Untrusted },
    Action { verb: "patch", name: "take_back", about: "take back message `seq` you sent", params: &[SEQ], default: false, level: Level::Untrusted },
    Action { verb: "patch", name: "replace", about: "replace the file you uploaded under the same name with `file`", params: &[FILE], default: false, level: Level::Untrusted },
];

pub struct Room {
    pub ch: Arc<Channels>,
}

/// Every file path a call names, in `files` or `file`.
pub fn paths(ask: &Ask) -> Vec<String> {
    let mut out: Vec<String> = ask.call.args.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    out.extend(ask.opt("file"));
    out
}

#[async_trait]
impl Kind for Room {
    fn name(&self) -> &'static str {
        "room"
    }

    fn about(&self) -> &'static str {
        "a private web room at the relay, whose link you give the other side; each message from it arrives in your prompt as one line, and you answer as the room's host."
    }

    fn actions(&self) -> &'static [Action] {
        ACTIONS
    }

    async fn held(&self, call: &Call) -> Vec<String> {
        let Ok(who) = super::holder(call) else { return vec![] };
        self.ch.store.of_holder(&who.node, &who.session, true).into_iter().filter(|r| r.kind == "room").map(|r| r.name).collect()
    }

    async fn owns(&self, call: &Call, name: &str) -> bool {
        self.held(call).await.iter().any(|h| h == name) || call.args.get("action").and_then(Value::as_str) == Some("join")
    }

    async fn list(&self, call: &Call) -> Vec<Value> {
        let Ok(who) = super::holder(call) else { return vec![] };
        self.ch.store.of_holder(&who.node, &who.session, true).iter().filter(|r| r.kind == "room").map(|r| self.ch.public(r)).collect()
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        let who = super::holder(&ask.call)?;
        let name = ask.name.as_deref();
        match (ask.verb.as_str(), ask.action.as_str()) {
            ("open", "new") => {
                let mut opened = self.ch.open(&who, "room", None, ask.yes("persistent")).await?;
                if ask.yes("encrypt") {
                    let offer = self.ch.encrypt(&who, opened["name"].as_str()).await?;
                    opened["password"] = offer["password"].clone();
                    opened["next"] = offer["next"].clone();
                }
                Ok(opened)
            }
            ("open", "join") => self.ch.join(&who, ask.named()?).await,
            ("open", "encrypt") => self.ch.encrypt(&who, name).await,
            ("close", _) => self.ch.close(&who, name, None).await,
            ("post", "message") => self.ch.write(&who, &ask.text("text"), name, Write { target: "say".into(), ..Write::default() }).await,
            ("post", "file") => {
                let files = paths(&ask);
                if files.is_empty() {
                    return Err(refuse("post file names `files` on your node"));
                }
                let mut sent = vec![];
                for (i, path) in files.iter().enumerate() {
                    let text = if i == 0 { ask.text("text") } else { String::new() };
                    sent.push(self.ch.send(&who, path, None, &text, name, None).await?);
                }
                Ok(json!({"sent": sent}))
            }
            ("get", "history") => self.ch.history(&who, name, ask.number("after")?, ask.number("limit")?).await,
            ("get", "files") => self.ch.message_files(&who, name, ask.number("seq")?.ok_or_else(|| refuse("get files names the message by `seq`"))?).await,
            ("patch", "clear") => self.ch.clear(&who, name).await,
            ("patch", "take_back") => self.ch.take_back(&who, name, ask.number("seq")?.ok_or_else(|| refuse("take_back names your message by `seq`"))?).await,
            ("patch", "replace") => {
                let file = ask.opt("file").or_else(|| paths(&ask).into_iter().next()).ok_or_else(|| refuse("replace names the new `file`"))?;
                self.ch.replace(&who, name, &file).await
            }
            (verb, action) => Err(refuse(format!("room has no {verb} {action}"))),
        }
    }
}
