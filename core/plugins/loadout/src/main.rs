//! Tool `loadout`: what a session carries beyond the files its harness reads by itself.
//!
//! Three layers: the shared instructions and skills, rendered where Codex and the DeepSeek
//! harness read them and kept in line across nodes; a harness section; and a model section.
//! `context` serves the last two to a harness plugin. See `docs/cxh/PLAN.md`, task T9.
//!
//! The source of the shared files is the node `LOADOUT_SOURCE` names, `mizar` by default. Every
//! run only reports until `LOADOUT_WRITE=1`. `LOADOUT_HOME`, `CODEX_HOME` and `DSH_HOME` move
//! the folders it reads and writes, for a scratch run. State and kept copies go in
//! `<AWM_DIR>/services/loadout/`.

mod check;
mod paths;
mod render;
mod sections;
mod shared;
mod sync;
mod watch;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::anyhow;
use awm_harness::contract::context::ContextAsk;
use awm_plugin_sdk::{Call, CallOpts, Context, Hub, Service, SubscriptionOpts, SupervisedSubscription, VerbError};
use paths::Paths;
use serde_json::{json, Value};
use sync::{Adopt, Entry, Fetched, Remote};
use tokio::sync::{Mutex as Gate, Notify};

const TOOL: &str = "loadout";
const SOURCE_NODE: &str = "mizar";
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const QUIET: Duration = Duration::from_millis(400);

struct App {
    paths: Paths,
    node: String,
    source: String,
    /// Write the rendered files and the pulled ones. Off, every run only reports.
    write: bool,
    /// One reconcile at a time.
    gate: Gate<()>,
    wake: Notify,
    /// The checksum of the served files that the last `changed` emit carried.
    served: Mutex<String>,
}

impl App {
    fn new(paths: Paths, node: &str, source: &str, write: bool) -> Self {
        Self { paths, node: node.into(), source: source.into(), write, gate: Gate::new(()), wake: Notify::new(), served: Mutex::default() }
    }

    fn from_env(ctx: &Context) -> Self {
        let on = |v: &str| std::env::var(v).is_ok_and(|s| matches!(s.trim(), "1" | "true" | "yes"));
        let source = std::env::var("LOADOUT_SOURCE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| SOURCE_NODE.into());
        Self::new(Paths::from_env(ctx.env()), &ctx.env().node, &source, on("LOADOUT_WRITE"))
    }

    fn is_source(&self) -> bool {
        self.node == self.source
    }

    /// Pull from the source when this node is not it, then render, then tell the other nodes
    /// when the served files changed.
    async fn run(&self, ctx: &Context, write: bool, adopt: &Adopt) -> Value {
        let _one = self.gate.lock().await;
        let (mut pulled, mut error) = (vec![], None);
        if self.is_source() {
            let served = sync::manifest(&self.paths);
            let digest = shared::sha256(serde_json::to_string(&served).unwrap_or_default().as_bytes());
            if std::mem::replace(&mut *self.served.lock().unwrap_or_else(|p| p.into_inner()), digest.clone()) != digest {
                ctx.emit("changed", json!({"sha256": digest}));
            }
        } else {
            match sync::pull(&self.paths, &HubRemote { hub: ctx.hub(), node: &self.source }, write, adopt).await {
                Ok(steps) => {
                    sync::record(&self.paths, &self.source, &steps, write);
                    pulled = steps;
                }
                Err(e) => error = Some(format!("{e:#}")),
            }
        }
        let rendered = render::reconcile(&self.paths, write);
        if !pulled.is_empty() || !rendered.is_empty() || error.is_some() {
            tracing::info!("loadout: {} (writing: {write}): pulled {pulled:?}, rendered {rendered:?}, error {error:?}", self.node);
        }
        json!({"node": self.node, "source": self.source, "writing": write, "pulled": pulled, "rendered": rendered, "error": error})
    }

    /// Run on start, on a change to any folder it renders from or into, and when the source says it changed.
    async fn watch(self: Arc<Self>, ctx: Context) -> anyhow::Result<()> {
        let watch = watch::Watch::new()?;
        loop {
            watch.add(&watch::folders(&self.paths));
            self.run(&ctx, self.write, &Adopt::default()).await;
            tokio::select! {
                changed = watch.changed() => changed?,
                _ = self.wake.notified() => {}
            }
            while let Ok(more) = tokio::time::timeout(QUIET, watch.changed()).await {
                more?;
            }
        }
    }
}

/// The source node's copy of this tool, over the gateway.
struct HubRemote<'a> {
    hub: &'a Hub,
    node: &'a str,
}

