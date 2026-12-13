//! The bot chat: a Discord or Slack chat that one of social's bot accounts is in, used as the bot.
//!
//! social holds the accounts and enforces each chat's level, so every call goes to social with
//! the caller's token. A chat is named `<account>/<channel>`. A seated chat is the seat kind's;
//! this kind is the unmanaged use, which `open mount` starts and the session's end ends.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use awm_plugin_sdk::{Call, Level, VerbError};
use serde_json::{json, Value};

use super::{backend, pick};
use crate::frame::{param, refuse, Action, Ask, Kind, Param};

const MESSAGE: Param = param("message_id", "string", "Chat: the message, by its platform id. Defaults to your latest line's.");
const TEXT: Param = param("text", "string", "The message.");

const ACTIONS: &[Action] = &[
    Action {
        verb: "open",
        name: "mount",
        about: "hold the chat: each new message in it is typed into your prompt as one line, until you close it or your session ends",
        params: &[param("force", "boolean", "Mount: take the chat from the session holding it.")],
        default: true,
        level: Level::Untrusted,
    },
    Action { verb: "close", name: "unmount", about: "let the chat go", params: &[], default: true, level: Level::Untrusted },
    Action {
        verb: "post",
        name: "message",
        about: "send `text` and `files` as the bot, in `thread` when given",
        params: &[
            TEXT,
            param("thread", "string", "Chat: the thread to answer in."),
            param("files", "array", "Files on your node, by absolute path."),
            param("quiet", "boolean", "Chat: send without a notification where the platform allows."),
        ],
        default: true,
        level: Level::Untrusted,
    },
    Action {
        verb: "post",
        name: "react",
        about: "put `emoji` on a message, or take it off with `remove`",
        params: &[param("emoji", "string", "React: a unicode emoji, or `<:name:id>` on Discord, `name` on Slack."), param("remove", "boolean", "React: take it off."), MESSAGE],
        default: false,
        level: Level::Untrusted,
    },
    Action {
        verb: "post",
        name: "forward",
        about: "forward a message of this chat to the seat of chat `to`, with a `note`",
        params: &[param("to", "string", "Forward: the target chat's channel id."), param("note", "string", "Forward: a note beside it."), MESSAGE],
        default: false,
        level: Level::Untrusted,
    },
    Action {
        verb: "get",
        name: "history",
        about: "social's synced copy of the chat, edits applied",
        params: &[param("since", "string", "History: from this time on."), param("limit", "number", "History: at most this many."), param("include_deleted", "boolean", "History: keep deleted messages.")],
        default: true,
        level: Level::Untrusted,
    },
    Action {
        verb: "get",
        name: "fetch",
        about: "the chat's messages live from the platform",
        params: &[param("limit", "number", "History: at most this many."), param("before", "string", "Fetch: messages before this message id.")],
        default: false,
        level: Level::Untrusted,
    },
    Action { verb: "get", name: "files", about: "save a message's attachments on your node", params: &[MESSAGE, param("idx", "number", "Files: only this attachment.")], default: false, level: Level::Untrusted },
    Action { verb: "patch", name: "edit", about: "rewrite your message `message_id` to `text`", params: &[MESSAGE, TEXT], default: false, level: Level::Untrusted },
    Action {
        verb: "patch",
        name: "take_back",
        about: "take back your message `message_id`: its text becomes `deleted: <reason>`",
        params: &[MESSAGE, param("reason", "string", "Take back: why.")],
        default: false,
        level: Level::Untrusted,
    },
];

/// How long social's account list is kept before it is read again.
const ACCOUNTS_FOR: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct Bot {
    accounts: Mutex<Option<(Instant, Vec<String>)>>,
}

/// A chat's two halves.
fn split(name: &str) -> Result<(&str, &str), VerbError> {
    name.split_once('/').filter(|(a, c)| !a.is_empty() && !c.is_empty()).ok_or_else(|| refuse(format!("a chat is named <account>/<channel>, not {name:?}")))
}

impl Bot {
    async fn accounts(&self, call: &Call) -> Vec<String> {
        if let Some((_, names)) = self.accounts.lock().unwrap_or_else(|p| p.into_inner()).as_ref().filter(|(at, _)| at.elapsed() < ACCOUNTS_FOR) {
            return names.clone();
        }
        let Ok(out) = backend(call, "social", "accounts", json!({}), None, 30).await else { return vec![] };
        let names: Vec<String> = out["accounts"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str().map(str::to_string)).collect();
        *self.accounts.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), names.clone()));
        names
    }
}

