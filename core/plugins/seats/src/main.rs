//! The seats plugin: the chat seats this node hosts.

mod brief;
mod engine;
mod link;
mod room;
mod store;
#[cfg(test)]
mod tests;
mod world;

use std::sync::Arc;

use awm_plugin_sdk::holders;
use awm_plugin_sdk::push::Pusher;
use awm_plugin_sdk::{Call, Level, Service, VerbError};
use serde_json::{json, Value};

use engine::{Seats, Settings};
use link::Link;
use room::Rooms;
use store::{Decl, Seat, ROOM};

/// Discord's cap on one message's content, counted in chars as twilight counts them.
const DISCORD_MAX: usize = 2000;

pub(crate) fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub(crate) fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

struct App {
    seats: Arc<Seats>,
    link: Arc<Link>,
    rooms: Arc<Rooms>,
    _watch: Arc<awm_plugin_sdk::sessions::SessionWatch>,
}

fn param(name: &str, kind: &str, required: bool) -> Value {
    json!({"name": name, "type": kind, "required": required})
}

/// The chat `session` answers: the one `channel` names among its seats, else its latest line's.
fn pick<'a>(seats: &'a [Seat], channel: &str, latest: Option<&store::Latest>) -> Result<&'a Seat, VerbError> {
    if channel.is_empty() {
        if let Some(l) = latest {
            if let Some(hit) = seats.iter().find(|s| s.account() == l.account && s.channel() == l.channel) {
                return Ok(hit);
            }
        }
        return match seats {
            [only] => Ok(only),
            _ => Err(VerbError::value("seats: this session holds several seats and no line names one. Pass channel, an id or a label such as `DM` or `#general`.")),
        };
    }
    let want = channel.trim_start_matches(['#', '@']).to_lowercase();
    let mut hits = seats.iter().filter(|s| s.channel() == channel || (channel == "DM" && s.decl.kind == "dm") || (!s.decl.channel_name.is_empty() && s.decl.channel_name.trim_start_matches('#').to_lowercase() == want));
    match (hits.next(), hits.next()) {
        (Some(hit), None) => Ok(hit),
        (None, _) => Err(VerbError::value(format!("seats: this session holds no seat {channel:?}. Use `social send` for any other chat."))),
        _ => Err(VerbError::value(format!("seats: {channel:?} names several seats. Pass the id."))),
    }
}

impl App {
    async fn agent_seats(&self, call: &Call) -> Result<(String, Vec<Seat>), VerbError> {
        let who = holders::caller(call, "a seat").await?;
        let seats = self.seats.store.of_session(&who.session).await;
        if seats.is_empty() {
            return Err(VerbError::new("HolderError", "this session is no seat's agent on this node"));
        }
        Ok((who.session, seats))
    }

    async fn send(&self, call: Call) -> Result<Value, VerbError> {
        let (session, seats) = self.agent_seats(&call).await?;
        let latest = self.seats.store.line(&session).await;
        let seat = pick(&seats, &s(&call.args, "channel"), latest.as_ref())?;
        let text = s(&call.args, "text");
        if seat.is_room() {
            if text.is_empty() || call.args.get("files").is_some_and(|f| f.as_array().is_some_and(|a| !a.is_empty())) {
                return Err(VerbError::value("seats send in a room seat takes text only: the room carries no files from here"));
            }
            return self.rooms.write(seat, &text).await.map_err(VerbError::runtime);
        }
        let files = call.args.get("files").filter(|f| f.as_array().is_some_and(|a| !a.is_empty())).cloned();
        if text.is_empty() && files.is_none() {
            return Err(VerbError::value("seats send needs text, a file, or both"));
        }
        let len = text.chars().count();
        if seat.decl.platform == "discord" && len > DISCORD_MAX {
            return Err(VerbError::value(format!("seats send: Discord takes at most {DISCORD_MAX} characters per message and this text has {len}. Send it as several messages, or attach it as a file.")));
        }
        let thread = match (s(&call.args, "thread"), s(&call.args, "channel").is_empty()) {
            (t, _) if !t.is_empty() => Some(t),
            (_, true) => latest.filter(|l| l.account == seat.account() && l.channel == seat.channel()).map(|l| l.thread).filter(|t| !t.is_empty()),
            _ => None,
        };
        Ok(self.link.send(&json!({"account": seat.account(), "channel": seat.channel(), "thread": thread, "text": text, "files": files})).await)
    }

