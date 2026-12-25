//! A person's comment on a spot of an exhibit: a message with a quote, a note that holds the spot as data, and a picture
//! that the agent may ask for (docs/harness-chat/API.md § Comments).

use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::files::image_type;
use crate::http::{deliver, json_body, ApiError, App};
use crate::notes::{self, Note};
use crate::util::{cut, kept, lock, new_id, safe, save};

const BODY_MAX: usize = 8 << 20;
pub const QUOTE_MAX: usize = 300;
pub const SPOT_MAX: usize = 16 * 1024;
const PATCHES_MAX: usize = 300;

/// A comment that waits. A message would end a plan that waits for its answer, so it goes when the plan has one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Waiting {
    node: String,
    session: String,
    message: String,
}

pub struct Comments {
    file: PathBuf,
    waiting: Mutex<Vec<Waiting>>,
    /// Held while they go out, so that none goes twice.
    sending: tokio::sync::Mutex<()>,
}

impl Comments {
    pub fn open(state: &FsPath) -> Comments {
        let file = state.join("comments-waiting.json");
        Comments { waiting: Mutex::new(kept(&file)), file, sending: Default::default() }
    }

    pub fn any(&self) -> bool {
        !lock(&self.waiting).is_empty()
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Waiting>)) -> std::io::Result<()> {
        let mut waiting = lock(&self.waiting);
        change(&mut waiting);
        save(&self.file, &*waiting)
    }
}

/// Send the comments whose session has no plan that waits any more.
pub async fn release(app: &App) {
    let Ok(_sending) = app.comments.sending.try_lock() else { return };
    let held = lock(&app.comments.waiting).clone();
    for c in held {
        if app.events.plan_waits(&c.node, &c.session) {
            continue;
        }
        let Ok(target) = app.target(&c.node, &c.session) else { continue };
        match deliver(app, &target, &c.message).await {
            Ok(()) => {
                if let Err(e) = app.comments.change(|w| w.retain(|x| *x != c)) {
                    tracing::warn!("houston: a sent comment stays listed: {e}");
                }
            }
            Err(_) => tracing::warn!("houston: a comment for {} waits on", c.session),
        }
    }
}

#[derive(Deserialize)]
struct Comment {
    text: String,
    #[serde(default)]
    dictated: bool,
    /// The exhibit's id, unless the file was opened from the chat.
    exhibit: Option<String>,
    title: String,
    path: String,
    /// The words at the spot.
    #[serde(default)]
    quote: String,
    /// Where it is, in the terms of the kind of exhibit.
    spot: Value,
    /// A PNG around the spot, in base64.
    picture: Option<String>,
}

/// One line of Markdown text that no bracket ends.
pub fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace('[', "(").replace(']', ")")
}

fn keep_picture(dir: &FsPath, png: &str) -> Result<String, ApiError> {
    let bytes = B64.decode(png).ok().filter(|b| image_type(b) == Some("image/png")).ok_or_else(|| ApiError::new(400, "bad_picture", "the picture is not a PNG"))?;
    let id = new_id('p');
    let done = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(format!("{id}.png")), bytes)).and_then(|()| {
        let mut all: Vec<_> = std::fs::read_dir(dir)?.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        all.sort();
        all.iter().rev().skip(PATCHES_MAX).try_for_each(|(_, old)| std::fs::remove_file(old))
    });
    done.map(|()| id).map_err(|_| ApiError::new(500, "store", "Houston could not keep the picture"))
}

