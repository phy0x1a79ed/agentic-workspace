//! The caller surfaces generated from `CALLER_VERBS`: CLI subcommands, a stdio MCP server and `POST /invoke`.

use crate::client::Client;
use crate::offer::{self, Site};
use outsource_proto::{raise, raise_msg, Caller, Msg, OfferArgs, Phase, PromiseStatus, PropertiesArgs, RunStats, CALLER_VERBS};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long `run` waits for its job: inside the 60 s a Codex session gives a tool call.
const RUN_WAIT: Duration = Duration::from_secs(45);

/// Builds the typed message for a caller verb, refusing provider verbs and unknown args. An
/// `offer` or `prep` is compiled from its transform shape and carries `caller`.
pub async fn verb_msg(verb: &str, args: Value, site: &Site, caller: Option<Caller>) -> Result<Msg, String> {
    if !CALLER_VERBS.iter().any(|v| v.name == verb) {
        return Err(format!("unknown verb {verb}"));
    }
    if verb == "offer" || verb == "prep" {
        let set = if verb == "offer" { offer::compile(args, site).await? } else { offer::compile_prep(args, site).await? };
        return Ok(Msg::Offer(OfferArgs { set, promise: None, inbound: vec![], caller }));
    }
    let msg = serde_json::from_value(json!({"selector": verb, "args": args})).map_err(|e| e.to_string())?;
    Ok(msg)
}

/// The reply as the surfaces show it: `return` unwrapped, anything else as an error object.
pub fn shown(reply: Msg) -> Result<Value, Value> {
    match reply {
        Msg::Return(v) => Ok(v),
        other => Err(serde_json::to_value(other).expect("msg serializes")),
    }
}

/// Runs a caller verb; an offer's materials are read at `site`.
pub async fn invoke(client: &Client, verb: &str, args: Value, site: &Site, caller: Option<Caller>) -> Result<Value, Value> {
    match verb {
        "run" => run(client, args, site, caller).await,
        _ => ask(client, verb, args, site, caller).await,
    }
}

fn raised(name: &str, message: impl Into<String>) -> Value {
    serde_json::to_value(raise_msg(name, message)).expect("msg serializes")
}

async fn ask(client: &Client, verb: &str, mut args: Value, site: &Site, caller: Option<Caller>) -> Result<Value, Value> {
    if let Some(image) = args.get("image").and_then(Value::as_str).filter(|i| verb == "offer" && !i.contains("://")) {
        args["image"] = address(client, image).await?.into();
    }
    let msg = verb_msg(verb, args, site, caller).await.map_err(|e| raised(raise::BAD_ARGS, e))?;
    shown(client.ask(msg).await.map_err(|e| raised("Unavailable", e))?)
}

/// The full address of an image given by its ready name or as `python:3.12-slim`.
async fn address(client: &Client, image: &str) -> Result<String, Value> {
    if image.contains([':', '/']) {
        return Ok(format!("docker://{image}"));
    }
    let vocab = shown(client.ask(Msg::Properties(PropertiesArgs {})).await.map_err(|e| raised("Unavailable", e))?)?;
    vocab["images"][image]["container"].as_str().map(String::from).ok_or_else(|| {
        let known: Vec<&str> = vocab["images"].as_object().into_iter().flatten().map(|(k, _)| k.as_str()).collect();
        raised(raise::BAD_ARGS, format!("no ready image {image:?}; known: [{}]; or give an address with its version, e.g. python:3.12-slim", known.join(", ")))
    })
}

/// Posts `command` as an offer and waits for its end, so the reply reads like an ssh call's.
async fn run(client: &Client, mut args: Value, site: &Site, caller: Option<Caller>) -> Result<Value, Value> {
    let began = Instant::now();
    let bad = |e: String| raised(raise::BAD_ARGS, e);
    let given = args.as_object_mut().ok_or_else(|| bad("run takes an object".into()))?;
    for (short, long, default) in [("command", "protocol", None), ("files", "requires", Some(json!([]))), ("out", "produces", Some(json!([])))] {
        let value = given.remove(short).or(default).ok_or_else(|| bad(format!("run needs a {short}")))?;
        if given.insert(long.into(), value).is_some() {
            return Err(bad(format!("run takes {short}, not {long}")));
        }
    }
    let posted = ask(client, "offer", args, site, caller).await?;
    let promise = posted["promise"].as_str().ok_or_else(|| raised("Unavailable", format!("no promise in {posted}")))?;
    let ended = client.ended(promise, RUN_WAIT.saturating_sub(began.elapsed())).await.map_err(|e| raised("Unavailable", format!("{promise}: {e}")))?;
    match ended {
        Some(PromiseStatus { phase: Phase::Settled { provider, stats, error, .. }, .. }) => {
            let RunStats { exit, log, exec_s, .. } = stats.unwrap_or_default();
            let mut out = json!({"promise": promise, "provider": provider, "exit": exit, "output": log.unwrap_or_default()});
            match error {
                Some(e) => out["error"] = e.into(),
                None if exec_s.is_none() => out["reused"] = true.into(),
                None => {}
            }
            Ok(out)
        }
        Some(PromiseStatus { phase: Phase::Failed { name, message }, .. }) => Err(raised(&name, message)),
        _ => Ok(json!({"promise": promise, "running": true, "next": "not done yet: poll `status` with this promise"})),
    }
}

