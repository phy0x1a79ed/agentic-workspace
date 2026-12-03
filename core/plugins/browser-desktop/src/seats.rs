//! Desktop seats: each one is a tab group of Tony's Chrome that one session drives.
//!
//! The group is the confinement. Every call reads the group's tabs from Chrome again, so a tab
//! Tony drags in or out, or closes, counts from the next call. A seat lives as long as its
//! extension connection: a Chrome or service restart ends it, and nothing reattaches silently.

use std::collections::HashSet;
use std::sync::Arc;

use awm_cdp::page::Page;
use awm_cdp::seat::{BookError, CdpFuture};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::link::Link;
use crate::settings::Settings;

#[derive(Clone)]
pub struct Seat {
    pub seat: String,
    pub session: String,
    pub level: String,
    pub group: i64,
    pub name: String,
    generation: u64,
    attached: HashSet<i64>,
}

impl Seat {
    fn view(&self) -> Value {
        json!({"seat": self.seat, "name": self.name, "level": self.level, "group": self.group})
    }
}

pub struct SeatBook {
    link: Arc<Link>,
    node: String,
    settings: Arc<Settings>,
    seats: Mutex<Vec<Seat>>,
}

/// The New Tab page, which no extension may attach to: a seat starts it as a blank page.
const NEW_TAB: [&str; 2] = ["chrome://newtab", "chrome://new-tab-page"];

fn fresh_name(taken: &[String]) -> String {
    let free: Vec<&str> = crate::words::WORDS.iter().copied().filter(|w| !taken.iter().any(|t| t == w)).collect();
    let pick = uuid::Uuid::new_v4().as_u128() as usize % free.len().max(1);
    free.get(pick).unwrap_or(&"seat").to_string()
}

fn seat_err(msg: impl Into<String>) -> BookError {
    BookError::Seat(msg.into())
}

fn tab_id(tab: &str) -> Result<i64, BookError> {
    tab.parse().map_err(|_| BookError::Usage(format!("tab {tab:?} is not a tab id: take one from tab_list")))
}

fn row(t: &Value) -> Value {
    json!({"tab": t["id"].as_i64().map(|i| i.to_string()), "url": t["url"], "title": t["title"], "active": t["active"]})
}

/// A tab of a seat, driven through the extension's debugger.
pub struct DesktopPage {
    link: Arc<Link>,
    tab: i64,
}

impl Page for DesktopPage {
    fn send<'a>(&'a self, method: &'a str, params: Value) -> CdpFuture<'a> {
        Box::pin(self.link.call("send", json!({"tabId": self.tab, "method": method, "params": params})))
    }
}

impl SeatBook {
    pub fn new(link: Arc<Link>, node: &str, settings: Arc<Settings>) -> Self {
        SeatBook { link, node: node.into(), settings, seats: Mutex::default() }
    }

    async fn all_tabs(&self) -> Result<Vec<Value>, BookError> {
        Ok(self.link.call("tabs", json!({})).await?.as_array().cloned().unwrap_or_default())
    }

    /// Each tab group's id and title.
    async fn group_titles(&self) -> Result<Vec<(i64, String)>, BookError> {
        let groups = self.link.call("groups", json!({})).await?;
        Ok(groups.as_array().into_iter().flatten().map(|g| (g["id"].as_i64().unwrap_or(-1), g["title"].as_str().unwrap_or("").to_string())).collect())
    }

    /// Every tab of the desktop's Chrome, with its group's name and the seat that holds it, so
    /// an agent can confirm its target with Tony or find a closed seat's group again.
    pub async fn desktop_tabs(&self) -> Result<Value, BookError> {
        let seats: Vec<(i64, String)> = self.seats.lock().await.iter().map(|s| (s.group, s.seat.clone())).collect();
        let (titles, tabs) = tokio::try_join!(self.group_titles(), self.all_tabs())?;
        let rows: Vec<Value> = tabs
            .iter()
            .map(|t| {
                let g = t["groupId"].as_i64();
                let mut r = row(t);
                r["group"] = json!(titles.iter().find(|(id, _)| Some(*id) == g).map(|(_, title)| title));
                r["seat"] = json!(seats.iter().find(|(id, _)| Some(*id) == g).map(|(_, s)| s));
                r
            })
            .collect();
        Ok(Value::Array(rows))
    }

