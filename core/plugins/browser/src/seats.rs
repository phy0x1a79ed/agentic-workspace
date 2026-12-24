//! Browser seats: each one is a tab group in one Chrome that one session drives.
//!
//! The group is the confinement. Every call reads the group's tabs from Chrome again, so a tab
//! Tony drags in or out, or closes, counts from the next call. A seat lives as long as its
//! browser's extension connection: a Chrome or service restart ends it, and its group stays
//! open as nobody's. Closing a seat closes its group's tabs, and the session's end closes it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use awm_cdp::page::Page;
use awm_cdp::seat::{BookError, CdpFuture};
use awm_plugin_sdk::Level;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::chrome::Chrome;
use crate::link::Links;
use crate::settings::Settings;

/// The calling session, as the browser host reads it from the token.
#[derive(Debug, Clone)]
pub struct Who {
    /// `<node>/<session>`: a seat's owner.
    pub key: String,
    /// The session's name and node, for `list`'s holders.
    pub label: String,
    pub level: Level,
    /// May act as Tony: his profile on alcor, his own Chrome on a desktop.
    pub tony: bool,
}

/// What an `open` asks for.
#[derive(Debug, Clone, Default)]
pub struct OpenAsk {
    pub tab: Option<String>,
    pub group: Option<String>,
    pub blank: bool,
    pub container: bool,
}

#[derive(Clone)]
pub struct Seat {
    /// The handle: `<node>:<word>`.
    pub name: String,
    pub session: String,
    pub label: String,
    pub browser: String,
    pub group: i64,
    pub title: String,
    generation: u64,
    attached: HashSet<i64>,
}

/// A fresh container's Chrome, which lives as long as its one seat.
struct Fresh {
    container: String,
    short: String,
    serving: tokio::task::JoinHandle<()>,
}

/// The service window's tabs on alcor's shared Chrome, valid for one connection.
#[derive(Default)]
struct ServiceTabs {
    generation: Option<u64>,
    /// Site and tab id.
    tabs: Vec<(String, i64)>,
    attached: HashSet<i64>,
}

pub struct SeatBook {
    pub node: String,
    links: Arc<Links>,
    /// alcor's Chromes. None on a desktop, whose one browser is Tony's own Chrome.
    alcor: Option<Arc<Chrome>>,
    settings: Arc<Settings>,
    seats: Mutex<Vec<Seat>>,
    boxes: Mutex<HashMap<String, Fresh>>,
    /// The open that drew a session's second-attach notice, by session and browser.
    notices: Mutex<HashMap<(String, String), String>>,
    service: Mutex<ServiceTabs>,
    /// The sealed tabs in use. Any other is one a restart left behind.
    sealed: std::sync::Mutex<HashSet<i64>>,
}

/// The New Tab page, which no extension may attach to: a seat starts it as a blank page.
const NEW_TAB: [&str; 2] = ["chrome://newtab", "chrome://new-tab-page"];
/// The title of a group whose tabs hold a secret mid sign-in. No agent may join it. Chrome keeps
/// the title, so a tab stays sealed after this plugin restarts.
const SEALED: &str = "awm sign-in";
const WHEN_DONE: &str = "Close this channel when you are done: its tab group and tabs close. They also close when this session ends.";

fn fresh_name(taken: &[String]) -> String {
    let free: Vec<&str> = crate::words::WORDS.iter().copied().filter(|w| !taken.iter().any(|t| t == w)).collect();
    let pick = uuid::Uuid::new_v4().as_u128() as usize % free.len().max(1);
    free.get(pick).unwrap_or(&"seat").to_string()
}

fn seat_err(msg: impl Into<String>) -> BookError {
    BookError::Seat(msg.into())
}

fn tab_id(tab: &str) -> Result<i64, BookError> {
    tab.parse().map_err(|_| BookError::Usage(format!("tab {tab:?} is not a tab id: take one from get tabs")))
}

fn row(t: &Value) -> Value {
    json!({"tab": t["id"].as_i64().map(|i| i.to_string()), "url": t["url"], "title": t["title"], "active": t["active"]})
}

fn origin(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let end = rest.find('/').map(|i| i + url.len() - rest.len()).unwrap_or(url.len());
    &url[..end]
}