    /// React to, or download from, a message in the agent's seat: the latest line's by default.
    async fn act(&self, call: &Call, action: &str, extra: Value) -> Result<Value, VerbError> {
        let (session, seats) = self.agent_seats(call).await?;
        let latest = self.seats.store.line(&session).await;
        let seat = pick(&seats, &s(&call.args, "channel"), latest.as_ref())?;
        if seat.is_room() {
            return Err(VerbError::value(format!("seats {}: a room seat's chat has no reactions or attachments. Answer with `seats send`.", call.verb)));
        }
        let message = Some(s(&call.args, "message_id"))
            .filter(|m| !m.is_empty())
            .or_else(|| latest.filter(|l| l.account == seat.account() && l.channel == seat.channel()).map(|l| l.message_id).filter(|m| !m.is_empty()))
            .ok_or_else(|| VerbError::value(format!("seats {}: no line of this seat names a message. Pass message_id.", call.verb)))?;
        let mut args = json!({"action": action, "account": seat.account(), "channel": seat.channel(), "message_id": message});
        if let (Value::Object(a), Value::Object(e)) = (&mut args, extra) {
            a.extend(e.into_iter().filter(|(_, v)| !v.is_null()));
        }
        self.link.act(args).await
    }

    async fn react(&self, call: Call) -> Result<Value, VerbError> {
        let emoji = s(&call.args, "emoji");
        if emoji.is_empty() {
            return Err(VerbError::value("seats react needs an emoji"));
        }
        self.act(&call, "react", json!({"emoji": emoji, "remove": call.args.get("remove")})).await
    }

    async fn delete(&self, call: Call) -> Result<Value, VerbError> {
        let reason = s(&call.args, "reason");
        if s(&call.args, "message_id").is_empty() || reason.is_empty() {
            return Err(VerbError::value("seats delete needs the message_id of your own message and a reason"));
        }
        self.act(&call, "delete", json!({"reason": reason})).await
    }

    async fn download(&self, call: Call) -> Result<Value, VerbError> {
        self.act(&call, "download", json!({"idx": call.args.get("idx")})).await
    }

    async fn public(&self, seat: &Seat) -> Value {
        self.seats.public(seat).await
    }

    async fn list(&self, _call: Call) -> Result<Value, VerbError> {
        let mut out = vec![];
        for seat in self.seats.store.all().await {
            out.push(self.public(&seat).await);
        }
        Ok(json!({"seats": out, "paused": self.seats.settings().paused, "link": self.link.status().await}))
    }

    fn named(call: &Call) -> Result<(String, String), VerbError> {
        if !call.trusted() {
            return Err(VerbError::permission(format!("{}: only a trusted session runs this", call.verb)));
        }
        Ok((s(&call.args, "account"), s(&call.args, "channel")))
    }

    fn no_seat(account: &str, channel: &str) -> VerbError {
        VerbError::value(format!("{account}/{channel} is no seat on this node; `seats list` shows them"))
    }

    async fn reset(&self, call: Call) -> Result<Value, VerbError> {
        let (account, channel) = Self::named(&call)?;
        let seat = self.seats.reset(&account, &channel).await.ok_or_else(|| Self::no_seat(&account, &channel))?;
        Ok(json!({"ok": true, "seat": self.public(&seat).await}))
    }

    async fn admit(&self, call: Call) -> Result<Value, VerbError> {
        let (account, channel) = Self::named(&call)?;
        let seat = self.seats.admit(&account, &channel).await.ok_or_else(|| Self::no_seat(&account, &channel))?;
        Ok(json!({"ok": true, "seat": self.public(&seat).await}))
    }

    /// Hand a seat one line from the calling agent, as a chat message would come.
    async fn wake(&self, call: Call) -> Result<Value, VerbError> {
        let (account, channel, text) = (s(&call.args, "account"), s(&call.args, "channel"), s(&call.args, "text"));
        if text.trim().is_empty() {
            return Err(VerbError::value("seats wake needs text: the line the seat's agent reads"));
        }
        let seat = self.seats.store.get(&account, &channel).await.ok_or_else(|| Self::no_seat(&account, &channel))?;
        let wanted: Level = seat.decl.level.parse().unwrap_or(Level::Untrusted);
        if call.level() < wanted {
            return Err(VerbError::permission(format!("seats wake: a {} call writes into no seat above its own level, and this seat is {}", call.level().as_str(), wanted.as_str())));
        }
        let sender = match holders::caller(&call, "a seat line").await {
            Ok(h) => format!("{}@{}, {}, session {}", if h.name.is_empty() { "agent" } else { &h.name }, h.node, call.level().as_str(), h.session),
            Err(_) => format!("unknown@{}, {}", call.peer_node().unwrap_or(&call.ctx.env().node), call.level().as_str()),
        };
        self.seats.take_line(&seat.key(), &format!("[agent/{sender}] {text}")).await;
        let seat = self.seats.store.get(&account, &channel).await.unwrap_or(seat);
        Ok(json!({"ok": true, "seat": self.public(&seat).await}))
    }

