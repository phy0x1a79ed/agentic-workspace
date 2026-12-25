//! Tony's buckets: his mail and chats (`inbox`, ordered), his drives (`drive`, folders) and his
//! calendar (`calendar`, events).
//!
//! social holds every account and decides who may use it, so each call goes to social with the
//! caller's token and its refusal comes back as it is. A bucket pushes nothing and cannot be
//! seated: `open` returns a handle and `close` lets it go. Nothing here sends as Tony: an inbox
//! takes a Gmail draft or files staged in a chat's compose box, and Tony sends them himself. A
//! calendar takes events of his own, with no guests.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use awm_plugin_sdk::{Call, Level, VerbError};
use serde_json::{json, Map, Value};

use super::backend;
use crate::frame::{param, refuse, Action, Ask, Kind, Param};

/// How long social's list of buckets is kept before it is read again.
const NAMES_FOR: Duration = Duration::from_secs(300);

const fn action(verb: &'static str, name: &'static str, about: &'static str, params: &'static [Param], default: bool) -> Action {
    Action { verb, name, about, params, default, level: Level::Untrusted }
}

const OPEN: Action = action("open", "open", "check you may use the bucket and return its handle; it pushes nothing, and it cannot be seated", &[], true);
const CLOSE: Action = action("close", "close", "let the bucket go", &[], true);

const CHAT: Param = param("chat", "string", "Inbox: the mailbox, sender address, channel or chat, by id or name; `get chats` lists them.");
const LIMIT: Param = param("limit", "number", "History: at most this many.");
const MESSAGE: Param = param("message_id", "string", "Chat: the message, by its platform id. Defaults to your latest line's.");
const FILES: Param = param("files", "array", "Files on your node, by absolute path.");
const BUCKET_FILES: Param = param("bucket_files", "array", "Inbox: files from a drive, as [{bucket, path}].");
const PATH: Param = param("path", "string", "Drive: the file or folder, relative to the drive's root.");

const INBOX: &[Action] = &[
    OPEN,
    CLOSE,
    action("get", "fetch", "a chat's or mailbox's latest messages, oldest first, with their attachments listed", &[CHAT, LIMIT, param("before", "string", "Fetch: messages before this message id.")], true),
    action("get", "chats", "the bucket's mailboxes, labels, channels or chats", &[param("include_dms", "boolean", "Chats: DMs too, on a Slack account.")], false),
    action("get", "search", "search the account's own index: Gmail's search syntax, or Slack's", &[param("query", "string", "Search: what to look for."), CHAT, LIMIT], false),
    action("get", "files", "save a message's attachments on your node", &[CHAT, MESSAGE, param("idx", "number", "Files: only this attachment.")], false),
    action(
        "post",
        "draft",
        "save a Gmail draft for Tony to finish and send; nothing is sent",
        &[
            param("recipients", "string", "Draft: the To addresses, comma separated."),
            param("cc", "string", "Draft: the Cc addresses."),
            param("subject", "string", "Draft: the subject."),
            param("text", "string", "The message."),
            param("reply_to", "string", "Draft: the message id it answers."),
            param("file", "string", "One file on your node, by absolute path."),
            FILES,
            BUCKET_FILES,
        ],
        false,
    ),
    action("post", "stage", "put files in a chat's compose box in alcor's browser for Tony to send; nothing is sent", &[CHAT, param("file", "string", "One file on your node, by absolute path."), FILES, BUCKET_FILES], false),
];

const TARGET: Param = param("to", "string", "Drive: the new path, or for rename the new name.");
const OVERWRITE: Param = param("overwrite", "boolean", "Drive: replace what is at the target.");
const PARENTS: Param = param("parents", "boolean", "Drive: make the missing folders above the path.");

