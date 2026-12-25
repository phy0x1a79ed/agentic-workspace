//! The tool `basic`: what an agent calls to put something in front of Tony in Houston (docs/harness-chat/API.md § The tool `basic`).
//! An entry belongs to the calling session, so every verb refuses a call that names none.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::ids::SessionId;
use awm_plugin_sdk::{Call, Service, VerbError};
use serde_json::{json, Value};

use crate::conv::{Failure, Target};
use crate::exhibits;
use crate::events::{Events, Kind, New, Patch};
use crate::handover::{self, How};
use crate::http::App;
use crate::parts;
use crate::util;

pub const TOOL: &str = "basic";

pub fn p(name: &str, ty: &str, required: bool, desc: &str) -> Value {
    json!({"name": name, "type": ty, "required": required, "description": desc})
}

pub fn refusal(why: impl Into<String>) -> Value {
    json!({"ok": false, "error": why.into()})
}

/// The calling session's node, id and name.
pub fn caller(call: &Call) -> Result<(String, String, String), Value> {
    let session = call.caller_session().ok_or_else(|| refusal("this verb is for a running session: no calling session"))?;
    Ok((call.caller_node().to_string(), session.to_string(), call.caller.name.clone().unwrap_or_default()))
}

/// The node and id of the calling session, when Tony trusts it.
pub fn trusted(call: &Call, otherwise: &str) -> Result<(String, String), String> {
    let (node, session, _) = caller(call).map_err(|e| util::refusal(&e, "refused"))?;
    call.trusted().then_some((node, session)).ok_or_else(|| otherwise.to_string())
}

/// Add the verbs of `tool`, each with its name, description and parameters, that `run` answers.
pub fn for_sessions<F>(service: Service, app: Arc<App>, tool: &str, timeout: Duration, verbs: impl IntoIterator<Item = (&'static str, impl AsRef<str>, Value)>, run: fn(&'static str, Arc<App>, Call) -> F) -> Service
where
    F: Future<Output = Result<Value, String>> + Send + 'static,
{
    verbs.into_iter().fold(service, |service, (name, about, params)| {
        let app = app.clone();
        service
            .verb(tool, name, about.as_ref(), params, move |call: Call| {
                let app = app.clone();
                // Its own task drops the caller's identity: Houston has checked it, and asks the mesh as itself.
                async move { tokio::spawn(run(name, app, call)).await.map(|done| done.unwrap_or_else(refusal)).map_err(|e| VerbError::runtime(e.to_string())) }
            })
            .timeout(timeout)
    })
}

pub fn text(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

fn options(args: &Value) -> Result<Option<Vec<String>>, Value> {
    match args.get("options") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a.iter().map(|o| o.as_str().map(str::to_string)).collect::<Option<Vec<_>>>().map(Some).ok_or_else(|| refusal("options are strings")),
        Some(_) => Err(refusal("options is a list of strings")),
    }
}

fn absolute(path: &str) -> Result<(), Value> {
    (path.starts_with('/') && !path.contains('\0')).then_some(()).ok_or_else(|| refusal("path is absolute"))
}

fn shown(call: &Call, events: &Events) -> Result<Value, Value> {
    let review = call.declared_args().get("review").and_then(Value::as_bool).unwrap_or(false);
    filed(if review { Kind::Review } else { Kind::Report }, call, events)
}

fn filed(kind: Kind, call: &Call, events: &Events) -> Result<Value, Value> {
    let (node, session, name) = caller(call)?;
    let args = call.declared_args();
    let path = text(&args, "path");
    if let Some(p) = &path {
        absolute(p)?;
    }
    let new = New { kind, node, session, name, title: text(&args, "title").unwrap_or_default(), text: text(&args, "text").unwrap_or_default(), options: options(&args)?.unwrap_or_default(), path };
    events.add(new).map(|e| json!({"ok": true, "id": e.id})).map_err(refusal)
}

fn edited(call: &Call, events: &Events) -> Result<Value, Value> {
    let (node, session, _) = caller(call)?;
    let args = call.declared_args();
    let id = text(&args, "id").ok_or_else(|| refusal("id is required"))?;
    let patch = Patch { title: text(&args, "title"), text: text(&args, "text"), options: options(&args)?, path: text(&args, "path") };
    if let Some(p) = patch.path.as_deref().filter(|p| !p.is_empty()) {
        absolute(p)?;
    }
    events.edit(&node, &session, &id, patch).map(|e| json!({"ok": true, "id": e.id})).map_err(refusal)
}

fn withdrawn(call: &Call, events: &Events) -> Result<Value, Value> {
    let (node, session, _) = caller(call)?;
    let id = text(&call.declared_args(), "id").ok_or_else(|| refusal("id is required"))?;
    events.withdraw(&node, &session, &id).map(|e| json!({"ok": true, "id": e.id})).map_err(refusal)
}

fn listed(call: &Call, events: &Events) -> Result<Value, Value> {
    let (node, session, _) = caller(call)?;
    Ok(json!({"ok": true, "entries": events.mine(&node, &session)}))
}

fn shown_file(call: &Call) -> Result<Value, Value> {
    caller(call)?;
    let args = call.declared_args();
    let path = text(&args, "path").ok_or_else(|| refusal("path is required"))?;
    absolute(&path)?;
    Ok(json!({"ok": true, "path": path}))
}

fn why(failure: Failure) -> Value {
    refusal(match failure {
        Failure::Refused(why) | Failure::Mesh(why) => why,
        Failure::Gone => "no machine holds that session any more".into(),
        other => format!("its chat could not be read: {other:?}"),
    })
}

