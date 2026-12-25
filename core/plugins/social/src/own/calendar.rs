//! Tony's own Google calendar: Calendar v3 REST, his primary calendar alone.
//!
//! Nothing here reaches another person. An event is added with no guests, a change is refused on
//! an event that has any or that someone else organizes, and every write tells Google
//! `sendUpdates=none`, because its default mails guests outside Google.
//!
//! Times are Tony's: UTC-7 all year. A date alone is an all-day event, whose last day counts
//! here, where Google's end date is the day after it.
//!
//! The base URL comes from `AWM_GCALENDAR_API` when set.

use awm_chat::{permission, value};
use awm_plugin_sdk::VerbError;
use chrono::{DateTime, Duration, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use reqwest::header::IF_MATCH;
use serde_json::{json, Map, Value};

use crate::own::config::CalendarConfig;
use crate::own::google::{self, url_from_env, Access, Google};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, VerbError>;

const ACCESS: Access = Access {
    what: "calendar",
    scope: "https://www.googleapis.com/auth/calendar.events.owned",
    asks: "seeing and changing events on calendars this account owns",
};
/// A repeating event needs a named zone. This one is British Columbia's at UTC-7 all year, whatever
/// date Google's copy of the zone table has for Vancouver's last clock change.
const ZONE: &str = "America/Dawson_Creek";
/// Google's most for one page of events.
const PAGE: usize = 2500;

fn tony() -> FixedOffset {
    FixedOffset::west_opt(7 * 3600).expect("seven hours is an offset")
}

/// A day, or a moment in Tony's time.
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Day(NaiveDate),
    At(DateTime<FixedOffset>),
}

fn midnight(day: NaiveDate) -> DateTime<FixedOffset> {
    tony().from_local_datetime(&day.and_time(NaiveTime::MIN)).single().expect("a fixed offset skips no time")
}

impl When {
    fn parse(key: &str, text: &str) -> Result<Self> {
        let text = text.trim();
        if let Ok(day) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
            return Ok(Self::Day(day));
        }
        if let Ok(at) = DateTime::parse_from_rfc3339(text) {
            return Ok(Self::At(at.with_timezone(&tony())));
        }
        ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"]
            .iter()
            .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
            .and_then(|t| tony().from_local_datetime(&t).single())
            .map(Self::At)
            .ok_or_else(|| value(format!("`{key}` is a date such as 2027-01-02, or a date and time in Tony's time such as `2027-01-02 18:30`, not {text:?}")))
    }

    /// One end of a Google event. `end` turns Google's day after into the last day.
    fn of(side: &Value, end: bool) -> Option<Self> {
        if let Some(day) = side["date"].as_str() {
            let day = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
            return Some(Self::Day(if end { day.pred_opt()? } else { day }));
        }
        DateTime::parse_from_rfc3339(side["dateTime"].as_str()?).ok().map(|t| Self::At(t.with_timezone(&tony())))
    }

    /// The same, as Google takes it. The nulls clear what an event of the other sort had.
    fn to_google(self, end: bool) -> Result<Value> {
        Ok(match self {
            Self::Day(day) => {
                let day = if end { day.succ_opt().ok_or_else(|| value("that date is out of range"))? } else { day };
                json!({"date": day.to_string(), "dateTime": null, "timeZone": null})
            }
            Self::At(t) => json!({"dateTime": t.to_rfc3339(), "date": null}),
        })
    }

    fn date(self) -> NaiveDate {
        match self {
            Self::Day(day) => day,
            Self::At(t) => t.date_naive(),
        }
    }

    fn text(self) -> String {
        match self {
            Self::Day(day) => day.to_string(),
            Self::At(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        }
    }
}