const DRIVE: &[Action] = &[
    OPEN,
    action("open", "reconnect", "sign a Google drive in again when its connection is broken. It answers the page Tony approves; call again with the address that page returned to", &[param("answer", "string", "Reconnect: the whole address the page returned to.")], false),
    CLOSE,
    action("get", "ls", "a folder's entries", &[PATH, param("recursive", "boolean", "Ls: every entry below the folder."), LIMIT], true),
    action("get", "stat", "one entry", &[PATH], false),
    action("get", "search", "files whose name holds `query`", &[param("query", "string", "Search: what to look for."), PATH, LIMIT], false),
    action(
        "get",
        "download",
        "save a file on your node, at any size",
        &[PATH, param("offset", "number", "Download: the byte to start at, set by the gateway for a large file."), param("modified", "string", "Download: the file's version, set by the gateway.")],
        false,
    ),
    action("post", "upload", "write `file` at `path`, replacing what is there", &[PATH, param("file", "string", "One file on your node, by absolute path."), FILES, param("mime", "string", "Upload: its type."), PARENTS], true),
    action("post", "mkdir", "make the folder `path` and any missing above it", &[PATH], false),
    action("patch", "move", "move `path` to `to`", &[PATH, TARGET, OVERWRITE, PARENTS], false),
    action("patch", "copy", "copy `path` to `to`", &[PATH, TARGET, OVERWRITE, PARENTS], false),
    action("patch", "rename", "give `path` the name `to`, in the same folder", &[PATH, TARGET, OVERWRITE], false),
    action("patch", "delete", "delete `path`; a drive's root is never deleted", &[PATH], false),
];

const START: Param = param("start", "string", "Calendar: a date, or a date and time in Tony's time (UTC-7), such as `2027-01-02 18:30`. A date alone is an all-day event.");
const END: Param = param("end", "string", "Calendar: the end, written as `start` is. A date is the last day, whole.");
const TITLE: Param = param("title", "string", "Calendar: the event's title.");
const WHERE: Param = param("where", "string", "Calendar: the event's place.");
const NOTES: Param = param("notes", "string", "Calendar: the event's description.");

const CALENDAR: &[Action] = &[
    OPEN,
    action("open", "reconnect", "sign the calendar in, for the first time or when its connection is broken. It answers the page Tony approves; call again with the address that page returned to", &[param("answer", "string", "Reconnect: the whole address the page returned to.")], false),
    CLOSE,
    action("get", "events", "the events from `start` to `end`, the coming week by default, each occurrence of a repeating one on its own row", &[START, END, param("query", "string", "Search: what to look for."), LIMIT], true),
    action("post", "add", "add an event of Tony's own; it takes no guests and nobody is told", &[TITLE, START, END, WHERE, NOTES, param("repeat", "string", "Calendar: daily, weekly, monthly, yearly, or a rule such as FREQ=WEEKLY;COUNT=10.")], true),
    action(
        "patch",
        "change",
        "change `event_id`; nobody is told, and an event with guests or another organizer is refused. An empty `where` or `notes` clears it",
        &[param("event_id", "string", "Calendar: the event, as `get events` gives it."), TITLE, START, END, WHERE, NOTES, param("series", "boolean", "Calendar: change every occurrence of a repeating event, not the one named.")],
        true,
    ),
];

/// social's rows of one listing, kept a while so a name resolves without a call each time.
/// Only a trusted caller's rows are kept: social shows a lower caller fewer, and those would
/// hide the rest from the next trusted call.
#[derive(Default)]
struct Names {
    rows: Mutex<Option<(Instant, Vec<Value>)>>,
}

impl Names {
    async fn get(&self, call: &Call, verb: &str, key: &str) -> Vec<Value> {
        let trusted = call.level() >= Level::Trusted;
        if let Some((_, rows)) = self.rows.lock().unwrap_or_else(|p| p.into_inner()).as_ref().filter(|(at, _)| trusted && at.elapsed() < NAMES_FOR) {
            return rows.clone();
        }
        let Ok(out) = backend(call, "social", verb, json!({"probe": false}), None, 30).await else { return vec![] };
        let rows: Vec<Value> = out[key].as_array().cloned().unwrap_or_default();
        if trusted && !rows.is_empty() {
            *self.rows.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), rows.clone()));
        }
        rows
    }

    async fn find(&self, call: &Call, verb: &str, key: &str, name: &str) -> Option<Value> {
        self.get(call, verb, key).await.into_iter().find(|r| r["name"] == name)
    }
}

