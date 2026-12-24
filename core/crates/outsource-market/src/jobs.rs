//! The promises as a person follows them, for a page that lists outsourced work.

use crate::{holder, now_ms, Inner, Market, Promise};
use outsource_proto::{OfferSet, Phase, STAGE};
use serde_json::{json, Value};

/// An ended promise stays on the list this long.
const RECENT_MS: u64 = 3_600_000;
/// How many files a title names before it counts the rest.
const NAMED: usize = 2;

impl Market {
    /// Every open promise and each that ended in the last hour, in the order they were posted.
    pub fn jobs(&self) -> Vec<Value> {
        let g = self.lock();
        let cutoff = now_ms().saturating_sub(RECENT_MS);
        let mut listed: Vec<(&String, &Promise)> = g.promises.iter().filter(|(_, p)| p.ended_ms.is_none_or(|e| e >= cutoff)).collect();
        listed.sort_by_key(|(_, p)| p.seq);
        listed.into_iter().map(|(id, p)| g.job(id, p)).collect()
    }
}

impl Inner {
    fn job(&self, id: &str, p: &Promise) -> Value {
        let provider = match &p.phase {
            Phase::Settled { provider, .. } => Some(provider.as_str()),
            phase => holder(phase).or(p.cancelled_at.as_deref()),
        };
        // A provider that has not registered since a restart is on a node this market cannot name yet.
        let provider_node = provider.and_then(|pid| Some(self.providers.get(pid)?.ingress.as_ref().map_or(pid, |i| &i.node)));
        // The clock starts when the job does, so the staging before it does not count.
        let estimate = provider.zip(p.award.as_ref()).map(|(pid, a)| {
            let mut bid = a.bid.clone();
            bid.remove(STAGE);
            self.time(pid, &p.set, &bid).0.round()
        });
        json!({
            "id": id,
            "title": title(&p.set),
            "node": self.name,
            "caller": p.caller.as_ref().map(|c| json!({"node": c.node, "session": c.session})),
            "provider": provider,
            "provider_node": provider_node,
            "phase": phase_name(&p.phase),
            "asked_at": p.asked_ms,
            "started_at": p.started_ms,
            "ended_at": p.ended_ms,
            "estimate_s": estimate,
        })
    }
}

fn phase_name(phase: &Phase) -> &'static str {
    match phase {
        Phase::Open => "open",
        Phase::Awarded { .. } => "awarded",
        Phase::Started { .. } => "started",
        Phase::Settled { .. } => "settled",
        Phase::Failed { .. } => "failed",
    }
}

/// What the job makes and from what, by file name. Its command can hold a secret, so no part of
/// it is shown.
fn title(set: &OfferSet) -> String {
    let Some(step) = set.steps.first() else { return String::new() };
    let env = &step.spec["env"];
    let inputs = step.spec["stage"].as_object().into_iter().flatten().map(|(name, _)| name.as_str()).filter(|n| env["stage"] != *n && env["image"] != *n);
    let copied = step.spec["outputs"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|o| !o.ends_with("/**"));
    let kept = step.spec["typed"].as_array().into_iter().flatten().filter_map(|t| t["path"].as_str());
    let (inputs, outputs) = (names(inputs), names(copied.chain(kept)));
    match (outputs, inputs) {
        (Some(o), Some(i)) => format!("{o} from {i}"),
        (Some(o), None) => o,
        (None, Some(i)) if step.op == "prep" => format!("Stage {i}"),
        (None, Some(i)) => i,
        (None, None) => step.op.clone(),
    }
}

fn names<'a>(paths: impl Iterator<Item = &'a str>) -> Option<String> {
    let all: Vec<&str> = paths.map(|p| p.trim_end_matches('/').rsplit('/').next().unwrap_or(p)).collect();
    let shown = all[..all.len().min(NAMED)].join(", ");
    match all.len() {
        0 => None,
        n if n > NAMED => Some(format!("{shown} and {} more", n - NAMED)),
        _ => Some(shown),
    }
}
