//! The `agent`, `retire` and `service` orders alcor holds for this node. One held `order_pull` is the push channel. Each
//! order is checked against alcor's grant key, recorded before anything starts, and reported once.

use std::sync::Arc;
use std::time::Duration;

use awm_plugin_sdk::Backoff;
use serde_json::{json, Map, Value};

use crate::app::{is_ok, text, truthy, App};
use crate::caller::Frame;
use crate::gateway::{Call, CallError, Gateway};
use crate::store::File;

const WAIT_S: u64 = 55;
const PULL_TIMEOUT: Duration = Duration::from_secs(75);
const DONE_TIMEOUT: Duration = Duration::from_secs(30);
const SERVICE_TIMEOUT: Duration = Duration::from_secs(120);
/// Long past any order's `not_after` (10 min), so a replay still finds its record.
const KEEP_MS: i64 = 24 * 3600 * 1000;
const NOTE_MAX: usize = 500;
/// The order kinds `run_order` carries out.
const KINDS: [&str; 3] = ["agent", "retire", "service"];

/// The `awm gateway` verb and service of a `service` order. Disabling reflection would end the process
/// that reports the order, so a node's reflection stays on from here.
fn service_args(payload: &Value) -> Result<[String; 2], String> {
    let name = text(payload, "service").filter(|n| n.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).ok_or("no valid service name")?;
    let on = truthy(payload.get("on"));
    if name == "reflection" && !on {
        return Err("reflection carries out these orders and cannot disable itself".into());
    }
    Ok([if on { "enable" } else { "disable" }.into(), name.into()])
}

async fn run_service(payload: &Value) -> (bool, String) {
    let args = match service_args(payload) {
        Ok(a) => a,
        Err(why) => return (false, why),
    };
    let awm = std::path::Path::new(&std::env::var("HOME").unwrap_or_default()).join(".local/bin/awm");
    let run = tokio::process::Command::new(awm).args(["gateway", &args[0], "--name", &args[1]]).kill_on_drop(true).output();
    match tokio::time::timeout(SERVICE_TIMEOUT, run).await {
        Err(_) => (false, "awm gateway timed out".into()),
        Ok(Ok(o)) if o.status.success() => (true, format!("{} {}", args[0], args[1])),
        Ok(Ok(o)) => (false, clip(String::from_utf8_lossy(&o.stderr).into_owned())),
        Ok(Err(e)) => (false, clip(e.to_string())),
    }
}

/// The `start_other` args of one `agent` order. The session waits for Tony, unless a note gives it
/// a first line. That line is fixed, so no vault text reaches the session.
fn order_start(body: &Value) -> Value {
    let p = &body["payload"];
    let mut start = json!({
        "remote_control": true, "suggest": true, "pin": true, "brief": false,
        "platform": p["platform"], "model": p["model"], "effort": p["effort"],
        "started_by": "Tony from the vault",
        "name": format!("agent {}", text(body, "order_id").unwrap_or("").chars().skip(1).take(6).collect::<String>()),
    });
    if let Some(note) = text(p, "note_id") {
        start["prompt"] = json!(format!("Read the note {note} as context only, then wait for Tony."));
    }
    start
}

/// The `stop` args of one `retire` order. A `to` always names the session: an order has no caller to fall back on.
fn order_stop(body: &Value) -> Value {
    json!({"to": {"id": body["payload"]["session_id"]}, "confirm": true})
}

fn clip(note: String) -> String {
    note.chars().take(NOTE_MAX).collect()
}

impl<G: Gateway> App<G> {
    /// Hold one pull at a time for as long as the service runs. A failed pull backs off, and the
    /// first pull that answers after it resends the reports that could not be delivered.
    pub async fn order_loop(self: Arc<Self>, grant_key: [u8; 32]) {
        let mut connected = false;
        let mut backoff = Backoff::doubling(2.0, 60.0);
        loop {
            match self.pull().await {
                Ok(envelopes) => {
                    backoff.reset();
                    if !connected {
                        self.resend_reports().await;
                        connected = true;
                    }
                    self.take_orders(&grant_key, envelopes).await;
                }
                Err(e) => {
                    connected = false;
                    tracing::warn!("reflection: order pull failed: {e}");
                    tokio::time::sleep(backoff.wait()).await;
                }
            }
        }
    }

    async fn pull(&self) -> Result<Vec<Value>, CallError> {
        let ask = json!({"node": self.node.name(), "kinds": KINDS, "wait_s": WAIT_S});
        let out = self.gw.call(Call::new("operations", "order_pull", ask, PULL_TIMEOUT)).await?;
        Ok(out.as_array().cloned().unwrap_or_default())
    }