/// social's rows of one listing, each probed now, with `live` and the `error` of one that does not answer.
async fn probed(call: &Call, least: Level, verb: &str, key: &str) -> Vec<Value> {
    if call.level() < least {
        return vec![];
    }
    match backend(call, "social", verb, json!({"probe": true}), None, 120).await {
        Ok(out) => out[key].as_array().cloned().unwrap_or_default(),
        Err(e) => vec![json!({"name": "social", "live": false, "error": e.message})],
    }
}

/// The arguments `keys` names, each `(from, to)` renamed, with `extra` set over them.
fn args(given: &Value, keys: &[(&str, &str)], extra: &[(&str, Value)]) -> Value {
    let mut out: Map<String, Value> = keys.iter().filter_map(|(from, to)| given.get(*from).filter(|v| !v.is_null()).map(|v| (to.to_string(), v.clone()))).collect();
    for (k, v) in extra {
        out.insert(k.to_string(), v.clone());
    }
    Value::Object(out)
}

/// One social verb, its arguments and its timeout in seconds.
type Plan = (&'static str, Value, u64);

/// A handle's answer: the bucket's own row, once social has admitted the caller.
async fn handle(ask: &Ask, verb: &str, key: &str, kind: &str) -> Result<Value, VerbError> {
    let name = ask.named()?;
    let out = backend(&ask.call, "social", verb, json!({"probe": false}), None, 30).await?;
    if out["pending"] == true {
        return Ok(out);
    }
    let row = out[key].as_array().into_iter().flatten().find(|r| r["name"] == name).cloned().ok_or_else(|| refuse(format!("no {kind} named {name:?}; `channel list kind={kind}` shows them")))?;
    Ok(json!({"handle": name, "kind": kind, "bucket": row}))
}

/// Tony's mail and chats: a Gmail or Slack account, or a chat site read through alcor's browser.
#[derive(Default)]
pub struct Inbox {
    names: Names,
}

#[async_trait]
impl Kind for Inbox {
    fn name(&self) -> &'static str {
        "inbox"
    }

    fn about(&self) -> &'static str {
        "Tony's own mail and chats: his Gmail and Slack accounts, and Slack, Teams and Discord through his tabs in alcor's browser. Ordered, read as Tony, and never sent: a draft or staged files only."
    }

    fn actions(&self) -> &'static [Action] {
        INBOX
    }

    /// Below trusted, `tony_accounts` files a grant request with Tony, so a name lookup skips
    /// the inbox and such a caller names `kind=inbox`.
    async fn owns(&self, call: &Call, name: &str) -> bool {
        call.level() >= Level::Trusted && self.names.find(call, "tony_accounts", "accounts", name).await.is_some()
    }

    async fn list(&self, call: &Call) -> Vec<Value> {
        if call.level() < Level::Trusted {
            return vec![];
        }
        self.names.get(call, "tony_accounts", "accounts").await.into_iter().map(|r| json!({"name": r["name"], "platform": r["platform"], "via": r["via"]})).collect()
    }

    async fn check(&self, call: &Call) -> Vec<Value> {
        probed(call, Level::Trusted, "tony_accounts", "accounts").await
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        match ask.verb.as_str() {
            "open" => return handle(&ask, "tony_accounts", "accounts", "inbox").await,
            "close" => return Ok(json!({"closed": ask.named()?})),
            _ => {}
        }
        let name = ask.named()?;
        let browser = self.names.find(&ask.call, "tony_accounts", "accounts", name).await.is_some_and(|r| r["via"] == "browser");
        let (verb, args, secs) = inbox_plan(&ask.action, name, browser, &ask.call.args)?;
        backend(&ask.call, "social", verb, args, None, secs).await
    }
}