/// A tab, driven through its browser's extension debugger.
pub struct TabPage {
    links: Arc<Links>,
    browser: String,
    pub tab: i64,
    /// The debugger session of one frame that another process runs. None is the page itself.
    frame: Option<String>,
}

impl Page for TabPage {
    fn send<'a>(&'a self, method: &'a str, params: Value) -> CdpFuture<'a> {
        Box::pin(self.links.call(&self.browser, "send", json!({"tabId": self.tab, "sessionId": self.frame, "method": method, "params": params})))
    }
}

impl crate::pay::Tab for TabPage {
    fn page(&self) -> &dyn Page {
        self
    }

    fn parts(&self) -> BoxFuture<'_, Result<Vec<Box<dyn Page>>, BookError>> {
        Box::pin(async move {
            let ids = self.links.call(&self.browser, "frames", json!({"tabId": self.tab})).await?;
            let part = |id: &Value| Some(Box::new(TabPage { links: self.links.clone(), browser: self.browser.clone(), tab: self.tab, frame: Some(id.as_str()?.into()) }) as Box<dyn Page>);
            Ok(ids.as_array().into_iter().flatten().filter_map(part).collect())
        })
    }
}

/// A tab only this plugin drives, opened for the seat's tab `from` to sign in.
pub struct Sealed {
    pub page: TabPage,
    pub name: String,
    pub session: String,
    group: i64,
    generation: u64,
    from: i64,
}

impl SeatBook {
    pub fn new(node: &str, links: Arc<Links>, alcor: Option<Arc<Chrome>>, settings: Arc<Settings>) -> Self {
        SeatBook { node: node.into(), links, alcor, settings, seats: Mutex::default(), boxes: Mutex::default(), notices: Mutex::default(), service: Mutex::default(), sealed: Default::default() }
    }

    /// Whether this host is a desktop: one Chrome, Tony's own, where publish works.
    pub fn desktop(&self) -> bool {
        self.alcor.is_none()
    }

    pub fn links(&self) -> &Arc<Links> {
        &self.links
    }

    async fn tabs(&self, browser: &str, group: Option<i64>) -> Result<Vec<Value>, BookError> {
        let args = group.map_or(json!({}), |g| json!({"groupId": g}));
        Ok(self.links.call(browser, "tabs", args).await?.as_array().cloned().unwrap_or_default())
    }

    /// Each tab group's id and title.
    async fn groups(&self, browser: &str) -> Result<Vec<(i64, String)>, BookError> {
        let groups = self.links.call(browser, "groups", json!({})).await?;
        Ok(groups.as_array().into_iter().flatten().map(|g| (g["id"].as_i64().unwrap_or(-1), g["title"].as_str().unwrap_or("").to_string())).collect())
    }

    async fn ensure(&self, browser: &str) -> Result<(), BookError> {
        if let Some(c) = self.alcor.as_ref().filter(|_| browser == self.node) {
            c.ensure().await?;
        }
        Ok(())
    }

    // -- opening and closing ------------------------------------------------