    /// Run each new verified order. A bad envelope gets one WARN and no `order_done`.
    pub async fn take_orders(self: &Arc<Self>, grant_key: &[u8; 32], envelopes: Vec<Value>) {
        for envelope in envelopes {
            let body = match awm_trust::grant::verify_order(&envelope, grant_key, &self.node.name(), self.node.now_ms() / 1000) {
                Ok(body) => body,
                Err(e) => {
                    tracing::warn!("reflection: dropped an order: {e}");
                    continue;
                }
            };
            let Some(id) = text(&body, "order_id").map(str::to_string) else {
                tracing::warn!("reflection: dropped an order with no order_id");
                continue;
            };
            if !self.record_order(&id).await {
                continue;
            }
            let (ok, note) = self.run_order(&body).await;
            self.report(&id, ok, &note).await;
        }
    }

    /// Record `id` before anything starts. False: seen before, or not recorded, so do not run it.
    async fn record_order(&self, id: &str) -> bool {
        let now = self.node.now_ms();
        let _guard = self.store.lock(File::Orders).await;
        let mut seen = self.store.read_object(File::Orders).await;
        if seen.contains_key(id) {
            return false;
        }
        seen.retain(|_, row| !truthy(row.get("reported")) || row["at_ms"].as_i64().unwrap_or(0) > now - KEEP_MS);
        seen.insert(id.to_string(), json!({"at_ms": now}));
        match self.store.write(File::Orders, &Value::Object(seen)).await {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("reflection: could not record order {id}, so it does not run: {e}");
                false
            }
        }
    }

    async fn run_order(self: &Arc<Self>, body: &Value) -> (bool, String) {
        let out = match body["kind"].as_str() {
            Some("service") => return run_service(&body["payload"]).await,
            Some("agent") => {
                let mut start = order_start(body);
                // Remote Control is how Tony reaches a Claude session. Another harness has its own way in, which its card shows.
                let chosen = self.choose(&mut crate::app::object(&start)).await;
                if chosen.is_ok_and(|p| p.is_ok_and(|p| !crate::models::unsupported(&p, &Map::from_iter([("remote_control".into(), json!(true))])).is_empty())) {
                    start["remote_control"] = json!(false);
                }
                self.handle("start_other", &Frame::order(), &start).await
            }
            // The verb the retire skill calls, so claims and waiters end the same way.
            Some("retire") => self.handle("stop", &Frame::order(), &order_stop(body)).await,
            _ => return (false, format!("this node takes {} orders only, not {}", KINDS.join(", "), body["kind"])),
        };
        if is_ok(&out) {
            (true, format!("session {}", text(&out, "session_id").unwrap_or("?")))
        } else {
            (false, clip(out.get("reason").or(out.get("error")).unwrap_or(&out).to_string()))
        }
    }

    /// Note the outcome and send the one `order_done`. A failed send stays spooled in the record.
    async fn report(&self, id: &str, ok: bool, note: &str) {
        self.update_order(id, json!({"ok": ok, "note": note})).await;
        self.send_done(id, ok, note).await;
    }

    async fn send_done(&self, id: &str, ok: bool, note: &str) {
        let done = json!({"order_id": id, "ok": ok, "note": note});
        match self.gw.call(Call::new("operations", "order_done", done, DONE_TIMEOUT)).await {
            Ok(_) => self.update_order(id, json!({"reported": true})).await,
            Err(e) => tracing::warn!("reflection: order {id} done not sent, kept for the next connect: {e}"),
        }
    }

    async fn update_order(&self, id: &str, fields: Value) {
        let _guard = self.store.lock(File::Orders).await;
        let mut seen = self.store.read_object(File::Orders).await;
        let Some(Value::Object(row)) = seen.get_mut(id) else { return };
        row.extend(fields.as_object().cloned().unwrap_or_default());
        if let Err(e) = self.store.write(File::Orders, &Value::Object(seen)).await {
            tracing::warn!("reflection: could not update order {id}: {e}");
        }
    }

    /// Send what the last run could not. A record with no outcome stopped mid-start.
    pub async fn resend_reports(&self) {
        let pending: Map<String, Value> = self.store.read_object(File::Orders).await.into_iter().filter(|(_, r)| !truthy(r.get("reported"))).collect();
        for (id, row) in pending {
            let ok = truthy(row.get("ok"));
            let note = text(&row, "note").unwrap_or("reflection stopped before the order's outcome was recorded");
            self.send_done(&id, ok, note).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_order_names_one_service_and_cannot_disable_reflection() {
        assert_eq!(service_args(&json!({"service": "dsh", "on": false})).unwrap(), ["disable", "dsh"]);
        assert_eq!(service_args(&json!({"service": "dsh", "on": true})).unwrap(), ["enable", "dsh"]);
        assert!(service_args(&json!({"service": "reflection", "on": false})).is_err());
        assert!(service_args(&json!({"service": "x; rm -rf", "on": true})).is_err());
    }
}