/// An event's start and end from the arguments, over its `now` ones when it has some. A start
/// moved alone keeps the event's length; a new event lasts an hour, or its one day.
fn span(args: &Value, now: Option<(When, When)>) -> Result<Option<(When, When)>> {
    let given = |k: &str| args[k].as_str().filter(|t| !t.trim().is_empty()).map(|t| When::parse(k, t)).transpose();
    let (from, to) = (given("start")?, given("end")?);
    if from.is_none() && to.is_none() {
        return Ok(None);
    }
    let start = from.or(now.map(|n| n.0)).ok_or_else(|| value("an event needs a `start`"))?;
    let end = match (to, start, now) {
        (Some(end), _, _) => end,
        (None, When::Day(d), Some((When::Day(a), When::Day(b)))) => When::Day(d + (b - a)),
        (None, When::At(t), Some((When::At(a), When::At(b)))) => When::At(t + (b - a)),
        (None, When::Day(d), _) => When::Day(d),
        (None, When::At(t), _) => When::At(t + Duration::hours(1)),
    };
    match (start, end) {
        (When::Day(a), When::Day(b)) if b >= a => {}
        (When::At(a), When::At(b)) if b > a => {}
        (When::Day(_), When::Day(_)) | (When::At(_), When::At(_)) => return Err(value(format!("the event would end ({}) before it starts ({})", end.text(), start.text()))),
        _ => return Err(value("`start` and `end` are both dates, for an all-day event, or both a date and time")),
    }
    Ok(Some((start, end)))
}

/// `repeat` as Google's recurrence rule.
fn rule(repeat: &str) -> Result<String> {
    let r = repeat.trim();
    let r = r.strip_prefix("RRULE:").unwrap_or(r);
    match r {
        "daily" | "weekly" | "monthly" | "yearly" => Ok(format!("RRULE:FREQ={}", r.to_uppercase())),
        _ if r.starts_with("FREQ=") && !r.contains(char::is_whitespace) => Ok(format!("RRULE:{r}")),
        _ => Err(value(format!("`repeat` is daily, weekly, monthly, yearly, or a rule such as FREQ=WEEKLY;COUNT=10, not {repeat:?}"))),
    }
}

/// Why a change to `event` would reach someone other than Tony, or None when it is his alone.
fn others(event: &Value) -> Option<String> {
    let guests = event["attendees"].as_array().into_iter().flatten().filter(|a| a["self"] != true).count();
    if guests > 0 || event["attendeesOmitted"] == true {
        return Some("it has guests, and a change would reach them".into());
    }
    (event["organizer"]["self"] != true).then(|| "someone else organizes it, so it is not Tony's own".into())
}

/// An event as an agent reads it.
fn row(e: &Value) -> Value {
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        if !v.is_null() && v != "" && v != json!([]) {
            out.insert(k.into(), v);
        }
    };
    put("event_id", e["id"].clone());
    put("title", e["summary"].clone());
    let (start, end) = (When::of(&e["start"], false), When::of(&e["end"], true));
    put("day", json!(start.map(|s| s.date().format("%a").to_string())));
    put("start", json!(start.map(When::text)));
    put("end", json!(end.map(When::text)));
    put("all_day", json!(matches!(start, Some(When::Day(_)))));
    put("where", e["location"].clone());
    put("notes", e["description"].clone());
    put("repeats", if e["recurringEventId"].is_string() { json!(true) } else { e["recurrence"].clone() });
    let people: Vec<&Value> = e["attendees"].as_array().into_iter().flatten().collect();
    put("guests", people.iter().filter(|a| a["self"] != true).map(|a| a["displayName"].as_str().or(a["email"].as_str()).unwrap_or("someone")).collect());
    put("tonys_answer", people.iter().find(|a| a["self"] == true).map(|a| a["responseStatus"].clone()).unwrap_or_default());
    if e["organizer"]["self"] != true {
        put("organizer", e["organizer"]["displayName"].as_str().or(e["organizer"]["email"].as_str()).into());
    }
    put("status", Some(&e["status"]).filter(|s| **s != "confirmed").cloned().unwrap_or_default());
    put("link", e["htmlLink"].clone());
    Value::Object(out)
}

