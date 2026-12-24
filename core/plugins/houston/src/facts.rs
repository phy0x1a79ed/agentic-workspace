//! What the Systems page shows of the fleet, held ready so that no page waits for a machine to answer:
//! alcor's roster and hour of history, every harness's account, and every market's jobs.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::http::{ApiError, App};
use crate::services;
use crate::util::lock;

const TELEMETRY_NODE: &str = "alcor";
const TIMEOUT: Duration = Duration::from_secs(20);
/// How old an answer grows while no browser is connected.
const UNSEEN: Duration = Duration::from_secs(300);
/// A read that takes longer is worth a line in the log.
const SLOW: Duration = Duration::from_secs(1);
/// Samples can reach alcor a little late, so each read of the history overlaps the one before.
const OVERLAP_MS: i64 = 90_000;
const HOUR_MS: i64 = 3600_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fact {
    Fleet,
    History,
    Accounts,
    Jobs,
}

impl Fact {
    pub const ALL: [Fact; 4] = [Fact::Fleet, Fact::History, Fact::Accounts, Fact::Jobs];

    /// How old an answer grows while a browser is connected.
    fn every(self) -> Duration {
        Duration::from_secs(match self {
            Fact::Fleet | Fact::Jobs => 15,
            Fact::History => 30,
            Fact::Accounts => 60,
        })
    }
}

#[derive(Default)]
struct Slot {
    /// The last good answer. It stays when a later read fails, for the history to grow on.
    value: std::sync::Mutex<Option<Arc<Value>>>,
    failed: std::sync::Mutex<Option<ApiError>>,
    /// One read serves all that ask while it runs.
    reading: tokio::sync::Mutex<()>,
}

#[derive(Default)]
pub struct Facts([Slot; 4]);

async fn telemetry(app: &App, verb: &str, args: Value) -> Result<Value, ApiError> {
    let answer = app.fleet.call("telemetry", verb, args, TELEMETRY_NODE, TIMEOUT).await.map_err(|e| ApiError::new(502, "telemetry", &e.to_string()))?;
    if answer.get("ok") == Some(&Value::Bool(false)) {
        return Err(ApiError::new(502, "telemetry", "the roster is not available"));
    }
    Ok(answer)
}

fn at(sample: &Value) -> i64 {
    sample["at"].as_i64().unwrap_or(0)
}

/// `history` with only the samples after `after`.
fn since(history: &Value, after: i64) -> Value {
    let nodes: serde_json::Map<String, Value> = history["nodes"].as_object().into_iter().flatten().map(|(name, n)| {
        let samples: Vec<&Value> = n["samples"].as_array().into_iter().flatten().filter(|s| at(s) > after).collect();
        (name.clone(), json!({"samples": samples, "seen": n["seen"]}))
    }).collect();
    json!({"at": history["at"], "step_s": history["step_s"], "nodes": nodes})
}

/// The hour that `held` and the later `new` make together.
fn grown(held: &Value, mut new: Value) -> Value {
    let from = at(&new) - HOUR_MS;
    for (name, old) in held["nodes"].as_object().into_iter().flatten() {
        let samples = old["samples"].as_array().map(Vec::as_slice).unwrap_or_default();
        let last = samples.last().map_or(0, at);
        let node = &mut new["nodes"][name];
        let later = node["samples"].as_array_mut().map(std::mem::take).unwrap_or_default();
        let all: Vec<Value> = samples.iter().cloned().chain(later.into_iter().filter(|s| at(s) > last)).filter(|s| at(s) > from).collect();
        let seen = if node["seen"].is_null() { old["seen"].clone() } else { node["seen"].clone() };
        *node = json!({"samples": all, "seen": seen});
    }
    new
}

async fn read(app: &App, fact: Fact) -> Result<Value, ApiError> {
    match fact {
        Fact::Fleet => telemetry(app, "fleet", json!({})).await,
        Fact::History => {
            let held = app.facts.value(fact);
            // A machine that was cut off sends its old samples late, so a long gap reads the whole hour again.
            let recent = held.filter(|h| crate::util::now_ms() - at(h) < UNSEEN.as_millis() as i64 / 2);
            match recent {
                Some(h) => Ok(grown(&h, telemetry(app, "history", json!({"after": at(&h) - OVERLAP_MS})).await?)),
                None => telemetry(app, "history", json!({})).await,
            }
        }
        Fact::Accounts => Ok(services::accounts(app).await),
        Fact::Jobs => Ok(services::jobs(app).await),
    }
}

impl Facts {
    fn slot(&self, fact: Fact) -> &Slot {
        &self.0[fact as usize]
    }

    fn value(&self, fact: Fact) -> Option<Arc<Value>> {
        lock(&self.slot(fact).value).clone()
    }

    /// Change the held answer in place, after a write that it does not know of.
    pub fn amend(&self, fact: Fact, change: impl FnOnce(&mut Value)) {
        if let Some(value) = lock(&self.slot(fact).value).as_mut() {
            change(Arc::make_mut(value));
        }
    }
}

async fn renew(app: &App, fact: Fact) {
    let slot = app.facts.slot(fact);
    let began = Instant::now();
    let got = read(app, fact).await;
    if began.elapsed() > SLOW {
        tracing::info!("houston: {fact:?} took {} ms", began.elapsed().as_millis());
    }
    match got {
        Ok(value) => {
            let value = Arc::new(value);
            *lock(&slot.value) = Some(value.clone());
            *lock(&slot.failed) = None;
            if fact == Fact::Accounts {
                app.expiry.watch(app.fleet.as_ref(), &value, crate::util::now_ms()).await;
            }
        }
        Err(e) => *lock(&slot.failed) = Some(e),
    }
}

