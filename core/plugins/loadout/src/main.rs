//! Tool `loadout`: what a session carries beyond the files its harness reads by itself.
//!
//! Three layers: the shared instructions and skills, rendered where Codex and the DeepSeek
//! harness read them and kept in line across nodes; a harness section; and a model section.
//! `context` serves the last two to a harness plugin. See `INSTALL.md`.
//!
//! The source of the shared files is the node `LOADOUT_SOURCE` names, `mizar` by default. It
//! pushes them to every other node that runs loadout, and only it may: a follower has no edge
//! back to it. Every run only reports until `LOADOUT_WRITE=1`. `LOADOUT_HOME`, `CODEX_HOME` and
//! `DSH_HOME` move the folders it reads and writes, for a scratch run. State and kept copies go
//! in `<AWM_DIR>/services/loadout/`.

mod check;
mod paths;
mod render;
mod sections;
mod shared;
mod sync;
mod watch;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use awm_harness::contract::context::ContextAsk;
use awm_plugin_sdk::{Call, CallOpts, Context, Hub, Service, VerbError};
use paths::Paths;
use serde::Serialize;
use serde_json::{json, Value};
use sync::{Adopt, Pushed};
use tokio::sync::{Mutex as Gate, Notify};

const TOOL: &str = "loadout";
const SOURCE_NODE: &str = "mizar";
const PUSH_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a follower whose last push failed waits for the next try. The SDK offers no event
/// for a peer that becomes reachable but the catalogue file, so this covers only a failure.
const RETRY: Duration = Duration::from_secs(300);
const QUIET: Duration = Duration::from_millis(400);
/// A push is one call, and a call line is capped at 64 MiB.
const PUSH_BYTES: usize = 48 << 20;

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The source's last push to one follower.
#[derive(Clone, Serialize)]
struct Push {
    at: String,
    ok: bool,
    error: Option<String>,
    /// What the follower answered: its steps and whether it wrote.
    reply: Value,
    /// The checksum of the files that landed. Empty until a push succeeds, and again once the
    /// follower leaves the catalogue, so its return gets everything.
    #[serde(skip)]
    digest: Option<String>,
}

/// A run asked for by a caller: push to every follower, or to one, and let the push adopt.
struct Force {
    adopt: Adopt,
    only: Option<String>,
}

struct App {
    paths: Paths,
    node: String,
    source: String,
    /// Write the rendered files and the pushed ones. Off, every run only reports.
    write: bool,
    /// One render or receipt at a time.
    gate: Gate<()>,
    /// One round of pushes at a time.
    pushing: Gate<()>,
    wake: Notify,
    /// The checksum of the files this node serves, as the last run or push saw them.
    served: Mutex<String>,
    pushes: Mutex<BTreeMap<String, Push>>,
    retry: Duration,
}

impl App {
    fn new(paths: Paths, node: &str, source: &str, write: bool) -> Self {
        Self {
            paths, node: node.into(), source: source.into(), write, gate: Gate::new(()), pushing: Gate::new(()), wake: Notify::new(),
            served: Mutex::default(), pushes: Mutex::default(), retry: RETRY,
        }
    }

