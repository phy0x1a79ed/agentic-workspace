//! stt, speech to text for the fleet. Claude Code's dictation runs hot in a container on this
//! node. A caller opens the direct session `listen`, sends 16 kHz mono s16le frames and then
//! `{op: "stop"}`, and gets the words as they appear and the tidied text at the end.
//! Nothing is submitted to a model, and no audio or text is kept.

pub mod record;
pub mod screen;
pub mod term;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use awm_plugin_sdk::{Backoff, Bridge, Call, Service, Session, VerbError, WsMsg, GATEWAY_PLUGIN};
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};

use crate::record::{record, Fail, Frame, Limits, Wire};
use crate::screen::Dialog;
use crate::term::{Config, Hot, Term, CONTAINER};

const TOOL: &str = "stt";
/// How long a caller waits for a process that is still starting.
const START_WAIT: Duration = Duration::from_secs(30);
/// How long a caller waits for the recording before it to leave an empty box.
const GATE_WAIT: Duration = Duration::from_secs(3);
/// How long the process has to show its prompt.
const BOOT: Duration = Duration::from_secs(120);
/// A process that ran this long was healthy, so its next restart waits the shortest time.
const HEALTHY: Duration = Duration::from_secs(120);
const SIGNED_OUT_RETRY: Duration = Duration::from_secs(600);
const LARGEST_FRAME: usize = 1 << 17;

#[derive(Default)]
struct Health {
    restarts: u64,
    last_error: Option<String>,
    signed_out: bool,
}

pub struct Stt<T = Hot> {
    cfg: Config,
    limits: Limits,
    hot: watch::Sender<Option<Arc<T>>>,
    health: Mutex<Health>,
    /// One recording at a time.
    gate: tokio::sync::Mutex<()>,
    /// A caller found the sign-in ended: the next start need not wait out its retry.
    retry: Notify,
}

impl<T: Term + 'static> Stt<T> {
    pub fn with(cfg: Config, limits: Limits) -> Arc<Self> {
        Arc::new(Stt { cfg, limits, hot: watch::channel(None).0, health: Mutex::default(), gate: tokio::sync::Mutex::new(()), retry: Notify::new() })
    }

    /// Serve recordings from `process`, as a start does once the process shows its prompt.
    pub fn install(&self, process: Arc<T>) {
        self.hot.send_replace(Some(process));
    }

    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The running process, waiting a while for one that is starting.
    async fn running(&self) -> Result<Arc<T>, Fail> {
        let mut rx = self.hot.subscribe();
        if let Some(h) = rx.borrow().clone() {
            return Ok(h);
        }
        if self.health().signed_out {
            self.retry.notify_one();
        }
        let waited = tokio::time::timeout(START_WAIT, rx.wait_for(|h| h.is_some())).await;
        match waited {
            Ok(Ok(h)) => Ok(h.clone().expect("waited for Some")),
            _ if self.health().signed_out => Err(Fail::SignedOut),
            _ => Err(Fail::Failed("the dictation is not running".into())),
        }
    }

    /// The session `listen`: one recording.
    pub async fn listen(&self, wire: &mut impl Wire, plugin: &str) {
        let admitted = async {
            if plugin == GATEWAY_PLUGIN {
                return Err(Fail::Failed("only plugins open listen".into()));
            }
            let Ok(one) = tokio::time::timeout(GATE_WAIT, self.gate.lock()).await else { return Err(Fail::Busy) };
            Ok((one, self.running().await?))
        }
        .await;
        match admitted {
            // The end of the recording is sent by `record`, still holding the gate while the box empties.
            Ok((_one, hot)) => drop(record(&*hot, wire, self.limits).await),
            Err(f) => wire.send(f.message()).await,
        }
    }

    pub async fn status(&self) -> Value {
        let until = signed_in_until().await;
        let h = self.health();
        json!({"ready": self.hot.borrow().is_some(), "busy": self.gate.try_lock().is_err(), "signed_in_until": until, "restarts": h.restarts, "last_error": h.last_error})
    }
}

impl Stt<Hot> {
    pub fn new(cfg: Config) -> Arc<Self> {
        Self::with(cfg, Limits::default())
    }

