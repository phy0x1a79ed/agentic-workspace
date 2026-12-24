//! The seat: a named, lasting slot that owns a chat (a room, or a Discord or Slack chat), its
//! setup and at most one live session (DECISIONS § tool-review/channels, Seats).
//!
//! `open` and `close` take one explicit action each, with no default: create and remove, start
//! and stop or sleep, claim and release. A seat lives on one node, and a call on another node goes
//! there. `post`, `get` and `patch` reach the seat's chat as its host, for the seat's occupant
//! or a trusted caller. A room seat is named `<project>/<scope>`, a bot-chat seat
//! `<account>/<chat>`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use awm_plugin_sdk::{Call, Level, VerbError};
use futures_util::future::join_all;
use serde_json::{json, Value};

use super::backend;
use crate::frame::{param, refuse, Action, Ask, Kind, Param};
use crate::seat::store::{Decl, Seat, State, HOUSTON, ROOM};
use crate::seat::Host;

const SESSION: Param = param("session", "string", "Seat: the session that moves in or out, by its `cc…` id or its harness id. Defaults to you.");
const MESSAGE: Param = param("message_id", "string", "Chat: the message, by its platform id. Defaults to your latest line's.");
const SEQ: Param = param("seq", "number", "A message's number, as history gives it.");
/// Shared with the site's `front`, which `open` lists once.
const FRONT: Param = param("front", "string", "Seat: `room` (the default), where its people read the agent in the room, or `houston`, where Tony reads the agent's own chat. Site: `public` (the public host, the default) or `portal` (this node's, behind its login).");
const EFFORTS: [&str; 3] = ["low", "medium", "high"];

const ACTIONS: &[Action] = &[
    Action {
        verb: "open",
        name: "create",
        about: "make a room seat named `<project>/<scope>` on this node, with its room and link, at `level` (at most yours), read at its `front`; bot-chat seats are declared in Ansible",
        params: &[param("level", "string", "Seat: trusted, cooperative or untrusted. Defaults to yours."), FRONT],
        default: false,
        level: Level::Cooperative,
    },
    Action { verb: "open", name: "start", about: "start a new agent in an empty seat, with its brief and `text` as its first line", params: &[param("text", "string", "The message.")], default: false, level: Level::Cooperative },
    Action {
        verb: "open",
        name: "claim",
        about: "make a running session the seat's agent, keeping its conversation: it takes the seat's name, brief, level and scope, and lets go of any other seat; an occupied seat needs `replace`, which tells and stops the occupant",
        params: &[SESSION, param("replace", "boolean", "Claim: take an occupied seat, stopping its occupant.")],
        default: false,
        level: Level::Cooperative,
    },
    Action { verb: "close", name: "remove", about: "delete a room seat and end its link, after letting its occupant go", params: &[], default: false, level: Level::Trusted },
    Action { verb: "close", name: "stop", about: "stop the seat's agent; the seat stays, empty, with its link", params: &[], default: false, level: Level::Cooperative },
    Action { verb: "close", name: "sleep", about: "stop the seat's agent keeping its conversation, as 4 idle hours do; the seat is asleep, and its next line resumes the agent", params: &[], default: false, level: Level::Cooperative },
    Action { verb: "close", name: "release", about: "the occupant stops being the seat's agent and runs on; the seat stays, empty, with its link", params: &[], default: false, level: Level::Cooperative },
    Action {
        verb: "post",
        name: "message",
        about: "answer in the seat's chat as its host: `text` and `files`, in your latest line's thread or `thread`; in a Houston seat, only Houston writes `text`, which reaches the agent as Tony's own words",
        params: &[param("text", "string", "The message."), param("files", "array", "Files on your node, by absolute path."), param("thread", "string", "Chat: the thread to answer in.")],
        default: true,
        level: Level::Untrusted,
    },
    Action { verb: "post", name: "react", about: "react to a message in a bot-chat seat", params: &[param("emoji", "string", "React: a unicode emoji, or `<:name:id>` on Discord, `name` on Slack."), param("remove", "boolean", "React: take it off."), MESSAGE], default: false, level: Level::Untrusted },
    Action {
        verb: "post",
        name: "forward",
        about: "forward a message of a bot-chat seat to the seat of chat `to` on the same account, with a `note`, instead of answering it",
        params: &[param("to", "string", "Forward: the target chat's channel id."), param("note", "string", "Forward: a note beside it."), MESSAGE],
        default: false,
        level: Level::Untrusted,
    },
    Action { verb: "get", name: "history", about: "the seat's chat, from the relay's record for a room, with each gap marked", params: &[param("after", "number", "History: only messages above this number."), param("limit", "number", "History: at most this many.")], default: true, level: Level::Untrusted },
    Action { verb: "get", name: "files", about: "save a message's files on this node: `seq` in a room, `message_id` in a bot chat", params: &[SEQ, MESSAGE, param("idx", "number", "Files: only this attachment.")], default: false, level: Level::Untrusted },
    Action { verb: "patch", name: "clear", about: "empty a room seat's history, files and numbering, on the same link", params: &[], default: false, level: Level::Cooperative },
    Action { verb: "patch", name: "take_back", about: "take back your message: `seq` in a room, `message_id` with a `reason` in a bot chat", params: &[SEQ, MESSAGE, param("reason", "string", "Take back: why.")], default: false, level: Level::Untrusted },
    Action { verb: "patch", name: "edit", about: "rewrite your message `message_id` in a bot-chat seat to `text`", params: &[MESSAGE, param("text", "string", "The message.")], default: false, level: Level::Untrusted },
    Action { verb: "patch", name: "wake", about: "hand the seat's agent one line, `text`, as a chat message comes", params: &[param("text", "string", "The message.")], default: false, level: Level::Trusted },
    Action { verb: "patch", name: "reset", about: "clear the seat's start breaker and its missing-scope hold", params: &[], default: false, level: Level::Trusted },
    Action { verb: "patch", name: "admit", about: "let a held outside sender's messages through to the seat", params: &[], default: false, level: Level::Trusted },
    Action {
        verb: "patch",
        name: "settings",
        about: "set a room seat's `title`, which Houston shows, and the `model` and `effort` of its agent, which restarts on them between turns; for the seat's agent or a trusted caller",
        params: &[param("title", "string", "Settings: the seat's display name."), param("model", "string", "Settings: the agent's model."), param("effort", "string", "Settings: low, medium or high.")],
        default: false,
        level: Level::Untrusted,
    },
];

