//! The standby pairing (fleet.md R139), on every gateway. One node of the pair restarts. Its
//! partner holds a session that answers Tony, watches the node, sends Wake-on-LAN when it stays
//! down past its deadline, and ends the hold once the node's boot routine releases it. A node
//! that stops answering with no handover gets the same hold, so a crash or a power cut is
//! covered too.
//!
//! `<AWM_DIR>/wake.toml`, which the cloud project's wake_node role writes, names the partner
//! and the wake table. Each hold is recorded in `<AWM_DIR>/wake/standby.json` on the holding
//! node.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use std::sync::Arc;

use awm_proto::WsMsg;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::gateway::{ApiError, Gateway};
use crate::peer::WsPipe;

/// The stream a gateway opens on its partner for `standby_take` and `standby_release`.
pub const PEER_PATH: &str = "/hub/standby";
/// The verbs a partner may ask for over [`PEER_PATH`], each for itself only.
pub const PEER_VERBS: [&str; 2] = ["standby_take", "standby_release"];
/// Consecutive failed probes of the partner, one per watchdog tick, before an unplanned hold.
pub const UNPLANNED_AFTER: u32 = 4;
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
const REFLECTION: &str = "reflection";
const WOL_PORT: u16 = 9;
const LIMITED_BROADCAST: &str = "255.255.255.255";

#[derive(Debug)]
pub struct Refused(pub String);

#[derive(Clone, Debug, Deserialize)]
pub struct Target {
    pub mac: String,
    pub broadcast: String,
    pub probe_host: String,
    #[serde(default = "ssh_port")]
    pub probe_port: u16,
    #[serde(default)]
    pub wakers: Vec<String>,
}

