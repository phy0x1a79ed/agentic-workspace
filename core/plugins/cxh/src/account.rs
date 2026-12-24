//! The `account` and `default_model` verbs: Codex's sign-in, and the model its own config names.

use serde_json::{json, Value};

use crate::app::{text, App, Done, Fail, Who};
use crate::catalogue::SIGNED_OUT;
use crate::rpc::Rpc;
use crate::work::only_houston;

const LAPSED: &str = "The Codex sign-in on this node no longer works: run `codex login --device-auth` there";
const SILENT: &str = "Codex could not read its account";

/// Whether Codex refused for want of a sign-in. Its own words may name the account, so they stay here.
fn lapsed(why: &str) -> bool {
    let why = why.to_lowercase();
    ["401", "unauthorized", "authentication required", "sign in", "log in"].iter().any(|s| why.contains(s))
}

impl App {
    /// The sign-in, proved by a read of the plan's usage, with one line on what is wrong.
    async fn sign_in(&self) -> (Option<bool>, Option<&'static str>) {
        if !self.paths.home_dir().join("auth.json").is_file() {
            return (Some(false), Some(SIGNED_OUT));
        }
        match self.read_usage().await {
            Ok(_) => (Some(true), None),
            Err(Fail::Refused(why)) if lapsed(&why) => (Some(false), Some(LAPSED)),
            Err(_) => (None, Some(SILENT)),
        }
    }

    /// The model and effort Codex's config names, or else its own default ones.
    async fn defaults(&self, rpc: &Rpc) -> Done<(Option<String>, Option<String>)> {
        let config = rpc.call("config/read", json!({"includeLayers": false})).await?["config"].take();
        let list = rpc.call("model/list", json!({})).await?;
        let named = text(&config, "model");
        let row = list["data"].as_array().into_iter().flatten().find(|m| named.map_or(m["isDefault"] == true, |n| m["id"] == n));
        let of_row = |k: &str| row.and_then(|m| m[k].as_str());
        let effort = text(&config, "model_reasoning_effort").or(of_row("defaultReasoningEffort"));
        Ok((named.or(of_row("id")).map(str::to_string), effort.map(str::to_string)))
    }

    pub async fn account(&self, who: &Who) -> Done {
        if !who.plugin {
            return Err(Fail::refused("account answers only a plugin"));
        }
        let (signed_in, detail) = self.sign_in().await;
        // A node where nobody signed in needs no server for this.
        let rpc = if signed_in == Some(false) { self.attached().await } else { self.rpc().await.ok() };
        let (model, effort) = match rpc {
            Some(rpc) => self.defaults(&rpc).await.unwrap_or_default(),
            None => (None, None),
        };
        Ok(json!({
            "ok": true, "service": "chatgpt", "signed_in": signed_in, "expires_at": null, "detail": detail,
            "default_model": model, "default_effort": effort, "can_set_default": signed_in == Some(true), "credit": null, "engine": null,
        }))
    }