/// The social verb behind one inbox action on bucket `name`, read through the browser or not.
fn inbox_plan(action: &str, name: &str, browser: bool, given: &Value) -> Result<Plan, VerbError> {
    let account = || ("account", json!(name));
    let site = || ("site", json!(name));
    Ok(match (action, browser) {
        ("fetch", false) => ("tony_fetch", args(given, &[("chat", "channel"), ("limit", "limit"), ("before", "before")], &[account()]), 120),
        ("fetch", true) => {
            if given.get("chat").and_then(Value::as_str).is_none_or(str::is_empty) {
                return Err(refuse("fetch on a chat site names the `chat`; `get chats` lists them"));
            }
            ("tony_chat_read", args(given, &[("chat", "chat"), ("limit", "limit")], &[site()]), 120)
        }
        ("chats", false) => ("tony_channels", args(given, &[("include_dms", "include_dms")], &[account()]), 120),
        ("chats", true) => ("tony_chat_read", args(given, &[], &[site()]), 120),
        ("search", false) => ("tony_search", args(given, &[("query", "query"), ("chat", "channel"), ("limit", "limit")], &[account()]), 120),
        ("search", true) => return Err(refuse(format!("{name} is read through the browser and has no search; fetch a chat"))),
        ("files", false) => ("tony_download", args(given, &[("chat", "channel"), ("message_id", "message_id"), ("idx", "idx")], &[account()]), 300),
        ("files", true) => ("tony_chat_download", args(given, &[("chat", "chat"), ("message_id", "message_id"), ("idx", "idx")], &[site()]), 300),
        ("draft", false) => {
            let keys = [("recipients", "to"), ("cc", "cc"), ("subject", "subject"), ("text", "body"), ("reply_to", "reply_to"), ("file", "file"), ("files", "files"), ("bucket_files", "bucket_files")];
            ("tony_draft", args(given, &keys, &[account()]), 300)
        }
        ("draft", true) => return Err(refuse(format!("{name} is a chat site: `stage` puts files in a chat's compose box"))),
        ("stage", true) => ("tony_chat_stage", args(given, &[("chat", "chat"), ("file", "file"), ("files", "files"), ("bucket_files", "bucket_files")], &[site()]), 180),
        ("stage", false) => return Err(refuse(format!("{name} is an account: `draft` saves a Gmail draft, and a Slack account takes none"))),
        (action, _) => return Err(refuse(format!("an inbox has no action {action}"))),
    })
}

/// Tony's drives: Google Drive, OneDrive and SharePoint folders.
#[derive(Default)]
pub struct Drive {
    names: Names,
}

#[async_trait]
impl Kind for Drive {
    fn name(&self) -> &'static str {
        "drive"
    }

    fn about(&self) -> &'static str {
        "Tony's drives: Google Drive, OneDrive and SharePoint folders, used as Tony. A cooperative session reads and adds to the lab drives; the rest take Tony's grant. Paths are relative to the drive's root."
    }

    fn actions(&self) -> &'static [Action] {
        DRIVE
    }

    async fn owns(&self, call: &Call, name: &str) -> bool {
        self.names.find(call, "buckets", "buckets", name).await.is_some()
    }

    /// The drives social shows this caller: a cooperative session sees the lab drives alone.
    async fn list(&self, call: &Call) -> Vec<Value> {
        if call.level() < Level::Cooperative {
            return vec![];
        }
        let Ok(out) = backend(call, "social", "buckets", json!({"probe": false}), None, 30).await else { return vec![] };
        out["buckets"].as_array().into_iter().flatten().map(|r| json!({"name": r["name"], "drive": r["kind"], "root": r["root"]})).collect()
    }

    async fn check(&self, call: &Call) -> Vec<Value> {
        probed(call, Level::Cooperative, "buckets", "buckets").await
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        match ask.verb.as_str() {
            "open" if ask.action == "reconnect" => {
                let given = args(&ask.call.args, &[("answer", "answer")], &[("bucket", json!(ask.named()?))]);
                return backend(&ask.call, "social", "bucket_reconnect", given, None, 120).await;
            }
            "open" => return handle(&ask, "buckets", "buckets", "drive").await,
            "close" => return Ok(json!({"closed": ask.named()?})),
            _ => {}
        }
        let (verb, args, secs) = drive_plan(&ask.action, ask.named()?, &ask.call.args)?;
        backend(&ask.call, "social", verb, args, None, secs).await
    }
}