    /// Open a seat: a new group around a new tab, Tony's tab `tab`, or the group `group` that
    /// nobody holds. A trusted session that may act as Tony gets his browser unless it asks
    /// for a fresh one; any other gets a fresh container, which alcor alone runs.
    pub async fn open(&self, who: &Who, ask: &OpenAsk) -> Result<Value, BookError> {
        if who.level == Level::Untrusted {
            return Err(seat_err("an untrusted session gets no browser"));
        }
        let fresh = ask.blank || ask.container || !who.tony;
        if fresh && self.alcor.is_none() {
            return Err(seat_err(if who.tony {
                format!("{}'s browser is Tony's own Chrome: it runs no fresh containers", self.node)
            } else {
                format!("only a trusted session drives Tony's Chrome on {}", self.node)
            }));
        }
        if fresh && (ask.tab.is_some() || ask.group.is_some()) {
            return Err(BookError::Usage("a fresh browser has no open tab or group to join: leave out tab and group, or open Tony's browser".into()));
        }
        let target = if fresh { format!("{}/new", self.node) } else { self.node.clone() };
        if let Some(notice) = self.repeat(who, ask, &target, fresh).await {
            return Ok(notice);
        }
        let mut taken: Vec<String> = self.seats.lock().await.iter().filter_map(|s| s.name.split_once(':').map(|(_, w)| w.to_string())).collect();
        let (browser, mut view) = if fresh {
            let word = fresh_name(&taken);
            let browser = format!("{}/{word}", self.node);
            let chrome = self.alcor.as_ref().expect("fresh needs alcor");
            let short = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
            let (container, serving) = chrome.launch(&short, &browser, who.tony && !ask.blank).await?;
            self.boxes.lock().await.insert(browser.clone(), Fresh { container, short, serving });
            let first = self.tabs(&browser, None).await?.into_iter().next().ok_or_else(|| seat_err("the fresh browser opened no tab"))?;
            match self.seat_on(who, &browser, &word, first, None).await {
                Ok(v) => (browser, v),
                Err(e) => {
                    self.stop_box(&browser).await;
                    return Err(e);
                }
            }
        } else {
            self.ensure(&self.node).await?;
            let browser = self.node.clone();
            taken.extend(self.groups(&browser).await?.into_iter().map(|(_, t)| t));
            let word = fresh_name(&taken);
            let v = match (&ask.group, &ask.tab) {
                (Some(g), _) => {
                    let (id, title) = self.nobodys_group(&browser, g).await?;
                    let first = self.tabs(&browser, Some(id)).await?.into_iter().next().ok_or_else(|| seat_err(format!("the group {title:?} has no tabs")))?;
                    self.seat_on(who, &browser, &word, first, Some((id, title))).await?
                }
                (None, Some(t)) => {
                    let tab = self.find(&browser, t).await?;
                    self.seat_on(who, &browser, &word, tab, None).await?
                }
                (None, None) => {
                    let op = if self.desktop() { "create" } else { "window" };
                    let tab = self.links.call(&browser, op, json!({"url": "about:blank"})).await?;
                    let mut v = self.seat_on(who, &browser, &word, tab, None).await?;
                    v["tonys_tabs"] = json!(self.tonys_tabs(&browser).await?);
                    v
                }
            };
            (browser, v)
        };
        view["browser"] = json!(browser);
        view["when_done"] = json!(WHEN_DONE);
        Ok(view)
    }

    /// The second-attach notice: a session that already holds `target` gets one notice per
    /// distinct open, and the same open sent again goes through.
    async fn repeat(&self, who: &Who, ask: &OpenAsk, target: &str, fresh: bool) -> Option<Value> {
        let held = {
            let seats = self.seats.lock().await;
            seats.iter().find(|s| s.session == who.key && (if fresh { s.browser.contains('/') } else { s.browser == target })).map(|s| s.name.clone())?
        };
        let asked = format!("{:?}", (&ask.tab, &ask.group, ask.blank, ask.container));
        let mut notices = self.notices.lock().await;
        let key = (who.key.clone(), target.to_string());
        if notices.get(&key) == Some(&asked) {
            notices.remove(&key);
            return None;
        }
        notices.insert(key, asked);
        let what = if fresh { "a fresh browser" } else { "this browser" };
        Some(json!({"notice": format!("This session already holds {what} as {held}: use that channel. To open a second one anyway, send the same open again."), "name": held}))
    }

    /// The group `group`, by its title or id, when no seat holds it.
    async fn nobodys_group(&self, browser: &str, group: &str) -> Result<(i64, String), BookError> {
        let groups = self.groups(browser).await?;
        let hits: Vec<(i64, String)> = groups.into_iter().filter(|(id, title)| title == group || id.to_string() == group).collect();
        let (id, title) = match hits.as_slice() {
            [(_, title)] if title == SEALED => return Err(seat_err("that group is a sign-in under way: no session joins it")),
            [one] => one.clone(),
            [] => return Err(seat_err(format!("no tab group named {group:?} is open: channel list shows them"))),
            _ => return Err(seat_err(format!("several tab groups are named {group:?}: name one by its id"))),
        };
        if self.seats.lock().await.iter().any(|s| s.browser == browser && s.group == id) {
            return Err(seat_err(format!("the group {title:?} is another session's")));
        }
        Ok((id, title))
    }