/// How long another node's seat list is kept before it is read again.
const DIRECTORY_FOR: Duration = Duration::from_secs(30);

/// Run `fut` on a task of its own, so the calls it makes carry no served call's token: the
/// seat host acts as itself.
async fn detached<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    tokio::spawn(fut).await.expect("a seat task panicked")
}

pub struct SeatKind {
    pub host: Option<Arc<Host>>,
    directory: Mutex<Option<(Instant, Vec<(String, String)>)>>,
}

impl SeatKind {
    pub fn new(host: Option<Arc<Host>>) -> Self {
        Self { host, directory: Mutex::default() }
    }

    fn host(&self) -> Result<&Arc<Host>, VerbError> {
        self.host.as_ref().ok_or_else(|| refuse("this node hosts no seats; seats live on the seat hosts, and `channel list kind=seat` shows them"))
    }

    async fn find(&self, name: &str) -> Option<Seat> {
        let host = self.host.as_ref()?;
        host.seats.store.all().await.into_iter().find(|s| s.name() == name || (!s.is_room() && s.id() == name))
    }

    /// The node of a seat this node does not host, from the other seat hosts' lists.
    async fn elsewhere(&self, call: &Call, name: &str) -> Option<String> {
        if call.remote() {
            return None;
        }
        let cached = self.directory.lock().unwrap_or_else(|p| p.into_inner()).as_ref().filter(|(at, _)| at.elapsed() < DIRECTORY_FOR).map(|(_, d)| d.clone());
        let directory = match cached {
            Some(d) => d,
            None => {
                let mut d = vec![];
                let here = call.ctx.env().node.clone();
                for node in call.hub().nodes_with("channel").into_iter().filter(|n| *n != here) {
                    let Ok(out) = backend(call, "channel", "list", json!({"kind": "seat"}), Some(&node), 20).await else { continue };
                    d.extend(out["channels"].as_array().into_iter().flatten().filter_map(|r| r["name"].as_str().map(|n| (n.to_string(), node.clone()))));
                }
                *self.directory.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), d.clone()));
                d
            }
        };
        directory.into_iter().find(|(n, _)| n == name).map(|(_, node)| node)
    }

    fn row(&self, host: &Host, seat: &Seat, public: Value) -> Value {
        let mut row = public;
        row["name"] = json!(seat.name());
        row["occupant"] = row["session_id"].clone();
        row["session_name"] = json!(seat.decl.name);
        row["link"] = json!(if seat.is_room() { host.rooms.row(seat).map(|r| r.link).unwrap_or_else(|| seat.room_link.clone()) } else { String::new() });
        row["room_open"] = json!(host.rooms.row(seat).is_some());
        row["chat"] = json!(if seat.is_room() { "room".to_string() } else { seat.id() });
        row
    }

    /// The rows of the seats here the caller sees: all of them, or only `named`.
    async fn rows(&self, call: &Call, named: Option<&str>) -> Vec<Value> {
        let Some(host) = &self.host else { return vec![] };
        let me = call.caller_session().map(str::to_string);
        let sees_all = call.trusted() || me.is_none();
        let mut rows = vec![];
        for seat in host.seats.store.all().await {
            if named.is_some_and(|n| n != seat.name()) || !(sees_all || me.as_deref() == Some(seat.session_id.as_str())) {
                continue;
            }
            let public = host.seats.public(&seat).await;
            let mut row = self.row(host, &seat, public);
            row["last_line"] = host.seats.last_line(&seat).await;
            row["waiting"] = host.seats.waiting(&seat).await;
            if !seat.is_room() {
                row["social_link"] = host.link.status().await;
            }
            rows.push(row);
        }
        rows
    }

    /// Whether the caller may act in the seat's chat: its occupant, or a trusted caller.
    fn may_speak(call: &Call, seat: &Seat) -> Result<(), VerbError> {
        if call.trusted() || call.caller_session().is_some_and(|s| s == seat.session_id) {
            return Ok(());
        }
        Err(VerbError::permission(format!("only the seat's agent, or a trusted session, speaks in seat {}", seat.name())))
    }

    /// Whether the caller may manage the seat: a seat above its own level needs a trusted caller.
    fn may_manage(call: &Call, seat: &Seat, what: &str) -> Result<(), VerbError> {
        let wanted: Level = seat.decl.level.parse().unwrap_or(Level::Trusted);
        if call.level() < wanted {
            return Err(VerbError::permission(format!("a {} session may not {what} seat {}, which is {}", call.level().as_str(), seat.name(), wanted.as_str())));
        }
        Ok(())
    }
}