/// The title, place and notes the arguments set. An empty one clears it.
fn words(args: &Value) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    for (key, field) in [("title", "summary"), ("where", "location"), ("notes", "description")] {
        if let Some(text) = args[key].as_str() {
            out.insert(field.into(), json!(text));
        }
    }
    if out.get("summary").and_then(Value::as_str).is_some_and(|t| t.trim().is_empty()) {
        return Err(value("an event needs a `title`"));
    }
    Ok(out)
}

pub struct Calendar {
    google: Google,
    api: String,
}

impl Calendar {
    pub fn create(cfg: CalendarConfig) -> anyhow::Result<Self> {
        Self::with_urls(cfg, url_from_env("AWM_GCALENDAR_API", "https://www.googleapis.com/calendar/v3"), google::Urls::from_env())
    }

    fn with_urls(cfg: CalendarConfig, api: String, sign_in: google::Urls) -> anyhow::Result<Self> {
        Ok(Self { google: Google::new(&cfg.name, &ACCESS, cfg.google, sign_in)?, api })
    }

    fn url(&self, id: Option<&str>) -> String {
        let tail = id.map(|i| format!("/{}", urlencoding::encode(i))).unwrap_or_default();
        format!("{}/calendars/primary/events{tail}", self.api)
    }

    /// The events `query` finds, across pages, until `enough` of them. True when more are left.
    async fn list(&self, query: &[(&str, String)], enough: usize) -> Result<(Vec<Value>, bool)> {
        let (mut out, mut page) = (vec![], None::<String>);
        loop {
            let got: Value = self.google.send(|| self.google.http.get(self.url(None)).query(query).query(&page.as_ref().map(|p| [("pageToken", p)]))).await?.json().await?;
            out.extend(got["items"].as_array().into_iter().flatten().cloned());
            page = got["nextPageToken"].as_str().filter(|p| !p.is_empty()).map(str::to_string);
            if page.is_none() || out.len() >= enough {
                let more = page.is_some() || out.len() > enough;
                out.truncate(enough);
                return Ok((out, more));
            }
        }
    }

    async fn event(&self, id: &str) -> Result<Value> {
        Ok(self.google.send(|| self.google.http.get(self.url(Some(id)))).await?.json().await?)
    }

    pub async fn probe(&self) -> Result<()> {
        self.google.send(|| self.google.http.get(self.url(None)).query(&[("maxResults", "1"), ("fields", "etag")])).await.map(drop)
    }

    pub async fn reconnect(&self, answer: Option<&str>) -> Result<Value> {
        self.google.reconnect(answer, self.probe()).await
    }

    /// The events from `start` to `end`, the coming week when neither is given, each occurrence
    /// of a repeating one on its own row.
    pub async fn events(&self, args: &Value, limit: usize) -> Result<Value> {
        let given = |k: &str| args[k].as_str().filter(|t| !t.trim().is_empty()).map(|t| When::parse(k, t)).transpose();
        let from = given("start")?.unwrap_or(When::Day(Utc::now().with_timezone(&tony()).date_naive()));
        let to = given("end")?.unwrap_or(When::Day(from.date() + Duration::days(6)));
        let min = match from {
            When::Day(d) => midnight(d),
            When::At(t) => t,
        };
        let max = match to {
            When::Day(d) => midnight(d + Duration::days(1)),
            When::At(t) => t,
        };
        if max <= min {
            return Err(value(format!("`end` ({}) is before `start` ({})", to.text(), from.text())));
        }
        let mut query = vec![
            ("singleEvents", "true".to_string()),
            ("orderBy", "startTime".into()),
            ("timeMin", min.to_rfc3339()),
            ("timeMax", max.to_rfc3339()),
            ("maxResults", limit.min(PAGE).to_string()),
        ];
        if let Some(q) = args["query"].as_str().filter(|q| !q.is_empty()) {
            query.push(("q", q.into()));
        }
        let (events, more) = self.list(&query, limit).await?;
        let rows: Vec<Value> = events.iter().map(row).collect();
        Ok(json!({"from": from.text(), "to": to.text(), "count": rows.len(), "events": rows, "truncated": more}))
    }