    fn from_env(ctx: &Context) -> Self {
        let on = |v: &str| std::env::var(v).is_ok_and(|s| matches!(s.trim(), "1" | "true" | "yes"));
        let source = std::env::var("LOADOUT_SOURCE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| SOURCE_NODE.into());
        Self::new(Paths::from_env(ctx.env()), &ctx.env().node, &source, on("LOADOUT_WRITE"))
    }

    fn is_source(&self) -> bool {
        self.node == self.source
    }

    /// The nodes this one pushes to: every other node that is connected and runs loadout.
    fn followers(&self, hub: &Hub) -> Vec<String> {
        let cat = hub.catalogue();
        cat.nodes.values().filter(|n| n.node != self.node && n.connected && n.entry(TOOL).is_some_and(|e| e.builds.iter().any(|b| b.up))).map(|n| n.node.clone()).collect()
    }

    /// Render, then, on the source, push to the followers that are due. A push goes to a follower
    /// whose last one failed or whose files are not the served ones, and to every one when forced.
    async fn run(&self, ctx: &Context, write: bool, force: Option<Force>) -> Value {
        let rendered = {
            let _one = self.gate.lock().await;
            render::reconcile(&self.paths, write)
        };
        let pushed = if self.is_source() {
            *held(&self.served) = sync::digest(&sync::manifest(&self.paths));
            self.push(ctx.hub(), force.as_ref()).await
        } else {
            vec![]
        };
        if !pushed.is_empty() || !rendered.is_empty() {
            tracing::info!("loadout: {} (writing: {write}): pushed {pushed:?}, rendered {rendered:?}", self.node);
        }
        json!({"node": self.node, "source": self.source, "writing": write, "pushed": pushed, "rendered": rendered})
    }

    async fn push(&self, hub: &Hub, force: Option<&Force>) -> Vec<Value> {
        let _round = self.pushing.lock().await;
        let here = self.followers(hub);
        let due: Vec<String> = {
            let mut pushes = held(&self.pushes);
            // A follower that left the catalogue is sent everything when it returns.
            pushes.iter_mut().filter(|(n, _)| !here.contains(n)).for_each(|(_, p)| p.digest = None);
            let served = held(&self.served).clone();
            let wanted = |n: &String| force.is_none_or(|f| f.only.as_ref().is_none_or(|o| o == n));
            here.iter().filter(|n| wanted(n)).filter(|n| force.is_some() || pushes.get(*n).and_then(|p| p.digest.as_ref()) != Some(&served)).cloned().collect()
        };
        if due.is_empty() {
            return vec![];
        }
        let files = sync::payload(&self.paths);
        let entries: Vec<_> = files.iter().map(|f| f.entry.clone()).collect();
        let digest = sync::digest(&entries);
        *held(&self.served) = digest.clone();
        let size: usize = files.iter().filter_map(|f| f.b64.as_ref()).map(String::len).sum();
        let args = json!({"entries": files, "adopt": force.map(|f| f.adopt.paths().to_vec()).unwrap_or_default()});
        let mut sends = tokio::task::JoinSet::new();
        for node in due {
            let (hub, args) = (hub.clone(), args.clone());
            sends.spawn(async move {
                let answer = if size > PUSH_BYTES {
                    Err(format!("the shared files are {size} bytes, over the {PUSH_BYTES} one push carries"))
                } else {
                    let opts = CallOpts { node: Some(node.clone()), timeout: PUSH_TIMEOUT };
                    hub.call_with(TOOL, "push", args, &opts).await.map_err(|e| format!("push to {node}: {e}"))
                };
                (node, answer)
            });
        }
        let mut out = vec![];
        while let Some(Ok((node, answer))) = sends.join_next().await {
            let at = chrono::Local::now().to_rfc3339();
            let push = match &answer {
                Ok(reply) => Push { at, ok: true, error: None, reply: reply.clone(), digest: Some(digest.clone()) },
                Err(e) => Push { at, ok: false, error: Some(e.clone()), reply: Value::Null, digest: None },
            };
            out.push(json!({"node": node, "ok": push.ok, "error": push.error, "reply": push.reply}));
            held(&self.pushes).insert(node, push);
        }
        out.sort_by_key(|o| o["node"].as_str().map(String::from));
        out
    }

    /// Each follower with whether it is reachable now and what the last push to it did.
    fn pushes_view(&self, hub: &Hub) -> Value {
        if !self.is_source() {
            return Value::Null;
        }
        let here = self.followers(hub);
        let pushes = held(&self.pushes);
        let names: BTreeSet<&String> = here.iter().chain(pushes.keys()).collect();
        Value::Object(names.into_iter().map(|n| (n.clone(), json!({"reachable": here.contains(n), "last": pushes.get(n)}))).collect())
    }

    /// Take a push from the source: plan or write the files, record what it found, render.
    async fn receive(&self, c: &Call) -> Result<Value, VerbError> {
        from_source(c, &self.node, &self.source)?;
        let pushed: Vec<Pushed> = c.req("entries")?;
        let adopt = Adopt::new(c.arg("adopt")?.unwrap_or_default());
        let _one = self.gate.lock().await;
        let outcome = sync::receive(&self.paths, pushed, self.write, &adopt);
        let shown = outcome.as_ref().map(Vec::as_slice).map_err(|e| format!("{e:#}"));
        sync::record(&self.paths, &self.source, shown.as_ref().map(|s| *s).map_err(String::as_str), self.write);
        let rendered = render::reconcile(&self.paths, self.write);
        tracing::info!("loadout: {} (writing: {}): pushed {outcome:?}, rendered {rendered:?}", self.node, self.write);
        let steps = outcome.map_err(|e| VerbError::runtime(format!("{e:#}")))?;
        Ok(json!({"node": self.node, "writing": self.write, "steps": steps, "rendered": rendered}))
    }

    /// Run on start, on a change to any folder it renders from or into, when the catalogue says a
    /// follower is there to push to, and again after a failed push.
    async fn watch(self: Arc<Self>, ctx: Context) -> anyhow::Result<()> {
        let (folders, peers) = (watch::Watch::new()?, watch::Watch::new()?);
        peers.add(&[(ctx.env().awm_dir.join("run"), &["catalogue.json"])]);
        loop {
            folders.add(&watch::folders(&self.paths));
            self.run(&ctx, self.write, None).await;
            loop {
                tokio::select! {
                    changed = folders.changed() => {
                        changed?;
                        while let Ok(more) = tokio::time::timeout(QUIET, folders.changed()).await {
                            more?;
                        }
                        break;
                    }
                    _ = self.wake.notified() => break,
                    changed = peers.changed(), if self.is_source() => {
                        changed?;
                        while let Ok(more) = tokio::time::timeout(QUIET, peers.changed()).await {
                            more?;
                        }
                        self.push(ctx.hub(), None).await;
                    }
                    _ = self.retry_wait() => {
                        self.push(ctx.hub(), None).await;
                    }
                }
            }
        }
    }

    /// Wait out the retry delay when a follower's last push failed, else never.
    async fn retry_wait(&self) {
        if self.is_source() && held(&self.pushes).values().any(|p| !p.ok) {
            tokio::time::sleep(self.retry).await;
        } else {
            std::future::pending::<()>().await;
        }
    }
}

/// A push is taken only from plugin loadout on the source node, as the gateway reports it. A
/// session is not that, even a trusted one whose call the source's loadout relays, and neither is
/// another node's loadout. The source takes none.
fn from_source(c: &Call, node: &str, source: &str) -> Result<(), VerbError> {
    let direct = c.caller_plugin() == Some(TOOL) && c.caller.node == source && c.caller.origin.is_none() && c.caller_session().is_none();
    if node != source && direct {
        Ok(())
    } else {
        Err(VerbError::permission(format!("{node} takes pushes only from plugin {TOOL} on {source}")))
    }
}

/// The private files are for plugins and trusted callers. A call through the gateway from an
/// untrusted session, such as an outside channel's, is refused.
fn gate(c: &Call) -> Result<(), VerbError> {
    if c.caller_plugin().is_some() || c.trusted() {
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
    let (a_context, a_check, a_sync, a_push, a_ready) = (app.clone(), app.clone(), app.clone(), app.clone(), app.clone());
    service
        .verb(TOOL, "context", "The text a session needs for its harness and model. A harness plugin calls it.", params(), move |c: Call| {
            let app = a_context.clone();
            async move {
                gate(&c)?;
                let ask: ContextAsk = serde_json::from_value(c.declared_args()).map_err(|e| VerbError::value(e.to_string()))?;
                Ok::<Value, VerbError>(json!(sections::context(&app.paths, &ask)))
            }
        })
        .verb(
            TOOL,
            "check",
            "What each harness really loads in a folder, with checksums: the shared sources, skills, harness and model sections, and installed hooks. On the source it also lists each follower with its last push.",
            json!([{"name": "cwd", "description": "The folder to check. Default: none, so no project files or memory."}, {"name": "model", "description": "A model id, for its sections."}]),
            move |c: Call| {
                let app = a_check.clone();
                async move {
                    gate(&c)?;
                    let node = check::Node { name: &app.node, source: &app.source, writing: app.write, pushes: app.pushes_view(c.hub()) };
                    Ok::<Value, VerbError>(check::check(&app.paths, &node, c.str_arg("cwd"), c.str_arg("model")))
                }
            },
        )
        .verb(
            TOOL,
            "sync",
            "Render the rest now and, on the source, push the shared files to every follower, or to `follower`. Reports only, unless writing is on or `write` is set. A follower writes only when its own writing is on.",
            json!([
                {"name": "write", "type": "boolean", "description": "Write this node's rendered files even when its writing is off."},
                {"name": "follower", "description": "On the source: push to this node only."},
                {"name": "adopt", "type": "array", "description": "On the source: paths, or `all`, whose version on the follower the source's replaces. The replaced copy is kept."}
            ]),
            move |c: Call| {
                let app = a_sync.clone();
                async move {
                    let adopt = Adopt::new(c.arg("adopt")?.unwrap_or_default());
                    let forced = c.arg::<bool>("write")?.unwrap_or(false) || adopt.any();
                    if forced && !c.trusted() {
                        return Err(VerbError::permission("only a trusted caller makes loadout write or adopt"));
                    }
                    if adopt.any() && !app.is_source() {
                        return Err(VerbError::value(format!("adopt runs on the source, {}, which pushes it", app.source)));
                    }
                    let force = Force { adopt, only: c.str_arg("follower").map(String::from) };
                    let (write, ctx) = (app.write || forced, c.ctx.clone());
                    // A task of its own, so that the pushes carry no session's token.
                    tokio::spawn(async move { app.run(&ctx, write, Some(force)).await }).await.map_err(|e| VerbError::runtime(e.to_string()))
                }
            },
        )
        .verb(
            TOOL,
            "push",
            "The source's shared files, with their bytes, for a follower to take. Only loadout on the source node calls it.",
            json!([
                {"name": "entries", "type": "array", "required": true, "description": "Each file: path, sha256, executable and b64."},
                {"name": "adopt", "type": "array", "description": "Paths, or `all`, whose local version the pushed one replaces."}
            ]),
            move |c: Call| {
                let app = a_push.clone();
                async move { app.receive(&c).await }
            },
        )
        .on_ready(async move {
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
    use awm_plugin_sdk::{Caller, Env, Lane};

    /// A follower of `mizar` on `altair`, writing or only reporting.
    async fn follower(tmp: &std::path::Path, own: Paths, write: bool) -> awm_plugin_sdk::TestService {
        let awm = tmp.join("awm-altair");
        let app = Arc::new(App::new(own, "altair", "mizar", write));
        serve(Service::new(Env::new("http://127.0.0.1:1", "loadout", "altair", &awm)), &app).into_test().await.unwrap()
    }

    /// The call loadout on `node` makes to a peer over an edge.
    fn edge(node: &str) -> Caller {
        Caller { node: node.into(), lane: Lane::Edge, ..Caller::default() }
    }

    fn push_args(source: &Paths) -> Value {
        json!({"entries": sync::payload(source), "adopt": []})
    }

    #[tokio::test]
    async fn a_follower_takes_the_sources_push_and_check_reports_its_own_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let (mizar, altair) = (Paths::under(&tmp.path().join("mizar")), Paths::under(&tmp.path().join("altair")));
        write_file(&mizar.global_instructions(), "global v1\n");
        write_file(&mizar.skills().join("debrief/SKILL.md"), "debrief v1\n");
        write_file(&altair.plugin.join("harness/cx.md"), "Codex tools.");
        std::fs::create_dir_all(&altair.codex).unwrap();

        // Writing is off, so a push only reports.
        let quiet = follower(tmp.path(), altair.clone(), false).await;
        let report = quiet.call_from("loadout", "push", push_args(&mizar), edge("mizar"), None).await.unwrap();
        assert_eq!(report["steps"].as_array().unwrap().len(), 2);
        assert_eq!(report["writing"], false);
        assert!(!altair.global_instructions().exists());
        let check = quiet.call("check", json!({"_caller_trust": "trusted"})).await.unwrap();
        assert_eq!((check["sync"]["wrote"].clone(), check["sync"]["source"].clone()), (json!(false), json!("mizar")));

        let svc = follower(tmp.path(), altair.clone(), true).await;
        let report = svc.call_from("loadout", "push", push_args(&mizar), edge("mizar"), None).await.unwrap();
        assert_eq!(report["steps"].as_array().unwrap().len(), 2, "{report}");
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "global v1\n");
        assert_eq!(std::fs::read_to_string(altair.codex.join("AGENTS.md")).unwrap(), "global v1\n");
        assert!(altair.codex.join("skills/debrief/SKILL.md").exists());

        write_file(&altair.global_instructions(), "edited on altair\n");
        write_file(&mizar.global_instructions(), "global v2\n");
        svc.call_from("loadout", "push", push_args(&mizar), edge("mizar"), None).await.unwrap();
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "edited on altair\n");
        let check = svc.call("check", json!({"_caller_trust": "trusted"})).await.unwrap();
        assert_eq!(check["sync"]["steps"][0], json!({"path": "CLAUDE.md", "action": "edited"}));
        assert_eq!(check["pushes"], Value::Null, "a follower pushes to no one");

        // The source's push can adopt what the follower edited.
        let adopting = json!({"entries": sync::payload(&mizar), "adopt": ["CLAUDE.md"]});
        svc.call_from("loadout", "push", adopting, edge("mizar"), None).await.unwrap();
        assert_eq!(std::fs::read_to_string(altair.global_instructions()).unwrap(), "global v2\n");

        let ask = json!({"harness": "cx", "event": "start"});
        let context = svc.call_from("cch", "context", ask.clone(), Caller::default(), None).await.unwrap();
        assert_eq!(context["text"], "Codex tools.");
        assert_eq!(context["sections"][0]["layer"], "harness");
        assert!(svc.call("context", ask.clone()).await.is_err(), "context answered an untrusted session");
        assert!(svc.call_from("social", "context", ask.clone(), Caller::default(), None).await.is_ok());
        assert!(svc.call("sync", json!({"write": true})).await.is_err(), "an untrusted caller forced a write");
        assert!(svc.call("sync", json!({"adopt": ["all"], "_caller_trust": "trusted"})).await.is_err(), "a follower adopted on its own");
    }

    #[tokio::test]
    async fn a_follower_refuses_a_push_from_any_caller_but_loadout_on_its_source() {
        let tmp = tempfile::tempdir().unwrap();
        let (mizar, altair) = (Paths::under(&tmp.path().join("mizar")), Paths::under(&tmp.path().join("altair")));
        write_file(&mizar.global_instructions(), "global v1\n");
        let svc = follower(tmp.path(), altair.clone(), true).await;
        let session = Caller { session: Some("cc01".into()), ..edge("mizar") };
        let trusted = json!({"entries": sync::payload(&mizar), "_caller_trust": "trusted"});
        let refused = [
            ("another node's loadout", svc.call_from("loadout", "push", push_args(&mizar), edge("lyra"), None).await),
            ("another plugin on the source", svc.call_from("social", "push", push_args(&mizar), edge("mizar"), None).await),
            ("a trusted session through the gateway", svc.call_as("push", trusted.clone(), session.clone(), None).await),
            ("a trusted session that the source's loadout relays", svc.call_from("loadout", "push", trusted, session, None).await),
            ("a value in the arguments naming the source", svc.call_from("loadout", "push", json!({"entries": [], "_caller_node": "mizar", "node": "mizar"}), edge("lyra"), None).await),
            ("a local caller", svc.call("push", push_args(&mizar)).await),
        ];
        for (who, got) in refused {
            assert!(got.is_err_and(|e| e.message.contains("takes pushes only from")), "{who} was not refused");
        }
        assert!(!altair.global_instructions().exists(), "a refused push wrote");
        svc.call_from("loadout", "push", push_args(&mizar), edge("mizar"), None).await.unwrap();
        assert!(altair.global_instructions().exists());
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
    async fn a_change_to_the_shared_files_reaches_the_harness_files_without_a_call() {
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

    /// The pushes the stub follower `node` has seen, and whether it answers them.
    fn follower_stub(mesh: &StubMesh, node: &str, up: Arc<std::sync::atomic::AtomicBool>) {
        mesh.tool(TOOL, node, &["push"], move |seen| {
            assert_eq!((seen.verb.as_str(), seen.plugin.as_str()), ("push", "loadout"));
            if up.load(std::sync::atomic::Ordering::SeqCst) { Ok(json!({"steps": [], "writing": false})) } else { Err("down".into()) }
        });
    }

    fn pushes_to(mesh: &StubMesh, node: &str) -> Vec<Value> {
        mesh.calls().into_iter().filter(|c| c.node == node && c.verb == "push").map(|c| c.args).collect()
    }

    #[tokio::test]
    async fn the_source_pushes_at_start_on_a_change_and_when_a_follower_comes_up_and_check_shows_each() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let (mizar, awm) = (Paths::under(&tmp.path().join("mizar")), tmp.path().join("awm"));
        write_file(&mizar.global_instructions(), "global v1\n");
        write_file(&mizar.skills().join("debrief/SKILL.md"), "debrief v1\n");
        let mesh = StubMesh::new(&awm, "mizar");
        let (altair_up, lyra_up) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        follower_stub(&mesh, "altair", altair_up);
        follower_stub(&mesh, "lyra", lyra_up.clone());
        let mut app = App::new(mizar.clone(), "mizar", "mizar", false);
        app.retry = Duration::from_millis(300);
        let app = Arc::new(app);
        let svc = serve(Service::new(Env::new("http://127.0.0.1:1", "loadout", "mizar", &awm)), &app).into_test().await.unwrap();
        tokio::spawn(app.clone().watch(svc.context()));

        // At start: every follower gets the files, with their bytes and checksums.
        until("the first pushes", || !pushes_to(&mesh, "altair").is_empty() && !pushes_to(&mesh, "lyra").is_empty()).await;
        let first = &pushes_to(&mesh, "altair")[0];
        let paths: Vec<&str> = first["entries"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap()).collect();
        assert_eq!(paths, ["CLAUDE.md", "skills/debrief/SKILL.md"]);
        assert_eq!(first["entries"][0]["sha256"], shared::sha256(b"global v1\n"));
        assert!(first["entries"][0]["b64"].as_str().is_some_and(|b| !b.is_empty()));

        // check shows each follower: the one that answered and the one that failed.
        let check = svc.call("check", json!({"_caller_trust": "trusted"})).await.unwrap();
        assert_eq!((check["pushes"]["altair"]["reachable"].clone(), check["pushes"]["altair"]["last"]["ok"].clone()), (json!(true), json!(true)));
        assert!(check["pushes"]["altair"]["last"]["at"].is_string());
        assert_eq!(check["pushes"]["lyra"]["last"]["ok"], false);
        assert!(check["pushes"]["lyra"]["last"]["error"].as_str().unwrap().contains("down"), "{check}");

        // Only the failed follower is tried again, after the retry delay, and then it is done.
        until("the retry", || pushes_to(&mesh, "lyra").len() >= 2).await;
        assert_eq!(pushes_to(&mesh, "altair").len(), 1, "a follower that has the files is not pushed again");
        lyra_up.store(true, Ordering::SeqCst);
        until("the retry that lands", || held(&app.pushes).get("lyra").is_some_and(|p| p.ok)).await;
        let tries = pushes_to(&mesh, "lyra").len();
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(pushes_to(&mesh, "lyra").len(), tries, "a landed push is not retried");

        // A change to the served files goes to every follower.
        write_file(&mizar.global_instructions(), "global v2\n");
        until("the push of the change", || pushes_to(&mesh, "altair").len() == 2 && pushes_to(&mesh, "lyra").len() == tries + 1).await;
        assert_eq!(pushes_to(&mesh, "altair")[1]["entries"][0]["sha256"], shared::sha256(b"global v2\n"));

        // A follower that comes up gets the files with no change to them.
        follower_stub(&mesh, "deneb", Arc::new(AtomicBool::new(true)));
        until("the push to the newcomer", || pushes_to(&mesh, "deneb").len() == 1).await;
        assert_eq!(pushes_to(&mesh, "deneb")[0]["entries"][0]["sha256"], shared::sha256(b"global v2\n"));
        assert_eq!(pushes_to(&mesh, "altair").len(), 2);

        // sync pushes to one follower, with an adoption, and carries no session's token.
        svc.call("sync", json!({"follower": "altair", "adopt": ["CLAUDE.md"], "_caller_trust": "trusted"})).await.unwrap();
        let forced = pushes_to(&mesh, "altair");
        assert_eq!((forced.len(), forced[2]["adopt"].clone()), (3, json!(["CLAUDE.md"])));
        assert_eq!(pushes_to(&mesh, "deneb").len(), 1);
        assert!(mesh.calls().iter().filter(|c| c.verb == "push").all(|c| c.token.is_none()), "a push carried a token");
    }
}