/// Whether the call is Tony's through Houston: the plugin's own key says so, and no session stands behind it.
fn from_houston(call: &Call) -> bool {
    call.caller_plugin() == Some("houston") && call.caller_session().is_none()
}

/// Whether a caller at `level` may move another session, `target` (its `list_other` row), into
/// a seat. A claim re-levels the session, so only a trusted caller moves one above its own level.
pub fn may_claim_for(level: Level, target: &Value) -> Result<(), String> {
    if level == Level::Trusted {
        return Ok(());
    }
    let id = target["session_id"].as_str().unwrap_or("?");
    match target["trust"].as_str().and_then(|t| t.parse::<Level>().ok()) {
        Some(t) if t <= level => Ok(()),
        Some(t) => Err(format!("a {} session may not claim a seat for {id}, which is {}", level.as_str(), t.as_str())),
        None => Err(format!("a {} session may not claim a seat for {id}, whose level is unknown", level.as_str())),
    }
}

/// The session `given` names, by its `cc…` id, its harness id (with or without dashes, or the
/// short form `claude attach` takes) or its claude.ai link id (F2).
pub fn resolve<'a>(rows: &'a [Value], given: &str) -> Result<&'a Value, String> {
    let bare: String = given.trim().to_lowercase().replace('-', "");
    let hits: Vec<&Value> = rows
        .iter()
        .filter(|r| {
            let id = r["session_id"].as_str().unwrap_or("");
            let hex = id.strip_prefix("cc").unwrap_or(id);
            let link = r["link"].as_str().or(r["rc_url"].as_str()).unwrap_or("");
            id == given || (!bare.is_empty() && (hex == bare || (bare.len() >= 8 && hex.starts_with(&bare)))) || (given.starts_with("session_") && link.ends_with(given))
        })
        .collect();
    match hits.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("no session on this node is {given:?}")),
        _ => Err(format!("{given:?} names {} sessions; pass the whole `cc…` id", hits.len())),
    }
}