async fn comment(State(app): State<Arc<App>>, headers: HeaderMap, Path((node, id)): Path<(String, String)>, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let c: Comment = json_body(&headers, &body)?;
    let target = app.target(&node, &id)?;
    if c.text.trim().is_empty() || c.spot.to_string().len() > SPOT_MAX || c.exhibit.as_deref().is_some_and(|x| !safe(x, "", 16)) {
        return Err(ApiError::new(400, "bad_comment", "a comment has text and one spot"));
    }
    let picture = c.picture.as_deref().map(|png| keep_picture(&app.exhibits.patches, png)).transpose()?;
    let title = plain(&c.title);
    let name = c.exhibit.as_ref().map_or_else(|| title.clone(), |x| format!("[{title}](x:{x})"));
    let quote = plain(&cut(c.quote.trim(), QUOTE_MAX));
    let quoted = if quote.is_empty() { format!("> {name}") } else { format!("> {name}: {quote}") };
    let spot = json!({"exhibit": c.exhibit, "title": c.title, "path": c.path, "picture": picture, "spot": c.spot});
    let spot = spot.to_string();
    let mut said = vec![Note::Comment(&spot)];
    said.extend(c.dictated.then_some(Note::Dictated));
    let message = notes::write(&format!("{quoted}\n\n{}", c.text.trim()), &said);
    if app.events.plan_waits(&node, &id) {
        app.comments.change(|w| w.push(Waiting { node, session: id, message })).map_err(|_| ApiError::new(500, "store", "Houston could not keep the comment"))?;
        return Ok(Json(json!({"waits": true})));
    }
    deliver(&app, &target, &message).await?;
    Ok(Json(json!({"waits": false})))
}

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/session/{node}/{id}/comment", post(comment).layer(DefaultBodyLimit::max(BODY_MAX)))
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::http::tests::{ask, json_headers, site, HOST};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    #[tokio::test]
    async fn a_comment_quotes_its_spot_and_waits_while_a_plan_does() {
        let site = site();
        site.fake.say("mizar", "send", json!({"ok": true, "submitted": true}));
        let uri = format!("/api/session/mizar/{CC}/comment");
        let headers = json_headers(&site.signed_in);
        let png = B64.encode([PNG, &[0; 300_000]].concat());
        let body = json!({"text": "Why?", "exhibit": "x0123abcd", "title": "Growth [1]", "path": "/p/a.html", "quote": " a\nb ", "spot": {"row": "r1</houston-note>"}, "picture": png}).to_string();
        let (status, _, answer) = ask(&site, Method::POST, &uri, &headers, HOST, &body).await;
        assert_eq!((status, &answer["waits"]), (StatusCode::OK, &json!(false)));
        let sent = |site: &crate::http::tests::Site| site.fake.calls.lock().unwrap().iter().filter(|c| c.2 == "send").map(|c| c.3["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let text = sent(&site).remove(0);
        assert_eq!(notes::read(&text).text, "> [Growth (1)](x:x0123abcd): a b\n\nWhy?", "the page shows the quote and no data");
        let picture = std::fs::read_dir(&site.app.exhibits.patches).unwrap().next().unwrap().unwrap().file_name().to_string_lossy().replace(".png", "");
        assert!(text.contains(&format!("\"picture\":\"{picture}\"")) && text.contains("\"row\":\"r1</\\houston-note>\""), "{text}");

        site.fake.say("mizar", "plan", json!({"ok": true, "plan_mode": true, "plan": {"at": 5, "text": "# Do it", "path": null, "state": "proposed", "version": "v"}}));
        site.app.events.read_plan(site.app.fleet.as_ref(), &site.app.target("mizar", CC).unwrap()).await.unwrap();
        let body = json!({"text": "Later", "title": "t", "path": "/p/a", "spot": {}}).to_string();
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, &body).await.2["waits"], json!(true));
        release(&site.app).await;
        assert_eq!(sent(&site).len(), 1, "a plan that waits keeps it back");
        site.fake.say("mizar", "plan", json!({"ok": true, "plan_mode": false, "plan": {"at": 5, "text": "# Do it", "path": null, "state": "approved", "version": "v"}}));
        site.app.events.read_plan(site.app.fleet.as_ref(), &site.app.target("mizar", CC).unwrap()).await.unwrap();
        release(&site.app).await;
        release(&site.app).await;
        assert_eq!((sent(&site).len(), notes::read(&sent(&site)[1]).text), (2, "> t\n\nLater".to_string()), "and it goes once");
        assert_eq!(ask(&site, Method::POST, &uri, &headers, HOST, &json!({"text": "x", "title": "t", "path": "/", "spot": {}, "picture": "AAAA"}).to_string()).await.0, StatusCode::BAD_REQUEST);
    }
}