fn ssh_port() -> u16 {
    22
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Pairing {
    pub partner: Option<String>,
    pub deadline_s: f64,
    pub rewake_every_s: f64,
    pub rewake_max: u32,
    pub reboot_command: Vec<String>,
    pub session_project: String,
    pub session_scope: String,
}

impl Default for Pairing {
    fn default() -> Self {
        Pairing {
            partner: None,
            deadline_s: 300.0,
            rewake_every_s: 120.0,
            rewake_max: 3,
            reboot_command: vec!["systemctl".into(), "reboot".into()],
            session_project: "awm".into(),
            session_scope: "standby".into(),
        }
    }
}

/// `wake.toml`.
#[derive(Clone, Debug, Deserialize)]
pub struct Table {
    pub node: String,
    #[serde(default)]
    pub targets: BTreeMap<String, Target>,
    #[serde(default)]
    pub standby: Pairing,
}

impl Table {
    pub fn path(state: &Path) -> PathBuf {
        state.join("wake.toml")
    }

    pub fn load(state: &Path) -> Result<Table, Refused> {
        let path = Table::path(state);
        let text = std::fs::read_to_string(&path).map_err(|e| Refused(format!("{}: {e}; the cloud project's wake_node role writes it", path.display())))?;
        Table::parse(&text).map_err(|e| Refused(format!("{}: {e}", path.display())))
    }

    pub fn parse(text: &str) -> Result<Table, String> {
        let table: Table = toml::from_str(text).map_err(|e| e.to_string())?;
        if let Some((name, t)) = table.targets.iter().find(|(_, t)| mac_bytes(&t.mac).is_none()) {
            return Err(format!("target {name}: `{}` is not a MAC address", t.mac));
        }
        if let Some(p) = table.standby.partner.as_ref().filter(|p| !table.targets.contains_key(*p)) {
            return Err(format!("standby partner {p} has no wake target entry"));
        }
        Ok(table)
    }

    /// Why this node may not wake `name`, or None when it may.
    pub fn refusal(&self, name: &str) -> Option<String> {
        if name == self.node {
            return Some(format!("{} cannot wake itself", self.node));
        }
        let Some(t) = self.targets.get(name) else { return Some(format!("{} has no wake entry for `{name}`", self.node)) };
        if !t.wakers.contains(&self.node) {
            let allowed = if t.wakers.is_empty() { "nobody".to_string() } else { t.wakers.join(", ") };
            return Some(format!("{} may not wake {name}; its wakers are {allowed} (fleet.md R139)", self.node));
        }
        None
    }

    fn partner(&self) -> Result<&str, Refused> {
        self.standby.partner.as_deref().ok_or_else(|| Refused(format!("{} has no standby partner in wake.toml", self.node)))
    }
}

fn mac_bytes(mac: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = mac.split([':', '-']).collect();
    let mut out = [0u8; 6];
    if parts.len() != 6 {
        return None;
    }
    for (b, p) in out.iter_mut().zip(parts) {
        *b = (p.len() == 2).then(|| u8::from_str_radix(p, 16).ok()).flatten()?;
    }
    Some(out)
}

/// The Wake-on-LAN packet: six 0xff, then the MAC sixteen times.
pub fn packet(mac: &str) -> Option<Vec<u8>> {
    let mac = mac_bytes(mac)?;
    Some([0xffu8; 6].into_iter().chain(mac.iter().copied().cycle().take(96)).collect())
}

/// Send the packet to the target's subnet broadcast and the limited broadcast. Needs no root.
pub fn send_wol(target: &Target) -> Vec<String> {
    let (Some(data), Ok(sock)) = (packet(&target.mac), std::net::UdpSocket::bind("0.0.0.0:0")) else { return vec![] };
    if sock.set_broadcast(true).is_err() {
        return vec![];
    }
    let mut addrs = vec![target.broadcast.clone()];
    if target.broadcast != LIMITED_BROADCAST {
        addrs.push(LIMITED_BROADCAST.into());
    }
    addrs.into_iter().filter(|a| sock.send_to(&data, (a.as_str(), WOL_PORT)).is_ok()).collect()
}

/// Whether `host` answers a TCP connect on `port` within 3 s.
pub async fn answers(host: &str, port: u16) -> bool {
    matches!(tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect((host, port))).await, Ok(Ok(_)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HoldState {
    Holding,
    Released,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hold {
    pub down: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub planned: bool,
    pub state: HoldState,
    pub taken_at: f64,
    pub deadline_at: f64,
    pub session_id: String,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub rewakes: u32,
    #[serde(default)]
    pub last_rewake_at: Option<f64>,
    #[serde(default)]
    pub up_seen_at: Option<f64>,
    #[serde(default)]
    pub nagged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<Value>,
}

impl Hold {
    fn public(&self) -> Value {
        json!({"down": self.down, "state": self.state, "planned": self.planned, "reason": self.reason, "session_id": self.session_id,
               "link": self.link, "taken_at": self.taken_at, "deadline_at": self.deadline_at, "rewakes": self.rewakes})
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Book {
    #[serde(default)]
    pub holds: BTreeMap<String, Hold>,
    #[serde(default)]
    pub misses: BTreeMap<String, u32>,
}

/// `standby.json`, written whole through a rename.
pub struct Store(pub PathBuf);

impl Store {
    pub fn of(state: &Path) -> Store {
        Store(state.join("wake").join("standby.json"))
    }

    pub fn load(&self) -> Book {
        std::fs::read_to_string(&self.0).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, book: &Book) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(self.0.parent().expect("under wake"))?;
            let tmp = self.0.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(book).expect("json"))?;
            std::fs::rename(&tmp, &self.0)
        };
        if let Err(e) = write() {
            tracing::error!("standby: {} not written: {e}", self.0.display());
        }
    }

    pub fn status(&self) -> Value {
        let book = self.load();
        json!({"holds": book.holds.values().map(Hold::public).collect::<Vec<_>>(), "misses": book.misses})
    }
}

/// What the pairing does outside its own files: the gateway, or a test's fake.
pub trait Effects: Sync {
    /// Call a tool on this node.
    fn call(&self, tool: &str, verb: &str, args: Value) -> impl Future<Output = Result<Value, String>>;
    /// Call `standby_take` or `standby_release` on the partner's gateway.
    fn partner_call(&self, partner: &str, verb: &str, args: Value) -> impl Future<Output = Result<Value, String>>;
    /// The tool of each harness provider on this node.
    fn harnesses(&self) -> Vec<String>;
    fn probe(&self, host: &str, port: u16) -> impl Future<Output = bool>;
    fn wake(&self, target: &Target) -> Vec<String>;
    fn reboot(&self, argv: &[String]);
    fn now(&self) -> f64;
}

pub fn brief(table: &Table, down: &str, reason: &str, deadline_at: f64, planned: bool) -> String {
    let node = &table.node;
    let when = chrono::DateTime::from_timestamp(deadline_at as i64, 0)
        .map(|t| t.with_timezone(&chrono::FixedOffset::west_opt(7 * 3600).expect("offset")).format("%H:%M (UTC-7)").to_string())
        .unwrap_or_default();
    let cause = if planned {
        format!("{down} is restarting on purpose: {reason}.")
    } else {
        format!("{down} stopped answering with no handover: {reason}.")
    };
    format!(
        "You are the standby on {node} for {down} (fleet.md R139). {cause}\n\
         1. Tony reaches you through this session's Remote Control link. Answer him from {node}. Nothing on {down} is reachable \
         while it is down: its sessions, its tethers and its ssh routes wait for it.\n\
         2. The gateway on {node} watches {down}. It sends Wake-on-LAN if {down} is still down at {when}, and tells you each time. \
         `awm gateway standby-status` shows the hold.\n\
         3. When {down} boots, its harness revives its pinned jobs and its gateway releases this hold. The release arrives here as \
         a message with the revive report.\n\
         4. On the release, tell Tony what came back and what failed, in one short message. Then stop this session with reflection stop.\n\
         5. If {down} stays down after the wakes, tell Tony and keep answering him. Do not try to repair {down} from here."
    )
}

/// Hold the standby for `down`. Only the configured partner may hand over. A hold already open
/// is kept, with the later of the two deadlines.
pub async fn take(table: &Table, store: &Store, fx: &impl Effects, down: &str, reason: &str, expect_down_s: Option<f64>, planned: bool) -> Result<Value, Refused> {
    if table.standby.partner.as_deref() != Some(down) {
        return Err(Refused(format!("{} is standby only for {}, not {down}", table.node, table.standby.partner.as_deref().unwrap_or("nobody"))));
    }
    let t = fx.now();
    let deadline_at = t + expect_down_s.unwrap_or(0.0).max(table.standby.deadline_s);
    let mut book = store.load();
    if let Some(held) = book.holds.get_mut(down).filter(|h| h.state == HoldState::Holding) {
        held.deadline_at = held.deadline_at.max(deadline_at);
        let out = with_ok(held.public(), true);
        store.save(&book);
        return Ok(out);
    }
    let started = fx
        .call(REFLECTION, "start_other", json!({
            "project": table.standby.session_project, "scope": table.standby.session_scope,
            "name": format!("standby-for-{down}"), "remote_control": true, "brief": false,
            "started_by": format!("the gateway on {}", table.node), "model": "sonnet", "effort": "medium",
            "prompt": brief(table, down, reason, deadline_at, planned)}))
        .await
        .map_err(|e| Refused(format!("no standby session started on {}: {e}", table.node)))?;
    let Some(session_id) = started.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(Refused(format!("no standby session started on {}: {started}", table.node)));
    };
    let held = Hold {
        down: down.into(),
        reason: reason.into(),
        planned,
        state: HoldState::Holding,
        taken_at: t,
        deadline_at,
        session_id: session_id.into(),
        link: started.get("link").and_then(Value::as_str).map(str::to_string),
        rewakes: 0,
        last_rewake_at: None,
        up_seen_at: None,
        nagged: false,
        released_at: None,
        report: None,
    };
    let out = with_ok(held.public(), false);
    book.holds.insert(down.into(), held);
    book.misses.remove(down);
    store.save(&book);
    Ok(out)
}

fn with_ok(mut public: Value, reused: bool) -> Value {
    public["ok"] = json!(true);
    public["reused"] = json!(reused);
    public
}

/// End the hold for `down` and pass its report to the standby session.
pub async fn release(store: &Store, fx: &impl Effects, down: &str, report: Option<Value>) -> Value {
    let mut book = store.load();
    let Some(held) = book.holds.get_mut(down).filter(|h| h.state == HoldState::Holding) else { return json!({"ok": true, "held": false}) };
    let report = report.unwrap_or_else(|| json!({}));
    held.state = HoldState::Released;
    held.released_at = Some(fx.now());
    held.report = Some(report.clone());
    let session_id = held.session_id.clone();
    store.save(&book);
    let note = format!("Release from {down}: it is back. Revive report: {report}. Tell Tony, then stop this session.");
    let delivered = tell(fx, &session_id, &note).await;
    json!({"ok": true, "held": true, "session_id": session_id, "delivered": delivered})
}

/// Before this node restarts: have the partner take the standby, then reboot when `reboot`
/// holds. Refuses, and reboots nothing, when the partner does not take it.
pub async fn handover(table: &Table, fx: &impl Effects, reason: &str, expect_down_s: f64, reboot: bool) -> Result<Value, Refused> {
    let partner = table.partner()?;
    let stays = |why: String| Refused(format!("{partner} did not take the standby, so {} stays up: {why}", table.node));
    let held = fx
        .partner_call(partner, "standby_take", json!({"down": table.node, "reason": reason, "expect_down_s": expect_down_s}))
        .await
        .map_err(stays)?;
    if held.get("ok") != Some(&json!(true)) {
        return Err(stays(held.to_string()));
    }
    let link = held.get("link").and_then(Value::as_str);
    let mut out = json!({
        "ok": true, "partner": partner, "standby_session": held.get("session_id"), "standby_link": link, "rebooting": false,
        "tell_tony": format!("{partner} holds the standby while {} restarts{}", table.node, link.map(|l| format!(": {l}")).unwrap_or(".".into())),
    });
    if reboot {
        fx.reboot(&table.standby.reboot_command);
        out["rebooting"] = json!(true);
    }
    Ok(out)
}

/// The reports of every harness as one: what each revived, found live and failed. One report
/// stands as it is.
fn merge_revive(mut reports: Vec<Value>) -> Value {
    if reports.len() <= 1 {
        return reports.pop().unwrap_or(Value::Null);
    }
    let join = |key: &str| Value::Array(reports.iter().flat_map(|r| r[key].as_array().cloned().unwrap_or_default()).collect());
    json!({"ok": reports.iter().all(|r| r["ok"] != false), "revived": join("revived"), "live": join("live"), "failed": join("failed")})
}

/// Wait for this boot's revive report from every harness on the node, then release the
/// partner's hold with them as one. A harness that never reports is named in the report, and
/// the hold is released with what the others said.
pub async fn boot(table: &Table, fx: &impl Effects, revive_wait: Duration, retry: Duration) -> Value {
    let started = fx.now();
    let harnesses = fx.harnesses();
    let mut waiting = harnesses.clone();
    let mut reports = vec![];
    let mut errors: Vec<String> = vec![];
    if harnesses.is_empty() {
        errors.push("the gateway names no harness provider".into());
    }
    loop {
        errors.clear();
        for tool in std::mem::take(&mut waiting) {
            match fx.call(&tool, "revive_report", json!({})).await {
                Ok(out) if out.get("unsupported") == Some(&json!(true)) => {}
                Ok(out) if out.get("this_boot") == Some(&json!(true)) => reports.push(out.get("report").cloned().unwrap_or(Value::Null)),
                Ok(_) => waiting.push(tool),
                Err(e) => {
                    tracing::warn!("standby boot: {tool} revive_report failed: {e}");
                    errors.push(format!("{tool}: revive_report failed: {e}"));
                    waiting.push(tool);
                }
            }
        }
        if waiting.is_empty() || fx.now() - started + retry.as_secs_f64() >= revive_wait.as_secs_f64() {
            break;
        }
        tokio::time::sleep(retry).await;
    }
    let mut report = json!({"node": table.node});
    if !reports.is_empty() {
        report["revive"] = merge_revive(reports);
    }
    if harnesses.is_empty() || waiting.len() == harnesses.len() {
        report["error"] = json!(if errors.is_empty() { "the harness never reported a revive for this boot".to_string() } else { errors.join("; ") });
    } else if !waiting.is_empty() {
        report["error"] = json!(format!("no revive report from {}", waiting.join(", ")));
    }
    if !waiting.is_empty() {
        report["missing"] = json!(waiting);
    }
    report["release"] = match &table.standby.partner {
        None => Value::Null,
        Some(p) => fx.partner_call(p, "standby_release", json!({"down": table.node, "report": report})).await.unwrap_or_else(|e| json!({"ok": false, "error": e})),
    };
    report
}

/// One pass over the partner: start an unplanned hold, send Wake-on-LAN past the deadline, or
/// nag a session whose node answers but never released it.
pub async fn watchdog_tick(table: &Table, store: &Store, fx: &impl Effects) -> Vec<String> {
    let Some(partner) = table.standby.partner.clone() else { return vec![] };
    let target = &table.targets[&partner];
    let alive = fx.probe(&target.probe_host, target.probe_port).await;
    let mut book = store.load();
    let t = fx.now();
    let pairing = &table.standby;
    let Some(held) = book.holds.get_mut(&partner).filter(|h| h.state == HoldState::Holding) else {
        let misses = if alive { 0 } else { book.misses.get(&partner).copied().unwrap_or(0) + 1 };
        book.misses.insert(partner.clone(), misses);
        store.save(&book);
        if misses < UNPLANNED_AFTER {
            return vec![];
        }
        let reason = format!("no answer on ssh for {misses} watchdog ticks");
        return vec![match take(table, store, fx, &partner, &reason, None, false).await {
            Ok(_) => "unplanned_hold".into(),
            Err(Refused(e)) => format!("unplanned_hold_failed: {e}"),
        }];
    };
    if alive {
        let seen = *held.up_seen_at.get_or_insert(t);
        if held.nagged || t - seen <= pairing.deadline_s {
            store.save(&book);
            return vec![];
        }
        held.nagged = true;
        let (session, note) = (held.session_id.clone(), format!(
            "{partner} answers ssh but has not released the hold after {:.0}s. Its boot routine may have failed: check its pinned jobs and tell Tony.",
            pairing.deadline_s));
        store.save(&book);
        tell(fx, &session, &note).await;
        return vec!["nagged".into()];
    }
    held.up_seen_at = None;
    let due = t >= held.deadline_at
        && held.rewakes < pairing.rewake_max
        && held.last_rewake_at.is_none_or(|last| t - last >= pairing.rewake_every_s);
    if !due || table.refusal(&partner).is_some() {
        store.save(&book);
        return vec![];
    }
    let sent = fx.wake(target);
    held.rewakes += 1;
    held.last_rewake_at = Some(t);
    let (session, note) = (held.session_id.clone(), format!(
        "{partner} is still down past its deadline. Sent Wake-on-LAN {} of {} to {}.", held.rewakes, pairing.rewake_max, sent.join(", ")));
    store.save(&book);
    tell(fx, &session, &note).await;
    vec!["rewake".into()]
}

/// Type `text` into the hold's session.
async fn tell(fx: &impl Effects, session_id: &str, text: &str) -> bool {
    fx.call(REFLECTION, "message", json!({"to": {"id": session_id}, "text": text})).await.is_ok()
}

/// How long the boot routine waits for this boot's revive report, run by the gateway once per
/// boot and run by hand.
const BOOT_WAIT: Duration = Duration::from_secs(900);
const HAND_BOOT_WAIT: Duration = Duration::from_secs(60);
const BOOT_RETRY: Duration = Duration::from_secs(20);
/// How long a partner call waits for its answer: a take starts a session.
const PARTNER_WAIT: Duration = Duration::from_secs(150);
impl Effects for Gateway {
    async fn call(&self, tool: &str, verb: &str, args: Value) -> Result<Value, String> {
        self.backend_call(tool, verb, args).await.map_err(|e| e.detail.to_string())
    }

    async fn partner_call(&self, partner: &str, verb: &str, args: Value) -> Result<Value, String> {
        let WsPipe { tx, mut rx } = self.edge_opener.open(partner, PEER_PATH, false).await?;
        tx.send(WsMsg::Text(json!({"verb": verb, "args": args}).to_string())).map_err(|_| format!("the edge to {partner} closed"))?;
        let reply = match tokio::time::timeout(PARTNER_WAIT, rx.recv()).await {
            Ok(Some(WsMsg::Text(t))) => serde_json::from_str::<Value>(&t).map_err(|e| format!("{partner}: {e}"))?,
            Ok(_) => return Err(format!("{partner} closed the standby stream with no answer")),
            Err(_) => return Err(format!("{partner} did not answer within {}s", PARTNER_WAIT.as_secs())),
        };
        let _ = tx.send(WsMsg::Close(None));
        match reply.get("ok") {
            Some(Value::Bool(true)) => Ok(reply.get("result").cloned().unwrap_or_default()),
            _ => Err(reply.get("error").map(|e| e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())).unwrap_or_else(|| reply.to_string())),
        }
    }

    fn harnesses(&self) -> Vec<String> {
        self.providers("harness", 1).into_iter().filter(|o| o.peer.is_none()).map(|o| o.name).collect()
    }

    async fn probe(&self, host: &str, port: u16) -> bool {
        answers(host, port).await
    }

    fn wake(&self, target: &Target) -> Vec<String> {
        send_wol(target)
    }

    fn reboot(&self, argv: &[String]) {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        let Some((cmd, rest)) = argv.split_first() else { return };
        if let Err(e) = Command::new(cmd).args(rest).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn() {
            tracing::error!("standby: {cmd} did not start: {e}");
        }
    }

    fn now(&self) -> f64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or_default()
    }
}