#[async_trait]
impl Kind for SeatKind {
    fn name(&self) -> &'static str {
        "seat"
    }

    fn about(&self) -> &'static str {
        "a named, lasting slot that owns a chat and at most one agent; open and close name their action, with no default."
    }

    fn actions(&self) -> &'static [Action] {
        ACTIONS
    }

    async fn held(&self, call: &Call) -> Vec<String> {
        let (Some(host), Some(me)) = (&self.host, call.caller_session()) else { return vec![] };
        host.seats.store.of_session(me).await.iter().map(Seat::name).collect()
    }

    async fn owns(&self, call: &Call, name: &str) -> bool {
        if call.args.get("kind").is_none() && call.args.get("action").and_then(Value::as_str) == Some("create") {
            return false;
        }
        self.find(name).await.is_some() || self.elsewhere(call, name).await.is_some()
    }

    /// Every seat the caller sees, from every seat host. A `name` lists that seat only, and one
    /// this node hosts asks no other node.
    async fn list(&self, call: &Call) -> Vec<Value> {
        let named = Some(crate::channel::text(&call.args, "name")).filter(|n| !n.is_empty());
        let mut rows = self.rows(call, named.as_deref()).await;
        if (call.trusted() || call.caller_session().is_none()) && !call.remote() && (named.is_none() || rows.is_empty()) {
            let here = call.ctx.env().node.clone();
            let (others, named) = (call.hub().nodes_with("channel").into_iter().filter(|n| *n != here), named.as_deref());
            let answers = join_all(others.map(|node| async move { backend(call, "channel", "list", json!({"kind": "seat", "name": named}), Some(&node), 20).await })).await;
            for out in answers.into_iter().flatten() {
                rows.extend(out["channels"].as_array().cloned().unwrap_or_default().into_iter().map(|mut r| {
                    if let Some(o) = r.as_object_mut() {
                        o.remove("kind");
                    }
                    r
                }));
            }
        }
        awm_sight::Sight::of(call).visible_rows(rows)
    }

    async fn act(&self, ask: Ask) -> Result<Value, VerbError> {
        let name = ask.named()?.to_string();
        if (ask.verb.as_str(), ask.action.as_str()) == ("open", "create") {
            return self.create(&ask, &name).await;
        }
        let Some(seat) = self.find(&name).await else {
            let node = self.elsewhere(&ask.call, &name).await.ok_or_else(|| refuse(format!("no seat is named {name:?}; `channel list kind=seat` shows them, and `open create` makes a room seat")))?;
            let mut args = ask.call.declared_args();
            args["kind"] = json!("seat");
            args["name"] = json!(name);
            args["action"] = json!(ask.action);
            let mut out = backend(&ask.call, "channel", &ask.verb, args, Some(&node), 300).await?;
            out["node"] = json!(node);
            return Ok(out);
        };
        let host = self.host()?.clone();
        match (ask.verb.as_str(), ask.action.as_str()) {
            ("patch", "wake" | "reset" | "admit") => upkeep(&host, seat, &ask).await,
            ("patch", "settings") => self.settings(&ask, &host, seat).await,
            ("open", "start") => self.start(&ask, &host, seat).await,
            ("open", "claim") => self.claim(&ask, &host, seat).await,
            ("close", action) => self.close(&ask, &host, seat, action).await,
            (verb, action) => {
                Self::may_speak(&ask.call, &seat)?;
                if seat.is_room() { self.room_chat(&ask, &host, &seat, verb, action).await } else { self.bot_chat(&ask, &host, &seat, verb, action).await }
            }
        }
    }
}