/// The social verb behind one drive action on drive `name`.
fn drive_plan(action: &str, name: &str, given: &Value) -> Result<Plan, VerbError> {
    let bucket = || ("bucket", json!(name));
    let moved = |verb: &'static str, dst: String| (verb, args(given, &[("path", "src"), ("overwrite", "overwrite"), ("parents", "parents")], &[bucket(), ("dst", json!(dst))]), 3600);
    let to = || given.get("to").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string).ok_or_else(|| refuse(format!("{action} names the target with `to`")));
    Ok(match action {
        "ls" => ("bucket_ls", args(given, &[("path", "path"), ("recursive", "recursive"), ("limit", "limit")], &[bucket()]), 600),
        "stat" => ("bucket_stat", args(given, &[("path", "path")], &[bucket()]), 120),
        "search" => ("bucket_search", args(given, &[("query", "query"), ("path", "path"), ("limit", "limit")], &[bucket()]), 120),
        "download" => ("bucket_get", args(given, &[("path", "path"), ("offset", "offset"), ("modified", "modified")], &[bucket()]), 3600),
        "upload" => ("bucket_put", args(given, &[("path", "path"), ("file", "file"), ("files", "files"), ("mime", "mime"), ("parents", "parents")], &[bucket()]), 3600),
        "mkdir" => ("bucket_mkdir", args(given, &[("path", "path")], &[bucket()]), 120),
        "move" => moved("bucket_mv", to()?),
        "copy" => moved("bucket_cp", to()?),
        "rename" => {
            let new = to()?;
            if new.contains('/') {
                return Err(refuse("rename takes a name in `to`, not a path; `move` takes a path"));
            }
            let path = given.get("path").and_then(Value::as_str).unwrap_or("").trim_end_matches('/');
            moved("bucket_mv", path.rsplit_once('/').map_or(new.clone(), |(parent, _)| format!("{parent}/{new}")))
        }
        "delete" => ("bucket_rm", args(given, &[("path", "path")], &[bucket()]), 300),
        action => return Err(refuse(format!("a drive has no action {action}"))),
    })
}

/// Tony's own Google calendar.
#[derive(Default)]
pub struct Calendar {
    names: Names,
}

#[async_trait]
impl Kind for Calendar {
    fn name(&self) -> &'static str {
        "calendar"
    }

    fn about(&self) -> &'static str {
        "Tony's own Google calendar, in his time (UTC-7). An agent reads it, and adds and changes events that are his alone: no guests, and nobody is told."
    }

    fn actions(&self) -> &'static [Action] {
        CALENDAR
    }

    /// Below trusted, `calendars` files a grant request with Tony, as an inbox lookup does.
    async fn owns(&self, call: &Call, name: &str) -> bool {
        call.level() >= Level::Trusted && self.names.find(call, "calendars", "calendars", name).await.is_some()
    }

    async fn list(&self, call: &Call) -> Vec<Value> {
        if call.level() < Level::Trusted {
            return vec![];
        }
        self.names.get(call, "calendars", "calendars").await
    }

    async fn check(&self, call: &Call) -> Vec<Value> {
        probed(call, Level::Trusted, "calendars", "calendars").await
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        match (ask.verb.as_str(), ask.action.as_str()) {
            ("open", "open") => return handle(&ask, "calendars", "calendars", "calendar").await,
            ("close", _) => return Ok(json!({"closed": ask.named()?})),
            _ => {}
        }
        let (verb, args, secs) = calendar_plan(&ask.action, ask.named()?, &ask.call.args)?;
        backend(&ask.call, "social", verb, args, None, secs).await
    }
}

