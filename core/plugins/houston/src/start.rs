//! `POST /api/start`: a new session with Tony's first message, which can carry the handover of the session it goes on from.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::handover::{self, How};
use crate::http::{json_body, ApiError, App};
use crate::notes::{self, Note};
use crate::sessions::platform_of;

const TIMEOUT: Duration = Duration::from_secs(120);

/// Not empty, within `max` bytes, and only letters, digits and the bytes of `extra`.
pub fn safe(text: &str, extra: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|b| b.is_ascii_alphanumeric() || extra.as_bytes().contains(&b))
}

/// Whether these can be a choice that `models` offers. The harness judges the rest. An empty effort is for a model that takes none.
pub fn offered(platform: &str, model: &str, effort: &str) -> bool {
    ["cc", "cx", "ds"].contains(&platform) && safe(model, "._:/-", 64) && (effort.is_empty() || safe(effort, "._:/-", 64))
}

pub fn bad_model() -> ApiError {
    ApiError::new(400, "bad_start", "platform, model or effort is not one `models` offers")
}

#[derive(Deserialize)]
struct Parent {
    node: String,
    id: String,
}

#[derive(Deserialize)]
struct Start {
    node: String,
    platform: String,
    model: String,
    #[serde(default)]
    effort: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    dictated: bool,
    parent: Option<Parent>,
    project: Option<String>,
    scope: Option<String>,
}

