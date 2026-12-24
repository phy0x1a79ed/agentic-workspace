//! Each room seat's channel room, held in process.
//!
//! The holder is `service:seats/<project>/<scope>`. A guest's message waits in the room's inbox file until the seat queued it as a
//! line, and the ack cursor (`log_cursor`) moves only then, so a restart replays none and loses
//! none. Only `open create`, and `open start` on a seat whose room ended, mint a room (F13). A Houston seat has no room.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::engine::Seats;
use super::store::Seat;
use crate::channel::store::Row;
use crate::channel::{Channels, Holder, Write, SERVICE_PREFIX};

type Key = (String, String);

/// The seat line of one inbox entry. A guest's line carries the trust the seat gives its
/// guests, a member's the level its node stamped.
pub fn line(scope: &str, level: &str, event: &Value) -> String {
    if let Some(n) = event["notice"].as_str() {
        return format!("[room/{scope}] {n}");
    }
    let field = |k: &str| event[k].as_str().unwrap_or("").to_string();
    let level = if field("by") == "member" { Some(field("level")).filter(|l| !l.is_empty()).unwrap_or_else(|| "untrusted".into()) } else { level.to_string() };
    let file = match event.get("file").filter(|f| f.is_object()) {
        None => String::new(),
        Some(f) if f["error"].is_string() => format!(" [file {} could not be fetched: {}]", f["name"].as_str().unwrap_or("?"), f["error"].as_str().unwrap_or("")),
        Some(f) => format!(" [file {}, {} bytes, saved at {}]", f["name"].as_str().unwrap_or("?"), f["size"], f["path"].as_str().unwrap_or("")),
    };
    format!("[room/{scope}/{}, {level}, msg {}] {}{file}", field("who"), event["seq"].as_i64().unwrap_or(0), field("text"))
}

/// The seat line of a message Tony sends a Houston seat from Houston.
pub fn houston_line(who: &str, level: &str, text: &str) -> String {
    format!("[houston/{who}, {level}] {text}")
}

pub struct Rooms {
    pub ch: Arc<Channels>,
    seats: Arc<Seats>,
    following: Mutex<HashMap<Key, tokio::task::JoinHandle<()>>>,
}

impl Rooms {
    pub fn new(ch: Arc<Channels>, seats: Arc<Seats>) -> Arc<Self> {
        Arc::new(Self { ch, seats, following: Mutex::default() })
    }

    /// The holder of the seat's room.
    pub fn holder(&self, seat: &Seat) -> Holder {
        let name = format!("seats/{}/{}", seat.decl.project, seat.decl.scope);
        Holder { node: self.ch.here.clone(), session: format!("{SERVICE_PREFIX}{name}"), name, level: "trusted".into(), isolated: false }
    }

    /// The seat's open room.
    pub fn row(&self, seat: &Seat) -> Option<Row> {
        let h = self.holder(seat);
        self.ch.store.of_holder(&h.node, &h.session, true).into_iter().find(|r| r.kind == "room")
    }

    /// Open the seat's room and follow it, and return its link: none for a Houston seat. Refused while it has one open.
    pub async fn mint(self: &Arc<Self>, seat: &Seat) -> Result<String, awm_plugin_sdk::VerbError> {
        if !seat.has_room() {
            return Ok(String::new());
        }
        if let Some(row) = self.row(seat) {
            return Err(crate::frame::refuse(format!("the seat's room {} is open; a seat has one room", row.link)));
        }
        let opened = self.ch.open(&self.holder(seat), "room", None, true).await?;
        let link = opened["link"].as_str().unwrap_or_default().to_string();
        self.seats.set_room_link(&seat.key(), &link).await;
        self.follow(seat);
        Ok(link)
    }

    /// Queue each message the seat's open room brings as a seat line, for as long as it is open.
    pub fn follow(self: &Arc<Self>, seat: &Seat) {
        let Some(row) = self.row(seat).filter(|_| seat.has_room()) else { return };
        let mut following = self.following.lock().unwrap_or_else(|p| p.into_inner());
        if following.get(&seat.key()).is_some_and(|t| !t.is_finished()) {
            return;
        }
        let me = self.clone();
        let (key, scope, level) = (seat.key(), seat.decl.scope.clone(), seat.decl.level.clone());
        following.insert(seat.key(), tokio::spawn(async move { me.run(key, scope, level, row.name).await }));
    }

    async fn run(self: Arc<Self>, key: Key, scope: String, level: String, name: String) {
        let mut bumped = self.ch.inbox_changes();
        loop {
            let Some(row) = self.ch.store.get(&name) else { return };
            for (event, cursor) in self.ch.transcripts.read_inbox(&name, row.log_cursor.max(0) as u64) {
                if !self.seats.take_line(&key, &line(&scope, &level, &event)).await {
                    return;
                }
                self.ch.store.set_log(&name, cursor as i64, None);
            }
            if !row.open || bumped.changed().await.is_err() {
                break;
            }
        }
        self.following.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
    }

    /// Write `text` into the seat's room as its host.
    pub async fn write(&self, seat: &Seat, text: &str) -> Result<Value, awm_plugin_sdk::VerbError> {
        let row = self.open_row(seat)?;
        self.ch.write(&self.holder(seat), text, Some(&row.name), Write { target: "say".into(), ..Write::default() }).await
    }

    /// Upload each file into the seat's room, with `text` beside the first.
    pub async fn send(&self, seat: &Seat, paths: &[String], text: &str) -> Result<Value, awm_plugin_sdk::VerbError> {
        let row = self.open_row(seat)?;
        let mut sent = vec![];
        for (i, path) in paths.iter().enumerate() {
            sent.push(self.ch.send(&self.holder(seat), path, None, if i == 0 { text } else { "" }, Some(&row.name), None).await?);
        }
        Ok(json!({"sent": sent}))
    }

    /// End the seat's room.
    pub async fn close(&self, seat: &Seat) -> Option<String> {
        let row = self.row(seat)?;
        let _ = self.ch.close(&self.holder(seat), Some(&row.name), None).await;
        if let Some(t) = self.following.lock().unwrap_or_else(|p| p.into_inner()).remove(&seat.key()) {
            t.abort();
        }
        Some(row.link)
    }

    fn open_row(&self, seat: &Seat) -> Result<Row, awm_plugin_sdk::VerbError> {
        self.row(seat).ok_or_else(|| crate::frame::refuse("the seat's room has ended; `open start` opens a fresh one for it"))
    }
}
