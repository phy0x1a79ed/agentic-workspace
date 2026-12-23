//! The caller of one call as the mesh proved it ([`Frame`]), the one helper every self-acting
//! verb resolves it through ([`App::resolve_caller`]), and the one place that builds the text a
//! provider is handed to type ([`App::provider_text`]).

use serde_json::{json, Value};

use crate::app::{text, App};
use crate::gateway::Gateway;
use crate::providers::{HarnessError, Provider};

/// Who made one call, from the call's identity and its connection alone: no field comes from
/// the caller's own arguments.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// The calling session's R9 id.
    pub session_id: Option<String>,
    /// The calling session's name on its own node.
    pub name: Option<String>,
    /// The node the calling session runs on, when it is not this one.
    pub node: Option<String>,
    /// The calling plugin, None for an agent's call through the gateway.
    pub plugin: Option<String>,
    /// The node the calling plugin speaks from.
    pub plugin_node: Option<String>,
    /// The call came over an edge from another node.
    pub remote: bool,
    /// The level the mesh stamped on the call: what a session of another node runs at.
    pub trust: Option<String>,
    /// The private projects the caller may not be shown.
    pub sight: awm_sight::Sight,
    /// The caller as its harness described it, so one call asks the providers once.
    pub(crate) actor: tokio::sync::OnceCell<Option<Value>>,
}

impl Frame {
    pub fn from_call(call: &awm_plugin_sdk::Call) -> Self {
        let node = call.caller_node();
        Self {
            session_id: call.caller_session().and_then(awm_plugin_sdk::ids::SessionId::checked),
            name: call.caller.name.clone().filter(|n| !n.is_empty()),
            node: (node != call.ctx.env().node).then(|| node.to_string()),
            plugin: call.caller_plugin().map(str::to_string),
            plugin_node: call.caller_plugin().map(|_| call.caller.node.clone()),
            remote: call.remote(),
            trust: call.caller_trust().map(str::to_string),
            sight: awm_sight::Sight::of(call),
            ..Self::default()
        }
    }

    /// A line that a plugin's service, reflection itself included, has typed.
    pub fn service(plugin: &str) -> Self {
        Self { plugin: Some(plugin.into()), ..Self::default() }
    }

    /// A verified order: alcor's operations speaking, not a local caller.
    pub fn order() -> Self {
        Self { plugin: Some("operations".into()), plugin_node: Some("alcor".into()), ..Self::default() }
    }

    /// Whether this is Tony through Houston: the plugin's own key says so, and no session stands behind the call.
    pub fn is_person(&self) -> bool {
        self.plugin.as_deref() == Some("houston") && self.session_id.is_none()
    }

    /// How a provider names the caller's own session.
    pub fn me(&self) -> Value {
        json!({"session_id": self.session_id})
    }

    /// The calling session's id as the log lines print it.
    pub fn shown(&self) -> &str {
        self.session_id.as_deref().unwrap_or("None")
    }
}

/// A session's prefix. A session with no name goes by its session id. `level` is shown only
/// when it differs from the receiver's.
fn sender_prefix(name: Option<&str>, session_id: Option<&str>, node: &str, level: Option<&str>) -> String {
    let who = match (name, session_id) {
        (Some(n), Some(id)) => format!("{n}@{node} [{id}]"),
        (Some(n), None) => format!("{n}@{node}"),
        (None, Some(id)) => format!("{id}@{node}"),
        (None, None) => format!("shell@{node}"),
    };
    match level {
        Some(l) => format!("from {who} ({l}): "),
        None => format!("from {who}: "),
    }
}

impl<G: Gateway> App<G> {
    /// The caller's own session and its provider, by its session id. Every verb that acts on the
    /// caller's own session resolves it here.
    pub async fn resolve_caller(&self, frame: &Frame) -> Result<(Provider, Value), HarnessError> {
        match &frame.session_id {
            Some(sid) => self.for_session(sid).await,
            None => Err(HarnessError::Failed(
                "could not tell which session is calling, so there is no session of your own to act on. Call through a \
                 session's own `awm mcp` proxy, or name a session with `to`"
                    .into(),
            )),
        }
    }

    /// The calling session as its harness here describes it, or None for a caller that is no
    /// session of this node.
    pub async fn actor(&self, frame: &Frame) -> Option<Value> {
        if frame.session_id.is_none() || frame.node.is_some() {
            return None;
        }
        let resolve = || async {
            match self.resolve_caller(frame).await {
                Ok((_, who)) => text(&who, "session_id").is_some().then_some(who),
                Err(_) => frame.session_id.as_ref().map(|sid| json!({"session_id": sid, "known": false})),
            }
        };
        frame.actor.get_or_init(resolve).await.clone()
    }

    /// The calling session and its level, or None for a caller that is no session. A session of
    /// another node runs at the level the mesh stamped on its call, untrusted when none came.
    pub async fn caller_level(&self, frame: &Frame) -> Option<(Value, String)> {
        if let (Some(_), Some(sid)) = (&frame.node, &frame.session_id) {
            let level = awm_trust::stamped_level(frame.trust.as_deref(), false);
            return Some((json!({"session_id": sid}), level.as_str().into()));
        }
        let actor = self.actor(frame).await?;
        let level = self.level(&actor).await;
        Some((actor, level))
    }

    /// The text a provider is handed to type on behalf of `frame`'s caller, for a session at
    /// `receiver`, None for the caller's own. Every typed line passes here. A slash command stays
    /// as it is, because a prefix would turn it into chat.
    pub async fn provider_text(&self, frame: &Frame, typed: &str, receiver: Option<&str>) -> String {
        if typed.starts_with('/') {
            return typed.to_string();
        }
        format!("{}{typed}", self.sender(frame, receiver).await)
    }

    /// Who the line is from, built from the frame alone.
    async fn sender(&self, frame: &Frame, receiver: Option<&str>) -> String {
        let here = self.node.name();
        let far = frame.node.as_deref().filter(|_| frame.session_id.is_some());
        if let (None, Some(plugin)) = (far, &frame.plugin) {
            return format!("from {plugin}@{}: ", frame.plugin_node.as_deref().unwrap_or(&here));
        }
        let Some((who, level)) = self.caller_level(frame).await else { return format!("from shell@{here}: ") };
        let (name, node) = match far {
            Some(node) => (frame.name.as_deref(), node),
            None => (text(&who, "name"), here.as_str()),
        };
        let shown = receiver.filter(|r| *r != level).map(|_| level.as_str());
        sender_prefix(name, text(&who, "session_id"), node, shown)
    }

    /// [`App::provider_text`] of an optional argument: a string is built, anything else is kept.
    pub async fn provider_value(&self, frame: &Frame, v: Option<&Value>, receiver: Option<&str>) -> Value {
        match v {
            Some(Value::String(s)) if !s.is_empty() => Value::String(self.provider_text(frame, s, receiver).await),
            Some(other) => other.clone(),
            None => Value::Null,
        }
    }
}
