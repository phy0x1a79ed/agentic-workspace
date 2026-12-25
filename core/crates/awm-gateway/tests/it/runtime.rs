//! The gateway's runtime against real spawned services: calls to absent and starting tools,
//! install hooks, the stale-env report, a peer's catalogue change and a forced restart.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use awm_gateway::config::Config;
use awm_gateway::gateway::ReloadRequest;
use awm_gateway::Gateway;
use awm_proto::{CallContext, Caller, Lane, Surface};
use serde_json::{json, Value};

struct Node {
    _dir: tempfile::TempDir,
    state: PathBuf,
    root: PathBuf,
    names: Mutex<Vec<String>>,
}

impl Node {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (state, root) = (dir.path().join(".awm"), dir.path().join("roots"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let node = Self { _dir: dir, state, root, names: Mutex::default() };
        node.config("");
        node
    }

    /// Write config.toml. Long windows keep a service that never registers from being restarted.
    fn config(&self, extra: &str) {
        let text = format!(
            "node = \"here\"\nlisten = \"127.0.0.1:0\"\nworkspace = {:?}\ncore_roots = [{:?}]\ntool_wait_s = 0.2\nreconnect_window_s = 600\nadopt_window_s = 600\n{extra}",
            self.root.parent().unwrap(),
            self.root
        );
        std::fs::write(self.state.join("config.toml"), text).unwrap();
    }

    /// A one-service plugin `name` serving tool `name`. Its service never registers, so it ignores
    /// the shutdown frame and would hold a stop for the whole grace period. It idles until
    /// [`Node::release`] touches its flag file, and exits on its own then.
    fn plugin(&self, name: &str, service_keys: &str, needs: &str) -> PathBuf {
        let dir = self.root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        self.names.lock().unwrap().push(name.into());
        let script = format!(
            "flag=\"$AWM_DIR/release-{name}\"\nrm -f \"$flag\"\nfor _ in $(seq 1200); do [ -e \"$flag\" ] && exit 0; sleep 0.05; done\n"
        );
        std::fs::write(dir.join("run.sh"), script).unwrap();
        std::fs::write(
            dir.join(awm_proto::MANIFEST_FILE),
            format!("[plugin]\nname = '{name}'\n[[service]]\nname = '{name}'\n{service_keys}[[tool]]\nname = '{name}'\nverbs = ['get']\n{needs}"),
        )
        .unwrap();
        dir
    }

    /// Let every idle service exit, ahead of a stop or a restart that would otherwise wait out
    /// the grace period.
    fn release_all(&self) {
        let names = self.names.lock().unwrap().clone();
        self.release(&names.iter().map(String::as_str).collect::<Vec<_>>());
    }

    fn release(&self, names: &[&str]) {
        for name in names {
            std::fs::write(self.state.join(format!("release-{name}")), "").unwrap();
        }
    }

    async fn open(&self) -> Arc<Gateway> {
        Gateway::open_with(&self.state, Config::load(&self.state).unwrap(), Arc::new(awm_gateway::peer::NoEdges)).await.unwrap()
    }
}

fn plugin_ctx(node: &str, plugin: &str) -> CallContext {
    CallContext {
        caller: Caller { node: node.into(), lane: Lane::Service, trust: Some("trusted".into()), ..Caller::default() },
        plugin: Some(plugin.into()),
        ..CallContext::local(node, Surface::Plugin)
    }
}

async fn until<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(v) = probe() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn pid_of(gw: &Gateway, service: &str) -> Option<i32> {
    gw.supervisor.journal.get(service).and_then(|e| e.pid)
}

fn refusal(gw: &Gateway, plugin: &str) -> Option<String> {
    gw.read_load().refused.iter().find(|r| r.plugin == plugin).map(|r| r.reason.clone())
}

fn loaded(gw: &Gateway, plugin: &str) -> bool {
    gw.read_load().plugins.iter().any(|p| p.name == plugin)
}

/// A call to a tool no table holds fails at once. A call to a tool that is in the table but not
/// up waits `tool_wait_s`, then fails with 503. A plugin calls a tool its needs do not name.
#[tokio::test]
async fn an_absent_tool_fails_at_once_and_a_starting_one_waits() {
    assert_eq!(Config::default().tool_wait_s, 10.0, "the default wait is R117 item 7's 10 s");
    let node = Node::new();
    node.plugin("slow", "", "");
    node.plugin("caller", "", "");
    let gw = node.open().await;
    let ctx = plugin_ctx(&gw.node, "caller");

    let started = Instant::now();
    let absent = gw.invoke("nobody", json!({"verb": "get"}), &ctx).await.unwrap_err();
    assert_eq!((absent.status, absent.detail.clone()), (404, json!("nobody not installed")));
    assert!(started.elapsed() < Duration::from_millis(500), "an absent tool fails at once");

    let started = Instant::now();
    let slow = gw.invoke("slow", json!({"verb": "get"}), &ctx).await.unwrap_err();
    assert_eq!(slow.status, 503, "{:?}", slow.detail);
    assert!(slow.detail.as_str().unwrap().contains("\"slow\" is not up"), "{:?}", slow.detail);
    assert!(started.elapsed() >= Duration::from_millis(150), "a starting tool is waited for");
}

/// The hook runs before the first start with its variables set, not again on an unchanged
/// stamp, and again once the folder changes. A page the hook builds is served. A plugin with no
/// `install` key runs none.
#[tokio::test]
async fn the_install_hook_runs_when_the_stamp_moves() {
    let node = Node::new();
    let dir = node.plugin("inst", "install = 'install.sh'\n", "[[page]]\nname = 'inst'\ndir = 'www'\n");
    std::fs::write(
        dir.join("install.sh"),
        "echo \"$AWM_PLUGIN $AWM_NODE_NAME $PWD\" >> \"$AWM_DIR/hook.log\"\nrm -rf www\nmkdir www\necho hi > www/index.html\n# pip install -e \"$AWM/../core/sdk/9.9.9/pkg\"\n",
    )
    .unwrap();
    // The SDK the hook pins, under the workspace and outside the plugin's folder.
    let sdk = node.root.parent().unwrap().join("core/sdk/9.9.9/pkg");
    std::fs::create_dir_all(&sdk).unwrap();
    std::fs::write(sdk.join("pyproject.toml"), "v1").unwrap();
    let plain = node.plugin("plain", "", "");
    std::fs::write(plain.join("install.sh"), "touch \"$AWM_DIR/plain-ran\"\n").unwrap();
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;

    let runs = || std::fs::read_to_string(node.state.join("hook.log")).unwrap_or_default().lines().count();
    until("the first spawn", || pid_of(&gw, "inst")).await;
    assert_eq!(runs(), 1);
    let line = std::fs::read_to_string(node.state.join("hook.log")).unwrap();
    assert_eq!(line.trim(), format!("inst here {}", dir.canonicalize().unwrap().display()));
    assert!(awm_gateway::hooks::stamp_path(&gw.state, "inst").is_file());
    assert!(gw.page_dir("inst", "inst").is_some(), "the page the hook built is served");

    let first = pid_of(&gw, "inst");
    node.release_all();
    gw.reload(&ReloadRequest { restart: vec!["inst".into()], force: false }).await.unwrap();
    until("the restart", || pid_of(&gw, "inst").filter(|p| Some(*p) != first)).await;
    assert_eq!(runs(), 1, "an unchanged stamp runs no hook");

    std::fs::write(dir.join("new-file"), "x").unwrap();
    let second = pid_of(&gw, "inst");
    node.release_all();
    gw.reload(&ReloadRequest { restart: vec!["inst".into()], force: false }).await.unwrap();
    until("the second restart", || pid_of(&gw, "inst").filter(|p| Some(*p) != second)).await;
    assert_eq!(runs(), 2, "a moved stamp runs the hook again");

    std::fs::write(sdk.join("pyproject.toml"), "v2 with a new dependency").unwrap();
    let third = pid_of(&gw, "inst");
    node.release_all();
    gw.reload(&ReloadRequest { restart: vec!["inst".into()], force: false }).await.unwrap();
    until("the third restart", || pid_of(&gw, "inst").filter(|p| Some(*p) != third)).await;
    assert_eq!(runs(), 3, "a change to the SDK the hook pins runs it again");
    assert!(!node.state.join("plain-ran").exists(), "no install key, no install step");
    node.release_all();
    awm_gateway::supervisor::stop_all(&gw).await;
}

/// A reload that makes a running local service `[[external]]` stops its child and leaves it down.
#[tokio::test]
async fn a_reload_that_makes_a_service_external_stops_its_child() {
    let node = Node::new();
    node.plugin("moving", "", "");
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;
    let pid = until("the spawn", || pid_of(&gw, "moving")).await;

    node.config("[[external]]\nservice = \"moving\"\n");
    let report = gw.reload(&ReloadRequest::default()).await.unwrap();
    assert_eq!(report["stopped"], json!(["moving"]));
    assert_eq!(report["started"], json!([]));
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "the local child is gone");
    assert_eq!(pid_of(&gw, "moving"), None, "nothing respawns it");
    node.release_all();
    awm_gateway::supervisor::stop_all(&gw).await;
}