/// The social verb behind one calendar action on calendar `name`.
fn calendar_plan(action: &str, name: &str, given: &Value) -> Result<Plan, VerbError> {
    // The frame takes any kind's arguments, so a guest list would vanish without a word.
    if ["recipients", "cc", "to"].iter().any(|k| given.get(*k).is_some_and(|v| !v.is_null() && v != "")) {
        return Err(refuse("a calendar event here takes no guests: an invitation goes out only from Tony. Leave them out, and ask him to invite them"));
    }
    let (verb, keys): (&'static str, &[&str]) = match action {
        "reconnect" => ("calendar_reconnect", &["answer"]),
        "events" => ("calendar_events", &["start", "end", "query", "limit"]),
        "add" => ("calendar_add", &["title", "start", "end", "where", "notes", "repeat"]),
        "change" => ("calendar_change", &["event_id", "title", "start", "end", "where", "notes", "series"]),
        action => return Err(refuse(format!("a calendar has no action {action}"))),
    };
    let keys: Vec<(&str, &str)> = keys.iter().map(|k| (*k, *k)).collect();
    Ok((verb, args(given, &keys, &[("calendar", json!(name))]), 120))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Registry;
    use std::sync::Arc;

    #[test]
    fn each_inbox_action_reaches_its_social_verb_and_nothing_sends() {
        let given = json!({"chat": "INBOX", "limit": 5, "recipients": "a@b.c", "text": "hi", "file": "/tmp/f", "query": "q", "message_id": "m1"});
        let verb = |action: &str, browser: bool| inbox_plan(action, "gmail", browser, &given).map(|(v, a, _)| (v, a));
        assert_eq!(verb("fetch", false).unwrap(), ("tony_fetch", json!({"account": "gmail", "channel": "INBOX", "limit": 5})));
        assert_eq!(verb("fetch", true).unwrap(), ("tony_chat_read", json!({"site": "gmail", "chat": "INBOX", "limit": 5})));
        assert_eq!(verb("chats", true).unwrap(), ("tony_chat_read", json!({"site": "gmail"})));
        assert_eq!(verb("draft", false).unwrap(), ("tony_draft", json!({"account": "gmail", "to": "a@b.c", "body": "hi", "file": "/tmp/f"})));
        assert_eq!(verb("stage", true).unwrap().0, "tony_chat_stage");
        assert_eq!(verb("files", false).unwrap(), ("tony_download", json!({"account": "gmail", "channel": "INBOX", "message_id": "m1"})));
        assert!(verb("stage", false).is_err() && verb("draft", true).is_err() && verb("search", true).is_err());
        assert!(inbox_plan("fetch", "slack", true, &json!({})).unwrap_err().message.contains("names the `chat`"));
        for a in INBOX {
            assert!(!["send", "reply", "forward"].contains(&a.name), "{} reads like a send", a.name);
        }
    }

    #[test]
    fn each_drive_action_reaches_its_social_verb() {
        let given = json!({"path": "docs/a.txt", "to": "b.txt", "overwrite": true, "offset": 7, "modified": "v1"});
        let plan = |action: &str| drive_plan(action, "lab", &given).map(|(v, a, _)| (v, a));
        assert_eq!(plan("rename").unwrap(), ("bucket_mv", json!({"bucket": "lab", "src": "docs/a.txt", "dst": "docs/b.txt", "overwrite": true})));
        assert_eq!(plan("move").unwrap().1["dst"], "b.txt");
        assert_eq!(plan("copy").unwrap().0, "bucket_cp");
        assert_eq!(plan("download").unwrap(), ("bucket_get", json!({"bucket": "lab", "path": "docs/a.txt", "offset": 7, "modified": "v1"})), "a large file's next piece carries on");
        assert_eq!(plan("delete").unwrap(), ("bucket_rm", json!({"bucket": "lab", "path": "docs/a.txt"})));
        assert!(drive_plan("rename", "lab", &json!({"path": "a", "to": "x/y"})).is_err());
        assert!(drive_plan("move", "lab", &json!({"path": "a"})).unwrap_err().message.contains("`to`"));
    }

    /// The gateway refuses a call this plugin's manifest does not declare.
    #[test]
    fn every_social_verb_a_bucket_calls_is_declared() {
        let plugin: toml::Table = include_str!("../../awm-plugin.toml").parse().unwrap();
        let declared = plugin["calls"].as_array().unwrap().iter().find(|c| c.get("tool").and_then(|t| t.as_str()) == Some("social")).unwrap()["verbs"].as_array().unwrap();
        let given = json!({"path": "a", "to": "b", "chat": "c"});
        let mut called = vec!["tony_accounts", "buckets", "bucket_reconnect", "calendars"];
        for browser in [true, false] {
            called.extend(INBOX.iter().filter_map(|a| inbox_plan(a.name, "x", browser, &given).ok()).map(|p| p.0));
        }
        called.extend(DRIVE.iter().filter_map(|a| drive_plan(a.name, "x", &given).ok()).map(|p| p.0));
        called.extend(CALENDAR.iter().filter_map(|a| calendar_plan(a.name, "x", &json!({})).ok()).map(|p| p.0));
        for verb in called {
            assert!(declared.iter().any(|d| d.as_str() == Some(verb)), "{verb} is called and not declared");
        }
    }

    #[test]
    fn each_calendar_action_reaches_its_social_verb_and_guests_are_refused() {
        let given = json!({"title": "Dinner", "start": "2027-01-02 18:30", "where": "", "event_id": "e1", "series": true, "limit": 5});
        let plan = |action: &str| calendar_plan(action, "tony", &given).map(|(v, a, _)| (v, a)).unwrap();
        assert_eq!(plan("events"), ("calendar_events", json!({"calendar": "tony", "start": "2027-01-02 18:30", "limit": 5})));
        assert_eq!(plan("add"), ("calendar_add", json!({"calendar": "tony", "title": "Dinner", "start": "2027-01-02 18:30", "where": ""})));
        assert_eq!(plan("change"), ("calendar_change", json!({"calendar": "tony", "event_id": "e1", "title": "Dinner", "start": "2027-01-02 18:30", "where": "", "series": true})));
        assert!(calendar_plan("add", "tony", &json!({"title": "Dinner", "recipients": "a@b.c"})).unwrap_err().message.contains("no guests"));
    }

    #[tokio::test]
    async fn a_bucket_is_never_seated_and_describe_lists_its_actions() {
        let r = Registry::new().with(Arc::new(Inbox::default())).with(Arc::new(Drive::default())).with(Arc::new(Calendar::default()));
        let d = r.description();
        assert!(d.contains("inbox: ") && d.contains("post: draft, stage.") && d.contains("patch: move, copy, rename, delete.") && d.contains("post: add*. get: events*. patch: change*."), "{d}");
        let env = awm_plugin_sdk::Env::new("http://127.0.0.1:1", "channel", "testnode", "/tmp");
        let svc = r.publish(awm_plugin_sdk::Service::new(env)).into_test().await.unwrap();
        for kind in ["inbox", "drive", "calendar"] {
            for action in ["create", "start", "claim"] {
                let e = svc.call("open", json!({"kind": kind, "name": "gmail", "action": action, "_caller_trust": "trusted"})).await.unwrap_err();
                assert!(e.message.contains(&format!("open on a {kind} takes action open")) && e.message.contains(&format!("not '{action}'")), "{e}");
            }
        }
    }
}
