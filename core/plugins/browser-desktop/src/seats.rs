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

    /// Every tab of the desktop's Chrome, so an agent can confirm its target with Tony.
    pub async fn desktop_tabs(&self) -> Result<Value, BookError> {
        let groups: Vec<(i64, String)> = self.seats.lock().await.iter().map(|s| (s.group, s.seat.clone())).collect();
        let rows: Vec<Value> = self
            .all_tabs()
            .await?
            .iter()
            .map(|t| {
                let mut r = row(t);
                r["seat"] = json!(groups.iter().find(|(g, _)| t["groupId"].as_i64() == Some(*g)).map(|(_, s)| s));
                r
            })
            .collect();
        Ok(Value::Array(rows))
    }

    /// Attach to `tab`, a tab id or a URL that names one tab, and put it in a new group of
    /// the set colour, named with one word no other seat holds.
    pub async fn open(&self, session: &str, level: &str, tab: Option<&str>) -> Result<Value, BookError> {
        if session.is_empty() {
            return Err(seat_err("a seat belongs to a session: no calling session reached the browser"));
        }
        let id = match tab.filter(|t| !t.is_empty()) {
            None => self.link.call("create", json!({"url": "about:blank"})).await?["id"].as_i64().unwrap_or_default(),
            Some(t) => self.find(t).await?,
        };
        let generation = self.link.generation().ok_or(BookError::Cdp(awm_cdp::CdpError::Closed))?;
        let (taken, names): (Vec<i64>, Vec<String>) = self.seats.lock().await.iter().map(|s| (s.group, s.name.clone())).unzip();
        let current = self.all_tabs().await?.into_iter().find(|t| t["id"].as_i64() == Some(id));
        if current.as_ref().and_then(|t| t["groupId"].as_i64()).is_some_and(|g| taken.contains(&g)) {
            return Err(seat_err("that tab is in another agent's seat"));
        }
        let url = current.as_ref().and_then(|t| t["url"].as_str()).unwrap_or_default();
        if NEW_TAB.iter().any(|p| url.starts_with(p)) {
            self.link.call("blank", json!({"tabId": id})).await?;
        } else if url.starts_with("chrome") {
            return Err(seat_err(format!("Chrome lets no extension drive {url}: pick a web page or a New Tab")));
        }
        let name = fresh_name(&names);
        let group = self.link.call("group", json!({"tabIds": [id], "title": name, "color": self.settings.color()})).await?.as_i64().unwrap_or_default();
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

    async fn find(&self, tab: &str) -> Result<i64, BookError> {
        let tabs = self.all_tabs().await?;
        if let Ok(id) = tab.parse::<i64>() {
            return tabs.iter().any(|t| t["id"] == id).then_some(id).ok_or_else(|| seat_err(format!("no tab {id} in this Chrome: take one from desktop_tabs")));
        }
        let url = |t: &&Value| t["url"].as_str().unwrap_or("").to_string();
        let exact: Vec<&Value> = tabs.iter().filter(|t| url(t) == tab).collect();
        let hits = if exact.is_empty() { tabs.iter().filter(|t| url(t).starts_with(tab)).collect() } else { exact };
        match hits.as_slice() {
            [one] => Ok(one["id"].as_i64().unwrap_or_default()),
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
            self.forget(seat_id).await;
            return Err(seat_err("this seat ended when Chrome or its awm extension restarted: call seat_open for a new one"));
        }
        let tabs = self.link.call("tabs", json!({"groupId": seat.group})).await?.as_array().cloned().unwrap_or_default();
        if tabs.is_empty() {
            self.forget(seat_id).await;
            return Err(seat_err("this seat's tab group is gone: call seat_open for a new one"));
        }
        Ok((seat, tabs))
    }

    async fn forget(&self, seat_id: &str) -> Option<Seat> {
        let mut seats = self.seats.lock().await;
        let i = seats.iter().position(|s| s.seat == seat_id)?;
        Some(seats.remove(i))
    }

    async fn in_group(&self, seat_id: &str, session: &str, tab: &str) -> Result<(Seat, i64), BookError> {
        let id = tab_id(tab)?;
        let (seat, tabs) = self.fresh(seat_id, session).await?;
        if !tabs.iter().any(|t| t["id"] == id) {
            return Err(seat_err("that tab is not in this seat's group"));
        }
        Ok((seat, id))
    }

    /// A tab of the seat for the page driver, attached on first use, its frame showing.
    pub async fn page(&self, seat_id: &str, session: &str, tab: &str) -> Result<DesktopPage, BookError> {
        let (seat, id) = self.in_group(seat_id, session, tab).await?;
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
        let (_, id) = self.in_group(seat_id, session, tab).await?;
        self.link.call("close", json!({"tabId": id})).await?;
        if let Some(s) = self.seats.lock().await.iter_mut().find(|s| s.seat == seat_id) {
            s.attached.remove(&id);
        }
        Ok(())
    }

    pub async fn tab_activate(&self, seat_id: &str, session: &str, tab: &str) -> Result<(), BookError> {
        let (_, id) = self.in_group(seat_id, session, tab).await?;
        self.link.call("activate", json!({"tabId": id})).await?;
        Ok(())
    }

    /// Detach the seat's debugger. Its group and tabs stay open.
    pub async fn close(&self, seat_id: &str, session: &str) -> Result<(), BookError> {
        {
            let seats = self.seats.lock().await;
            if !seats.iter().any(|s| s.seat == seat_id && s.session == session) {
                return Err(seat_err("no such seat for this session"));
            }
        }
        let Some(seat) = self.forget(seat_id).await else { return Ok(()) };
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
        let owner = seats.iter().position(|s| s.attached.contains(&tab));
        for s in seats.iter_mut() {
            s.attached.remove(&tab);
        }
        if let (Some(i), "canceled_by_user") = (owner, reason) {
            let gone = seats.remove(i);
            tracing::info!(seat = %gone.seat, "Tony cancelled the debugger: the seat ends");
        }
    }

    pub async fn list(&self, session: &str) -> Vec<Value> {
        self.seats.lock().await.iter().filter(|s| s.session == session).map(Seat::view).collect()
    }
}
