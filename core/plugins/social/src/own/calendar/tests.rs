//! The calendar against a loopback stand-in of Calendar v3 that keeps its events in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode as Sc};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use serde_json::{json, Value};

use super::*;

#[derive(Default)]
struct Fake {
    events: Vec<Value>,
    /// The query of the last list, and each write with its query.
    listed: HashMap<String, String>,
    writes: Vec<(HashMap<String, String>, Value)>,
    /// Edit the event between the read and the write of a change.
    edited_meanwhile: bool,
}

type St = Arc<Mutex<Fake>>;
type Q = Query<HashMap<String, String>>;

async fn token(Form(f): Form<HashMap<String, String>>) -> Response {
    if f["grant_type"] == "authorization_code" {
        return Json(json!({"access_token": "a", "refresh_token": "r-test", "scope": ACCESS.scope})).into_response();
    }
    if f["refresh_token"] != "r-test" {
        return (Sc::BAD_REQUEST, Json(json!({"error": "invalid_grant"}))).into_response();
    }
    Json(json!({"access_token": "tok", "expires_in": 3600})).into_response()
}

/// Two events a page, whatever is asked, so every read of more crosses pages.
async fn list(State(s): State<St>, Query(q): Q) -> Response {
    let mut st = s.lock().unwrap();
    let hits: Vec<Value> = st.events.iter().filter(|e| q.get("iCalUID").is_none_or(|u| e["iCalUID"] == *u)).cloned().collect();
    let at: usize = q.get("pageToken").map_or(0, |p| p.parse().unwrap());
    let mut out = json!({"items": hits.iter().skip(at).take(2).collect::<Vec<_>>()});
    if at + 2 < hits.len() {
        out["nextPageToken"] = json!((at + 2).to_string());
    }
    st.listed = q;
    Json(out).into_response()
}

async fn one(State(s): State<St>, Path(id): Path<String>) -> Response {
    match s.lock().unwrap().events.iter().find(|e| e["id"] == id) {
        Some(e) => Json(e.clone()).into_response(),
        None => (Sc::NOT_FOUND, Json(json!({"error": {"message": "Not Found"}}))).into_response(),
    }
}

async fn insert(State(s): State<St>, Query(q): Q, Json(b): Json<Value>) -> Response {
    let mut st = s.lock().unwrap();
    st.writes.push((q, b.clone()));
    let mut e = b;
    e["id"] = json!("new");
    e["organizer"] = json!({"self": true});
    st.events.push(e.clone());
    Json(e).into_response()
}

async fn patch(State(s): State<St>, h: HeaderMap, Path(id): Path<String>, Query(q): Q, Json(b): Json<Value>) -> Response {
    let mut st = s.lock().unwrap();
    if st.edited_meanwhile || h["if-match"] != "\"v1\"" {
        return (Sc::PRECONDITION_FAILED, Json(json!({"error": {"message": "Precondition Failed"}}))).into_response();
    }
    st.writes.push((q, b.clone()));
    let e = st.events.iter_mut().find(|e| e["id"] == id).unwrap();
    for (k, v) in b.as_object().unwrap() {
        e[k] = v.clone();
    }
    Json(e.clone()).into_response()
}

fn event(id: &str, start: &str, end: &str, extra: Value) -> Value {
    let side = |t: &str| if t.len() == 10 { json!({"date": t}) } else { json!({"dateTime": t}) };
    let mut e = json!({"id": id, "summary": id, "status": "confirmed", "etag": "\"v1\"", "iCalUID": format!("{id}@g"), "organizer": {"self": true}, "start": side(start), "end": side(end)});
    for (k, v) in extra.as_object().unwrap() {
        e[k] = v.clone();
    }
    e
}

async fn stand(events: Vec<Value>, refresh: &str, file: Option<std::path::PathBuf>) -> (St, Calendar) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let st: St = Arc::new(Mutex::new(Fake { events, ..Default::default() }));
    let app = Router::new()
        .route("/token", post(token))
        .route("/calendars/primary/events", get(list).post(insert))
        .route("/calendars/primary/events/{id}", get(one).patch(patch))
        .with_state(st.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let google = google::Credentials { client_id: "c".into(), client_secret: "s".into(), refresh_token: refresh.into(), token_file: file };
    let urls = google::Urls { token: format!("{base}/token"), auth: format!("{base}/auth") };
    (st, Calendar::with_urls(CalendarConfig { name: "tony".into(), google }, base, urls).unwrap())
}