    /// Attach to `tab`, a tab id or a URL that names one tab. A tab in a closed seat's group
    /// reconnects to that group, its name and its tabs. Any other tab starts a new group of
    /// the set colour, named with one word no other seat holds.
    pub async fn open(&self, session: &str, level: &str, tab: Option<&str>) -> Result<Value, BookError> {
        if session.is_empty() {
            return Err(seat_err("a seat belongs to a session: no calling session reached the browser"));
        }
        let current = match tab.filter(|t| !t.is_empty()) {
            None => self.link.call("create", json!({"url": "about:blank"})).await?,
            Some(t) => self.find(t).await?,
        };
        let id = current["id"].as_i64().unwrap_or_default();
        let held = current["groupId"].as_i64().filter(|g| *g >= 0);
        let generation = self.link.generation().ok_or(BookError::Cdp(awm_cdp::CdpError::Closed))?;
        let (taken, names): (Vec<i64>, Vec<String>) = self.seats.lock().await.iter().map(|s| (s.group, s.name.clone())).unzip();
        if held.is_some_and(|g| taken.contains(&g)) {
            return Err(seat_err("that tab is in another agent's seat"));
        }
        let url = current["url"].as_str().unwrap_or_default();
        if NEW_TAB.iter().any(|p| url.starts_with(p)) {
            self.link.call("blank", json!({"tabId": id})).await?;
        } else if url.starts_with("chrome") {
            return Err(seat_err(format!("Chrome lets no extension drive {url}: pick a web page or a New Tab")));
        }
        let earlier = match held {
            Some(g) => self.group_titles().await?.into_iter().find(|(id, title)| *id == g && crate::words::WORDS.contains(&title.as_str())),
            None => None,
        };
        let (group, name) = match earlier {
            Some(reconnect) => reconnect,
            None => {
                let name = fresh_name(&names);
                (self.link.call("group", json!({"tabIds": [id], "title": name, "color": self.settings.color()})).await?.as_i64().unwrap_or_default(), name)
            }
        };
        self.link.call("attach", json!({"tabId": id})).await?;
        let seat = Seat {
            seat: format!("{}:{}", self.node, uuid::Uuid::new_v4().simple().to_string().get(..12).unwrap_or_default()),
            session: session.into(),
            level: level.into(),
            group,
            name,
            generation,
            attached: HashSet::from([id]),
        };
        let mut view = seat.view();
        view["tab"] = json!(id.to_string());
        self.seats.lock().await.push(seat);
        Ok(view)
    }