/// The handover of an earlier session, recorded as a parent of the calling one.
async fn continued(call: Call, app: Arc<App>) -> Result<Value, Value> {
    let (node, session, _) = caller(&call)?;
    if !call.trusted() {
        return Err(refusal("only a trusted session reads another session's work"));
    }
    let args = call.declared_args();
    let id = text(&args, "session_id").and_then(|id| SessionId::checked(&id)).ok_or_else(|| refusal("session_id is the id of a session, such as cc and 32 hex digits"))?;
    if id == session {
        return Err(refusal("that is this session"));
    }
    let on = |node: &str, id: &str| Target::new(&app.sessions.known_nodes(), node, id).map_err(|_| refusal(format!("no such session on {node}")));
    let child = on(&node, &session)?;
    let parent = match text(&args, "node") {
        Some(node) => on(&node, &id)?,
        None => handover::locate(&app, &id).await.ok_or_else(|| why(Failure::Gone))?,
    };
    let given = handover::of(&app, &parent, &node).await.map_err(why)?;
    let recorded = handover::record(&app, How::Continued, &child, &parent, &given.text).await;
    if let Err(e) = &recorded {
        tracing::warn!("houston: the parent of {session} is not recorded: {e:?}");
    }
    Ok(json!({"ok": true, "node": parent.node, "session_id": parent.id, "title": given.title, "text": given.text, "recorded": recorded.is_ok()}))
}

type Verb = fn(&Call, &Events) -> Result<Value, Value>;

pub fn register(service: Service, app: Arc<App>) -> Service {
    let id = || p("id", "string", true, "The entry's id, as ask or show gave it.");
    let title = |required| p("title", "string", required, "One line Tony reads in his list.");
    let body = p("text", "string", false, "Markdown: the question's detail, or what the result is. Link to an exhibit with [its words](x:group/title).");
    let options = p("options", "array", false, "Answers Tony picks with one tap. He can also type his own.");
    let path = |desc: &str| p("path", "string", false, desc);
    let verbs: Vec<(&str, &str, Value, Verb)> = vec![
        ("ask", "Ask Tony a question and keep working. Use this and not your harness's question tool. Houston shows the question in this chat and in Tony's list by itself, \
so do not repeat it in your reply. You need not end your turn: his answer arrives in this session as a message that starts with Answer to \"<title>\", \
and wakes you when you are idle. When the chat has already answered the question, close it with withdraw. Returns the entry's id.",
         json!([title(true), body.clone(), options.clone()]), |c, e| filed(Kind::Question, c, e)),
        ("show", "Put a result in Tony's Houston list for him to read. You go on working. It is a report: he may reply, which you get as a message, \
and you hear nothing when he marks it done. Set review when you need his approval: you then get his approval or his feedback as a message, \
and the entry stays open until he approves, so edit it after each round. Returns the entry's id.",
         json!([title(true), body.clone(), path("An absolute path of a file to show with it."), p("review", "boolean", false, "True when Tony must approve it.")]), shown),
        ("file", "Show a file in the Houston chat as it is on disk, a link and no copy. Use this and not your harness's own way to show a file. Keeps no entry.",
         json!([p("path", "string", true, "Absolute path of the file."), p("caption", "string", false, "")]), |c, _| shown_file(c)),
        ("edit", "Change one of your own open entries, by id.", json!([id(), title(false), body, options, path("A new absolute path.")]), edited),
        ("withdraw", "Close one of your own open entries that no longer needs Tony, by id. Withdraw a question as soon as the chat has answered it.", json!([id()]), withdrawn),
        ("mine", "List your own open entries.", json!([]), |c, e| listed(c, e)),
    ];
    let handing = app.clone();
    let service = service.verb(TOOL, "continue", "Take up the work of an earlier session. Call it when Tony asks you to carry on what another session did, and before you start on it. \
Returns that session's last journal, its open tasks and the end of its chat as text, and records it as the session yours came from. It does not wake or change the other session.",
        json!([p("session_id", "string", true, "The earlier session's id."), p("node", "string", false, "Its machine. Without it, Houston looks for the session.")]), move |call: Call| {
            let app = handing.clone();
            // Its own task drops the caller's identity: Houston has checked it, and reads and records as itself.
            async move { tokio::spawn(continued(call, app)).await.map(|r| r.unwrap_or_else(|refused| refused)).map_err(|e| VerbError::new("RuntimeError", e.to_string())) }
        })
        .timeout(std::time::Duration::from_secs(90));
    verbs.into_iter().fold(service, |service, (name, description, params, run)| {
        let app = app.clone();
        let events = app.events.clone();
        service.verb(TOOL, name, description, params, move |mut call: Call| {
            let (events, app) = (events.clone(), app.clone());
            async move {
                if let Some(text) = text(&call.args, "text").filter(|t| parts::has_links(t)) {
                    let (node, session, _) = match caller(&call) {
                        Ok(who) => who,
                        Err(refused) => return Ok(refused),
                    };
                    let pinned = tokio::spawn(async move { exhibits::pinned(&app, &node, &session, &text).await }).await;
                    match pinned.unwrap_or_else(|e| Err(e.to_string())) {
                        Ok(text) => call.args["text"] = json!(text),
                        Err(why) => return Ok(refusal(why)),
                    }
                }
                Ok::<Value, VerbError>(run(&call, &events).unwrap_or_else(|refused| refused))
            }
        })
    })
}