#[tokio::test]
async fn events_read_in_tonys_time_across_pages() {
    let events = vec![
        event("trip", "2027-01-02", "2027-01-04", json!({})),
        event("utc", "2027-01-03T02:30:00Z", "2027-01-03T04:00:00Z", json!({"location": "Here"})),
        event("party", "2027-01-03T18:00:00-08:00", "2027-01-03T19:00:00-08:00", json!({"recurringEventId": "p", "organizer": {"email": "o@x"}, "attendees": [{"self": true, "responseStatus": "accepted"}, {"email": "g@x"}]})),
    ];
    let (st, c) = stand(events, "r-test", None).await;
    let got = c.events(&json!({"start": "2027-01-02", "end": "2027-01-03", "query": "x"}), 100).await.unwrap();
    let rows = got["events"].as_array().unwrap();
    assert_eq!((got["count"].clone(), got["truncated"].clone()), (json!(3), json!(false)));
    let span = |i: usize| (rows[i]["start"].as_str().unwrap(), rows[i]["end"].as_str().unwrap(), rows[i]["day"].as_str().unwrap(), rows[i]["all_day"] == true);
    assert_eq!(span(0), ("2027-01-02", "2027-01-03", "Sat", true), "an all-day event ends on its last day");
    assert_eq!(span(1), ("2027-01-02 19:30", "2027-01-02 21:00", "Sat", false));
    assert_eq!(span(2), ("2027-01-03 19:00", "2027-01-03 20:00", "Sun", false), "a zone still at UTC-8 is converted");
    assert_eq!((&rows[2]["guests"], &rows[2]["organizer"], &rows[2]["tonys_answer"], &rows[2]["repeats"]), (&json!(["g@x"]), &json!("o@x"), &json!("accepted"), &json!(true)));
    {
        let q = &st.lock().unwrap().listed;
        assert_eq!((q["timeMin"].as_str(), q["timeMax"].as_str()), ("2027-01-02T00:00:00-07:00", "2027-01-04T00:00:00-07:00"), "the last day counts whole");
        assert_eq!((q["singleEvents"].as_str(), q["orderBy"].as_str(), q["q"].as_str()), ("true", "startTime", "x"));
    }
    assert_eq!(c.events(&json!({}), 1).await.unwrap()["truncated"], true);
    assert!(c.events(&json!({"start": "tomorrow"}), 1).await.is_err());
}

#[tokio::test]
async fn an_added_event_is_tonys_alone_and_tells_nobody() {
    let (st, c) = stand(vec![], "r-test", None).await;
    let asked = json!({"title": "Dinner", "start": "2027-01-02 18:30", "where": "Here", "attendees": [{"email": "g@x"}], "sendUpdates": "all"});
    let got = c.add(&asked).await.unwrap();
    assert_eq!((got["added"]["start"].as_str(), got["added"]["end"].as_str()), (Some("2027-01-02 18:30"), Some("2027-01-02 19:30")));
    c.add(&json!({"title": "Trip", "start": "2027-01-02", "end": "2027-01-03"})).await.unwrap();
    c.add(&json!({"title": "Class", "start": "2027-01-04T09:00", "repeat": "weekly"})).await.unwrap();
    let st = st.lock().unwrap();
    assert!(st.writes.iter().all(|(q, _)| q["sendUpdates"] == "none"));
    assert_eq!(st.writes[0].1, json!({"summary": "Dinner", "location": "Here", "start": {"dateTime": "2027-01-02T18:30:00-07:00"}, "end": {"dateTime": "2027-01-02T19:30:00-07:00"}}));
    assert_eq!((&st.writes[1].1["start"], &st.writes[1].1["end"]), (&json!({"date": "2027-01-02"}), &json!({"date": "2027-01-04"})));
    assert_eq!((&st.writes[2].1["recurrence"], &st.writes[2].1["start"]["timeZone"]), (&json!(["RRULE:FREQ=WEEKLY"]), &json!(ZONE)));
}

#[tokio::test]
async fn a_bad_event_is_refused_before_google_sees_it() {
    let (st, c) = stand(vec![], "r-test", None).await;
    for (args, why) in [
        (json!({"start": "2027-01-02"}), "`title`"),
        (json!({"title": " ", "start": "2027-01-02"}), "`title`"),
        (json!({"title": "t"}), "`start`"),
        (json!({"title": "t", "start": "2027-01-02 25:00"}), "`start` is a date"),
        (json!({"title": "t", "start": "2027-01-02 18:00", "end": "2027-01-02 17:00"}), "before it starts"),
        (json!({"title": "t", "start": "2027-01-02 18:00", "end": "2027-01-03"}), "both dates"),
        (json!({"title": "t", "start": "2027-01-02", "repeat": "often"}), "`repeat`"),
    ] {
        let e = c.add(&args).await.unwrap_err();
        assert!(e.message.contains(why), "{args}: {}", e.message);
    }
    assert!(st.lock().unwrap().writes.is_empty());
}

