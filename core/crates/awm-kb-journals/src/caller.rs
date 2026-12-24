//! Who calls, and what they may read, write and see.
//!
//! The bound follows the calling session's trust level. A `trusted` caller is unbounded. A
//! cooperative or untrusted caller needs its own scope: cooperative reads this node and writes
//! only its own scope, untrusted reads and writes only its own scope. A call over an edge is
//! bound to the stamped peer node, so no cooperative or untrusted peer reads here.
//!
//! Within its bound, a caller reads no private channel it does not work inside, and no post
//! tagged with such a project's name ([`Sight`]). A session on this node still writes to any
//! channel it can name, reads its own scope's inbox whole, and reads the replies on a thread its
//! scope started, so a private project can answer the session that started it.

use std::time::{Duration, Instant};

use awm_plugin_sdk::config::label;
use awm_plugin_sdk::{Call, Lane};
use awm_sight::Sight;
use awm_trust::JournalBound;
use serde_json::Value;

use crate::posts::{Names, Post};
use crate::{Fail, Journals, Result};

/// The caller of one verb, as the SDK stamps it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Who {
    /// The calling node, for a call over an edge.
    pub remote: Option<String>,
    /// The trust level as the gateway wrote it; none is untrusted.
    pub trust: Option<String>,
    /// The calling session's own `<project>/<scope>`.
    pub scope: Option<String>,
    /// The calling session's R9 id, for a local caller only.
    pub session: Option<String>,
    /// The calling session's name, for a local caller only. The session may rename itself, so
    /// only [`Journals::unveil`] reads it, and only beside the seat engine's record.
    pub name: Option<String>,
    /// Whether the caller occupies a seat with a standing grant, and so sees every private journal.
    pub unveiled: bool,
    pub lane: Lane,
    /// The calling plugin, proved by its key. None for an agent's call.
    pub plugin: Option<String>,
}

impl Who {
    /// One of awm's own services on this node, which no mark binds.
    pub fn service() -> Who {
        Who { trust: Some("trusted".into()), lane: Lane::Service, ..Who::default() }
    }

    pub fn from_call(call: &Call) -> Who {
        let arg = |k: &str| call.args.get(k).and_then(Value::as_str).map(str::to_string);
        let local = call.caller.lane == Lane::Local;
        let session = call.caller.session.as_deref().filter(|_| local).and_then(awm_plugin_sdk::ids::SessionId::checked);
        Who {
            remote: call.remote().then(|| call.caller_node().to_string()),
            trust: call.caller.trust.clone().or_else(|| arg(awm_plugin_sdk::service::TRUST_KEY)),
            scope: call.caller.scope.clone().or_else(|| arg(awm_plugin_sdk::service::SCOPE_KEY)),
            session,
            name: call.caller.name.clone().filter(|_| local),
            unveiled: false,
            lane: call.caller.lane,
            plugin: call.caller_plugin().map(str::to_string),
        }
    }

    pub fn peer(&self) -> bool {
        self.remote.is_some()
    }

    /// The caller as a stored author or editor: `peer:<node>` over an edge.
    pub fn principal(&self) -> Option<String> {
        self.remote.as_ref().map(|n| format!("peer:{n}"))
    }

    /// Whether the caller may read what sessions opened and came from: any caller on this node, and
    /// from another of Tony's nodes only the plugin `houston`, at the trusted level.
    pub fn reads_history(&self) -> bool {
        !self.peer() || (self.plugin.as_deref() == Some("houston") && self.trust.as_deref() == Some("trusted"))
    }

    /// What the caller may read.
    pub fn sight(&self) -> Sight {
        if self.unveiled {
            return Sight::service();
        }
        Sight::for_caller(self.peer(), self.lane, self.scope.as_deref())
    }

    /// What the caller may write to by naming it.
    pub fn reach(&self) -> Sight {
        self.sight().reach()
    }

    /// Whether the caller is a session on this node that works in `project/scope`.
    fn works_in(&self, project: &str, scope: &str) -> bool {
        !self.peer() && self.scope.as_deref() == Some(&format!("{project}/{scope}"))
    }

    /// What the caller may read of one scope's inbox.
    pub fn inbox_sight(&self, project: &str, scope: &str) -> Sight {
        if self.works_in(project, scope) { Sight::service() } else { self.sight() }
    }

    /// Whether the caller's own scope wrote the post.
    pub fn wrote(&self, p: &Post) -> bool {
        !self.peer() && self.scope.as_deref().and_then(|s| s.split_once('/')).is_some_and(|(project, scope)| p.author == crate::inbox::self_ref(project, scope))
    }
}

/// Whether a post is hidden: by its channel, or by a tag named for a private project.
pub fn hides_post(sight: &Sight, p: &Post, names: &Names) -> bool {
    sight.hides(&p.project, Some(&p.scope)) || p.tag_ids.iter().filter_map(|t| names.get(t)).any(|n| sight.hides_tag(n))
}