/// An `[[external]]` plugin's hook runs in the gateway, and its registered service then hears
/// `shutdown` so its own unit respawns it. An unchanged stamp runs no hook and sends nothing; a
/// restart sends `shutdown` without a hook; a failed hook refuses the plugin.
#[tokio::test]
async fn an_external_plugins_hook_runs_in_the_gateway_then_restarts_it() {
    let node = Node::new();
    let dir = node.plugin("ext", "install = 'install.sh'\n", "");
    std::fs::write(dir.join("install.sh"), "sleep 0.3\necho ran >> \"$AWM_DIR/hook.log\"\n").unwrap();
    node.config("[[external]]\nservice = \"ext\"\n");
    let gw = node.open().await;
    let id = gw.hub.register("ext", "ext", None, None, Default::default()).unwrap();
    let awm_gateway::hub::Claim::Claimed { mut rx, .. } = gw.hub.claim(&id) else { panic!("claim") };
    let runs = || std::fs::read_to_string(node.state.join("hook.log")).unwrap_or_default().lines().count();
    let shutdowns = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<String>| {
        std::iter::from_fn(|| rx.try_recv().ok()).filter(|f| f.contains("shutdown")).count()
    };
    let installing = |gw: &Gateway| gw.services_view(&Caller::default()).as_array().unwrap().iter().any(|r| r["installing"] == json!(true));

    awm_gateway::supervisor::start_all(&gw, false).await;
    assert!(installing(&gw), "the flag is up before the hook ends");
    until("the install", || (!installing(&gw)).then_some(())).await;
    assert_eq!((runs(), shutdowns(&mut rx)), (1, 1));
    assert!(awm_gateway::hooks::stamp_path(&gw.state, "ext").is_file());
    assert_eq!(pid_of(&gw, "ext"), None, "the gateway never spawns it");

    gw.reload(&ReloadRequest::default()).await.unwrap();
    until("the no-op", || (!installing(&gw)).then_some(())).await;
    assert_eq!((runs(), shutdowns(&mut rx)), (1, 0), "an unchanged stamp runs no hook");

    let report = gw.reload(&ReloadRequest { restart: vec!["ext".into()], force: false }).await.unwrap();
    assert_eq!(report["stopped"], json!([]), "the restart waits for the hook");
    until("the restart", || (!installing(&gw)).then_some(())).await;
    assert_eq!((runs(), shutdowns(&mut rx)), (1, 1), "a restart sends shutdown without a hook");

    std::fs::write(dir.join("new-file"), "x").unwrap();
    gw.reload(&ReloadRequest::default()).await.unwrap();
    until("the reinstall", || (!installing(&gw)).then_some(())).await;
    assert_eq!((runs(), shutdowns(&mut rx)), (2, 1), "a moved stamp reinstalls and restarts");

    std::fs::write(dir.join("install.sh"), "echo boom >&2\nexit 1\n").unwrap();
    gw.reload(&ReloadRequest::default()).await.unwrap();
    let reason = until("the refusal", || refusal(&gw, "ext")).await;
    assert!(reason.contains("boom"), "{reason}");
    assert_eq!(shutdowns(&mut rx), 0, "a failed hook leaves the old service up");
}

