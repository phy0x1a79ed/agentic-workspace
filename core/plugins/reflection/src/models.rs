//! Which harness a start runs on: the model decides it, from the catalogue each harness serves
//! (`models`). The same catalogue, with each harness's allowance, is what a status report and the
//! board show.

use awm_harness::contract::catalogue::Model;
use awm_plugin_sdk::ids::Platform;
use futures_util::future::join_all;
use serde_json::{json, Map, Value};

use crate::app::{text, truthy, App};
use crate::gateway::Gateway;
use crate::providers::{HarnessError, Provider};

/// The model and effort of a Claude start that names neither. No other harness has a default, so
/// a start never lands on a model nobody chose.
const DEFAULT_MODEL: &str = "opus";
const DEFAULT_EFFORT: &str = "medium";

/// The models of one provider, or why it gave none.
type Catalogue = (Provider, Result<Vec<Model>, String>);

/// `model` without Claude Code's long-context suffix, as catalogues list it.
fn base(model: &str) -> &str {
    model.strip_suffix("[1m]").unwrap_or(model)
}

fn names(models: &[Model], wanted: &str) -> bool {
    models.iter().any(|m| m.id == wanted || m.label.eq_ignore_ascii_case(wanted))
}

/// Every model on offer, as a refusal lists them.
fn offer(all: &[Catalogue]) -> String {
    let rows: Vec<String> = all
        .iter()
        .map(|(p, got)| match got {
            Ok(models) => format!("{}: {}", p.code.as_deref().unwrap_or(&p.tool), models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ")),
            Err(why) => format!("{}: no list ({why})", p.code.as_deref().unwrap_or(&p.tool)),
        })
        .collect();
    rows.join("; ")
}

impl<G: Gateway> App<G> {
    async fn catalogue(&self, p: Provider) -> Catalogue {
        let got = match self.harness_call(&p, "models", json!({})).await {
            Ok(out) => serde_json::from_value(out["models"].clone()).map_err(|e| format!("its catalogue does not parse: {e}")),
            Err(e) => Err(e.to_string()),
        };
        (p, got)
    }

    async fn catalogues(&self) -> Vec<Catalogue> {
        let serving = self.local_providers().await.into_iter().filter(|p| p.serves("models"));
        join_all(serving.map(|p| self.catalogue(p))).await
    }

    /// The `models` verb: each harness of this node with its models and allowances.
    pub async fn models(&self) -> Value {
        let rows = join_all(self.catalogues().await.into_iter().map(|(p, got)| async move {
            let mut row = json!({"harness": p.tool, "platform": p.code, "label": p.name});
            match got {
                Ok(models) => row["models"] = json!(models),
                Err(why) => row["error"] = json!(why),
            }
            if p.serves("allowance") {
                row["allowance"] = match self.harness_call(&p, "allowance", json!({})).await {
                    Ok(out) => out["allowance"].clone(),
                    Err(e) => json!([{"service": p.code, "label": p.name, "error": e.to_string(), "at_ms": self.node.now_ms()}]),
                };
            }
            row
        }))
        .await;
        json!({"ok": true, "harnesses": rows})
    }

    /// The provider that `args` start a session on, with the model and effort filled in. The
    /// inner error is the refusal.
    pub async fn choose(&self, args: &mut Map<String, Value>) -> Result<Result<Provider, String>, HarnessError> {
        let claude = Platform::Claude.code();
        let asked = args.remove("platform").filter(|p| truthy(Some(p))).and_then(|p| p.as_str().map(str::to_string));
        let model = args.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()).map(str::to_string);
        let code = match (&asked, &model) {
            (None, None) => claude.to_string(),
            (Some(code), _) => code.clone(),
            (None, Some(model)) => {
                let all = self.catalogues().await;
                let listed = |code: &str| all.iter().any(|(p, got)| p.code.as_deref() == Some(code) && got.is_ok());
                let hits: Vec<&str> = all
                    .iter()
                    .filter(|(_, got)| got.as_ref().is_ok_and(|m| names(m, base(model))))
                    .filter_map(|(p, _)| p.code.as_deref())
                    .collect();
                match hits.as_slice() {
                    [one] => one.to_string(),
                    // Claude Code takes full model names that its short catalogue does not list, and
                    // a Claude start never waits on that list: cch judges the name itself.
                    [] if model.starts_with("claude-") || !listed(claude) => claude.into(),
                    [] => return Ok(Err(format!("no harness on this node offers the model {model}. On offer: {}", offer(&all)))),
                    many => return Ok(Err(format!("{model} is on {}. Name one with platform", many.join(" and ")))),
                }
            }
        };
        let p = self.for_platform(&code).await?;
        if code == claude {
            for (key, default) in [("model", DEFAULT_MODEL), ("effort", DEFAULT_EFFORT)] {
                if !truthy(args.get(key)) {
                    args.insert(key.into(), json!(default));
                }
            }
            return Ok(Ok(p));
        }
        let (p, got) = self.catalogue(p).await;
        let models = match got {
            Ok(models) => models,
            Err(why) => return Ok(Err(format!("{} gave no model list: {why}", p.tool))),
        };
        let offered = || offer(&[(p.clone(), Ok(models.clone()))]);
        let Some(model) = model else {
            return Ok(Err(format!("a {} start names its model. On offer: {}", p.name, offered())));
        };
        let Some(found) = models.iter().find(|m| names(std::slice::from_ref(m), &model)) else {
            return Ok(Err(format!("{} does not offer the model {model}. On offer: {}", p.name, offered())));
        };
        if !found.available {
            return Ok(Err(format!("{} cannot run now: {}", found.label, found.reason.as_deref().unwrap_or("no reason given"))));
        }
        if let Some(effort) = args.get("effort").and_then(Value::as_str).filter(|e| !e.is_empty()) {
            if !found.efforts.iter().any(|e| e == effort) {
                let takes = if found.efforts.is_empty() { "no effort level".into() } else { found.efforts.join(", ") };
                return Ok(Err(format!("{} does not take effort {effort}; it takes {takes}", found.label)));
            }
        }
        args.insert("model".into(), json!(found.id));
        Ok(Ok(p))
    }
}

/// The arguments set in `args` that `p`'s `start` does not honour. Trust is reflection's own to
/// keep. A provider that declares no list is asked as it is.
pub fn unsupported(p: &Provider, args: &Map<String, Value>) -> Vec<String> {
    let Some(known) = &p.start_options else { return vec![] };
    args.iter().filter(|(k, v)| truthy(Some(v)) && *k != "trust" && !known.contains(k)).map(|(k, _)| k.clone()).collect()
}

/// The refusal of [`unsupported`] arguments.
pub fn refuse_options(p: &Provider, args: &Map<String, Value>) -> Option<String> {
    let over = unsupported(p, args);
    (!over.is_empty()).then(|| format!("{} cannot honour {}. Nothing was started", p.name, over.join(", ")))
}

/// The session's page in Houston. A spare of the warm pool has none.
pub fn houston_of(row: &Value) -> Value {
    match (text(row, "node"), text(row, "session_id")) {
        (Some(node), Some(id)) if text(row, "pool").as_deref() != Some("spare") => {
            json!({"kind": "url", "value": format!("https://houston.tony-xy-liu.com/#/s/{node}/{id}")})
        }
        _ => Value::Null,
    }
}

/// The session's own way in, for an answer that names one.
pub fn open_of(row: &Value) -> Value {
    match (row.get("open"), text(row, "link")) {
        (Some(open), _) if open.is_object() => open.clone(),
        (_, Some(link)) => json!({"kind": "url", "value": link}),
        _ => Value::Null,
    }
}