/// How long the seat engine's word that a session occupies a standing seat holds.
const UNVEILED_FOR: Duration = Duration::from_secs(300);

fn unbounded() -> JournalBound {
    JournalBound { read_nodes: None, read_scope: None, write_scope: None }
}

impl Journals {
    /// The caller, unveiled when it occupies a seat that `AWM_KB_STANDING_REVEAL` names. Its name
    /// only picks the seat: the seat engine's record of the occupant decides, so a session that
    /// renames itself gains nothing, and a resumed agent holds the grant once the engine records
    /// its new id.
    pub async fn unveil(&self, who: &Who) -> Who {
        let mut who = who.clone();
        who.unveiled = who.unveiled || self.standing(who.name.as_deref(), who.session.as_deref()).await;
        who
    }

    pub(crate) async fn standing(&self, name: Option<&str>, session: Option<&str>) -> bool {
        let (Some(name), Some(session)) = (name, session) else { return false };
        if !self.standing_reveal.iter().any(|n| n == name) {
            return false;
        }
        if self.unveiled.lock().unwrap_or_else(|p| p.into_inner()).get(session).is_some_and(|at| at.elapsed() < UNVEILED_FOR) {
            return true;
        }
        let here = label(&self.node);
        let Some(seat) = name.strip_prefix("seat:room/") else { return false };
        let held = match self.outside().seats(seat).await {
            Ok(out) => out["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r["session_name"] == name && r["occupant"] == session && r["node"].as_str().map(label).as_deref() == Some(here.as_str())),
            Err(e) => {
                tracing::info!("the standing grant of {name} went unchecked: {e}");
                false
            }
        };
        if held {
            self.unveiled.lock().unwrap_or_else(|p| p.into_inner()).insert(session.to_string(), Instant::now());
        }
        held
    }

    /// `bounds.of`: the caller's bound.
    pub fn bound(&self, who: &Who) -> Result<JournalBound> {
        let level = who.trust.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| "untrusted".into());
        if level == "trusted" {
            return Ok(unbounded());
        }
        let node = who.remote.as_deref().map(awm_plugin_sdk::config::label).unwrap_or_else(|| self.here());
        let own = who.scope.clone().unwrap_or_default();
        let (project, scope) = own.split_once('/').unwrap_or((own.as_str(), ""));
        if project.is_empty() || scope.is_empty() {
            return Err(Fail::refused(format!(
                "a {level} session reaches the journal only from its own scope, and none came with this call"
            )));
        }
        let lvl: awm_trust::Level = level.parse().unwrap_or(awm_trust::Level::Untrusted);
        Ok(awm_trust::journal_bound(&self.edges(), lvl, &node, project, scope))
    }

    pub fn check_read(&self, bound: &JournalBound, project: &str, scope: &str) -> Result<()> {
        let here = self.here();
        if !bound.may_read(&here, Some(project), Some(scope)) {
            return Err(Fail::refused(format!("this session may not read {project}/{scope} on {here}")));
        }
        Ok(())
    }

    pub fn check_write(&self, bound: &JournalBound, project: &str, scope: &str) -> Result<()> {
        self.check_read(bound, project, scope)?;
        if !bound.may_write(Some(project), Some(scope)) {
            return Err(Fail::refused(format!(
                "this session writes only under {}",
                bound.write_scope.clone().unwrap_or_else(|| "None".into())
            )));
        }
        Ok(())
    }

    /// `bounds.narrow`: the project and scope a fetch may cover.
    pub fn narrow(&self, bound: &JournalBound, project: Option<String>, scope: Option<String>) -> Result<(Option<String>, Option<String>)> {
        let here = self.here();
        if bound.read_nodes.as_ref().is_some_and(|n| !n.contains(&here)) {
            return Err(Fail::refused(format!("this session may not read the journals on {here}")));
        }
        let Some(read) = &bound.read_scope else { return Ok((project, scope)) };
        let (own_p, own_s) = read.split_once('/').unwrap_or((read.as_str(), ""));
        let p = project.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| own_p.to_string());
        let s = scope.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| own_s.to_string());
        if p != own_p || s != own_s {
            return Err(Fail::refused(format!("this session reads only {read}")));
        }
        Ok((Some(own_p.to_string()), Some(own_s.to_string())))
    }

    /// Whether a caller may see a post: its bound reaches the channel, and no mark hides it.
    pub fn visible(&self, bound: &JournalBound, sight: &Sight, p: &Post, names: &Names) -> bool {
        bound.may_read(&self.here(), Some(&p.project), Some(&p.scope)) && !hides_post(sight, p, names)
    }

    /// Refuse a peer's read while a tag clash stands between it and this node.
    pub fn refuse_clashed(&self, who: &Who) -> Result<()> {
        let peer = who.remote.as_deref();
        if self.blocked(peer)? {
            return Err(Fail::permission(format!(
                "a tag clash stands between {} and this node; reads between them wait until an agent renames the newer tag",
                peer.unwrap_or("")
            )));
        }
        Ok(())
    }
}