/// The rows of one account's `social seats` answer: its chats that are no seat, each one only
/// for its holder when `me` names the caller.
fn listed(account: &str, seats: &Value, me: Option<&str>) -> Vec<Value> {
    let chats = seats["seats"].as_array().into_iter().flatten().filter(|c| c["seat"].is_null());
    chats
        .filter(|c| me.is_none_or(|s| c["holder"]["session_id"] == json!(s)))
        .map(|chat| json!({"name": format!("{account}/{}", chat["id"].as_str().unwrap_or("")), "chat": chat["name"], "chat_kind": chat["kind"], "holder": chat["holder"]}))
        .collect()
}

#[async_trait]
impl Kind for Bot {
    fn name(&self) -> &'static str {
        "bot"
    }

    fn about(&self) -> &'static str {
        "a Discord or Slack chat one of social's bot accounts is in, named <account>/<channel>, used as the bot at the chat's level."
    }

    fn actions(&self) -> &'static [Action] {
        ACTIONS
    }

    async fn owns(&self, call: &Call, name: &str) -> bool {
        match name.split_once('/') {
            Some((account, _)) => self.accounts(call).await.iter().any(|a| a == account),
            None => false,
        }
    }

    /// Every chat of every bot account for a trusted caller or a plugin; for any other session,
    /// only the chats it holds.
    async fn list(&self, call: &Call) -> Vec<Value> {
        let me = call.caller_session().filter(|_| !call.trusted()).map(str::to_string);
        let mut rows = vec![];
        for account in self.accounts(call).await {
            let Ok(out) = backend(call, "social", "seats", json!({"account": account}), None, 30).await else { continue };
            rows.extend(listed(&account, &out, me.as_deref()));
        }
        rows
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        let (account, channel) = split(ask.named()?)?;
        let at = |keys: &[&str]| {
            let mut a = pick(&ask.call, keys);
            a.insert("account".into(), json!(account));
            a.insert("channel".into(), json!(channel));
            Value::Object(a)
        };
        let social = |verb: &'static str, args: Value, secs: u64| backend(&ask.call, "social", verb, args, None, secs);
        match (ask.verb.as_str(), ask.action.as_str()) {
            ("open", _) => social("mount", at(&["force"]), 60).await,
            ("close", _) => social("unmount", at(&[]), 60).await,
            ("post", "message") => social("send", at(&["text", "thread", "files", "quiet"]), 300).await,
            ("post", "react") => social("react", at(&["emoji", "remove", "message_id"]), 60).await,
            ("post", "forward") => {
                let to = ask.opt("to").ok_or_else(|| refuse("forward names the target chat with `to`"))?;
                let mut args = pick(&ask.call, &["message_id", "note"]);
                args.insert("account".into(), json!(account));
                args.insert("channel".into(), json!(to));
                social("forward", Value::Object(args), 60).await
            }
            ("get", "history") => social("history", at(&["since", "limit", "include_deleted"]), 60).await,
            ("get", "fetch") => social("fetch", at(&["limit", "before"]), 60).await,
            ("get", "files") => social("download_attachments", at(&["message_id", "idx"]), 300).await,
            ("patch", action) => {
                let message = ask.opt("message_id").ok_or_else(|| refuse(format!("{action} names your message by `message_id`")))?;
                let mut args = json!({"action": if action == "edit" { "edit" } else { "delete" }, "account": account, "channel": channel, "message_id": message});
                match action {
                    "edit" => args["text"] = json!(ask.opt("text").ok_or_else(|| refuse("edit gives the new `text`"))?),
                    _ => args["reason"] = json!(ask.opt("reason").ok_or_else(|| refuse("take_back gives a `reason`"))?),
                }
                social("chat_patch", args, 60).await
            }
            (verb, action) => Err(refuse(format!("bot chat has no {verb} {action}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_below_trusted_lists_only_the_chats_it_holds() {
        let seats = json!({"seats": [
            {"id": "C1", "name": "general", "seat": null, "holder": {"session_id": "cc11"}},
            {"id": "C2", "name": "ops", "seat": null, "holder": null},
            {"id": "D3", "name": "tony", "seat": {"state": "empty"}, "holder": null},
        ]});
        let names = |me| listed("opal", &seats, me).iter().map(|r| r["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(None), ["opal/C1", "opal/C2"], "a trusted caller sees every chat that is no seat");
        assert_eq!(names(Some("cc11")), ["opal/C1"]);
        assert!(names(Some("cc99")).is_empty());
    }
}