impl HubRemote<'_> {
    async fn files<T: serde::de::DeserializeOwned>(&self, verb: &str, args: Value) -> anyhow::Result<Vec<T>> {
        let opts = CallOpts { node: Some(self.node.into()), timeout: CALL_TIMEOUT };
        let got = self.hub.call_with(TOOL, verb, args, &opts).await.map_err(|e| anyhow!("{verb} on {}: {e}", self.node))?;
        Ok(serde_json::from_value(got["files"].clone())?)
    }
}

impl Remote for HubRemote<'_> {
    async fn manifest(&self) -> anyhow::Result<Vec<Entry>> {
        self.files("manifest", json!({})).await
    }

    async fn fetch(&self, paths: &[String]) -> anyhow::Result<Vec<Fetched>> {
        self.files("fetch", json!({"paths": paths})).await
    }
}

/// Pull whenever the source says its files changed, and again each time the subscription is made.
fn follow_source(app: &Arc<App>, ctx: &Context) {
    let (hub, connecting, hearing) = (ctx.hub().clone(), app.clone(), app.clone());
    SupervisedSubscription::spawn(
        "loadout/changed",
        SubscriptionOpts::default(),
        move || {
            let (hub, app) = (hub.clone(), connecting.clone());
            async move {
                let sub = hub.subscribe(TOOL, "changed", Some(&app.source)).await?;
                app.wake.notify_one();
                Ok(sub)
            }
        },
        move |_event: Value| {
            let app = hearing.clone();
            async move {
                app.wake.notify_one();
                Ok(())
            }
        },
    );
}

/// The private files are for plugins and trusted callers. A call through the gateway from an
/// untrusted session, such as an outside channel's, is refused. `only` limits the plugins.
fn gate(c: &Call, only: Option<&str>) -> Result<(), VerbError> {
    let plugin_ok = c.caller_plugin().is_some_and(|p| only.is_none_or(|o| o == p));
    if plugin_ok || c.trusted() {
        Ok(())
    } else {
        Err(VerbError::permission(format!("{} serves its instructions to plugins and trusted callers only", c.verb)))
    }
}

fn params() -> Value {
    json!([
        {"name": "harness", "required": true, "description": "The platform code: cc, cx or ds."},
        {"name": "model", "description": "The model's id in the harness's catalogue."},
        {"name": "cwd", "description": "The session's folder."},
        {"name": "session_id"},
        {"name": "event", "description": "start, compact or model."},
    ])
}