/// A failed hook refuses its plugin alone, names its last output, and cascades to the plugins
/// that need its tool. A restart that names it runs the hook again.
#[tokio::test]
async fn a_failed_install_hook_refuses_its_plugin_and_dependents() {
    let node = Node::new();
    let dir = node.plugin("broken", "install = 'install.sh'\n", "");
    std::fs::write(dir.join("install.sh"), "echo first line\necho boom >&2\nexit 3\n").unwrap();
    let dependent = node.plugin("dependent", "", "[[calls]]\ntool = 'broken'\nverbs = ['get']\n");
    // It starts before the hook failure refuses it, then is stopped; exiting at once spares the grace wait.
    std::fs::write(dependent.join("run.sh"), "exit 0\n").unwrap();
    node.plugin("bystander", "", "");
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;

    let reason = until("the refusal", || refusal(&gw, "broken")).await;
    assert!(reason.contains("install hook") && reason.contains("boom") && reason.contains("first line"), "{reason}");
    let cascaded = until("the cascade", || refusal(&gw, "dependent")).await;
    assert!(cascaded.contains("\"broken\""), "{cascaded}");
    assert!(pid_of(&gw, "broken").is_none(), "a refused plugin never spawns");
    until("the bystander", || pid_of(&gw, "bystander")).await;
    assert!(!awm_gateway::hooks::stamp_path(&gw.state, "broken").exists());

    gw.reload(&ReloadRequest::default()).await.unwrap();
    assert!(refusal(&gw, "broken").is_some(), "a plain reload keeps the refusal while the folder is unchanged");

    std::fs::write(dir.join("install.sh"), "exit 0\n").unwrap();
    gw.reload(&ReloadRequest::default()).await.unwrap();
    until("the fixed plugin", || pid_of(&gw, "broken")).await;
    assert!(loaded(&gw, "broken"));
    node.release_all();
    awm_gateway::supervisor::stop_all(&gw).await;
}