    pub async fn default_model(&self, args: &Value, who: &Who) -> Done {
        only_houston(who, "set the default model")?;
        let model = text(args, "model").ok_or_else(|| Fail::refused("default_model needs a model"))?;
        let rpc = self.rpc().await?;
        self.check_model(&rpc, model, text(args, "effort")).await?;
        let effort = match text(args, "effort") {
            Some(asked) => Some(asked.to_string()),
            None => {
                let (_, saved) = self.defaults(&rpc).await?;
                let row = self.catalogue(&rpc).await?.into_iter().find(|m| m.id == model);
                row.and_then(|m| saved.filter(|e| m.efforts.contains(e)).or(m.default_effort))
            }
        };
        let edit = |key: &str, value: Value| json!({"keyPath": key, "value": value, "mergeStrategy": "replace"});
        let edits = [edit("model", json!(model)), edit("model_reasoning_effort", json!(effort))];
        rpc.call("config/batchWrite", json!({"edits": edits})).await?;
        let (model, effort) = self.defaults(&rpc).await?;
        Ok(json!({"ok": true, "default_model": model, "default_effort": effort}))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::control::tests::{count, fixture_on};

    fn by(plugin: bool, houston: bool) -> Who {
        Who { plugin, houston, ..Who::default() }
    }

    /// A signed-in server whose config keeps what is written to it.
    async fn rig(usage: Result<Value, String>) -> (tempfile::TempDir, Arc<App>, crate::rpc::fake::Fake) {
        let config = Mutex::new(json!({"model": null, "model_reasoning_effort": null}));
        let row = |id: &str, default: bool, efforts: &[&str]| {
            let efforts: Vec<Value> = efforts.iter().map(|e| json!({"reasoningEffort": e})).collect();
            json!({"id": id, "isDefault": default, "defaultReasoningEffort": "medium", "supportedReasoningEfforts": efforts})
        };
        let list = json!({"data": [row("m-1", true, &["medium", "high"]), row("m-2", false, &["medium"])]});
        let (dir, app, srv) = fixture_on(Arc::new(move |m, p| match m {
            "initialize" => Ok(json!({"userAgent": "x/0.178.0"})),
            "account/read" => Ok(json!({"account": {"email": "someone@example.org", "planType": "plus"}, "requiresOpenaiAuth": true})),
            "account/rateLimits/read" => usage.clone(),
            "model/list" => Ok(list.clone()),
            "config/read" => Ok(json!({"config": *config.lock().unwrap()})),
            "config/batchWrite" => {
                for e in p["edits"].as_array().unwrap() {
                    config.lock().unwrap()[e["keyPath"].as_str().unwrap()] = e["value"].clone();
                }
                Ok(json!({}))
            }
            _ => Ok(json!({})),
        }))
        .await;
        std::fs::create_dir_all(app.paths.home_dir()).unwrap();
        std::fs::write(app.paths.home_dir().join("auth.json"), "{}").unwrap();
        (dir, app, srv)
    }

    async fn ask(app: &Arc<App>, verb: &str, args: Value, who: &Who) -> Value {
        app.handle(verb, &args, who).await.unwrap()
    }

    #[tokio::test]
    async fn the_account_names_nobody_and_the_default_is_codexs_own_config() {
        let limits = json!({"rateLimits": {"planType": "plus", "primary": {"usedPercent": 5.0, "windowDurationMins": 300}}});
        let (_dir, app, _srv) = rig(Ok(limits)).await;
        let got = ask(&app, "account", json!({}), &by(true, false)).await;
        assert_eq!(
            got,
            json!({"ok": true, "service": "chatgpt", "signed_in": true, "expires_at": null, "detail": null, "default_model": "m-1",
                   "default_effort": "medium", "can_set_default": true, "credit": null, "engine": null})
        );
        assert_eq!(ask(&app, "account", json!({}), &by(false, false)).await["ok"], false, "no agent");
        let set = |args: Value, who: Who| {
            let app = app.clone();
            async move { ask(&app, "default_model", args, &who).await }
        };
        assert_eq!(set(json!({"model": "m-1"}), by(true, false)).await["ok"], false, "only Houston");
        assert_eq!(set(json!({"model": "m-1", "effort": "max"}), by(true, true)).await["ok"], false, "no such effort");
        assert_eq!(set(json!({"model": "m-1", "effort": "high"}), by(true, true)).await, json!({"ok": true, "default_model": "m-1", "default_effort": "high"}));
        assert_eq!(set(json!({"model": "m-1"}), by(true, true)).await["default_effort"], "high", "the saved effort stays");
        assert_eq!(set(json!({"model": "m-2"}), by(true, true)).await["default_effort"], "medium", "m-2 takes no high");
    }

    #[tokio::test]
    async fn a_dead_sign_in_says_so_in_our_words_and_a_node_without_one_starts_no_server() {
        let (_dir, app, srv) = rig(Err("401 for someone@example.org".into())).await;
        let got = ask(&app, "account", json!({}), &by(true, false)).await;
        assert_eq!((&got["signed_in"], &got["detail"]), (&json!(false), &json!(LAPSED)));
        std::fs::remove_file(app.paths.home_dir().join("auth.json")).unwrap();
        let before = count(&srv, "account/read");
        let got = ask(&app, "account", json!({}), &by(true, false)).await;
        assert_eq!((&got["signed_in"], &got["detail"], count(&srv, "account/read")), (&json!(false), &json!(SIGNED_OUT), before));
    }

    /// This node's real sign-in and default, read only, over the server that already runs. The
    /// connection skips `App::rpc`, which writes Codex's config.
    #[tokio::test]
    #[ignore = "reads this node's own Codex server"]
    async fn real_account() {
        let (_dir, app, _srv) = rig(Err("unused".into())).await;
        let rpc = Rpc::connect(&crate::paths::Paths::from_env().socket()).await.unwrap();
        println!("usage read: {:?}", rpc.call("account/rateLimits/read", json!({})).await.map(|_| ()).map_err(|e| lapsed(&e.to_string())));
        println!("default: {:?}", app.defaults(&rpc).await);
    }
}