    /// Declare the room seat of a scope on this node, hold its channel room, and answer its link.
    async fn room(&self, call: Call) -> Result<Value, VerbError> {
        let (project, scope) = (s(&call.args, "project"), s(&call.args, "scope"));
        let plain = |v: &str| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) && !v.starts_with(['/', '.']);
        if !plain(&project) || !plain(&scope) {
            return Err(VerbError::value("seats room needs a project and a scope, each of letters, digits and - _ . /"));
        }
        let level = Some(s(&call.args, "level")).filter(|l| !l.is_empty()).unwrap_or_else(|| "trusted".into());
        let wanted: Level = level.parse().map_err(|_| VerbError::value(format!("seats room: no level {level:?}")))?;
        if call.level() < wanted {
            return Err(VerbError::permission(format!("seats room: a {} call declares no seat above its own level, and this one asks for {level}", call.level().as_str())));
        }
        let node = call.ctx.env().node.clone();
        let decl = Decl {
            account: ROOM.into(),
            channel_id: format!("{project}:{}", scope.replace('/', ":")),
            channel_name: scope.clone(),
            kind: ROOM.into(),
            platform: ROOM.into(),
            node,
            scope: scope.clone(),
            project: project.clone(),
            level,
            server_label: project.clone(),
            chat_label: scope.clone(),
            name: format!("seat:room/{project}/{scope}"),
            ..Default::default()
        };
        let seat = self.seats.upsert(&decl).await;
        let attached = self.rooms.link(&seat, std::time::Duration::from_secs(60)).await;
        let seat = self.seats.store.get(&seat.decl.account, &seat.decl.channel_id).await.unwrap_or(seat);
        let link = attached.clone().or_else(|| Some(seat.room_link.clone()).filter(|l| !l.is_empty()));
        Ok(json!({"link": link, "attached": attached.is_some(), "seat": self.public(&seat).await}))
    }

    /// A session's level from reflection's row, or None when it does not say.
    async fn session_level(call: &Call, session: &str) -> Option<Level> {
        holders::session_rows(call.hub(), false).await?.iter().find(|r| s(r, "session_id") == session).and_then(|r| ["trust", "level"].iter().find_map(|k| r.get(*k).and_then(Value::as_str)).and_then(|t| t.parse().ok()))
    }

    async fn adopt(&self, call: Call) -> Result<Value, VerbError> {
        let (account, channel) = Self::named(&call)?;
        let session = s(&call.args, "session_id");
        let seat = self.seats.store.get(&account, &channel).await.ok_or_else(|| Self::no_seat(&account, &channel))?;
        let wanted: Level = seat.decl.level.parse().unwrap_or(Level::Untrusted);
        match Self::session_level(&call, &session).await {
            Some(l) if l < wanted => return Err(VerbError::permission(format!("session {session} runs at {}, below the seat's {}", l.as_str(), wanted.as_str()))),
            None if wanted == Level::Trusted => return Err(VerbError::permission(format!("session {session}'s level cannot be read, and the seat is trusted"))),
            _ => {}
        }
        let seat = self.seats.adopt(&seat.decl, &session).await;
        Ok(json!({"ok": true, "seat": self.public(&seat).await}))
    }
}