#[tokio::test]
async fn a_change_that_would_reach_someone_else_is_refused() {
    let at = |id: &str, extra: Value| event(id, "2027-01-02T18:00:00-07:00", "2027-01-02T20:00:00-07:00", extra);
    let events = vec![
        at("guests", json!({"attendees": [{"self": true}, {"email": "g@x"}]})),
        at("hidden", json!({"attendeesOmitted": true})),
        at("theirs", json!({"organizer": {"email": "o@x"}})),
        at("series", json!({"recurrence": ["RRULE:FREQ=WEEKLY"], "iCalUID": "s@g"})),
        at("series_1", json!({"recurringEventId": "series", "iCalUID": "s@g"})),
        at("series_2", json!({"recurringEventId": "series", "iCalUID": "s@g"})),
        at("series_3", json!({"recurringEventId": "series", "iCalUID": "s@g", "attendees": [{"email": "g@x"}]})),
        at("own", json!({"attendees": [{"self": true}]})),
    ];
    let (st, c) = stand(events, "r-test", None).await;
    let title = json!({"title": "New"});
    for (id, series, why) in [("guests", false, "guests"), ("hidden", false, "guests"), ("theirs", false, "someone else organizes"), ("series_3", false, "guests"), ("series_1", true, "in one of its occurrences")] {
        let e = c.change(id, &title, series).await.unwrap_err();
        assert!(e.error_class == "PermissionError" && e.message.contains(why), "{id}: {}", e.message);
    }
    assert!(c.change("series", &title, false).await.unwrap_err().message.contains("pass `series`"));
    assert!(st.lock().unwrap().writes.is_empty(), "nothing was written");
    c.change("series_1", &title, false).await.unwrap();
    c.change("own", &title, false).await.unwrap();
    st.lock().unwrap().edited_meanwhile = true;
    assert!(c.change("own", &title, false).await.unwrap_err().message.contains("Read it again"));
}

#[tokio::test]
async fn a_change_writes_only_what_it_names() {
    let events = vec![
        event("dinner", "2027-01-02T18:00:00-07:00", "2027-01-02T20:00:00-07:00", json!({"location": "Here"})),
        event("series", "2027-01-04T09:00:00-07:00", "2027-01-04T10:00:00-07:00", json!({"recurrence": ["RRULE:FREQ=WEEKLY"]})),
        event("series_1", "2027-01-11T09:00:00-07:00", "2027-01-11T10:00:00-07:00", json!({"recurringEventId": "series"})),
    ];
    let (st, c) = stand(events, "r-test", None).await;
    let got = c.change("dinner", &json!({"start": "2027-01-02 19:00"}), false).await.unwrap();
    assert_eq!((got["was"]["end"].as_str(), got["changed"]["end"].as_str()), (Some("2027-01-02 20:00"), Some("2027-01-02 21:00")), "it keeps its length");
    c.change("dinner", &json!({"where": ""}), false).await.unwrap();
    c.change("dinner", &json!({"start": "2027-01-02"}), false).await.unwrap();
    assert!(c.change("dinner", &json!({}), false).await.unwrap_err().message.contains("nothing to change"));
    assert!(c.change("series_1", &json!({"start": "2027-01-11 11:00"}), true).await.unwrap_err().message.contains("starts on 2027-01-04"));
    c.change("series_1", &json!({"start": "2027-01-04 11:00"}), true).await.unwrap();
    let st = st.lock().unwrap();
    assert!(st.writes.iter().all(|(q, _)| q["sendUpdates"] == "none"));
    assert_eq!(st.writes[1].1, json!({"location": ""}));
    assert_eq!((&st.writes[2].1["start"], &st.writes[2].1["end"]["date"]), (&json!({"date": "2027-01-02", "dateTime": null, "timeZone": null}), &json!("2027-01-03")));
    assert_eq!(st.writes[3].1["start"], json!({"dateTime": "2027-01-04T11:00:00-07:00", "date": null, "timeZone": ZONE}));
}

#[tokio::test]
async fn the_first_sign_in_needs_no_token() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cal.token");
    let (_, c) = stand(vec![], "", Some(file.clone())).await;
    assert!(c.probe().await.unwrap_err().message.contains("not signed in"));
    let url = c.reconnect(None).await.unwrap()["url"].as_str().unwrap().to_string();
    assert!(url.contains(&urlencoding::encode(ACCESS.scope).into_owned()));
    let state = url.split("state=").nth(1).unwrap().split('&').next().unwrap();
    c.reconnect(Some(&format!("http://localhost:8765/?state={state}&code=ok"))).await.unwrap();
    c.probe().await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "r-test\n");
}