impl SeatKind {
    async fn create(&self, ask: &Ask, name: &str) -> Result<Value, VerbError> {
        let host = self.host()?.clone();
        let (project, scope) = name.split_once('/').filter(|(p, s)| !p.is_empty() && !s.is_empty()).ok_or_else(|| refuse(format!("a room seat is named <project>/<scope>, not {name:?}")))?;
        let plain = |v: &str| v.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) && !v.starts_with(['/', '.']);
        if !plain(project) || !plain(scope) {
            return Err(refuse("a seat's project and scope are letters, digits and - _ . /"));
        }
        let level = ask.opt("level").unwrap_or_else(|| ask.call.level().as_str().to_string());
        let wanted: Level = level.parse().map_err(|_| refuse(format!("no level {level:?}")))?;
        if ask.call.level() < wanted {
            return Err(VerbError::permission(format!("a {} session makes no seat above its own level, and this one asks for {level}", ask.call.level().as_str())));
        }
        let front = ask.opt("front").unwrap_or_else(|| "room".into());
        if !["room", HOUSTON].contains(&front.as_str()) {
            return Err(refuse(format!("a seat's front is room or houston, not {front:?}")));
        }
        let channel_id = format!("{project}:{}", scope.replace('/', ":"));
        if let Some(existing) = host.seats.store.get(ROOM, &channel_id).await {
            return Err(refuse(format!("seat {} exists already, on {}, with link {}; claim it or start it", existing.name(), existing.decl.node, existing.room_link)));
        }
        let decl = Decl {
            account: ROOM.into(),
            channel_id,
            channel_name: scope.into(),
            kind: ROOM.into(),
            platform: ROOM.into(),
            node: host.here.clone(),
            scope: scope.into(),
            project: project.into(),
            level,
            server_label: project.into(),
            chat_label: scope.into(),
            name: format!("seat:room/{project}/{scope}"),
            front,
            ..Default::default()
        };
        let h = host.clone();
        let (seat, link) = detached(async move {
            let seat = h.seats.upsert(&decl).await;
            let link = h.rooms.mint(&seat).await;
            (seat, link)
        })
        .await;
        let link = link?;
        let public = host.seats.public(&seat).await;
        Ok(json!({"seat": self.row(&host, &seat, public), "link": link, "node": host.here}))
    }

    async fn start(&self, ask: &Ask, host: &Arc<Host>, seat: Seat) -> Result<Value, VerbError> {
        Self::may_manage(&ask.call, &seat, "start")?;
        if seat.state != State::Empty {
            return Err(refuse(format!("seat {} is {} with session {}; `open claim` with `replace`, or `close stop` first", seat.name(), seat.state.as_str(), seat.session_id)));
        }
        if seat.has_room() && host.rooms.row(&seat).is_none() {
            if seat.room_link.is_empty() {
                return Err(refuse(format!("seat {} has no room yet; `open create` makes it", seat.name())));
            }
            // Its room ended: a fresh one, for this seat only, never beside a live one.
            let (h, s) = (host.clone(), seat.clone());
            detached(async move { h.rooms.mint(&s).await }).await?;
        }
        let who = awm_plugin_sdk::holders::caller(&ask.call, "a seat start").map(|h| format!("{}@{}, {}, session {}", h.name, h.node, ask.call.level().as_str(), h.session)).unwrap_or_else(|_| format!("{}@{}", ask.call.caller_plugin().unwrap_or("agent"), ask.call.caller_node()));
        let text = ask.opt("text").unwrap_or_else(|| "The seat was started. Read your scope's journals, then wait for the chat.".into());
        let (h, key, line) = (host.clone(), seat.key(), format!("[agent/{who}] {text}"));
        detached(async move { h.seats.take_line(&key, &line, false).await }).await;
        let seat = host.seats.store.get(seat.account(), seat.channel()).await.unwrap_or(seat);
        let public = host.seats.public(&seat).await;
        Ok(json!({"seat": self.row(host, &seat, public), "started": true}))
    }

    async fn claim(&self, ask: &Ask, host: &Arc<Host>, seat: Seat) -> Result<Value, VerbError> {
        Self::may_manage(&ask.call, &seat, "claim")?;
        if seat.has_room() && seat.room_link.is_empty() && host.rooms.row(&seat).is_none() {
            return Err(refuse(format!("seat {} has no room yet; `open create` makes it", seat.name())));
        }
        let me = ask.call.caller_session().map(str::to_string);
        let given = match ask.opt("session").or_else(|| me.clone()) {
            Some(g) => g,
            None => return Err(refuse("claim names the `session` that moves in, or comes from one")),
        };
        let h = host.clone();
        let rows = detached(async move { h.seats.sessions().await.unwrap_or_default() }).await;
        let row = resolve(&rows, &given).map_err(|e| refuse(format!("{e}; seat {} is on {}, and its agent must run there", seat.name(), host.here)))?;
        let session = row["session_id"].as_str().unwrap_or_default().to_string();
        let caller_moves = me.as_deref() == Some(session.as_str());
        if !caller_moves {
            may_claim_for(ask.call.level(), row).map_err(VerbError::permission)?;
        }
        let (h, key, s, replace) = (host.clone(), seat.key(), session.clone(), ask.yes("replace"));
        let claimed = detached(async move { h.seats.claim(&key, &s, replace).await }).await.map_err(refuse)?;
        let seat = host.seats.store.get(seat.account(), seat.channel()).await.unwrap_or(seat);
        let public = host.seats.public(&seat).await;
        let mut out = json!({"seat": self.row(host, &seat, public), "session": session, "node": host.here, "released": claimed.released, "stopped": claimed.stopped});
        if caller_moves {
            out["note"] = json!(format!("you moved in: this session is now the agent of seat {}", seat.name()));
        }
        Ok(out)
    }

    async fn close(&self, ask: &Ask, host: &Arc<Host>, seat: Seat, action: &str) -> Result<Value, VerbError> {
        let own = ask.call.caller_session().is_some_and(|s| s == seat.session_id);
        if !own {
            Self::may_manage(&ask.call, &seat, action)?;
        }
        let name = seat.name();
        let (h, key) = (host.clone(), seat.key());
        let tell = |old: String, text: String| {
            let h = host.clone();
            async move {
                if !old.is_empty() {
                    let hub = h.hub.clone();
                    detached(async move { awm_plugin_sdk::push::reflect(&hub, &h.here, &old, &text).await }).await;
                }
            }
        };
        match action {
            "release" => {
                let (_, old) = detached(async move { h.seats.release(&key).await }).await.ok_or_else(|| refuse(format!("no seat {name}")))?;
                tell(old.clone(), format!("[seat {name}] you no longer answer seat {name} (link {}). Any other seat you hold is unchanged.", seat.room_link)).await;
                Ok(json!({"seat": name, "released": Some(old).filter(|o| !o.is_empty()), "link": seat.room_link}))
            }
            "stop" | "sleep" => {
                let asleep = action == "sleep";
                let old = detached(async move { h.seats.stop_agent(&key, asleep).await }).await.map_err(|e| VerbError::runtime(format!("the occupant did not stop: {e}")))?;
                Ok(json!({"seat": name, "stopped": old, "asleep": asleep && old.is_some(), "link": seat.room_link}))
            }
            _ => {
                if !seat.is_room() {
                    return Err(refuse(format!("seat {name} is a bot chat's, declared in Ansible; only a room seat is removed here")));
                }
                let (h2, s2) = (host.clone(), seat.clone());
                let (_, old) = detached(async move {
                    let out = h.seats.remove(&key).await;
                    h2.rooms.close(&s2).await;
                    out
                })
                .await
                .ok_or_else(|| refuse(format!("no seat {name}")))?;
                tell(old.clone(), format!("[seat {name}] seat {name} was removed and its link {} ended. Any other seat you hold is unchanged.", seat.room_link)).await;
                Ok(json!({"removed": name, "released": Some(old).filter(|o| !o.is_empty()), "ended": seat.room_link}))
            }
        }
    }

    async fn settings(&self, ask: &Ask, host: &Arc<Host>, seat: Seat) -> Result<Value, VerbError> {
        Self::may_speak(&ask.call, &seat)?;
        if !seat.is_room() {
            return Err(refuse(format!("seat {} is a bot chat's, whose settings come from Ansible and the Ops board", seat.name())));
        }
        let (title, model, effort) = (ask.opt("title"), ask.opt("model"), ask.opt("effort"));
        if let Some(e) = effort.as_deref().filter(|e| !EFFORTS.contains(e)) {
            return Err(refuse(format!("effort is low, medium or high, not {e:?}")));
        }
        let h = host.clone();
        let seat = detached(async move {
            let key = seat.key();
            let mut seat = Some(seat);
            if let Some(t) = title {
                seat = h.seats.update(&key, |s| s.title = t).await;
            }
            if let Some(s) = &seat {
                let now = h.seats.pair(s);
                let next = (model.unwrap_or_else(|| now.0.clone()), effort.unwrap_or_else(|| now.1.clone()));
                if next != now {
                    seat = h.seats.set_refresh(&key.0, &key.1, &next.0, &next.1).await;
                }
            }
            seat
        })
        .await
        .ok_or_else(|| refuse("the seat is gone"))?;
        let public = host.seats.public(&seat).await;
        Ok(json!({"seat": self.row(host, &seat, public)}))
    }

    /// A Houston seat's chat: Tony's `text` from Houston goes to its agent as his own words, and the agent answers in its own chat.
    async fn houston_chat(&self, ask: &Ask, host: &Arc<Host>, seat: &Seat, verb: &str, action: &str) -> Result<Value, VerbError> {
        if (verb, action) != ("post", "message") || !from_houston(&ask.call) || !super::room::paths(ask).is_empty() {
            return Err(refuse(format!(
                "seat {0} is a Houston seat: it has no room, takes only `post` of `text` from Houston, and its agent answers in its own chat; `channel patch kind=seat name={0} action=wake text=<text>` hands its agent a line",
                seat.name()
            )));
        }
        let (h, key, text) = (host.clone(), seat.key(), ask.text("text"));
        if !detached(async move { h.seats.take_line(&key, &text, true).await }).await {
            return Err(refuse(format!("seat {} is gone", seat.name())));
        }
        Ok(json!({"seat": seat.name(), "queued": true}))
    }

    async fn room_chat(&self, ask: &Ask, host: &Arc<Host>, seat: &Seat, verb: &str, action: &str) -> Result<Value, VerbError> {
        if seat.houston() {
            return self.houston_chat(ask, host, seat, verb, action).await;
        }
        let rooms = &host.rooms;
        let holder = rooms.holder(seat);
        let row = rooms.row(seat).ok_or_else(|| refuse(format!("seat {}'s room has ended; `open start` opens a fresh one", seat.name())))?;
        let ch = rooms.ch.clone();
        match (verb, action) {
            ("post", "message") => {
                let files = super::room::paths(ask);
                if files.is_empty() { rooms.write(seat, &ask.text("text")).await } else { rooms.send(seat, &files, &ask.text("text")).await }
            }
            ("get", "history") => ch.history(&holder, Some(&row.name), ask.number("after")?, ask.number("limit")?).await,
            ("get", "files") => ch.message_files(&holder, Some(&row.name), ask.number("seq")?.ok_or_else(|| refuse("get files in a room names the message by `seq`"))?).await,
            ("patch", "clear") => ch.clear(&holder, Some(&row.name)).await,
            ("patch", "take_back") => ch.take_back(&holder, Some(&row.name), ask.number("seq")?.ok_or_else(|| refuse("take_back in a room names your message by `seq`"))?).await,
            (verb, action) => Err(refuse(format!("a room seat takes no {verb} {action}"))),
        }
    }

    async fn bot_chat(&self, ask: &Ask, host: &Arc<Host>, seat: &Seat, verb: &str, action: &str) -> Result<Value, VerbError> {
        let me = ask.call.caller_session().unwrap_or_default().to_string();
        let latest = host.seats.store.line(&me).await.filter(|l| l.account == seat.account() && l.channel == seat.channel());
        let message = ask.opt("message_id").or_else(|| latest.as_ref().map(|l| l.message_id.clone()).filter(|m| !m.is_empty()));
        let act = |action: &str, extra: Value| {
            let mut args = json!({"action": action, "account": seat.account(), "channel": seat.channel(), "message_id": message});
            if let (Some(a), Some(e)) = (args.as_object_mut(), extra.as_object()) {
                a.extend(e.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())));
            }
            let link = host.link.clone();
            async move { link.act(args).await }
        };
        match (verb, action) {
            ("post", "message") => {
                let mut body = json!({"account": seat.account(), "channel": seat.channel(), "text": ask.text("text"), "files": ask.call.args.get("files")});
                awm_plugin_sdk::files::inline(&mut body)?;
                let thread = ask.opt("thread").or_else(|| latest.as_ref().map(|l| l.thread.clone()).filter(|t| !t.is_empty()));
                body["thread"] = json!(thread);
                Ok(host.link.send(&body).await)
            }
            ("post", "react") => act("react", json!({"emoji": ask.opt("emoji").ok_or_else(|| refuse("react names the `emoji`"))?, "remove": ask.call.args.get("remove")})).await,
            ("post", "forward") => {
                let to = ask.opt("to").ok_or_else(|| refuse("forward names the target chat with `to`"))?;
                let args = json!({"account": seat.account(), "channel": to, "message_id": message, "note": ask.opt("note")});
                backend(&ask.call, "social", "forward", args, None, 60).await
            }
            ("get", "history") => {
                let args = json!({"account": seat.account(), "channel": seat.channel(), "limit": ask.call.args.get("limit")});
                backend(&ask.call, "social", "history", args, None, 60).await
            }
            ("get", "files") => act("download", json!({"idx": ask.call.args.get("idx")})).await,
            ("patch", "edit") => act("edit", json!({"text": ask.opt("text").ok_or_else(|| refuse("edit gives the new `text`"))?})).await,
            ("patch", "take_back") => act("delete", json!({"reason": ask.opt("reason").ok_or_else(|| refuse("take_back gives a `reason`"))?})).await,
            (verb, action) => Err(refuse(format!("a bot-chat seat takes no {verb} {action}"))),
        }
    }
}