/// `stale_env` names a running plugin whose `[env]` is older than the config's, spawned or adopted.
#[tokio::test]
async fn stale_env_judges_spawned_and_adopted_plugins() {
    let node = Node::new();
    node.config("[env]\nFLAVOUR = \"one\"\n");
    node.plugin("idle", "", "");
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;
    let pid = until("the spawn", || pid_of(&gw, "idle")).await;

    let report = gw.reload(&ReloadRequest::default()).await.unwrap();
    assert_eq!(report["stale_env"], json!([]), "{report}");
    node.config("[env]\nFLAVOUR = \"two\"\n");
    let report = gw.reload(&ReloadRequest::default()).await.unwrap();
    assert_eq!(report["stale_env"], json!(["idle"]), "{report}");

    // A gateway restart: the service runs on, and the next gateway adopts it.
    awm_gateway::supervisor::leave_running(&gw);
    node.config("[env]\nFLAVOUR = \"one\"\n");
    let next = node.open().await;
    awm_gateway::supervisor::start_all(&next, false).await;
    assert_eq!(pid_of(&next, "idle"), Some(pid), "the live process is adopted");
    until("the adopted env", || next.supervisor.env_of_running().contains_key("idle").then_some(())).await;
    let report = next.reload(&ReloadRequest::default()).await.unwrap();
    assert_eq!(report["stale_env"], json!([]), "{report}");
    node.config("[env]\nFLAVOUR = \"three\"\n");
    let report = next.reload(&ReloadRequest::default()).await.unwrap();
    assert_eq!(report["stale_env"], json!(["idle"]), "an adopted process carries its spawn env: {report}");
    node.release_all();
    awm_gateway::supervisor::stop_all(&next).await;
}