pub async fn start(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<Json<Value>, ApiError> {
    app.own_page(&headers)?;
    let s: Start = json_body(&headers, &body)?;
    app.known_node(&s.node)?;
    if !offered(&s.platform, &s.model, &s.effort) {
        return Err(bad_model());
    }
    let given = |part: &Option<String>| part.clone().filter(|p| !p.is_empty());
    let (project, scope) = (given(&s.project), given(&s.scope));
    if project.as_deref().is_some_and(|p| !safe(p, "._-", 100)) || scope.as_deref().is_some_and(|p| !safe(p, "._-/", 200)) || (scope.is_some() && project.is_none()) {
        return Err(ApiError::new(400, "bad_start", "that is not a project and a scope"));
    }
    let said = !s.text.trim().is_empty();
    if s.parent.is_some() && !said {
        return Err(ApiError::new(400, "empty", "a session that goes on from another needs a first message"));
    }
    let parent = match &s.parent {
        Some(p) => {
            let from = app.target(&p.node, &p.id)?;
            let given = handover::of(&app, &from, &s.node).await?;
            Some((from, given.text))
        }
        None => None,
    };
    let name = format!("agent {:06x}", rand::random::<u32>() & 0xff_ffff);
    // Only Claude Code has Remote Control, and a harness refuses a start with an option it does not know. Without a scope
    // the session starts in the lobby, and a project is only a suggestion there.
    let mut args = json!({"platform": s.platform, "model": s.model, "effort": s.effort, "name": name, "remote_control": s.platform == "cc", "suggest": scope.is_none(), "pin": true,
                          "brief": false, "started_by": "Tony from Houston"});
    for (key, part) in [("project", &project), ("scope", &scope)] {
        if let Some(part) = part {
            args[key] = json!(part);
        }
    }
    if said {
        let mut notes = vec![];
        if s.dictated {
            notes.push(Note::Dictated);
        }
        if let Some((from, text)) = &parent {
            notes.push(Note::Seed { node: &from.node, id: &from.id, text });
        }
        args["prompt"] = json!(notes::write(&s.text, &notes));
    }
    let done = app.fleet.call("reflection", "start_other", args, &s.node, TIMEOUT).await.map_err(|e| ApiError::new(502, "node", &e.to_string()))?;
    let text = |key: &str| done.get(key).and_then(Value::as_str);
    let id = text("session_id").filter(|id| done.get("ok") != Some(&Value::Bool(false)) && platform_of(id).is_some());
    let id = id.ok_or_else(|| ApiError::new(422, "refused", text("reason").or(text("error")).unwrap_or("the node did not start a session")))?;
    if let Some((from, text)) = &parent {
        if let Err(e) = handover::record(&app, How::Seeded, &app.target(&s.node, id)?, from, text).await {
            tracing::warn!("houston: the parent of {id} is not recorded: {e:?}");
        }
    }
    Ok(Json(json!({"node": s.node, "session_id": id, "name": text("name").unwrap_or(&name)})))
}

#[cfg(test)]
mod tests {
    use axum::http::{Method, StatusCode};

    use super::*;
    use crate::http::tests::{ask, json_headers, site, HOST};

    const CC: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    #[tokio::test]
    async fn a_start_carries_the_persons_words_and_each_harness_only_what_it_takes() {
        let site = site();
        for (platform, id, body, want) in [
            ("cc", CC, json!({"model": "opus", "effort": "max", "text": "hello"}), json!({"prompt": "hello", "remote_control": true, "suggest": true, "effort": "max"})),
            ("cx", "cx0a3b7e7bd495448ea3bea297269e91a8", json!({"model": "gpt-6-sol", "effort": "low", "text": "hi", "dictated": true, "project": "lab", "scope": "a/b"}),
             json!({"prompt": notes::write("hi", &[Note::Dictated]), "remote_control": false, "suggest": false, "project": "lab", "scope": "a/b"})),
            ("ds", "ds0a3b7e7bd495448ea3bea297269e91a8", json!({"model": "qwen4", "project": "lab"}), json!({"prompt": null, "effort": "", "suggest": true, "project": "lab"})),
        ] {
            site.fake.say("mizar", "start_other", json!({"ok": true, "session_id": id}));
            let mut body = body;
            (body["node"], body["platform"]) = (json!("mizar"), json!(platform));
            let (status, _, answer) = ask(&site, Method::POST, "/api/start", &json_headers(&site.signed_in), HOST, &body.to_string()).await;
            assert_eq!(status, StatusCode::OK, "{platform}: {answer}");
            let sent = site.fake.calls.lock().unwrap().last().unwrap().3.clone();
            for (key, value) in want.as_object().unwrap() {
                assert_eq!(&sent[key], value, "{platform} {key}");
            }
        }
        let old = "cc11111111111111111111111111111111";
        site.fake.say("mizar", "private", json!({"ok": true, "private": false}));
        site.fake.say("mizar", "read", json!({"ok": true, "items": [{"id": "1", "at": 5, "kind": "user", "from": "person", "text": "the old work"}], "start": null, "end": "e"}));
        site.fake.say("mizar", "session_parent", json!({"ok": true}));
        site.fake.say("mizar", "start_other", json!({"ok": true, "session_id": CC}));
        let body = json!({"node": "mizar", "platform": "cc", "model": "opus", "effort": "low", "text": "go on", "parent": {"node": "mizar", "id": old}});
        assert_eq!(ask(&site, Method::POST, "/api/start", &json_headers(&site.signed_in), HOST, &body.to_string()).await.0, StatusCode::OK);
        let calls = site.fake.calls.lock().unwrap().clone();
        let args = |verb: &str| calls.iter().rfind(|c| c.2 == verb).unwrap().3.clone();
        let (prompt, link) = (args("start_other")["prompt"].as_str().unwrap().to_string(), args("session_parent"));
        assert!(prompt.contains("the old work"));
        assert_eq!(notes::read(&prompt), notes::Said { text: "go on".into(), dictated: false, seeded: Some(("mizar".into(), old.into())) });
        assert_eq!((&link["session_id"], &link["parent"], &link["how"]), (&json!(CC), &json!(old), &json!("seeded")));
        for bad in [json!({"scope": "x"}), json!({"project": "../x"}), json!({"parent": {"node": "mizar", "id": CC}})] {
            let mut body = json!({"node": "mizar", "platform": "cc", "model": "opus", "effort": "low"});
            body.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
            assert_eq!(ask(&site, Method::POST, "/api/start", &json_headers(&site.signed_in), HOST, &body.to_string()).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
    }
}