/// A seat's upkeep, for a trusted caller: `wake` hands its agent one line, as a chat message
/// comes; `reset` clears its start breaker and scope hold; `admit` lets a held outside sender
/// through.
async fn upkeep(host: &Arc<Host>, seat: Seat, ask: &Ask) -> Result<Value, VerbError> {
    let (account, channel) = (seat.account().to_string(), seat.channel().to_string());
    let h = host.clone();
    let seat = match ask.action.as_str() {
        "wake" => {
            let text = ask.opt("text").ok_or_else(|| refuse("wake gives the `text` the seat's agent reads"))?;
            let who = awm_plugin_sdk::holders::caller(&ask.call, "a seat line").map(|c| format!("{}@{}, {}, session {}", c.name, c.node, ask.call.level().as_str(), c.session)).unwrap_or_else(|_| format!("{}@{}", ask.call.caller_plugin().unwrap_or("agent"), ask.call.caller_node()));
            let line = format!("[agent/{who}] {text}");
            detached(async move {
                h.seats.take_line(&(account.clone(), channel.clone()), &line, false).await;
                h.seats.store.get(&account, &channel).await
            })
            .await
        }
        "reset" => detached(async move { h.seats.reset(&account, &channel).await }).await,
        _ => detached(async move { h.seats.admit(&account, &channel).await }).await,
    };
    let seat = seat.ok_or_else(|| refuse("the seat is gone"))?;
    Ok(json!({"ok": true, "seat": host.seats.public(&seat).await}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Value> {
        vec![
            json!({"session_id": "cc87fa5b1be1cd4cbd8fffc6692d3987d1", "link": "https://claude.ai/code/session_012TZ1zxpUA3wREPfR2oFp3L", "started_at": "2026-12-08T21:53:47+00:00"}),
            json!({"session_id": "cc9cef5ad47ab3439599a410a2fc455590", "link": ""}),
        ]
    }

    #[test]
    fn a_claim_takes_either_session_id_and_resolves_both_to_one_session() {
        let rows = rows();
        let kraken = "cc87fa5b1be1cd4cbd8fffc6692d3987d1";
        for given in [kraken, "87fa5b1b-e1cd-4cbd-8fff-c6692d3987d1", "87fa5b1be1cd4cbd8fffc6692d3987d1", "87fa5b1b", "session_012TZ1zxpUA3wREPfR2oFp3L"] {
            assert_eq!(resolve(&rows, given).map(|r| r["session_id"].as_str().unwrap()), Ok(kraken), "{given}");
        }
        assert!(resolve(&rows, "cc").unwrap_err().contains("no session"), "a stub names nothing");
        assert!(resolve(&rows, "deadbeef").unwrap_err().contains("no session on this node"));
    }

    #[test]
    fn a_seat_has_one_name_and_no_room_prefix_form() {
        let room = Seat { decl: Decl { account: ROOM.into(), channel_id: "metasmith:engine:macos-test".into(), project: "metasmith".into(), scope: "engine/macos-test".into(), ..Default::default() }, ..Default::default() };
        assert_eq!(room.name(), "metasmith/engine/macos-test");
        assert_ne!(room.name(), room.id(), "F9: `room/<project>:<scope>` is no name form");
        let bot = Seat { decl: Decl { account: "slack-bot".into(), channel_id: "D0C9FPAN1BM".into(), slug: "rajan".into(), ..Default::default() }, ..Default::default() };
        assert_eq!(bot.name(), "slack-bot/rajan");
    }

    #[test]
    fn claiming_for_another_session_never_lifts_it_above_the_caller() {
        let at = |trust: Option<&str>| json!({"session_id": "cc11", "trust": trust});
        assert!(may_claim_for(Level::Cooperative, &at(Some("untrusted"))).is_ok());
        assert!(may_claim_for(Level::Cooperative, &at(Some("cooperative"))).is_ok());
        let up = may_claim_for(Level::Cooperative, &at(Some("trusted"))).unwrap_err();
        assert!(up.contains("which is trusted"), "{up}");
        assert!(may_claim_for(Level::Untrusted, &at(Some("cooperative"))).is_err());
        assert!(may_claim_for(Level::Cooperative, &at(None)).unwrap_err().contains("unknown"));
        assert!(may_claim_for(Level::Trusted, &at(None)).is_ok(), "a trusted caller moves any session");
    }
}