/// A node whose exclusive plugin `idle` runs build v1.
fn exclusive_node() -> (Node, PathBuf, awm_gateway::builds::Builds) {
    let node = Node::new();
    let dir = node.plugin("idle", "", "");
    let path = dir.join(awm_proto::MANIFEST_FILE);
    let manifest = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, manifest.replacen("\n[[service]]", "\nexclusive = true\n[[service]]", 1)).unwrap();
    let builds = awm_gateway::builds::Builds::open(&node.state);
    builds.install("idle", "v1", &dir).unwrap();
    (node, dir, builds)
}

/// The old build stops before the new one starts, so two never compete for one port.
#[tokio::test]
async fn a_restart_replaces_the_old_build_of_an_exclusive_plugin() {
    let (node, dir, builds) = exclusive_node();
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;
    let old = until("the first build", || pid_of(&gw, "idle")).await;

    awm_gateway::supervisor::leave_running(&gw);
    builds.install("idle", "v2", &dir).unwrap();
    let next = node.open().await;
    awm_gateway::supervisor::start_all(&next, false).await;
    until("the new build", || pid_of(&next, "idle.experimental")).await;
    assert!(!awm_gateway::survival::group_alive(old), "the old build is gone before the new one starts");
    node.release_all();
    awm_gateway::supervisor::stop_all(&next).await;
}

#[tokio::test]
async fn a_restart_adopts_a_running_experimental_build() {
    let (node, dir, builds) = exclusive_node();
    builds.install("idle", "v2", &dir).unwrap();
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;
    let pid = until("the spawn", || pid_of(&gw, "idle.experimental")).await;
    let proxy = gw.egress.port_of("idle").unwrap();

    awm_gateway::supervisor::leave_running(&gw);
    until("the old proxy closed", || std::net::TcpListener::bind(("127.0.0.1", proxy)).ok().map(drop)).await;
    let next = node.open().await;
    awm_gateway::supervisor::start_all(&next, false).await;
    assert_eq!(pid_of(&next, "idle.experimental"), Some(pid), "the live process is adopted");
    node.release_all();
    awm_gateway::supervisor::stop_all(&next).await;
}

/// A deploy gives up on a tripped service, so a breaker that tripped on the old build must not
/// read as the new build's.
#[tokio::test]
async fn a_service_row_shows_the_breaker_of_the_build_it_runs() {
    for (broken, want) in [("idle", false), ("idle.experimental", true)] {
        let (node, dir, builds) = exclusive_node();
        builds.install("idle", "v2", &dir).unwrap();
        let services = json!({broken: {"tripped": true, "exits": []}});
        std::fs::write(node.state.join("services.json"), json!({"boot_id": "old-boot", "services": services}).to_string()).unwrap();
        let gw = node.open().await;
        let rows = gw.services_view(&Caller::default());
        let row = rows.as_array().unwrap().iter().find(|r| r["name"] == "idle").unwrap();
        assert_eq!(row["tripped"], json!(want), "{broken}: {row}");
    }
}

/// An exclusive plugin's own unit registers by the plain service name, whichever build is active,
/// and a call still reaches it.
#[tokio::test]
async fn an_external_exclusive_service_answers_calls_on_a_new_build() {
    let (node, dir, builds) = exclusive_node();
    node.config("[[external]]\nservice = \"idle\"\n");
    builds.install("idle", "v2", &dir).unwrap();
    let gw = node.open().await;
    let path = node.state.join("idle.sock");
    let socket = tokio::net::UnixListener::bind(&path).unwrap();
    let mesh = awm_gateway::hub::MeshReg { socket: Some(path.display().to_string()), ..Default::default() };
    let id = gw.hub.register("idle", "idle", None, None, mesh).unwrap();
    let awm_gateway::hub::Claim::Claimed { .. } = gw.hub.claim(&id) else { panic!("claim") };
    let (tools, drop_unbound) = gw.bindings("idle");
    gw.hub.ready("idle", &json!({"functions": [{"name": "get"}]}), &tools, drop_unbound);

    let ctx = plugin_ctx("here", "idle");
    let call = gw.invoke("idle", json!({"verb": "get", "args": {}}), &ctx);
    let (answer, reached) = tokio::join!(call, tokio::time::timeout(Duration::from_secs(5), async { socket.accept().await.map(drop) }));
    assert!(reached.is_ok(), "the call never reached the service: {answer:?}");
}

