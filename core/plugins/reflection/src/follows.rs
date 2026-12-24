//! The session another one continues from: the link that places it in Houston's session tree.
//! It is drawn and nothing else. Trust, mode and reports go by the session that made the start.

use serde_json::{json, Value};

use crate::app::{is_ok, text, truthy, App, Failure};
use crate::caller::Frame;
use crate::gateway::Gateway;
use crate::providers::{platform_of, HarnessError, Ref};

fn refused(why: impl Into<String>) -> Value {
    json!({"ok": false, "reason": why.into()})
}

impl<G: Gateway> App<G> {
    /// The id of the session `named` names by id or whole name, running or ended, on this node or a peer.
    pub async fn earlier(&self, named: &str) -> Result<String, String> {
        match Ref::parse(named)? {
            Ref::Id(id) => {
                let id = id.canonical();
                let found = self.held_here(&id).await || self.held_by_peer(&id).await;
                found.then_some(id.clone()).ok_or_else(|| format!("no node that answers knows the session {id} to continue from"))
            }
            Ref::Name(name) => {
                let mut ids: Vec<String> = match self.resolve(&Ref::Name(name.clone())).await {
                    Ok((_, found)) => found.get("session_id").and_then(Value::as_str).map(str::to_string).into_iter().collect(),
                    Err(HarnessError::Unknown(_)) => vec![],
                    Err(e) => return Err(e.to_string()),
                };
                ids.extend(self.named_by_peers(name.display()).await);
                ids.sort();
                ids.dedup();
                match ids.as_slice() {
                    [] => Err(format!("no session named {} to continue from. A retired session is found by its id only", name.display())),
                    [id] => Ok(id.clone()),
                    many => Err(format!("{} names {} sessions: {}. Pass the id of one", name.display(), many.len(), many.join(", "))),
                }
            }
        }
    }

    /// Whether this node holds the session: running, stopped, retired, or as a transcript alone.
    async fn held_here(&self, id: &str) -> bool {
        if matches!(self.session_state(id).await.as_deref(), Some("live" | "stopped")) || !self.retired_here(&[id.to_string()]).await.is_empty() {
            return true;
        }
        let Ok(p) = self.for_platform(platform_of(id)).await else { return false };
        self.harness_call(&p, "read", json!({"session_id": id, "limit": 1})).await.is_ok_and(|out| is_ok(&out))
    }

    /// Set, change or clear the link of the session `to`, or of the caller's own.
    pub(crate) async fn continues_from(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let to = match Ref::from_args(args) {
            Ok(to) => to,
            Err(why) => return Ok(refused(why)),
        };
        let clear = truthy(args.get("clear"));
        let from = match (text(args, "from"), clear) {
            (Some(named), false) => Some(named),
            (None, true) => None,
            _ => return Ok(refused("pass from, the id or the name of the earlier session, or clear: true")),
        };
        // A link steers no more than a new name does, so whoever may rename the session may set it.
        let (_, named, _) = self.steer_target(frame, to.as_ref(), Some("rename")).await?;
        let session = named.get("session_id").and_then(Value::as_str).unwrap_or_default().to_string();
        if !self.held_here(&session).await {
            return Ok(refused(format!("no session on this node has the id {session}. For one on another node, pass node beside verb")));
        }
        let parent = match from {
            Some(named) => match self.earlier(named).await {
                Ok(id) if id == session => return Ok(refused("a session cannot continue from itself")),
                Ok(id) => Some(id),
                Err(why) => return Ok(refused(why)),
            },
            None => None,
        };
        if !self.record_parent(&session, parent.as_deref().unwrap_or_default(), "follows").await {
            return Ok(refused("the journal did not record the link"));
        }
        Ok(json!({"ok": true, "session_id": session, "continues_from": parent}))
    }
}