    pub async fn add(&self, args: &Value) -> Result<Value> {
        let mut body = words(args)?;
        if !body.contains_key("summary") {
            return Err(value("an event needs a `title`"));
        }
        let (start, end) = span(args, None)?.ok_or_else(|| value("an event needs a `start`"))?;
        let repeat = args["repeat"].as_str().filter(|r| !r.trim().is_empty()).map(rule).transpose()?;
        for (key, when, last) in [("start", start, false), ("end", end, true)] {
            let mut side = when.to_google(last)?;
            side.as_object_mut().expect("a time is an object").retain(|_, v| !v.is_null());
            if repeat.is_some() && matches!(when, When::At(_)) {
                side["timeZone"] = json!(ZONE);
            }
            body.insert(key.into(), side);
        }
        if let Some(r) = repeat {
            body.insert("recurrence".into(), json!([r]));
        }
        let made: Value = self.google.send(|| self.google.http.post(self.url(None)).query(&[("sendUpdates", "none")]).json(&body)).await?.json().await?;
        Ok(json!({"added": row(&made)}))
    }

    /// Change event `id`. One occurrence of a repeating event changes alone, unless `series`.
    pub async fn change(&self, id: &str, args: &Value, series: bool) -> Result<Value> {
        let mut event = self.event(id).await?;
        if series {
            if let Some(whole) = event["recurringEventId"].as_str().map(str::to_string) {
                event = self.event(&whole).await?;
            }
        } else if event["recurrence"].is_array() {
            return Err(value("that is a whole repeating event: pass `series` to change all of it, or the `event_id` of one occurrence, as `get events` lists them"));
        }
        let mut reach = others(&event);
        if series && reach.is_none() {
            // An occurrence changed on its own is an event of its own under the same UID, and may
            // have guests the series lacks.
            let uid = event["iCalUID"].as_str().filter(|u| !u.is_empty()).ok_or_else(|| VerbError::runtime("Google gave no UID for that series, so its occurrences cannot be checked for guests"))?;
            let (all, _) = self.list(&[("iCalUID", uid.to_string()), ("maxResults", PAGE.to_string())], usize::MAX).await?;
            reach = all.iter().filter(|e| e["status"] != "cancelled").find_map(others).map(|why| format!("in one of its occurrences, {why}"));
        }
        if let Some(why) = reach {
            return Err(permission(format!("not changed: {why}. Tony changes this one himself in Google Calendar")));
        }

        let mut body = words(args)?;
        let now = When::of(&event["start"], false).zip(When::of(&event["end"], true));
        if let Some((start, end)) = span(args, now)? {
            let first = now.map(|n| n.0.date());
            if series && first != Some(start.date()) {
                let first = first.map(|d| d.to_string()).unwrap_or_default();
                return Err(value(format!("this series starts on {first}, and moving its first day would drop or shift the occurrences before the new one: keep that date in `start` and change the time, or change one occurrence")));
            }
            for (key, when, last) in [("start", start, false), ("end", end, true)] {
                let mut side = when.to_google(last)?;
                if series && matches!(when, When::At(_)) && !event[key]["timeZone"].is_string() {
                    side["timeZone"] = json!(ZONE);
                }
                body.insert(key.into(), side);
            }
        }
        if body.is_empty() {
            return Err(value("nothing to change: give `title`, `start`, `end`, `where` or `notes`"));
        }
        let (id, etag) = (event["id"].as_str().unwrap_or(id), event["etag"].as_str().unwrap_or("*"));
        let sent = self.google.send(|| self.google.http.patch(self.url(Some(id))).query(&[("sendUpdates", "none")]).header(IF_MATCH, etag).json(&body)).await;
        let changed: Value = match sent {
            Err(e) if e.message.contains("<HttpError 412 ") => return Err(VerbError::runtime("not changed: the event was edited while this change was being made. Read it again first")),
            sent => sent?.json().await?,
        };
        Ok(json!({"was": row(&event), "changed": row(&changed)}))
    }
}
