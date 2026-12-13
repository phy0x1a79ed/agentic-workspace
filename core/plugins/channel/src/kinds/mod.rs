//! The channel kinds this plugin serves itself. channel-browsers adds its own beside these,
//! each as its own module registered in `main.rs`.

pub mod bot;
pub mod bucket;
pub mod machine;
pub mod peer;
pub mod room;
pub mod seat;
pub mod site;

use std::time::Duration;

use awm_plugin_sdk::hub::{CallOpts, HubError};
use awm_plugin_sdk::{Call, VerbError};
use serde_json::Value;

use crate::channel::{self, Holder};

/// The plugin services that may hold rooms themselves: genai for the Muse link, and the seats
/// plugin's room seats while it is the rollback build.
const SERVICE_HOLDERS: [&str; 2] = ["genai", "seats"];

/// A plugin service on this node, with no session behind the call, that may hold a room.
/// Its `key` names one of several rooms it holds: holder `service:<plugin>/<key>`.
pub fn service_holder(call: &Call) -> Result<Option<Holder>, VerbError> {
    let c = &call.caller;
    let Some(plugin) = call.caller_plugin() else { return Ok(None) };
    let own = c.lane == awm_plugin_sdk::Lane::Service && c.node == call.ctx.env().node && c.session.is_none();
    if !own || !SERVICE_HOLDERS.contains(&plugin) {
        return Ok(None);
    }
    let name = match call.str_arg("key").filter(|k| !k.is_empty()) {
        None => plugin.to_string(),
        Some(k) if k.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_./".contains(ch)) => format!("{plugin}/{k}"),
        Some(k) => return Err(channel::refuse(format!("`key` takes letters, digits and - _ . /, not '{k}'"))),
    };
    Ok(Some(Holder { node: c.node.clone(), session: format!("{}{name}", channel::SERVICE_PREFIX), name, level: "trusted".into(), isolated: false }))
}

/// The calling session as the holder of a room or a machine.
pub fn holder(call: &Call) -> Result<Holder, VerbError> {
    if let Some(h) = service_holder(call)? {
        return Ok(h);
    }
    let h = awm_plugin_sdk::holders::caller(call, "a channel")?;
    Ok(Holder {
        node: h.node,
        session: h.session,
        name: h.name,
        level: call.caller_trust().filter(|t| !t.is_empty()).unwrap_or("untrusted").to_string(),
        isolated: call.caller_session().is_some_and(|s| awm_plugin_sdk::ids::SessionId::parse(s).is_ok()),
    })
}

/// A backend's refusal, as a channel call reports it, its class kept.
pub fn backend_error(e: HubError) -> VerbError {
    match e {
        HubError::Verb { error, error_class, .. } => VerbError::new(error_class.as_deref().unwrap_or("ValueError"), error),
        HubError::NotInstalled { detail, .. } | HubError::NotUp { detail, .. } | HubError::Http { detail, .. } => VerbError::runtime(detail),
        HubError::Transport { reason, .. } => VerbError::runtime(format!("the backend could not be reached: {reason}")),
    }
}

/// One backend verb, with the served call's token handed on, so the backend acts for the caller.
pub async fn backend(call: &Call, tool: &str, verb: &str, args: Value, node: Option<&str>, secs: u64) -> Result<Value, VerbError> {
    let opts = CallOpts { node: node.map(str::to_string), timeout: Duration::from_secs(secs) };
    call.hub().call_with(tool, verb, args, &opts).await.map_err(backend_error)
}

/// The arguments of `call` that `keys` names, as one object.
pub fn pick(call: &Call, keys: &[&str]) -> serde_json::Map<String, Value> {
    keys.iter().filter_map(|k| call.args.get(*k).filter(|v| !v.is_null()).map(|v| (k.to_string(), v.clone()))).collect()
}