/// The verbs MCP and HTTP expose: every caller verb but the CLI-only ones.
pub fn remote_verbs() -> impl Iterator<Item = &'static outsource_proto::VerbSpec> {
    CALLER_VERBS.iter().filter(|v| !v.cli_only)
}

pub fn clap_verbs(cmd: clap::Command) -> clap::Command {
    CALLER_VERBS.iter().fold(cmd, |cmd, v| {
        let schema: Value = serde_json::from_str(v.schema).expect("catalog schema is JSON");
        let props = schema["properties"].as_object().cloned().unwrap_or_default();
        let required: Vec<&str> = schema["required"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let sub = props.keys().fold(clap::Command::new(v.name).about(v.summary), |sub, key| {
            let key: &'static str = Box::leak(key.clone().into_boxed_str());
            sub.arg(
                clap::Arg::new(key)
                    .long(key)
                    .required(required.contains(&key))
                    .num_args(1..)
                    .help("JSON or a plain string; @path reads a file"),
            )
        });
        cmd.subcommand(sub)
    })
}

/// The args object of a CLI verb: each flag parsed as JSON when it parses, else as a string.
pub fn clap_args(verb: &str, m: &clap::ArgMatches) -> anyhow::Result<Value> {
    let spec = CALLER_VERBS.iter().find(|v| v.name == verb).expect("clap built from catalog");
    let schema: Value = serde_json::from_str(spec.schema)?;
    let mut args = serde_json::Map::new();
    for (key, prop) in schema["properties"].as_object().into_iter().flatten() {
        let Some(vals) = m.get_many::<String>(key) else { continue };
        let vals: Vec<Value> = vals.map(|s| cli_value(s)).collect::<anyhow::Result<_>>()?;
        let value = if prop["type"] == "array" && !(vals.len() == 1 && vals[0].is_array()) { Value::Array(vals) } else { vals.into_iter().next().unwrap_or(Value::Null) };
        args.insert(key.clone(), value);
    }
    Ok(Value::Object(args))
}

fn cli_value(s: &str) -> anyhow::Result<Value> {
    let text = match s.strip_prefix('@') {
        Some(path) => std::fs::read_to_string(path)?,
        None => s.to_string(),
    };
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// Serves MCP over stdio: one JSON-RPC message per line.
pub async fn mcp_stdio(client: Arc<Client>) -> anyhow::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(resp) = mcp_handle(&client, &req).await {
            out.write_all(format!("{resp}\n").as_bytes()).await?;
            out.flush().await?;
        }
    }
    Ok(())
}

pub async fn mcp_handle(client: &Client, req: &Value) -> Option<Value> {
    let id = req.get("id")?.clone();
    let result = match req["method"].as_str().unwrap_or("") {
        "initialize" => json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "outsource", "version": env!("CARGO_PKG_VERSION")},
        }),
        "tools/list" => json!({"tools": mcp_tools()}),
        "tools/call" => {
            let name = req["params"]["name"].as_str().unwrap_or("");
            let args = req["params"].get("arguments").cloned().unwrap_or(json!({}));
            let out = if remote_verbs().any(|v| v.name == name) {
                invoke(client, name, args, &Site::here(), None).await
            } else {
                Err(json!({"selector": "doesNotUnderstand", "args": {"selector": name}}))
            };
            let (text, is_error) = match out {
                Ok(v) => (v.to_string(), false),
                Err(e) => (e.to_string(), true),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": is_error})
        }
        "ping" => json!({}),
        m => return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("no method {m}")}})),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

pub fn mcp_tools() -> Vec<Value> {
    remote_verbs()
        .map(|v| json!({"name": v.name, "description": v.summary, "inputSchema": serde_json::from_str::<Value>(v.schema).unwrap()}))
        .collect()
}

/// `POST /invoke` with `{verb, args}`.
pub fn http_router(client: Arc<Client>) -> axum::Router {
    use axum::{http::StatusCode, routing::post, Json};
    axum::Router::new().route(
        "/invoke",
        post(move |Json(body): Json<Value>| {
            let client = client.clone();
            async move {
                let verb = body["verb"].as_str().unwrap_or("").to_string();
                if !remote_verbs().any(|v| v.name == verb) {
                    return (StatusCode::NOT_FOUND, Json(json!({"selector": "doesNotUnderstand", "args": {"selector": verb}})));
                }
                match invoke(&client, &verb, body.get("args").cloned().unwrap_or(json!({})), &Site::afar(), None).await {
                    Ok(v) => (StatusCode::OK, Json(v)),
                    Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, Json(e)),
                }
            }
        }),
    )
}