    /// The tabs of Tony's browser that no seat holds, for an open that named no tab.
    async fn tonys_tabs(&self, browser: &str) -> Result<Value, BookError> {
        let held: Vec<i64> = self.seats.lock().await.iter().filter(|s| s.browser == browser).map(|s| s.group).collect();
        let free: Vec<String> = self
            .tabs(browser, None)
            .await?
            .iter()
            .filter(|t| !t["groupId"].as_i64().is_some_and(|g| held.contains(&g)))
            .filter(|t| !t["url"].as_str().unwrap_or("").starts_with("about:blank"))
            .take(20)
            .map(|t| format!("{}: {}", t["id"], t["title"].as_str().unwrap_or("")))
            .collect();
        Ok(json!({"note": "This opened a new tab. If Tony asked you to join one of his open tabs instead, close this and open again with `tab` set to its id.", "tabs": free}))
    }

    /// Make the seat around `tab`: in `group` when joining one, else in a new group named `word`.
    async fn seat_on(&self, who: &Who, browser: &str, word: &str, tab: Value, group: Option<(i64, String)>) -> Result<Value, BookError> {
        if who.key.is_empty() {
            return Err(seat_err("a seat belongs to a session: no calling session reached the browser"));
        }
        let id = tab["id"].as_i64().unwrap_or_default();
        let in_group = tab["groupId"].as_i64().filter(|g| *g >= 0);
        let held = self.seats.lock().await.iter().any(|s| s.browser == browser && in_group == Some(s.group));
        if group.is_none() && held {
            return Err(seat_err("that tab is in another session's group"));
        }
        if let Some(g) = in_group {
            if self.groups(browser).await?.iter().any(|(id, title)| *id == g && title == SEALED) {
                return Err(seat_err("that tab is a sign-in under way: no session joins it"));
            }
        }
        let url = tab["url"].as_str().unwrap_or_default();
        if NEW_TAB.iter().any(|p| url.starts_with(p)) {
            self.links.call(browser, "blank", json!({"tabId": id})).await?;
        } else if url.starts_with("chrome") {
            return Err(seat_err(format!("Chrome lets no extension drive {url}: pick a web page or a New Tab")));
        }
        let generation = self.links.generation(browser).ok_or(BookError::Cdp(awm_cdp::CdpError::Closed))?;
        let (group, title) = match group {
            Some(g) => g,
            None => (self.links.call(browser, "group", json!({"tabIds": [id], "title": word, "color": self.settings.color()})).await?.as_i64().unwrap_or_default(), word.to_string()),
        };
        self.links.call(browser, "attach", json!({"tabId": id})).await?;
        let seat = Seat {
            name: format!("{}:{word}", self.node),
            session: who.key.clone(),
            label: who.label.clone(),
            browser: browser.into(),
            group,
            title: title.clone(),
            generation,
            attached: HashSet::from([id]),
        };
        let view = json!({"name": seat.name, "group": title, "tab": id.to_string()});
        self.seats.lock().await.push(seat);
        Ok(view)
    }