fn service(svc: Service, app: Arc<App>) -> Service {
    macro_rules! verb {
        ($svc:expr, $name:literal, $desc:literal, $params:expr, $method:ident) => {{
            let a = app.clone();
            $svc.verb("seats", $name, $desc, $params, move |call| {
                let a = a.clone();
                async move { a.$method(call).await }
            })
        }};
    }
    let account_channel = || json!([param("account", "string", true), param("channel", "string", true)]);
    let svc = verb!(
        svc,
        "send",
        "Reply in your seat's chat, in your latest line's thread. With `channel` and no `thread` it posts top-level. `files`: absolute paths on this node, 24 MiB in all. A reply queues here and goes out once if the chat is unreachable. Other chats: `social send`.",
        json!([param("text", "string", false), param("channel", "string", false), param("thread", "string", false), param("file", "string", false), param("files", "array", false)]),
        send
    );
    let svc = verb!(
        svc,
        "react",
        "React to a message in your seat's chat with an emoji (a unicode emoji, or a custom one as `<:name:id>` on Discord, `name` on Slack). With no `message_id` it reacts to your latest line's message. `remove` takes the reaction off. Fails on a platform without reactions.",
        json!([param("emoji", "string", true), param("remove", "boolean", false), param("message_id", "string", false), param("channel", "string", false)]),
        react
    );
    let svc = verb!(
        svc,
        "delete",
        "Take back a message you sent in your seat's chat: its text becomes `deleted: <reason>`, as a journal edit keeps its trace. Needs the `message_id` that `seats send` returned, and a `reason`.",
        json!([param("message_id", "string", true), param("reason", "string", true), param("channel", "string", false)]),
        delete
    );
    let svc = verb!(
        svc,
        "download",
        "Save the files posted with a message in your seat's chat to a fresh temp dir on this node, and return each file's `path`. With no `message_id` it takes your latest line's message. `idx` picks one attachment. Files together may not pass 24 MiB. Fails on a platform without attachments.",
        json!([param("message_id", "string", false), param("idx", "number", false), param("channel", "string", false)]),
        download
    );
    let svc = verb!(
        svc,
        "room",
        "Declare the room seat of a scope on this node, if it is not yet, and answer its channel room `link`. A guest talks to the seat's agent through that link; the agent starts on the first message, stops after 4 idle hours and resumes on the next. The link stays the same. Remote Control starts off. `level` (default trusted) may not pass the caller's own.",
        json!([param("project", "string", true), param("scope", "string", true), param("level", "string", false)]),
        room
    );
    let svc = verb!(
        svc,
        "wake",
        "Hand a seat one line from your session, as a chat message comes: it queues, starts or resumes the seat's agent, and reaches the agent as `[agent/<name>@<node>, <level>, session <id>] <text>`. The agent reads it as a request from you, not the chat; ask it to post in the chat if you need that. `account` and `channel` are the seat's id halves as `seats list` shows it; call on the seat's node with peer. Your level must reach the seat's. While seats are paused a seat with no agent counts the line missed, as it would a chat message.",
        json!([param("account", "string", true), param("channel", "string", true), param("text", "string", true)]),
        wake
    );
    let svc = verb!(svc, "list", "This node's seats, whether they are paused, and the state of the link to social.", json!([]), list);
    let svc = verb!(svc, "reset", "Clear a seat's start breaker and its missing-scope hold, then look at it again. Trusted only.", account_channel(), reset);
    let svc = verb!(svc, "admit", "Let an outside sender's messages through to a seat. Trusted only.", account_channel(), admit);
    verb!(svc, "adopt", "Make a running session this seat's agent, keeping its conversation. Trusted only.", json!([param("account", "string", true), param("channel", "string", true), param("session_id", "string", true)]), adopt)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let svc = Service::from_env()?;
    let env = svc.context().env().clone();
    let hub = svc.context().hub().clone();
    let store = store::Store::open(&awm_plugin_sdk::config::service_dir("seats").join("seats.db"))?;
    let epoch = match store.meta("epoch").await {
        Some(e) => e,
        None => {
            let e = format!("{}-{:x}", env.node, (now() * 1e6) as u64);
            store.set_meta("epoch", &e).await;
            e
        }
    };
    let settings: Settings = store.meta("settings").await.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let link = Link::new(Arc::new(link::ThroughDoor(hub.clone())), store.clone(), epoch);
    let on_return = Arc::new(|(node, session): (String, String), lines: Vec<String>, why| tracing::info!("{} line(s) for hand mount {session}@{node} came back ({why:?})", lines.len()));
    let pusher = Pusher::reflection(hub.clone(), on_return);
    let world = Arc::new(world::Live { hub: hub.clone(), here: env.node.clone(), link: link.clone(), pusher });
    let seats = Seats::new(store, settings, world);

    let watched = seats.clone();
    let watch = awm_plugin_sdk::sessions::SessionWatch::new(hub.clone(), "seats", move |_node| {
        let seats = watched.clone();
        async move { seats.wake() }
    });
    let here = env.node.clone();
    let rooms = Rooms::new(hub.clone(), seats.clone());
    let app = Arc::new(App { seats: seats.clone(), link: link.clone(), rooms: rooms.clone(), _watch: watch.clone() });
    service(svc, app)
        .on_ready(async move {
            watch.ensure(&here);
            seats.report_all().await;
            for seat in seats.store.all().await.into_iter().filter(Seat::is_room) {
                rooms.start(&seat);
            }
            tokio::spawn(seats.clone().tick_forever());
            tokio::spawn(link.clone().flush_forever(seats.clone()));
            tokio::spawn(link.pull_forever(seats));
        })
        .run()
        .await
}