/// The held answer at once. Only the first ask after a start, or one after a failed read, waits for a read.
async fn answer(app: &App, fact: Fact) -> Result<Arc<Value>, ApiError> {
    let slot = app.facts.slot(fact);
    let ready = || app.facts.value(fact).filter(|_| lock(&slot.failed).is_none());
    if let Some(value) = ready() {
        return Ok(value);
    }
    let _one = slot.reading.lock().await;
    if let Some(value) = ready() {
        return Ok(value);
    }
    renew(app, fact).await;
    match lock(&slot.failed).clone() {
        Some(e) => Err(e),
        None => app.facts.value(fact).ok_or_else(|| ApiError::new(502, "facts", "nothing was read")),
    }
}

/// Keep one fact fresh: often while a browser is connected, and seldom otherwise.
pub async fn keep(app: Arc<App>, fact: Fact) {
    let mut browsers = app.live.browsers_watch();
    loop {
        {
            let _one = app.facts.slot(fact).reading.lock().await;
            renew(&app, fact).await;
        }
        let done = Instant::now();
        loop {
            let wait = if *browsers.borrow_and_update() > 0 { fact.every() } else { UNSEEN };
            tokio::select! {
                _ = tokio::time::sleep_until(done + wait) => break,
                gone = browsers.changed() => if gone.is_err() { return },
            }
        }
    }
}

type Reply = Result<Json<Value>, ApiError>;

async fn reply(app: &App, headers: &HeaderMap, fact: Fact) -> Reply {
    app.reader(headers)?;
    Ok(Json(answer(app, fact).await?.as_ref().clone()))
}

pub async fn fleet(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    reply(&app, &headers, Fact::Fleet).await
}

pub async fn accounts(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    reply(&app, &headers, Fact::Accounts).await
}

pub async fn jobs(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    reply(&app, &headers, Fact::Jobs).await
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    after: Option<i64>,
}

pub async fn history(State(app): State<Arc<App>>, headers: HeaderMap, Query(q): Query<HistoryQuery>) -> Reply {
    app.reader(&headers)?;
    let held = answer(&app, Fact::History).await?;
    Ok(Json(q.after.map_or_else(|| held.as_ref().clone(), |after| since(&held, after))))
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::fleet::CallError;
    use crate::http::tests::{ask, site, HOST};

    #[tokio::test]
    async fn a_page_gets_the_held_answer_and_a_failed_read_is_an_error() {
        let site = site();
        site.fake.say("alcor", "fleet", json!({"nodes": [1]}));
        for uri in ["/api/fleet", "/api/history", "/api/accounts", "/api/jobs"] {
            assert_eq!(ask(&site, Method::GET, uri, &HeaderMap::new(), HOST, "").await.0, StatusCode::UNAUTHORIZED, "{uri} signed out");
        }
        assert!(site.fake.calls.lock().unwrap().is_empty());
        for _ in 0..3 {
            assert_eq!(ask(&site, Method::GET, "/api/fleet", &site.signed_in, HOST, "").await.2, json!({"nodes": [1]}));
        }
        assert_eq!(site.fake.calls.lock().unwrap().len(), 1, "one read serves them all");
        for broken in [Err(CallError::Unsupported), Ok(json!({"ok": false, "error": "refused"}))] {
            site.fake.script("alcor", "fleet", vec![broken]);
            renew(&site.app, Fact::Fleet).await;
            assert!(lock(&site.app.facts.slot(Fact::Fleet).failed).is_some());
        }
        site.fake.say("alcor", "fleet", json!({"nodes": [2]}));
        assert_eq!(ask(&site, Method::GET, "/api/fleet", &site.signed_in, HOST, "").await.2, json!({"nodes": [2]}), "the next ask tries again");
    }

    #[tokio::test]
    async fn the_history_grows_by_what_is_new_and_a_page_gets_what_it_lacks() {
        let site = site();
        let now = crate::util::now_ms();
        let hour = |at: i64, oak: &[i64], fern: &[i64]| {
            let of = |ages: &[i64]| json!({"samples": ages.iter().map(|age| json!({"at": now - age})).collect::<Vec<_>>(), "seen": ages.last().map(|age| now - age)});
            json!({"at": at, "step_s": 30, "nodes": {"oak": of(oak), "fern": of(fern)}})
        };
        site.fake.say("alcor", "history", hour(now - 30_000, &[HOUR_MS - 1000, 60_000, 30_000], &[90_000]));
        renew(&site.app, Fact::History).await;
        site.fake.say("alcor", "history", hour(now + 2000, &[60_000, 30_000, 0], &[]));
        renew(&site.app, Fact::History).await;
        assert_eq!(site.fake.calls.lock().unwrap().last().unwrap().3, json!({"after": now - 30_000 - OVERLAP_MS}));
        let ages = |v: &Value, node: &str| v["nodes"][node]["samples"].as_array().unwrap().iter().map(|s| now - at(s)).collect::<Vec<_>>();
        let all = ask(&site, Method::GET, "/api/history", &site.signed_in, HOST, "").await.2;
        assert_eq!((ages(&all, "oak"), ages(&all, "fern")), (vec![60_000, 30_000, 0], vec![90_000]));
        assert_eq!(all["nodes"]["fern"]["seen"], json!(now - 90_000), "a silent machine keeps the time of its last sample");
        let new = ask(&site, Method::GET, &format!("/api/history?after={}", now - 30_000), &site.signed_in, HOST, "").await.2;
        assert_eq!((ages(&new, "oak"), ages(&new, "fern")), (vec![0], vec![]));
    }
}