/// An adopted process keeps the egress proxy it was spawned with: the next gateway serves the
/// journaled port, or respawns the process when it cannot.
#[tokio::test]
async fn adoption_keeps_the_egress_port() {
    let proxy_of = |pid: i32| -> u16 {
        let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let line = env.split(|b| *b == 0).find(|kv| kv.starts_with(b"HTTPS_PROXY=http://127.0.0.1:")).expect("HTTPS_PROXY in the spawn env");
        std::str::from_utf8(&line[b"HTTPS_PROXY=http://127.0.0.1:".len()..]).unwrap().parse().unwrap()
    };
    let node = Node::new();
    node.plugin("idle", "", "");
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;
    let pid = until("the spawn", || pid_of(&gw, "idle")).await;
    let proxy = proxy_of(pid);
    let addr = ("127.0.0.1", proxy);

    awm_gateway::supervisor::leave_running(&gw);
    until("the old proxy closed", || std::net::TcpListener::bind(addr).ok().map(drop)).await;
    let next = node.open().await;
    awm_gateway::supervisor::start_all(&next, false).await;
    assert_eq!(pid_of(&next, "idle"), Some(pid), "the live process is adopted");
    assert_eq!(next.egress.port_of("idle"), Some(proxy), "the adopting gateway serves the spawn's port");
    assert!(std::net::TcpStream::connect(addr).is_ok(), "the adopted process's proxy answers");

    // The port is taken while no gateway runs: the next gateway respawns rather than adopt a
    // process whose proxy it cannot serve.
    awm_gateway::supervisor::leave_running(&next);
    let squatter = until("the port free to squat", || std::net::TcpListener::bind(addr).ok()).await;
    let last = node.open().await;
    awm_gateway::supervisor::start_all(&last, false).await;
    let respawned = until("the respawn", || pid_of(&last, "idle").filter(|p| *p != pid)).await;
    assert_ne!(proxy_of(respawned), proxy, "the respawn gets a port this gateway serves");
    drop(squatter);
    node.release_all();
    awm_gateway::supervisor::stop_all(&last).await;
}

/// A peer's catalogue starts the plugins whose calls now resolve and stops those whose calls
/// broke. It reads no config and no new folder, and restarts nothing else.
#[tokio::test]
async fn a_peer_catalogue_re_resolves_calls_only() {
    let node = Node::new();
    node.plugin("dep", "", "[[calls]]\ntool = 'remote'\nverbs = ['get']\n");
    node.plugin("steady", "", "");
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;
    let steady = until("steady", || pid_of(&gw, "steady")).await;
    assert!(refusal(&gw, "dep").is_some_and(|r| r.contains("\"remote\"")));

    node.plugin("fresh", "", "");
    node.config("[env]\nUNREAD = \"yes\"\n");
    let far = |tools: Value| serde_json::from_value(json!({"node": "far", "connected": true, "entries": tools})).unwrap();
    let remote = json!([{"tool": "remote", "plugin": "remote", "service": "remote",
                         "verbs": [{"name": "get", "level": "public"}], "builds": []}]);
    assert!(gw.catalogue.set_peer("far", far(remote)));
    let report = gw.reload_needs().await.unwrap();
    assert_eq!(report["started"], json!(["dep"]), "{report}");
    until("dep", || pid_of(&gw, "dep")).await;
    assert!(!loaded(&gw, "fresh"), "a new folder waits for a reload");
    assert!(gw.cfg().env.is_empty(), "the config is not read again");
    assert_eq!(pid_of(&gw, "steady"), Some(steady), "steady keeps its process");

    node.release(&["dep"]);
    assert!(gw.catalogue.set_peer("far", far(json!([]))));
    let report = gw.reload_needs().await.unwrap();
    assert_eq!(report["stopped"], json!(["dep"]), "{report}");
    assert!(refusal(&gw, "dep").is_some());
    assert_eq!(pid_of(&gw, "steady"), Some(steady));
    node.release_all();
    awm_gateway::supervisor::stop_all(&gw).await;
}