impl Gateway {
    /// `handover`, `standby_take`, `standby_release`, `standby_status` and `boot`.
    pub async fn standby_verb(&self, verb: &str, args: &Value) -> Result<Value, ApiError> {
        let refused = |Refused(why)| ApiError::new(409, why);
        let store = Store::of(&self.state);
        if verb == "standby_status" {
            return Ok(store.status());
        }
        let table = Table::load(&self.state).map_err(refused)?;
        let text = |k: &str| args.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| ApiError::new(400, format!("{verb} needs `{k}`")));
        let seconds = |k: &str| args.get(k).and_then(Value::as_f64);
        match verb {
            "handover" => handover(&table, self, text("reason")?, seconds("expect_down_s").unwrap_or(120.0), args.get("reboot") == Some(&json!(true))).await.map_err(refused),
            "standby_take" => {
                let _held = self.standby.lock().await;
                take(&table, &store, self, text("down")?, text("reason")?, seconds("expect_down_s"), true).await.map_err(refused)
            }
            "standby_release" => {
                let _held = self.standby.lock().await;
                Ok(release(&store, self, text("down")?, args.get("report").cloned()).await)
            }
            "boot" => Ok(boot(&table, self, HAND_BOOT_WAIT, BOOT_RETRY).await),
            _ => Err(ApiError::new(404, format!("Unknown verb {verb:?} for domain \"gateway\""))),
        }
    }

    /// A partner's `standby_take` or `standby_release`, over [`PEER_PATH`]: for itself only.
    pub async fn standby_from(&self, node: &str, request: &Value) -> Value {
        let verb = request.get("verb").and_then(Value::as_str).unwrap_or_default();
        if !PEER_VERBS.contains(&verb) {
            return json!({"ok": false, "error": format!("{node} may ask {} only for {}", self.node, PEER_VERBS.join(" and "))});
        }
        let mut args = request.get("args").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
        args["down"] = json!(node);
        match self.standby_verb(verb, &args).await {
            Ok(result) => json!({"ok": true, "result": result}),
            Err(e) => json!({"ok": false, "error": e.detail.get("error").cloned().unwrap_or(e.detail)}),
        }
    }

    /// With a standby partner in wake.toml: watch it, and once per boot release its hold on this
    /// node. The boot's id in `<AWM_DIR>/wake/boot_id` marks a boot whose release went through.
    pub fn start_standby(self: &Arc<Self>) {
        let Ok(table) = Table::load(&self.state) else { return };
        if table.standby.partner.is_none() {
            return;
        }
        let gw = self.clone();
        tokio::spawn(async move {
            let (mark, boot_id) = (gw.state.join("wake").join("boot_id"), std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default());
            if std::fs::read_to_string(&mark).unwrap_or_default() != boot_id {
                let report = boot(&table, gw.as_ref(), BOOT_WAIT, BOOT_RETRY).await;
                tracing::info!("standby boot: {report}");
                if report["release"]["ok"] == json!(true) {
                    let _ = std::fs::write(&mark, &boot_id);
                }
            }
        });
        let gw = self.clone();
        tokio::spawn(async move {
            let store = Store::of(&gw.state);
            loop {
                tokio::time::sleep(WATCH_EVERY).await;
                if gw.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let Ok(table) = Table::load(&gw.state) else { continue };
                let _held = gw.standby.lock().await;
                for event in watchdog_tick(&table, &store, gw.as_ref()).await {
                    tracing::info!("standby watchdog: {event}");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const MIZAR: &str = r#"
node = "mizar"
[standby]
partner = "alcor"
rewake_max = 2
reboot_command = ["true"]
[targets.alcor]
mac = "00:23:24:d8:15:c9"
broadcast = "172.16.0.255"
probe_host = "172.16.0.23"
wakers = ["mizar"]
[targets.mira]
mac = "aa:bb:cc:dd:ee:ff"
broadcast = "172.16.0.255"
probe_host = "172.16.0.24"
"#;
    const ALCOR: &str = r#"
node = "alcor"
[standby]
partner = "mizar"
[targets.mizar]
mac = "00:23:24:bf:7e:4f"
broadcast = "172.16.0.255"
probe_host = "172.16.0.25"
wakers = ["alcor"]
"#;

    /// Records each call, answers it from `replies` (an `Err` is a failed call), and keeps a clock.
    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<(String, String, Value, Option<String>)>>,
        replies: Mutex<BTreeMap<(String, String), Vec<Result<Value, String>>>>,
        harnesses: Vec<String>,
        up: bool,
        t: Mutex<f64>,
        woke: Mutex<Vec<String>>,
        rebooted: Mutex<Vec<Vec<String>>>,
    }

    impl Fake {
        fn new() -> Fake {
            let fake = Fake { t: Mutex::new(1000.0), ..Fake::default() };
            fake.reply(REFLECTION, "start_other", Ok(json!({"session_id": "cc-a", "link": "https://x/s"})));
            fake
        }
        /// Queue a reply; the last one queued for a verb repeats.
        fn reply(&self, tool: &str, verb: &str, r: Result<Value, String>) {
            self.replies.lock().unwrap().entry((tool.into(), verb.into())).or_default().push(r);
        }
        fn answer(&self, tool: &str, verb: &str, args: Value, node: Option<&str>) -> Result<Value, String> {
            self.calls.lock().unwrap().push((tool.into(), verb.into(), args, node.map(str::to_string)));
            let mut replies = self.replies.lock().unwrap();
            match replies.get_mut(&(tool.to_string(), verb.to_string())) {
                Some(q) if q.len() > 1 => q.remove(0),
                Some(q) => q[0].clone(),
                None => Ok(json!({"ok": true})),
            }
        }
        fn verbs(&self) -> Vec<String> {
            self.calls.lock().unwrap().iter().map(|c| c.1.clone()).collect()
        }
        fn last(&self) -> (String, String, Value, Option<String>) {
            self.calls.lock().unwrap().last().cloned().unwrap()
        }
        fn pass(&self, s: f64) {
            *self.t.lock().unwrap() += s;
        }
    }

    impl Effects for Fake {
        async fn call(&self, tool: &str, verb: &str, args: Value) -> Result<Value, String> {
            self.answer(tool, verb, args, None)
        }
        async fn partner_call(&self, partner: &str, verb: &str, args: Value) -> Result<Value, String> {
            self.answer("gateway", verb, args, Some(partner))
        }
        fn harnesses(&self) -> Vec<String> {
            self.harnesses.clone()
        }
        async fn probe(&self, _host: &str, _port: u16) -> bool {
            self.up
        }
        fn wake(&self, target: &Target) -> Vec<String> {
            self.woke.lock().unwrap().push(target.probe_host.clone());
            vec![target.broadcast.clone()]
        }
        fn reboot(&self, argv: &[String]) {
            self.rebooted.lock().unwrap().push(argv.to_vec());
        }
        fn now(&self) -> f64 {
            *self.t.lock().unwrap()
        }
    }

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::of(dir.path());
        (dir, store)
    }

    #[test]
    fn the_packet_is_six_ff_then_sixteen_macs() {
        let p = packet("00:23:24:d8:15:c9").unwrap();
        assert_eq!((p.len(), &p[..6], &p[6..12]), (102, &[0xff; 6][..], &[0x00, 0x23, 0x24, 0xd8, 0x15, 0xc9][..]));
        assert!(packet("00:23:24:d8:15").is_none() && packet("zz:23:24:d8:15:c9").is_none());
    }

    #[test]
    fn the_wake_table_refuses_by_r139() {
        let mizar = Table::parse(MIZAR).unwrap();
        assert_eq!(mizar.refusal("alcor"), None);
        assert!(mizar.refusal("mizar").unwrap().contains("cannot wake itself"));
        assert!(mizar.refusal("mira").unwrap().contains("its wakers are nobody"));
        assert!(mizar.refusal("capella").unwrap().contains("no wake entry"));
        assert!(Table::parse(&MIZAR.replace("partner = \"alcor\"", "partner = \"lyra\"")).unwrap_err().contains("no wake target entry"));
        assert!(Table::parse(&MIZAR.replace("00:23:24:d8:15:c9", "00:23")).unwrap_err().contains("not a MAC"));
    }

    #[tokio::test]
    async fn a_handover_has_the_partner_take_the_standby_then_reboots() {
        let (table, fx) = (Table::parse(MIZAR).unwrap(), Fake::new());
        fx.reply("gateway", "standby_take", Ok(json!({"ok": true, "session_id": "cc-b", "link": "https://l"})));
        let out = handover(&table, &fx, "kernel update", 120.0, true).await.unwrap();
        assert_eq!(fx.last(), ("gateway".into(), "standby_take".into(), json!({"down": "mizar", "reason": "kernel update", "expect_down_s": 120.0}), Some("alcor".into())));
        assert!(out["rebooting"] == json!(true) && out["tell_tony"].as_str().unwrap().contains("https://l"), "{out}");
        assert_eq!(*fx.rebooted.lock().unwrap(), [vec!["true".to_string()]]);
    }

    #[tokio::test]
    async fn a_handover_never_reboots_without_a_standby() {
        let (table, fx) = (Table::parse(MIZAR).unwrap(), Fake::new());
        fx.reply("gateway", "standby_take", Err("alcor unreachable".into()));
        let Refused(why) = handover(&table, &fx, "x", 120.0, true).await.unwrap_err();
        assert!(why.contains("stays up"), "{why}");
        fx.reply("gateway", "standby_take", Ok(json!({"ok": false})));
        assert!(handover(&table, &fx, "x", 120.0, true).await.is_err());
        assert!(fx.rebooted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_take_starts_a_briefed_session_and_a_release_messages_it_the_report() {
        let ((_dir, store), table, fx) = (store(), Table::parse(ALCOR).unwrap(), Fake::new());
        let out = take(&table, &store, &fx, "mizar", "kernel update", None, true).await.unwrap();
        assert_eq!((out["session_id"].clone(), out["reused"].clone()), (json!("cc-a"), json!(false)));
        let (_, verb, args, node) = fx.last();
        assert_eq!((verb.as_str(), node, args["remote_control"].clone(), args["name"].clone()), ("start_other", None, json!(true), json!("standby-for-mizar")));
        assert!(args["prompt"].as_str().unwrap().contains("kernel update") && args["prompt"].as_str().unwrap().contains("reflection stop"));
        assert_eq!(take(&table, &store, &fx, "mizar", "again", Some(900.0), true).await.unwrap()["reused"], json!(true), "an open hold is kept");
        assert_eq!(fx.verbs(), ["start_other"]);
        let Refused(why) = take(&table, &store, &fx, "capella", "x", None, true).await.unwrap_err();
        assert!(why.contains("standby only for mizar"), "{why}");

        let out = release(&store, &fx, "mizar", Some(json!({"revive": {"revived": ["8162a704"]}}))).await;
        assert_eq!((out["held"].clone(), out["delivered"].clone()), (json!(true), json!(true)));
        let (_, verb, args, _) = fx.last();
        assert!(verb == "message" && args["to"] == json!({"id": "cc-a"}) && args["text"].as_str().unwrap().contains("8162a704"), "{args}");
        assert_eq!(store.status()["holds"][0]["state"], json!("released"));
        assert_eq!(release(&store, &fx, "mizar", None).await["held"], json!(false));
    }

    #[tokio::test]
    async fn the_watchdog_rewakes_past_the_deadline_with_backoff_and_a_cap() {
        let ((_dir, store), table, fx) = (store(), Table::parse(MIZAR).unwrap(), Fake::new());
        take(&table, &store, &fx, "alcor", "a", None, true).await.unwrap();
        let mut seen = vec![];
        for step in [200.0, 101.0, 30.0, 120.0, 500.0] {
            fx.pass(step);
            seen.push(watchdog_tick(&table, &store, &fx).await.join(","));
        }
        assert_eq!(seen, ["", "rewake", "", "rewake", ""]);
        assert_eq!(fx.woke.lock().unwrap().len(), 2);
        assert!(fx.last().2["text"].as_str().unwrap().contains("Wake-on-LAN 2 of 2"));
    }

    #[tokio::test]
    async fn the_watchdog_starts_an_unplanned_hold_after_misses_and_nags_a_silent_return() {
        let ((_dir, store), table, mut fx) = (store(), Table::parse(ALCOR).unwrap(), Fake::new());
        for _ in 1..UNPLANNED_AFTER {
            assert!(watchdog_tick(&table, &store, &fx).await.is_empty());
        }
        assert_eq!(watchdog_tick(&table, &store, &fx).await, ["unplanned_hold"]);
        let hold = &store.status()["holds"][0];
        assert_eq!((hold["planned"].clone(), hold["down"].clone()), (json!(false), json!("mizar")));
        fx.up = true;
        assert!(watchdog_tick(&table, &store, &fx).await.is_empty());
        fx.pass(301.0);
        assert_eq!(watchdog_tick(&table, &store, &fx).await, ["nagged"]);
        fx.pass(301.0);
        assert!(watchdog_tick(&table, &store, &fx).await.is_empty(), "it nags once");
    }

    #[tokio::test]
    async fn boot_waits_for_this_boots_revive_then_releases_the_partner() {
        let (table, mut fx) = (Table::parse(MIZAR).unwrap(), Fake::new());
        fx.harnesses = vec!["harness-cc".into()];
        let revived = json!({"revived": ["c20d4fcd"]});
        fx.reply("harness-cc", "revive_report", Ok(json!({"this_boot": false})));
        fx.reply("harness-cc", "revive_report", Ok(json!({"this_boot": true, "report": revived})));
        fx.reply("gateway", "standby_release", Ok(json!({"ok": true, "held": true})));
        let out = boot(&table, &fx, Duration::from_secs(60), Duration::ZERO).await;
        assert_eq!(fx.verbs(), ["revive_report", "revive_report", "standby_release"]);
        assert_eq!(fx.last().2, json!({"down": "mizar", "report": {"node": "mizar", "revive": revived}}));
        assert_eq!(fx.last().3.as_deref(), Some("alcor"));
        assert_eq!(out["release"], json!({"ok": true, "held": true}));
    }

    #[tokio::test]
    async fn boot_releases_even_when_no_revive_reports() {
        let (table, mut fx) = (Table::parse(MIZAR).unwrap(), Fake::new());
        fx.harnesses = vec!["harness-cc".into()];
        fx.reply("harness-cc", "revive_report", Err("unknown verb".into()));
        let out = boot(&table, &fx, Duration::ZERO, Duration::ZERO).await;
        assert!(out["error"].as_str().unwrap().contains("revive_report failed"), "{out}");
        assert_eq!(fx.verbs(), ["revive_report", "standby_release"]);
    }

    #[tokio::test]
    async fn boot_waits_for_every_harness_and_releases_with_what_they_said() {
        let (table, mut fx) = (Table::parse(MIZAR).unwrap(), Fake::new());
        fx.harnesses = vec!["harness-cc".into(), "harness-cx".into(), "harness-ds".into()];
        fx.reply("harness-cc", "revive_report", Ok(json!({"this_boot": true, "report": {"ok": true, "revived": ["cc1"], "live": [], "failed": []}})));
        fx.reply("harness-cx", "revive_report", Ok(json!({"this_boot": false})));
        fx.reply("harness-cx", "revive_report", Ok(json!({"this_boot": true, "report": {"ok": true, "revived": ["cx1"], "live": ["cx2"], "failed": []}})));
        fx.reply("harness-ds", "revive_report", Ok(json!({"ok": false, "unsupported": true})));
        let out = boot(&table, &fx, Duration::from_secs(60), Duration::ZERO).await;
        assert_eq!(out["revive"], json!({"ok": true, "revived": ["cc1", "cx1"], "live": ["cx2"], "failed": []}));
        assert!(out.get("error").is_none() && out.get("missing").is_none(), "{out}");
        assert_eq!(fx.verbs().iter().filter(|v| *v == "revive_report").count(), 4, "a harness that reported is not asked again");
    }

    #[tokio::test]
    async fn a_harness_that_never_reports_is_named_and_the_hold_still_ends() {
        let (table, mut fx) = (Table::parse(MIZAR).unwrap(), Fake::new());
        fx.harnesses = vec!["harness-cc".into(), "harness-cx".into()];
        fx.reply("harness-cc", "revive_report", Ok(json!({"this_boot": true, "report": {"revived": ["cc1"]}})));
        fx.reply("harness-cx", "revive_report", Ok(json!({"this_boot": false})));
        let out = boot(&table, &fx, Duration::ZERO, Duration::ZERO).await;
        assert_eq!((out["revive"].clone(), out["missing"].clone()), (json!({"revived": ["cc1"]}), json!(["harness-cx"])));
        assert!(out["error"].as_str().unwrap().contains("harness-cx"), "{out}");
        assert_eq!(fx.last().1, "standby_release");
    }
}