    /// Keep the process running: start it, and start it again when it ends, with a growing wait.
    pub async fn supervise(self: Arc<Self>) {
        let mut backoff = Backoff::doubling(2.0, 300.0);
        loop {
            let started = Instant::now();
            let outcome = self.run_once().await;
            self.hot.send_replace(None);
            {
                let mut h = self.health();
                h.restarts += 1;
                h.signed_out = matches!(outcome, Err(Fail::SignedOut));
                h.last_error = outcome.err().map(|f| format!("{}: {}", f.code(), f.detail()));
            }
            if started.elapsed() > HEALTHY {
                backoff.reset();
            }
            let wait = if self.health().signed_out { SIGNED_OUT_RETRY } else { backoff.wait() };
            tracing::warn!("stt: the dictation ended ({}); starting again in {}s", self.health().last_error.clone().unwrap_or_default(), wait.as_secs());
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.retry.notified(), if self.health().signed_out => {}
            }
        }
    }

    /// One run of the process, from its start to its end.
    async fn run_once(&self) -> Result<(), Fail> {
        let hot = Arc::new(Hot::spawn(&self.cfg).await.map_err(|e| Fail::Failed(format!("docker did not start: {e:#}")))?);
        let mut screen = hot.screen();
        let boot = async {
            loop {
                let s = screen.borrow_and_update().clone();
                if s.signed_out {
                    return Err(Fail::SignedOut);
                }
                match (s.input, s.dialog) {
                    (Some(_), _) => return Ok(()),
                    (None, Some(Dialog::Trust { yes_selected: true })) => hot.press(b"\r"),
                    (None, Some(Dialog::Trust { yes_selected: false })) => hot.press(b"\x1b[B"),
                    (None, Some(Dialog::Other)) => hot.press(b"\x1b"),
                    (None, None) => {}
                }
                screen.changed().await.map_err(|_| Fail::Failed("the process ended while starting".into()))?;
            }
        };
        match tokio::time::timeout(BOOT, boot).await {
            Ok(r) => r?,
            Err(_) => return Err(Fail::Failed("the prompt did not appear".into())),
        }
        tracing::info!("stt: the dictation is ready");
        self.health().last_error = None;
        self.hot.send_replace(Some(hot.clone()));
        hot.gone().await;
        Err(Fail::Failed("the process ended".into()))
    }
}

/// When the container's sign-in ends, from Claude itself. Null when the process is down.
async fn signed_in_until() -> Value {
    let run = tokio::process::Command::new("docker").args(["exec", CONTAINER, "claude", "auth", "status", "--json"]).kill_on_drop(true).output();
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(20), run).await else { return Value::Null };
    serde_json::from_slice::<Value>(&out.stdout).ok().and_then(|v| v.get("loginExpiresAt").cloned()).unwrap_or(Value::Null)
}

/// The caller's end of `listen`, as the session bridge.
struct Link(Bridge);

impl Wire for Link {
    async fn recv(&mut self) -> Option<Frame> {
        loop {
            match self.0.recv().await? {
                WsMsg::Binary(b) if b.len() <= LARGEST_FRAME => return Some(Frame::Audio(b)),
                WsMsg::Binary(_) => continue,
                WsMsg::Text(t) => match serde_json::from_str::<Value>(&t).ok().and_then(|v| v["op"].as_str().map(str::to_string)).as_deref() {
                    Some("stop") => return Some(Frame::Stop),
                    Some("cancel") => return Some(Frame::Cancel),
                    _ => continue,
                },
                WsMsg::Close(_) => return None,
            }
        }
    }

    async fn send(&mut self, msg: Value) {
        let _ = self.0.send_json(&msg).await;
    }
}

pub fn service(svc: Service, stt: Arc<Stt>) -> Service {
    let on_status = stt.clone();
    svc.api("emitters", json!([]))
        .verb(TOOL, "status", "Whether the dictation is ready or busy, when its sign-in ends, how often it restarted and its last error.", json!([]), move |_call: Call| {
            let stt = on_status.clone();
            async move { Ok::<Value, VerbError>(stt.status().await) }
        })
        .session("listen", move |s: Session| {
            let stt = stt.clone();
            async move {
                let mut link = Link(s.open_bridge().await?);
                stt.listen(&mut link, &s.plugin).await;
                link.0.close().await;
                Ok(())
            }
        })
}