/// A tripped breaker keeps a plain restart down. `force` passes it.
#[tokio::test]
async fn a_forced_restart_passes_a_tripped_breaker() {
    let node = Node::new();
    node.plugin("crashy", "", "");
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    std::fs::write(
        node.state.join("services.json"),
        json!({"boot_id": boot.trim(), "services": {"crashy": {"tripped": true, "exits": []}}}).to_string(),
    )
    .unwrap();
    let gw = node.open().await;
    awm_gateway::supervisor::start_all(&gw, false).await;
    assert!(gw.supervisor.failed().contains(&"crashy".to_string()));

    let restart = |force| ReloadRequest { restart: vec!["crashy".into()], force };
    gw.reload(&restart(false)).await.unwrap();
    assert!(pid_of(&gw, "crashy").is_none(), "a plain restart leaves a tripped plugin down");

    gw.reload(&restart(true)).await.unwrap();
    until("the forced start", || pid_of(&gw, "crashy")).await;
    assert!(!gw.supervisor.journal.tripped("crashy"));
    node.release_all();
    awm_gateway::supervisor::stop_all(&gw).await;
}

/// A mount's response passes through chunk by chunk: the first event reaches the client while
/// the service still holds the second.
#[tokio::test]
async fn a_mount_streams_its_response() {
    use axum::body::Body;
    use tokio::sync::Notify;

    let release = Arc::new(Notify::new());
    let held = release.clone();
    let upstream = axum::Router::new().route(
        "/events",
        axum::routing::get(move || {
            let held = held.clone();
            async move {
                let events = futures_util::stream::unfold(0, move |n| {
                    let held = held.clone();
                    async move {
                        match n {
                            0 => Some((Ok::<_, std::io::Error>("data: one\n\n"), 1)),
                            1 => {
                                held.notified().await;
                                Some((Ok("data: two\n\n"), 2))
                            }
                            _ => None,
                        }
                    }
                });
                ([("content-type", "text/event-stream")], Body::from_stream(events))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mount = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, upstream).await });

    let node = Node::new();
    let gw = node.open().await;
    let id = gw.hub.register("sse", "sse", None, Some(mount), Default::default()).unwrap();
    let _claim = gw.hub.claim(&id);
    gw.hub.ready("sse", &json!({"functions": []}), &["sse".to_string()], false);
    tokio::spawn(awm_gateway::server::serve(gw.clone()));
    let url = until("the listener", || gw.url.get().cloned()).await;

    let mut resp = reqwest::get(format!("{url}/s/sse/events")).await.unwrap();
    assert_eq!(resp.headers()["content-type"], "text/event-stream");
    let first = tokio::time::timeout(Duration::from_secs(5), resp.chunk()).await.expect("the first event is held back");
    assert_eq!(first.unwrap().unwrap(), "data: one\n\n");
    release.notify_one();
    let second = tokio::time::timeout(Duration::from_secs(5), resp.chunk()).await.unwrap();
    assert_eq!(second.unwrap().unwrap(), "data: two\n\n");
}

/// A page answers from its own folder only: `Path::join` drops the folder for an absolute path.
#[tokio::test]
async fn a_page_path_stays_in_the_pages_folder() {
    let node = Node::new();
    let dir = node.plugin("site", "", "[[page]]\nname = 'main'\ndir = 'www'\n");
    std::fs::create_dir_all(dir.join("www")).unwrap();
    std::fs::write(dir.join("www/index.html"), "entry").unwrap();
    std::fs::write(dir.join("www/app.js"), "go()").unwrap();
    let secret = node.state.join("secret.txt");
    std::fs::write(&secret, "secret").unwrap();
    let secret = secret.display().to_string();
    let gw = node.open().await;
    tokio::spawn(awm_gateway::server::serve(gw.clone()));
    let url = until("the listener", || gw.url.get().cloned()).await;
    for (path, status) in [("app.js".to_string(), 200), ("some/route".into(), 200), (secret.clone(), 400), (secret.replace('/', "%2F"), 400), ("a%2F..%2F..%2Fplugin.toml".into(), 400)] {
        let resp = reqwest::get(format!("{url}/p/site/main/{path}")).await.unwrap();
        assert_eq!(resp.status().as_u16(), status, "{path}");
        assert_ne!(resp.text().await.unwrap(), "secret", "{path}");
    }
}

/// A connection from another Unix account reaches nothing on the main listener, unless it sends a
/// service token or opens a socket of an `[[external]]` service that registered with its token.
#[tokio::test]
async fn another_account_is_refused_unless_a_service_proves_itself() {
    use awm_gateway::loopback::{own_uid, Peer};
    use axum::extract::connect_info::MockConnectInfo;

    let node = Node::new();
    let token_file = node.state.join("ext.token");
    std::fs::write(&token_file, "s3cret\n").unwrap();
    node.config(&format!("[[external]]\nservice = \"ext\"\ntoken_file = {token_file:?}\n"));
    let gw = node.open().await;
    let app = awm_gateway::server::router(gw.clone()).layer(MockConnectInfo(Peer { uid: Some(own_uid() + 1) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let http = reqwest::Client::new();
    let gated = |resp: reqwest::Response| async move {
        let status = resp.status().as_u16();
        (status, status == 403 && resp.text().await.unwrap().contains("not this gateway's account"))
    };
    let register = |name: &'static str, token: &'static str| {
        http.post(format!("{url}/hub/service/register")).header("X-Awm-Service-Token", token).json(&json!({"name": name})).send()
    };

    assert_eq!(gated(http.get(format!("{url}/status")).send().await.unwrap()).await, (403, true));
    let invoke = http.post(format!("{url}/invoke")).json(&json!({"name": "gateway", "args": {}})).send().await.unwrap();
    assert_eq!(gated(invoke).await, (403, true), "no pid header makes it the host");
    assert_eq!(gated(register("ext", "wrong").await.unwrap()).await, (403, true));
    assert_eq!(gated(register("other", "s3cret").await.unwrap()).await, (403, false), "one service's token registers no other");

    let resp = register("ext", "s3cret").await.unwrap();
    assert_eq!(resp.status(), 200);
    let id = resp.json::<Value>().await.unwrap()["service_id"].as_str().unwrap().to_string();
    let control = |id: String| http.get(format!("{url}/hub/service/control/{id}")).send();
    assert_eq!(gated(control(id).await.unwrap()).await.1, false, "the registered service reaches its control socket");
    assert_eq!(gated(control("nope".into()).await.unwrap()).await, (403, true));
    let status = http.get(format!("{url}/status")).header("X-Awm-Service-Token", "s3cret").send().await.unwrap();
    assert_eq!(status.status(), 200, "a token passes as its service");
}

/// A reader keeps a snapshot, not the lock: a reload's write never queues behind it, so a reader
/// that reads again cannot wedge every worker (seen on mizar, 2026-12-13).
#[tokio::test]
async fn a_held_load_snapshot_never_blocks_a_reload() {
    let node = Node::new();
    node.plugin("one", "", "");
    let gw = node.open().await;
    let held = gw.read_load();
    assert!(gw.load.try_write().is_ok(), "a held read_load() still holds the load lock");
    assert!(gw.tools().contains_key("one") && held.plugins.iter().any(|p| p.name == "one"));
}

/// A tool whose service this node's profiles leave off is a peer's: listing it here would take
/// every call that names no node (channel's relay on a member node, 2026-12-13).
#[tokio::test]
async fn a_service_off_by_profile_lists_no_local_tool() {
    let node = Node::new();
    node.plugin("hosted", "profiles = ['relay-host']\n", "");
    node.plugin("one", "", "");
    let gw = node.open().await;
    let local = |tool: &str| gw.catalogue.files().nodes["here"].entries.iter().any(|e| e.tool == tool);
    assert!(local("one") && !local("hosted"));
}