/// The verbs, which answer from `app`.
fn serve(service: Service, app: &Arc<App>) -> Service {
    let ctx = service.context();
    let (a_context, a_check, a_sync, a_manifest, a_fetch, a_ready) = (app.clone(), app.clone(), app.clone(), app.clone(), app.clone(), app.clone());
    service
        .verb(TOOL, "context", "The text a session needs for its harness and model. A harness plugin calls it.", params(), move |c: Call| {
            let app = a_context.clone();
            async move {
                gate(&c, None)?;
                let ask: ContextAsk = serde_json::from_value(c.declared_args()).map_err(|e| VerbError::value(e.to_string()))?;
                Ok::<Value, VerbError>(json!(sections::context(&app.paths, &ask)))
            }
        })
        .verb(
            TOOL,
            "check",
            "What each harness really loads in a folder, with checksums: the shared sources, skills, harness and model sections, and installed hooks.",
            json!([{"name": "cwd", "description": "The folder to check. Default: none, so no project files or memory."}, {"name": "model", "description": "A model id, for its sections."}]),
            move |c: Call| {
                let app = a_check.clone();
                async move {
                    gate(&c, None)?;
                    let node = check::Node { name: &app.node, source: &app.source, writing: app.write };
                    Ok::<Value, VerbError>(check::check(&app.paths, &node, c.str_arg("cwd"), c.str_arg("model")))
                }
            },
        )
        .verb(
            TOOL,
            "sync",
            "Pull the source node's shared files and render the rest now. Reports only, unless writing is on or `write` is set.",
            json!([
                {"name": "write", "type": "boolean", "description": "Write even when the node's writing is off."},
                {"name": "adopt", "type": "array", "description": "Paths, or `all`, whose local version the source's replaces. The replaced copy is kept."}
            ]),
            move |c: Call| {
                let app = a_sync.clone();
                async move {
                    let adopt = Adopt::new(c.arg("adopt")?.unwrap_or_default());
                    let forced = c.arg::<bool>("write")?.unwrap_or(false) || adopt.any();
                    if forced && !c.trusted() {
                        return Err(VerbError::permission("only a trusted caller makes loadout write or adopt"));
                    }
                    Ok(app.run(&c.ctx, app.write || forced, &adopt).await)
                }
            },
        )
        .verb(TOOL, "manifest", "The shared files this node serves to the others, with checksums.", json!([]), move |c: Call| {
            let app = a_manifest.clone();
            async move {
                gate(&c, Some(TOOL))?;
                Ok::<Value, VerbError>(json!({"files": sync::manifest(&app.paths)}))
            }
        })
        .verb(
            TOOL,
            "fetch",
            "The bytes of some of the files `manifest` lists, base64 encoded.",
            json!([{"name": "paths", "type": "array", "required": true}]),
            move |c: Call| {
                let app = a_fetch.clone();
                async move {
                    gate(&c, Some(TOOL))?;
                    let wanted: Vec<String> = c.req("paths")?;
                    Ok::<Value, VerbError>(json!({"files": sync::serve(&app.paths, &wanted)}))
                }
            },
        )
        .emitter("changed", Some("The files this node serves changed. A node that follows it pulls."))
        .on_ready(async move {
            if !a_ready.is_source() {
                follow_source(&a_ready, &ctx);
            }
            ctx.spawn("watch", a_ready.watch(ctx.clone()));
        })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let service = Service::from_env()?;
    let app = Arc::new(App::from_env(&service.context()));
    serve(service, &app).run().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::write_file;
    use awm_plugin_sdk::testing::StubMesh;
    use awm_plugin_sdk::Env;

    /// A node whose source is `mizar`, a stub that serves the files of `source`.
    async fn follower(tmp: &std::path::Path, source: Paths, own: Paths) -> awm_plugin_sdk::TestService {
        let awm = tmp.join("awm");
        let mesh = StubMesh::new(&awm, "altair");
        mesh.tool("loadout", "mizar", &["manifest", "fetch"], move |seen| match seen.verb.as_str() {
            "manifest" => Ok(json!({"files": sync::manifest(&source)})),
            "fetch" => Ok(json!({"files": sync::serve(&source, &serde_json::from_value::<Vec<String>>(seen.args["paths"].clone()).unwrap())})),
            other => Err(format!("no verb {other}")),
        });
        let app = Arc::new(App::new(own, "altair", "mizar", false));
        serve(Service::new(Env::new("http://127.0.0.1:1", "loadout", "altair", &awm)), &app).into_test().await.unwrap()
    }

    #[tokio::test]
    async fn a_node_follows_the_source_through_the_gateway_and_check_reports_its_own_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let (mizar, altair) = (Paths::under(&tmp.path().join("mizar")), Paths::under(&tmp.path().join("altair")));
        write_file(&mizar.global_instructions(), "global v1\n");
        write_file(&mizar.skills().join("debrief/SKILL.md"), "debrief v1\n");
        write_file(&altair.plugin.join("harness/cx.md"), "Codex tools.");
        std::fs::create_dir_all(&altair.codex).unwrap();
        let svc = follower(tmp.path(), mizar.clone(), altair.clone()).await;
        let trusted = json!({"write": true, "_caller_trust": "trusted"});

        // Writing is off, so a plain sync reports and a caller that is not trusted cannot force it.
        let report = svc.call("sync", json!({})).await.unwrap();
        assert_eq!(report["pulled"].as_array().unwrap().len(), 2);
        assert_eq!(report["writing"], false);
        assert!(!altair.global_instructions().exists());
        assert!(svc.call("sync", json!({"write": true})).await.is_err());

        let report = svc.call("sync", trusted.clone()).await.unwrap();
        assert_eq!(report["error"], Value::Null, "{report}");
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "global v1\n");
        assert_eq!(std::fs::read_to_string(altair.codex.join("AGENTS.md")).unwrap(), "global v1\n");
        assert!(altair.codex.join("skills/debrief/SKILL.md").exists());

        write_file(&altair.global_instructions(), "edited on altair\n");
        write_file(&mizar.global_instructions(), "global v2\n");
        svc.call("sync", trusted).await.unwrap();
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "edited on altair\n");
        let check = svc.call("check", json!({"_caller_trust": "trusted"})).await.unwrap();
        assert_eq!(check["sync"]["steps"][0], json!({"path": "CLAUDE.md", "action": "edited"}));

        let ask = json!({"harness": "cx", "event": "start"});
        let context = svc.call_from("cch", "context", ask.clone(), awm_plugin_sdk::Caller::default(), None).await.unwrap();
        assert_eq!(context["text"], "Codex tools.");
        assert_eq!(context["sections"][0]["layer"], "harness");

        // The private files go to plugins and trusted callers, not to an untrusted session.
        let none = awm_plugin_sdk::Caller::default();
        for (verb, args, plugin) in [("context", ask.clone(), "cch"), ("manifest", json!({}), "loadout"), ("fetch", json!({"paths": ["CLAUDE.md"]}), "loadout")] {
            assert!(svc.call(verb, args.clone()).await.is_err(), "{verb} answered an untrusted session");
            assert!(svc.call_from("social", verb, args.clone(), none.clone(), None).await.is_ok() == (verb == "context"), "{verb} from another plugin");
            assert!(svc.call_from(plugin, verb, args.clone(), none.clone(), None).await.is_ok(), "{verb} refused {plugin}");
            let mut trusted = args;
            trusted["_caller_trust"] = json!("trusted");
            assert!(svc.call(verb, trusted).await.is_ok(), "{verb} refused a trusted caller");
        }
    }

    async fn until(what: &str, mut ready: impl FnMut() -> bool) {
        for _ in 0..100 {
            if ready() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    #[tokio::test]
    async fn a_change_to_the_source_reaches_the_harness_files_without_a_call() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::under(tmp.path());
        write_file(&p.global_instructions(), "global v1\n");
        std::fs::create_dir_all(&p.codex).unwrap();
        let awm = tmp.path().join("awm");
        let ctx = Service::new(Env::new("http://127.0.0.1:1", "loadout", "mizar", &awm)).context();
        let app = Arc::new(App::new(p.clone(), "mizar", "mizar", true));
        tokio::spawn(app.clone().watch(ctx));
        let file = p.codex.join("AGENTS.md");
        until("the first render", || std::fs::read_to_string(&file).is_ok_and(|t| t == "global v1\n")).await;
        write_file(&p.skills().join("debrief/SKILL.md"), "s");
        until("the skill link", || p.codex.join("skills/debrief/SKILL.md").exists()).await;
        write_file(&p.global_instructions(), "global v2\n");
        until("the second render", || std::fs::read_to_string(&file).is_ok_and(|t| t == "global v2\n")).await;
    }

    #[tokio::test]
    async fn a_follower_pulls_again_when_the_source_says_it_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let mesh = StubMesh::new(tmp.path(), "altair");
        mesh.tool("loadout", "mizar", &["manifest", "fetch"], |_| Ok(json!({"files": []})));
        let ctx = Service::new(Env::new("http://127.0.0.1:1", "loadout", "altair", tmp.path())).context();
        let app = Arc::new(App::new(Paths::under(tmp.path()), "altair", "mizar", false));
        follow_source(&app, &ctx);
        let woken = || tokio::time::timeout(Duration::from_secs(5), app.wake.notified());
        woken().await.expect("a pull when the subscription opens");
        assert_eq!(mesh.emit("loadout", "changed", &json!({"sha256": "x"})), 1);
        woken().await.expect("a pull when the source emits");
    }
}