    /// The row of `tab`, a tab id or a URL that names one tab.
    async fn find(&self, tab: &str) -> Result<Value, BookError> {
        let tabs = self.all_tabs().await?;
        if let Ok(id) = tab.parse::<i64>() {
            return tabs.into_iter().find(|t| t["id"] == id).ok_or_else(|| seat_err(format!("no tab {id} in this Chrome: take one from desktop_tabs")));
        }
        let url = |t: &&Value| t["url"].as_str().unwrap_or("").to_string();
        let exact: Vec<&Value> = tabs.iter().filter(|t| url(t) == tab).collect();
        let hits = if exact.is_empty() { tabs.iter().filter(|t| url(t).starts_with(tab)).collect() } else { exact };
        match hits.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(seat_err(format!("no tab is open to {tab}: take one from desktop_tabs"))),
            many => Err(seat_err(format!("{} tabs are open to {tab}: name one by its id from desktop_tabs", many.len()))),
        }
    }

    /// The seat and its group's tabs as Chrome holds them now. A seat whose connection or
    /// group is gone ends here.
    async fn fresh(&self, seat_id: &str, session: &str) -> Result<(Seat, Vec<Value>), BookError> {
        let seat = {
            let seats = self.seats.lock().await;
            seats.iter().find(|s| s.seat == seat_id && s.session == session).cloned().ok_or_else(|| seat_err("no such seat for this session"))?
        };
        if self.link.generation() != Some(seat.generation) {
            self.forget(seat_id, None).await;
            return Err(seat_err("this seat ended when Chrome or its awm extension restarted: call seat_open for a new one"));
        }
        let tabs = self.link.call("tabs", json!({"groupId": seat.group})).await?.as_array().cloned().unwrap_or_default();
        if tabs.is_empty() {
            self.forget(seat_id, None).await;
            return Err(seat_err("this seat's tab group is gone: call seat_open for a new one"));
        }
        Ok((seat, tabs))
    }

    /// Remove a seat, only `session`'s when one is named.
    async fn forget(&self, seat_id: &str, session: Option<&str>) -> Option<Seat> {
        let mut seats = self.seats.lock().await;
        let i = seats.iter().position(|s| s.seat == seat_id && session.is_none_or(|w| s.session == w))?;
        Some(seats.remove(i))
    }

    async fn in_group(&self, seat_id: &str, session: &str, tab: &str) -> Result<(Seat, i64, Value), BookError> {
        let id = tab_id(tab)?;
        let (seat, tabs) = self.fresh(seat_id, session).await?;
        let row = tabs.into_iter().find(|t| t["id"] == id).ok_or_else(|| seat_err("that tab is not in this seat's group"))?;
        Ok((seat, id, row))
    }

    /// The address a tab of the seat shows.
    pub async fn tab_url(&self, seat_id: &str, session: &str, tab: &str) -> Result<String, BookError> {
        let (_, _, row) = self.in_group(seat_id, session, tab).await?;
        Ok(row["url"].as_str().unwrap_or_default().to_string())
    }

    /// The extension connection, for the ops that need no seat state.
    pub fn link(&self) -> &Link {
        &self.link
    }

    /// A tab of the seat for the page driver, attached on first use, its frame showing.
    pub async fn page(&self, seat_id: &str, session: &str, tab: &str) -> Result<DesktopPage, BookError> {
        let (seat, id, _) = self.in_group(seat_id, session, tab).await?;
        if !seat.attached.contains(&id) {
            self.link.call("attach", json!({"tabId": id})).await?;
            if let Some(s) = self.seats.lock().await.iter_mut().find(|s| s.seat == seat_id) {
                s.attached.insert(id);
            }
        }
        let pg = DesktopPage { link: self.link.clone(), tab: id };
        crate::cue::pulse(&pg, &self.settings.cue_color()).await;
        Ok(pg)
    }

    /// Box element `r` of a seat's tab before `action` hits it.
    pub async fn target(&self, pg: &DesktopPage, r: u64, action: &str) {
        crate::cue::target(pg, &self.settings.cue_color(), r, action).await
    }

    pub async fn tab_list(&self, seat_id: &str, session: &str) -> Result<Value, BookError> {
        let (_, tabs) = self.fresh(seat_id, session).await?;
        Ok(Value::Array(tabs.iter().map(row).collect()))
    }

    pub async fn tab_open(&self, seat_id: &str, session: &str, url: &str) -> Result<String, BookError> {
        let (seat, _) = self.fresh(seat_id, session).await?;
        let t = self.link.call("create", json!({"url": url, "groupId": seat.group})).await?;
        Ok(t["id"].as_i64().unwrap_or_default().to_string())
    }

    pub async fn tab_close(&self, seat_id: &str, session: &str, tab: &str) -> Result<(), BookError> {
        let (_, id, _) = self.in_group(seat_id, session, tab).await?;
        self.link.call("close", json!({"tabId": id})).await?;
        if let Some(s) = self.seats.lock().await.iter_mut().find(|s| s.seat == seat_id) {
            s.attached.remove(&id);
        }
        Ok(())
    }

    pub async fn tab_activate(&self, seat_id: &str, session: &str, tab: &str) -> Result<(), BookError> {
        let (_, id, _) = self.in_group(seat_id, session, tab).await?;
        self.link.call("activate", json!({"tabId": id})).await?;
        Ok(())
    }

    /// Detach the seat's debugger. Its group and tabs stay open.
    pub async fn close(&self, seat_id: &str, session: &str) -> Result<(), BookError> {
        let seat = self.forget(seat_id, Some(session)).await.ok_or_else(|| seat_err("no such seat for this session"))?;
        if self.link.generation() == Some(seat.generation) {
            for tab in seat.attached {
                self.link.call("detach", json!({"tabId": tab})).await?;
            }
        }
        Ok(())
    }

    /// Detach each seat on `node` whose session is not in `live`, and return their ids.
    pub async fn close_orphans(&self, node: &str, live: &HashSet<String>) -> Vec<String> {
        let orphans: Vec<(String, String)> = {
            let seats = self.seats.lock().await;
            seats.iter().filter(|s| s.session.split_once('/').is_some_and(|(n, id)| n == node && !live.contains(id))).map(|s| (s.seat.clone(), s.session.clone())).collect()
        };
        let mut closed = vec![];
        for (seat, session) in orphans {
            if let Err(e) = self.close(&seat, &session).await {
                tracing::warn!(%seat, %session, error = ?e, "could not detach the seat of a retired session");
            }
            closed.push(seat);
        }
        closed
    }

    /// Chrome dropped the debugger on `tab`. When Tony cancelled it from Chrome's bar, the seat
    /// that held the tab ends, so his cancel sticks.
    pub async fn detached(&self, tab: i64, reason: &str) {
        let mut seats = self.seats.lock().await;
        let Some(i) = seats.iter().position(|s| s.attached.contains(&tab)) else { return };
        seats[i].attached.remove(&tab);
        if reason == "canceled_by_user" {
            let gone = seats.remove(i);
            tracing::info!(seat = %gone.seat, "Tony cancelled the debugger: the seat ends");
        }
    }

    pub async fn list(&self, session: &str) -> Vec<Value> {
        self.seats.lock().await.iter().filter(|s| s.session == session).map(Seat::view).collect()
    }
}