    /// The row of `tab`, a tab id or a URL that names one tab.
    async fn find(&self, browser: &str, tab: &str) -> Result<Value, BookError> {
        let tabs = self.tabs(browser, None).await?;
        if let Ok(id) = tab.parse::<i64>() {
            return tabs.into_iter().find(|t| t["id"] == id).ok_or_else(|| seat_err(format!("no tab {id} is open in this Chrome")));
        }
        let url = |t: &&Value| t["url"].as_str().unwrap_or("").to_string();
        let exact: Vec<&Value> = tabs.iter().filter(|t| url(t) == tab).collect();
        let hits = if exact.is_empty() { tabs.iter().filter(|t| url(t).starts_with(tab)).collect() } else { exact };
        match hits.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(seat_err(format!("no tab is open to {tab}"))),
            many => Err(seat_err(format!("{} tabs are open to {tab}: name one by its id", many.len()))),
        }
    }

    /// The seat and its group's tabs as Chrome holds them now. A seat whose connection or
    /// group is gone ends here.
    async fn fresh(&self, name: &str, session: &str) -> Result<(Seat, Vec<Value>), BookError> {
        let seat = self.seats.lock().await.iter().find(|s| s.name == name && s.session == session).cloned().ok_or_else(|| seat_err(format!("this session holds no browser channel {name}")))?;
        if self.links.generation(&seat.browser) != Some(seat.generation) {
            self.forget(name).await;
            return Err(seat_err("this channel ended when its Chrome or its awm extension restarted: open a new one"));
        }
        let tabs = self.tabs(&seat.browser, Some(seat.group)).await?;
        if tabs.is_empty() {
            self.forget(name).await;
            return Err(seat_err("this channel's tab group is gone: open a new one"));
        }
        Ok((seat, tabs))
    }

    async fn forget(&self, name: &str) -> Option<Seat> {
        let gone = {
            let mut seats = self.seats.lock().await;
            let i = seats.iter().position(|s| s.name == name)?;
            seats.remove(i)
        };
        if gone.browser.contains('/') {
            self.stop_box(&gone.browser).await;
        }
        Some(gone)
    }

    async fn stop_box(&self, browser: &str) {
        let Some(b) = self.boxes.lock().await.remove(browser) else { return };
        if let Some(c) = &self.alcor {
            c.stop_seat(&b.container, &b.short, browser, b.serving).await;
        }
    }

    /// The tab `tab` names in the seat's group, or with none the group's active tab.
    async fn in_group(&self, name: &str, session: &str, tab: Option<&str>) -> Result<(Seat, i64, Value), BookError> {
        let (seat, tabs) = self.fresh(name, session).await?;
        let row = match tab {
            Some(t) => {
                let id = tab_id(t)?;
                tabs.into_iter().find(|t| t["id"] == id).ok_or_else(|| seat_err("that tab is not in this channel's group"))?
            }
            None => tabs.iter().find(|t| t["active"] == json!(true)).cloned().unwrap_or_else(|| tabs[0].clone()),
        };
        let id = row["id"].as_i64().unwrap_or_default();
        Ok((seat, id, row))
    }

    /// The address a tab of the seat shows.
    pub async fn tab_url(&self, name: &str, session: &str, tab: Option<&str>) -> Result<String, BookError> {
        let (_, _, row) = self.in_group(name, session, tab).await?;
        Ok(row["url"].as_str().unwrap_or_default().to_string())
    }

    /// The browser a seat lives in.
    pub async fn browser_of(&self, name: &str, session: &str) -> Result<String, BookError> {
        Ok(self.fresh(name, session).await?.0.browser)
    }

    /// A tab of the seat for the page driver, attached on first use, its frame showing.
    pub async fn page(&self, name: &str, session: &str, tab: Option<&str>) -> Result<TabPage, BookError> {
        let (seat, id, _) = self.in_group(name, session, tab).await?;
        if !seat.attached.contains(&id) {
            self.links.call(&seat.browser, "attach", json!({"tabId": id})).await?;
            if let Some(s) = self.seats.lock().await.iter_mut().find(|s| s.name == name) {
                s.attached.insert(id);
            }
        }
        let pg = TabPage { links: self.links.clone(), browser: seat.browser, tab: id, frame: None };
        crate::cue::pulse(&pg, &self.settings.cue_color()).await;
        Ok(pg)
    }

    /// Box element `r` of a seat's tab before `action` hits it.
    pub async fn target(&self, pg: &TabPage, r: u64, action: &str) {
        crate::cue::target(pg, &self.settings.cue_color(), r, action).await
    }

    pub async fn tab_list(&self, name: &str, session: &str) -> Result<Value, BookError> {
        let (_, tabs) = self.fresh(name, session).await?;
        Ok(json!({"tabs": tabs.iter().map(row).collect::<Vec<_>>()}))
    }

    pub async fn tab_open(&self, name: &str, session: &str, url: &str) -> Result<Value, BookError> {
        let (seat, _) = self.fresh(name, session).await?;
        let t = self.links.call(&seat.browser, "create", json!({"url": url, "groupId": seat.group})).await?;
        Ok(json!({"tab": t["id"].as_i64().unwrap_or_default().to_string()}))
    }

    pub async fn tab_close(&self, name: &str, session: &str, tab: Option<&str>) -> Result<Value, BookError> {
        let (seat, id, _) = self.in_group(name, session, tab).await?;
        self.links.call(&seat.browser, "close", json!({"tabId": id})).await?;
        if let Some(s) = self.seats.lock().await.iter_mut().find(|s| s.name == name) {
            s.attached.remove(&id);
        }
        Ok(json!({"closed": id.to_string()}))
    }

    pub async fn tab_activate(&self, name: &str, session: &str, tab: Option<&str>) -> Result<Value, BookError> {
        let (seat, id, _) = self.in_group(name, session, tab).await?;
        self.links.call(&seat.browser, "activate", json!({"tabId": id})).await?;
        Ok(json!({"active": id.to_string()}))
    }

    /// Bring a seat's tab and window to the front, as for Tony in the viewer.
    pub async fn raise(&self, name: &str, session: &str, tab: Option<&str>) -> Result<(String, i64), BookError> {
        let (seat, id, _) = self.in_group(name, session, tab).await?;
        self.links.call(&seat.browser, "raise", json!({"tabId": id})).await?;
        Ok((seat.browser, id))
    }

    /// Open a blank sealed tab beside the seat's tab `tab`, attached, and that tab's address. It
    /// is a new tab, so nothing an agent planted in the old one reaches it.
    pub async fn seal(&self, name: &str, session: &str, tab: Option<&str>) -> Result<(Sealed, String), BookError> {
        let (seat, from, row) = self.in_group(name, session, tab).await?;
        self.sweep_sealed(&seat.browser).await?;
        let call = |op: &'static str, args: Value| self.links.call(&seat.browser, op, args);
        let id = call("create", json!({"url": "about:blank", "windowId": row["windowId"]})).await?["id"].as_i64().ok_or_else(|| seat_err("Chrome opened no tab"))?;
        // Before the tab has its title, so another sign-in's sweep never takes it for a leftover.
        self.live_sealed().insert(id);
        let page = TabPage { links: self.links.clone(), browser: seat.browser.clone(), tab: id, frame: None };
        let sealed = Sealed { page, name: name.into(), session: session.into(), group: seat.group, generation: seat.generation, from };
        let ready = async {
            call("group", json!({"tabIds": [id], "title": SEALED, "color": "grey"})).await?;
            call("attach", json!({"tabId": id})).await
        };
        if let Err(e) = ready.await {
            self.discard(&sealed).await;
            return Err(e.into());
        }
        Ok((sealed, row["url"].as_str().unwrap_or_default().into()))
    }

    /// Give a sealed tab, clean by now, to its seat in place of the tab it came from. The
    /// debugger detaches first, so nothing it recorded reaches the agent.
    pub async fn unseal(&self, s: &Sealed) -> Result<String, BookError> {
        self.fresh(&s.name, &s.session).await?;
        let (b, id) = (&s.page.browser, s.page.tab);
        self.links.call(b, "detach", json!({"tabId": id})).await?;
        self.links.call(b, "join", json!({"tabIds": [id], "groupId": s.group})).await?;
        self.links.call(b, "activate", json!({"tabId": id})).await?;
        self.live_sealed().remove(&id);
        // The agent may have closed or moved the old tab meanwhile.
        let _ = self.tab_close(&s.name, &s.session, Some(&s.from.to_string())).await;
        Ok(id.to_string())
    }

    /// Bring a sealed tab to the front, for Tony to finish at the viewer what only he can.
    pub async fn show(&self, s: &Sealed) -> Result<(), BookError> {
        self.links.call(&s.page.browser, "raise", json!({"tabId": s.page.tab})).await?;
        Ok(())
    }

    /// Close a sealed tab with whatever it holds.
    pub async fn discard(&self, s: &Sealed) {
        if self.links.generation(&s.page.browser) == Some(s.generation) {
            if let Err(e) = self.links.call(&s.page.browser, "close", json!({"tabId": s.page.tab})).await {
                tracing::warn!(tab = s.page.tab, "could not close a sealed tab: {e}");
            }
        }
        self.live_sealed().remove(&s.page.tab);
    }

    fn live_sealed(&self) -> std::sync::MutexGuard<'_, HashSet<i64>> {
        self.sealed.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Close every sealed tab of `browser` that a restart left behind.
    async fn sweep_sealed(&self, browser: &str) -> Result<(), BookError> {
        for (id, _) in self.groups(browser).await?.into_iter().filter(|(_, t)| t == SEALED) {
            let mut old: Vec<i64> = self.tabs(browser, Some(id)).await?.iter().filter_map(|t| t["id"].as_i64()).collect();
            old.retain(|t| !self.live_sealed().contains(t));
            if !old.is_empty() {
                self.links.call(browser, "close", json!({"tabIds": old})).await?;
            }
        }
        Ok(())
    }

    /// Hand a tab to Tony, on a desktop: it leaves the group and the seat, and stays open.
    pub async fn publish(&self, name: &str, session: &str, tab: Option<&str>) -> Result<Value, BookError> {
        if !self.desktop() {
            return Err(seat_err(format!("publish hands a tab to Tony in his own Chrome, and {}'s browser is not his desktop", self.node)));
        }
        let (seat, id, row) = self.in_group(name, session, tab).await?;
        self.links.call(&seat.browser, "detach", json!({"tabId": id})).await?;
        self.links.call(&seat.browser, "ungroup", json!({"tabIds": [id]})).await?;
        if let Some(s) = self.seats.lock().await.iter_mut().find(|s| s.name == name) {
            s.attached.remove(&id);
        }
        Ok(json!({"published": id.to_string(), "url": row["url"], "title": row["title"]}))
    }

    /// Close the seat: its group's tabs, and its container when it has one.
    pub async fn close(&self, name: &str, session: &str) -> Result<Value, BookError> {
        let seat = self.seats.lock().await.iter().find(|s| s.name == name && s.session == session).cloned().ok_or_else(|| seat_err(format!("this session holds no browser channel {name}")))?;
        self.forget(name).await;
        if self.links.generation(&seat.browser) == Some(seat.generation) && !seat.browser.contains('/') {
            let ids: Vec<i64> = self.tabs(&seat.browser, Some(seat.group)).await?.iter().filter_map(|t| t["id"].as_i64()).collect();
            if !ids.is_empty() {
                self.links.call(&seat.browser, "close", json!({"tabIds": ids})).await?;
            }
        }
        Ok(json!({"closed": name}))
    }

    /// Close each seat on `node` whose session is not in `live`, and return their names.
    pub async fn close_orphans(&self, node: &str, live: &HashSet<String>) -> Vec<String> {
        let orphans: Vec<(String, String)> = {
            let seats = self.seats.lock().await;
            seats.iter().filter(|s| s.session.split_once('/').is_some_and(|(n, id)| n == node && !live.contains(id))).map(|s| (s.name.clone(), s.session.clone())).collect()
        };
        let mut closed = vec![];
        for (name, session) in orphans {
            if let Err(e) = self.close(&name, &session).await {
                tracing::warn!(%name, %session, error = ?e, "could not close the browser channel of a retired session");
            }
            closed.push(name);
        }
        closed
    }

    /// Chrome dropped the debugger on `tab`. When Tony cancelled it from Chrome's bar, the seat
    /// that held the tab ends and its group stays, as nobody's.
    pub async fn detached(&self, browser: &str, tab: i64, reason: &str) {
        let mut seats = self.seats.lock().await;
        let Some(i) = seats.iter().position(|s| s.browser == browser && s.attached.contains(&tab)) else { return };
        seats[i].attached.remove(&tab);
        if reason == "canceled_by_user" {
            let gone = seats.remove(i);
            tracing::info!(seat = %gone.name, "Tony cancelled the debugger: the channel ends");
        }
    }

    /// How many seats live on alcor's shared Chrome.
    pub async fn shared_seats(&self) -> usize {
        self.seats.lock().await.iter().filter(|s| s.browser == self.node).count()
    }

    /// The container a seat's display belongs to: None for the shared Chrome.
    pub async fn container_of(&self, browser: &str) -> Option<String> {
        self.boxes.lock().await.get(browser).map(|b| b.container.clone())
    }

    /// Every browser `who` can reach here, with its open tab groups and their holders. Tony's
    /// browser shows all its groups to a session that may act as Tony, and only its own to any
    /// other. A fresh browser shows to its holder.
    pub async fn list(&self, who: &Who) -> Vec<Value> {
        if who.level == Level::Untrusted || (self.desktop() && !who.tony) {
            return vec![];
        }
        let seats = self.seats.lock().await.clone();
        let mut browsers = vec![self.node.clone()];
        browsers.extend(self.boxes.lock().await.keys().filter(|b| who.tony || seats.iter().any(|s| &s.browser == *b && s.session == who.key)).cloned());
        let mut rows = vec![];
        for b in browsers {
            let connected = self.links.generation(&b).is_some();
            let mut groups = vec![];
            for (id, title) in if connected { self.groups(&b).await.unwrap_or_default() } else { vec![] } {
                if title == SEALED {
                    continue;
                }
                let seat = seats.iter().find(|s| s.browser == b && s.group == id);
                if !who.tony && seat.is_none_or(|s| s.session != who.key) {
                    continue;
                }
                let tabs = self.tabs(&b, Some(id)).await.map(|t| t.len()).unwrap_or(0);
                let mut g = json!({"group": title, "id": id, "tabs": tabs, "holder": seat.map_or("nobody", |s| s.label.as_str())});
                if let Some(s) = seat.filter(|s| s.session == who.key) {
                    g["name"] = json!(s.name);
                }
                groups.push(g);
            }
            let mut r = json!({"name": b, "node": self.node, "connected": connected, "groups": groups});
            if b == self.node {
                r["tony"] = json!(true);
                if self.alcor.is_some() {
                    r["note"] = json!("open with blank for a fresh container with a blank profile");
                }
            }
            if self.links.stale(&b) {
                r["extension"] = json!("stale: its folder holds older code than this service");
            }
            rows.push(r);
        }
        rows
    }

    // -- the service window (fleet.md R102 item 4) -----------------------------

    /// The site's tab in alcor's service window, attached. A tab already open on the site's
    /// origin outside every group is adopted, so a restart opens no second one.
    async fn service_tab(&self, site: &str, url: &str) -> Result<i64, BookError> {
        self.ensure(&self.node).await?;
        let browser = self.node.clone();
        let mut st = self.service.lock().await;
        let all = self.tabs(&browser, None).await?;
        let generation = self.links.generation(&browser);
        if st.generation != generation {
            *st = ServiceTabs { generation, ..ServiceTabs::default() };
        }
        let live = |id: i64| all.iter().any(|t| t["id"] == id);
        st.tabs.retain(|(_, t)| live(*t));
        let tab = match st.tabs.iter().find(|(s, _)| s == site) {
            Some((_, t)) => *t,
            None => {
                let ours: Vec<i64> = st.tabs.iter().map(|(_, t)| *t).collect();
                let found = all.iter().find(|t| t["groupId"].as_i64().unwrap_or(-1) < 0 && t["url"].as_str().is_some_and(|u| origin(u) == origin(url)) && t["id"].as_i64().is_some_and(|id| !ours.contains(&id)));
                let tab = match found {
                    Some(t) => t["id"].as_i64().unwrap_or_default(),
                    None => {
                        let window = st.tabs.first().and_then(|(_, first)| all.iter().find(|t| t["id"] == *first)).and_then(|t| t["windowId"].as_i64());
                        let made = match window {
                            Some(w) => self.links.call(&browser, "create", json!({"url": url, "windowId": w})).await?,
                            None => self.links.call(&browser, "window", json!({"url": url})).await?,
                        };
                        made["id"].as_i64().unwrap_or_default()
                    }
                };
                st.tabs.push((site.into(), tab));
                tab
            }
        };
        if st.attached.insert(tab) {
            if let Err(e) = self.links.call(&browser, "attach", json!({"tabId": tab})).await {
                st.attached.remove(&tab);
                return Err(e.into());
            }
        }
        Ok(tab)
    }

    /// Run a page-level method on the site's service tab, opening the tab first.
    pub async fn service_send(&self, site: &str, url: &str, method: &str, params: Value) -> Result<Value, BookError> {
        if !awm_cdp::page_method_allowed(method) {
            return Err(seat_err(format!("{method} is not open on a service tab")));
        }
        let tab = self.service_tab(site, url).await?;
        let params = if params.is_null() { json!({}) } else { params };
        Ok(self.links.call(&self.node, "send", json!({"tabId": tab, "method": method, "params": params})).await?)
    }

    /// The cookies the site's service tab sends to its own URL, through the page's own
    /// DevTools, so social can fetch from that origin directly. The one place cookies leave Chrome.
    pub async fn service_cookies(&self, site: &str, url: &str) -> Result<Value, BookError> {
        let tab = self.service_tab(site, url).await?;
        Ok(self.links.call(&self.node, "send", json!({"tabId": tab, "method": "Network.getCookies", "params": {"urls": [url]}})).await?)
    }

    /// Close the site's service tab, if open.
    pub async fn service_close(&self, site: &str) -> Result<bool, BookError> {
        let mut st = self.service.lock().await;
        let Some(i) = st.tabs.iter().position(|(s, _)| s == site) else { return Ok(false) };
        let (_, tab) = st.tabs.remove(i);
        st.attached.remove(&tab);
        if st.generation.is_some() && st.generation == self.links.generation(&self.node) {
            self.links.call(&self.node, "close", json!({"tabId": tab})).await?;
        }
        Ok(true)
    }
}
