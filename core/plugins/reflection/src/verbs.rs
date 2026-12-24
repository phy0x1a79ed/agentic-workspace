//! The verbs: each one's work on the session it acts on, through that session's provider, and
//! the wrapper that turns every failure into `ok: false` with a reason, logged once.

use std::sync::Arc;

use awm_harness::contract::args::{bool_lenient, int_lenient};
use awm_plugin_sdk::ids;
use futures_util::future::join_all;
use serde_json::{json, Map, Value};

use awm_pycompat::repr::str_repr;
use crate::app::{declared, is_false, is_ok, merged, object, ok_or_absent, text, truthy, App, Failure};
use crate::caller::Frame;
use crate::gateway::{Call, Gateway};
use crate::ledger::Ticket;
use crate::providers::{HarnessError, Provider, Ref, DOWN_FOR};
use crate::trust::recorded_in;
use crate::waits::NewWait;

/// The mode the gateway's gate restricts hardest (core modes.rs).
pub const UNKNOWN_MODE: &str = "unknown";
/// The level an isolated session starts at when the caller names none (fleet.md R109).
pub const ISOLATED_TRUST: &str = "untrusted";
/// `harness_event` kinds that report a session's lifecycle.
pub const LIFECYCLE: [&str; 6] = ["started", "stopped", "remote_control", "renamed", "state", "private"];
/// The emit topic of the session lifecycle, `reflection/sessions`.
pub const SESSIONS_TOPIC: &str = "sessions";
/// The keys every `list_other` row carries, null when its provider gave none.
pub const ROW_KEYS: [&str; 8] = ["session_id", "parent", "state", "live", "alive", "kind", "name", "transcript"];


const OWN_STOP: &str = "that is your own session; stopping it ends this conversation. Pass confirm=true to proceed.";
const TERMINAL_WAIT: &str =
    "a terminal session stays open; the wake line is typed in when every listed session has retired. End your turn now";

fn flag(args: &Value, key: &str, default: bool) -> bool {
    bool_lenient(args.get(key), default)
}

fn int(args: &Value, key: &str) -> i64 {
    int_lenient(args.get(key), 0)
}

/// The `to` a verb names, None for the caller's own session, or the refusal of a malformed one.
fn to_arg(args: &Value) -> Result<Option<Ref>, Value> {
    Ref::from_args(args).map_err(|e| reason(&e))
}

/// The `to` a verb requires, or the refusal of a missing or malformed one.
fn required_to(args: &Value) -> Result<Ref, Value> {
    to_arg(args)?.ok_or_else(|| reason("to is required: {id} or {name}"))
}

/// Unwraps a `to_arg` or `required_to` result, returning its refusal as the verb's reply.
macro_rules! or_refuse {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(refused) => return Ok(refused),
        }
    };
}

/// A field as Python's `str()` prints it.
fn shown(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "None".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn reason(text: &str) -> Value {
    json!({"ok": false, "reason": text})
}

/// The refusal of an effort above high, the upper limit for any session an agent starts or retunes.
/// Codex has levels above `max`, so a level that is not known to be low enough is refused too.
fn over_limit(level: Option<&Value>) -> Option<Value> {
    let level = level.and_then(Value::as_str).filter(|l| !l.is_empty())?;
    awm_trust::trust::check_effort(level).err().map(|e| reason(&e.to_string()))
}

/// What finds a session and says what it waits for, without the empty fields.
fn brief_row(r: &Value) -> Value {
    let scope = [text(r, "project"), text(r, "scope")].into_iter().flatten().collect::<Vec<_>>().join("/");
    let link = r["open"]["value"].as_str().or(text(r, "link"));
    let all = [("name", text(r, "name")), ("id", text(r, "session_id")), ("node", text(r, "node")), ("scope", Some(scope.as_str())), ("state", text(r, "state")), ("needs", text(r, "needs")), ("link", link)];
    Value::Object(all.into_iter().filter_map(|(k, v)| Some((k.to_string(), json!(v.filter(|v| !v.is_empty())?)))).collect())
}

impl<G: Gateway> App<G> {
    /// Run `verb` for `frame`'s caller. Every failure answers `{ok: false, error}`.
    pub async fn handle(self: &Arc<Self>, verb: &str, frame: &Frame, args: &Value) -> Value {
        let out = match verb {
            "message_self" => self.message_self(frame, args).await,
            "compact" => self.compact(frame, args).await,
            "mode" => self.mode(frame, args).await,
            "enter_plan" => self.enter_plan(frame).await,
            "remote_control" => {
                let extra = json!({"on": flag(args, "on", false), "name": args.get("name").filter(|n| truthy(Some(n)))});
                self.on_target(frame, args, "remote_control", Some("remote_control"), extra).await
            }
            "model" => self.on_target(frame, args, "set", Some("model"), json!({"model": args.get("model")})).await,
            "effort" => match over_limit(args.get("level")) {
                Some(refused) => Ok(refused),
                None => self.on_target(frame, args, "set", Some("effort"), json!({"effort": args.get("level")})).await,
            },
            "rename" => self.on_target(frame, args, "set", Some("rename"), json!({"name": args.get("name")})).await,
            "cd" => self.cd(frame, args).await,
            "mcp" => {
                let extra = json!({"action": args.get("action"), "server": args.get("server")});
                self.on_target(frame, args, "mcp", Some("mcp"), extra).await
            }
            "interrupt" => self.on_target(frame, args, "interrupt", Some("interrupt"), json!({})).await,
            "stop" => self.stop(frame, args).await,
            "link" => self.on_target(frame, args, "link", None, json!({})).await,
            "message" => self.message(frame, args).await,
            "pending" => Ok(self.pending(frame).await),
            "whoami" => self.whoami(frame).await,
            "session_of" => self.session_of(args).await,
            "start_other" => self.start_other(frame, args).await,
            "continues_from" => self.continues_from(frame, args).await,
            "list_other" => Ok(self.list_other(frame, args).await),
            "probe" => Ok(self.probe(args).await),
            "stop_other" => self.stop_other(frame, args).await,
            "resume_other" => self.resume_other(frame, args).await,
            "adopt_other" => self.on_other(frame, args, "adopt", "start_other", json!({})).await.map(|(out, _)| out),
            "wait" => self.wait(frame, args).await,
            "waits" => Ok(frame.sight.trim(self.holders_of_claims().await, "waits")),
            "models" => Ok(self.models().await),
            "retired" => Ok(self.retired(args).await),
            "trust_set" => self.trust_set(frame, args).await,
            "retired_among" => Ok(self.retired_among(args).await),
            "harness_event" => Ok(self.harness_event(args).await),
            _ => Ok(json!({"ok": false, "error": format!("unknown verb {}", str_repr(verb))})),
        };
        self.guarded(verb, frame, out).await
    }

    /// Turn a failure into `ok: false` with a reason, and log it once. Never logs the args: a
    /// `text` is the caller's own prompt.
    async fn guarded(&self, verb: &str, frame: &Frame, out: Result<Value, Failure>) -> Value {
        match out {
            Ok(v) => {
                if v.is_object() && !ok_or_absent(&v) {
                    let why = v.get("reason").filter(|r| truthy(Some(r))).or_else(|| v.get("error"));
                    tracing::info!("reflection: {verb} refused for caller {}: {}", frame.shown(), shown(why));
                }
                v
            }
            Err(e) => {
                let mut why = e.to_string();
                let unknown = matches!(&e, Failure::Harness(HarnessError::Unknown(_)));
                if let Failure::Harness(HarnessError::Unknown(r)) = &e {
                    // Only a session of this node looks further: a call for a session elsewhere
                    // must not fan out again from here.
                    if frame.session_id.is_some() && frame.node.is_none() {
                        why.push_str(&crate::peers::hint_text(&self.holders(r).await));
                    }
                }
                tracing::warn!("reflection: {verb} failed for caller {}: {why}", frame.shown());
                let mut out = json!({"ok": false, "error": why});
                if unknown && verb == "message" {
                    out["code"] = json!("gone");
                }
                out
            }
        }
    }

    // --- the caller's own session ------------------------------------------------

    async fn own(&self, frame: &Frame, verb: &str, extra: Value) -> Result<(Provider, Value, Value), Failure> {
        let (p, who) = self.resolve_caller(frame).await?;
        let out = self.harness_call(&p, verb, merged(&frame.me(), &extra)).await?;
        Ok((p, who, out))
    }

    async fn with_ticket(&self, p: &Provider, who: &Value, out: Value) -> Value {
        if truthy(out.get("ticket")) {
            let t = Ticket {
                ticket: shown(out.get("ticket")),
                session_id: text(who, "session_id").unwrap_or_default().into(),
                tool: p.tool.clone(),
                command: text(&out, "text").unwrap_or_default().into(),
                followup: text(&out, "followup").unwrap_or_default().into(),
                name: text(who, "name").unwrap_or_default().into(),
                cwd: text(who, "cwd").map(str::to_string),
            };
            self.open_ticket(&t).await;
        }
        out
    }

    async fn message_self(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let extra = json!({
            "text": self.provider_value(frame, args.get("text"), None).await,
            "submit": flag(args, "enter", true),
            "delay_ms": int(args, "delay_ms"),
            "confirm": flag(args, "confirm", false),
            "followup": self.provider_value(frame, args.get("followup"), None).await,
        });
        let (p, who, out) = self.own(frame, "send", extra).await?;
        Ok(self.with_ticket(&p, &who, out).await)
    }

    async fn compact(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let extra = json!({"delay_ms": int(args, "delay_ms"), "followup": self.provider_value(frame, args.get("followup"), None).await});
        let (p, who, out) = self.own(frame, "compact", extra).await?;
        Ok(self.with_ticket(&p, &who, out).await)
    }

    async fn mode(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        Ok(self.own(frame, "mode", json!({"expect_session": args.get("expect_session")})).await?.2)
    }

    async fn enter_plan(&self, frame: &Frame) -> Result<Value, Failure> {
        Ok(self.own(frame, "plan_mode", json!({"on": true})).await?.2)
    }

    async fn whoami(&self, frame: &Frame) -> Result<Value, Failure> {
        let (p, who) = self.resolve_caller(frame).await?;
        let sid = text(&who, "session_id").unwrap_or_default().to_string();
        let session = text(&who, "name").map_or_else(|| json!(sid), |n| json!(n));
        let extra = json!({"ok": true, "harness": p.tool, "platform": p.code, "trust": self.level(&who).await,
                           "session": session});
        Ok(merged(&who, &extra))
    }

    /// The session at `pid`, or the one that holds `key`, with its mode and trust, for the
    /// gateway's gate and stamps. One `resolve` per provider answers every case: a pid no harness
    /// plugin claims is `known: false`, with the mode the plugins say of it (null when it is
    /// positively not a started session), or `unknown` when none could say. `owned: true` says a
    /// harness runs the pid but the call brought no valid key for one of its sessions.
    async fn session_of(&self, args: &Value) -> Result<Value, Failure> {
        let pid = int(args, "pid");
        let ask = json!({"pid": (pid > 0).then_some(pid), "key": args.get("key")});
        let answers: Vec<(Provider, Value)> = self
            .everyone_here("resolve", &ask)
            .await
            .into_iter()
            .filter_map(|(p, got)| got.map_err(|e| tracing::info!("reflection: {e}")).ok().map(|v| (p, v)))
            .collect();
        match crate::providers::pid_owner(pid, &answers) {
            Err(e @ HarnessError::Ambiguous(_)) => Err(e.into()),
            Err(e) => {
                let modes: Vec<&Value> = answers.iter().filter_map(|(_, r)| r.get("mode")).collect();
                // A key that nobody claims may belong to a harness that is restarting.
                let unclaimed_key = pid <= 0 && truthy(args.get("key"));
                let mode = if modes.is_empty() || (unclaimed_key && !matches!(e, HarnessError::Owned(_))) {
                    json!(UNKNOWN_MODE)
                } else {
                    modes.into_iter().find(|m| !m.is_null()).cloned().unwrap_or(Value::Null)
                };
                let owned = matches!(e, HarnessError::Owned(_));
                Ok(json!({"ok": true, "known": false, "owned": owned, "mode": mode, "reason": e.to_string()}))
            }
            Ok((p, who)) => {
                let mode = who.get("mode").cloned().unwrap_or(json!(UNKNOWN_MODE));
                let extra = json!({"ok": true, "known": true, "harness": p.tool, "platform": p.code, "mode": mode,
                                   "trust": self.level(&who).await});
                Ok(merged(&who, &extra))
            }
        }
    }

    // --- a session named by `to`, or the caller's own --------------------------------

    /// The target `named` as its harness describes it, or `named` with `known: false`.
    async fn described(&self, p: &Provider, named: &Map<String, Value>) -> Value {
        let unknown = || merged(&Value::Object(named.clone()), &json!({"known": false}));
        match self.harness_call(p, "status", Value::Object(named.clone())).await {
            Ok(who) if !is_false(&who, "ok") && text(&who, "session_id").is_some() => who,
            _ => unknown(),
        }
    }

    /// The one target-and-steer helper: the provider and target args of the session `to` names,
    /// else of the caller's own session, and the level of a session the calling session names. A
    /// `to` is a steer, checked when `steer` names the verb.
    pub(crate) async fn steer_target(&self, frame: &Frame, to: Option<&Ref>, steer: Option<&str>) -> Result<(Provider, Map<String, Value>, Option<String>), Failure> {
        let (p, named) = self.target(to, frame).await?;
        let caller = self.caller_level(frame).await;
        if to.is_none() || caller.is_none() {
            return Ok((p, named, None));
        }
        let target = self.described(&p, &named).await;
        if let Some(verb) = steer {
            self.check_steer(caller.as_ref(), verb, Some(&target)).await?;
        }
        let receiver = self.level(&target).await;
        Ok((p, named, Some(receiver)))
    }

    async fn on_target(&self, frame: &Frame, args: &Value, verb: &str, steer: Option<&str>, extra: Value) -> Result<Value, Failure> {
        let to = or_refuse!(to_arg(args));
        let (p, named, _) = self.steer_target(frame, to.as_ref(), steer).await?;
        Ok(self.harness_call(&p, verb, merged(&Value::Object(named), &extra)).await?)
    }

    /// A verb that needs a `to` and always checks the steer.
    async fn on_other(&self, frame: &Frame, args: &Value, verb: &str, steer: &str, extra: Value) -> Result<(Value, Map<String, Value>), Failure> {
        let to = match required_to(args) {
            Ok(to) => to,
            Err(refused) => return Ok((refused, Map::new())),
        };
        let (p, named, _) = self.steer_target(frame, Some(&to), Some(steer)).await?;
        let out = self.harness_call(&p, verb, merged(&Value::Object(named.clone()), &extra)).await?;
        Ok((out, named))
    }

    /// Record the level a session runs at from now on: a seat's, when the session claims it.
    /// Only a plugin on this node sets it; channel checks that the caller may.
    async fn trust_set(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        if frame.plugin.is_none() || frame.remote {
            return Ok(reason("trust_set is for a plugin on this node"));
        }
        let Some(level) = args.get("level").and_then(Value::as_str).filter(|l| l.parse::<awm_trust::Level>().is_ok()) else {
            return Ok(reason("trust_set names a level: trusted, cooperative or untrusted"));
        };
        let to = match required_to(args) {
            Ok(to) => to,
            Err(refused) => return Ok(refused),
        };
        let (p, named, _) = self.steer_target(frame, Some(&to), None).await?;
        let who = self.described(&p, &named).await;
        let Some(id) = text(&who, "session_id").map(str::to_string) else {
            return Ok(reason("no session answers that `to`"));
        };
        self.record_trust(&id, level, "seat").await;
        Ok(json!({"ok": true, "session_id": id, "trust": level}))
    }

    async fn stop(self: &Arc<Self>, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let to = or_refuse!(to_arg(args));
        let confirm = flag(args, "confirm", false);
        let (p, named) = match &to {
            Some(to) => self.steer_target(frame, Some(to), Some("stop")).await.map(|(p, named, _)| (p, named))?,
            None => {
                let (p, who) = self.resolve_caller(frame).await?;
                if !confirm {
                    return Ok(json!({"ok": false, "reason": OWN_STOP, "kind": "self"}));
                }
                (p, object(&json!({"session_id": who.get("session_id")})))
            }
        };
        let sid = text(&Value::Object(named.clone()), "session_id").map(str::to_string);
        let extra = json!({"keep": false, "confirm": confirm});
        let out = self.harness_call(&p, "stop", merged(&Value::Object(named), &extra)).await?;
        Ok(self.after_retire(out, sid.as_deref()).await)
    }

    /// A retired session ends its scope claims, and wakes its waiters here and on each peer (R51).
    async fn after_retire(self: &Arc<Self>, out: Value, session_id: Option<&str>) -> Value {
        let sid = text(&out, "session_id").or(session_id).map(str::to_string);
        let Some(sid) = sid.filter(|s| is_ok(&out) && ids::SessionId::parse(s).is_ok()) else { return out };
        self.release_claims(&sid).await;
        let woken = self.retire(&sid, true, |row| self.wake(row)).await;
        let app = self.clone();
        let told = sid.clone();
        self.detach(async move { app.tell_peers(&told).await });
        merged(&out, &json!({"woken": woken}))
    }

    async fn message(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let to = or_refuse!(required_to(args));
        let (p, named, receiver) = self.steer_target(frame, Some(&to), None).await?;
        let extra = json!({"text": self.provider_value(frame, args.get("text"), receiver.as_deref()).await, "confirm": flag(args, "confirm", false)});
        let mut out = self.harness_call(&p, "send", merged(&Value::Object(named), &extra)).await?;
        if is_false(&out, "ok") && truthy(out.get("unknown_ref")) && out.get("code").is_none() {
            out["code"] = json!("gone");
        }
        let actor = if is_ok(&out) { self.actor(frame).await } else { None };
        let hint = match &actor {
            Some(a) => self.first_message_hint(text(a, "session_id")).await,
            None => None,
        };
        Ok(match hint {
            Some(h) => merged(&out, &json!({"hint": h})),
            None => out,
        })
    }

    /// Move a session, claiming the scope it moves into (sessions lane, scope claims).
    async fn cd(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let to = or_refuse!(to_arg(args));
        let (p, named, _) = self.steer_target(frame, to.as_ref(), Some("cd")).await?;
        let before = self.harness_call(&p, "status", Value::Object(named.clone())).await?;
        let sid = text(&before, "session_id").or_else(|| named.get("session_id").and_then(Value::as_str)).unwrap_or_default().to_string();
        let path = args.get("path").and_then(Value::as_str);
        let place = self.scope_of(path).await;
        let interactive = before.get("kind").and_then(Value::as_str) == Some("interactive");
        let mut claim = json!("unavailable");
        let mut warning = None;
        if let (Some((project, scope)), false) = (&place, sid.is_empty()) {
            let ask = json!({"project": project, "scope": scope, "session_id": sid, "pid": before.get("pid"), "terminal": interactive});
            if let Some(got) = self.scopes_call("claim", ask).await {
                if !ok_or_absent(&got) && !truthy(got.get("claimed")) {
                    let why = text(&got, "reason").map(str::to_string);
                    if !interactive {
                        let why = why.unwrap_or_else(|| format!("{project}/{scope} is held by {}", shown(got.get("holder"))));
                        return Ok(json!({"ok": false, "claim": got, "reason": why}));
                    }
                    warning = Some(why.unwrap_or_else(|| format!("{project}/{scope} is held")));
                }
                claim = got;
            }
        }
        let line = match &place {
            Some((project, scope)) => self.brief_line(project, scope).await,
            None => String::new(),
        };
        let mut extra = json!({"cwd": args.get("path")});
        if !line.is_empty() {
            extra["brief"] = json!(line);
        }
        let out = self.harness_call(&p, "set", merged(&Value::Object(named), &extra)).await?;
        let old = self.scope_of(text(&before, "cwd")).await;
        if let Some((project, scope)) = old.as_ref().filter(|o| is_ok(&out) && Some(*o) != place.as_ref() && !sid.is_empty() && claim != json!("unavailable")) {
            self.scopes_call("release", json!({"project": project, "scope": scope, "session_id": sid})).await;
        }
        let mut out = merged(&out, &json!({"claim": claim}));
        if let Some(w) = warning {
            out["warning"] = json!(w);
        }
        Ok(out)
    }

    /// Every change that waits or was lost. A caller that may not see all projects gets the rows of
    /// the sessions it can list.
    async fn pending(&self, frame: &Frame) -> Value {
        let mut rows = vec![];
        for (p, out) in self.answers("pending", &json!({})).await {
            for r in out.get("pending").and_then(Value::as_array).cloned().unwrap_or_default() {
                if r.is_object() {
                    rows.push(merged(&r, &json!({"harness": p.tool})));
                }
            }
        }
        let lost: Vec<Value> = self.recent_lost().await.iter().map(|e| merged(e, &json!({"state": "lost"}))).collect();
        let mut lists = [rows, self.open_tickets().await, lost];
        if !frame.sight.is_open() {
            let listed = self.list_other(frame, &json!({"include_stopped": true})).await;
            let ids: Vec<&str> = listed["sessions"].as_array().into_iter().flatten().filter_map(|r| text(r, "session_id")).collect();
            lists.iter_mut().for_each(|l| l.retain(|r| text(r, "session_id").is_some_and(|id| ids.contains(&id))));
        }
        let [rows, tickets, lost] = lists;
        json!({"ok": true, "pending": rows, "tickets": tickets, "lost": lost})
    }

    // --- lifecycle ---------------------------------------------------------------

    async fn start_other(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let caller = self.caller_level(frame).await;
        self.check_steer(caller.as_ref(), "start_other", None).await?;
        if let Some(refused) = over_limit(args.get("effort")).filter(|_| !frame.is_person()) {
            return Ok(refused);
        }
        let mut fwd = declared(args);
        // The gateway routed the call by it and leaves it in the arguments.
        fwd.remove("node");
        let follows = match fwd.remove("continues_from").filter(|f| truthy(Some(f))) {
            Some(named) => match self.earlier(&shown(Some(&named))).await {
                Ok(id) => Some(id),
                Err(why) => return Ok(reason(&why)),
            },
            None => None,
        };
        let p = match self.choose(&mut fwd).await? {
            Ok(p) => p,
            Err(why) => return Ok(reason(&why)),
        };
        if let Some(why) = crate::models::refuse_options(&p, &fwd) {
            return Ok(reason(&why));
        }
        let requested = match args.get("trust").filter(|t| truthy(Some(t))) {
            Some(t) => Some(shown(Some(t))),
            None if truthy(args.get("isolated")) => Some(ISOLATED_TRUST.to_string()),
            None => None,
        };
        let level = self.start_level(caller.as_ref(), requested.as_deref()).await?;
        // A lobby start claims nothing until its own `cd`.
        let place = (truthy(args.get("project")) && truthy(args.get("scope")) && !truthy(args.get("suggest")))
            .then(|| (shown(args.get("project")), shown(args.get("scope"))));
        if let Some((project, scope)) = &place {
            if let Some(holder) = self.held_by(project, scope).await {
                let why = format!(
                    "session {} holds {project}/{scope}. Start the session elsewhere, or ask Tony on the board (R7).",
                    shown(holder.get("session_id"))
                );
                return Ok(json!({"ok": false, "holder": holder, "reason": why}));
            }
        }
        if frame.is_person() {
            // The words are Tony's own, so no sender goes before them. cch holds the effort limit itself and
            // takes this mark from reflection alone; `declared` drops one that a caller sends.
            if p.code.as_deref() == Some(ids::Platform::Claude.code()) {
                fwd.insert("_person".into(), json!(true));
            }
        } else if fwd.contains_key("prompt") {
            let prompt = self.provider_value(frame, args.get("prompt"), Some(&level)).await;
            fwd.insert("prompt".into(), prompt);
        }
        let lowered = !level.is_empty() && level != crate::trust::DEFAULT_LEVEL;
        // The session may run its prompt and call awm before this start returns.
        let _held = if lowered { Some(self.starting(&p, &level).await) } else { None };
        let mut out = self.harness_call(&p, "start", Value::Object(fwd)).await?;
        let Some(sid) = text(&out, "session_id").map(str::to_string) else { return Ok(out) };
        if !is_ok(&out) {
            return Ok(out);
        }
        // The first link wins, and the claim links a session to the one its scope was branched from.
        if let Some(parent) = self.actor(frame).await.as_ref().and_then(|a| text(a, "session_id")) {
            self.record_parent(&sid, parent, "start").await;
        }
        if let Some(place) = &place {
            out = self.start_claim(&p, place, out).await;
            if !is_ok(&out) {
                return Ok(out);
            }
        }
        if let Some(from) = &follows {
            out["continues_from"] = json!(from);
            if !self.record_parent(&sid, from, "follows").await {
                out["warning"] = json!("the link to the session it continues from was not recorded; set it with `continues_from`");
            }
        }
        out["harness"] = json!(p.tool);
        out["open"] = crate::models::open_of(&out);
        if !level.is_empty() {
            let origin = match &frame.session_id {
                Some(sid) => format!("session:{sid}"),
                None => frame.plugin.clone().unwrap_or_else(|| "service".into()),
            };
            if !self.record_trust(&sid, &level, &origin).await && lowered {
                let why = format!("could not record that {sid} runs as {level}, so the start was undone");
                return Ok(json!({"ok": false, "stopped": self.undo_start(&p, &sid).await, "reason": why}));
            }
            out["trust"] = json!(level);
        }
        Ok(out)
    }

    /// Stop a session whose start could not be finished: its id, or null when it did not stop.
    async fn undo_start(&self, p: &Provider, sid: &str) -> Value {
        match self.harness_call(p, "stop", json!({"session_id": sid, "keep": false, "confirm": true})).await {
            Ok(st) if ok_or_absent(&st) => json!(sid),
            got => {
                tracing::warn!("reflection: could not stop {sid}, whose start failed: {got:?}");
                Value::Null
            }
        }
    }

    /// Claim the scope a started session runs in, or stop the session (scopes.md R42). The claim
    /// carries the new session's pid, so it ends with the session's process. A session with no
    /// process of its own has no pid, and its claim ends when it retires.
    async fn start_claim(&self, p: &Provider, place: &(String, String), out: Value) -> Value {
        let (project, scope) = place;
        let sid = text(&out, "session_id").unwrap_or_default().to_string();
        let new_pid = match self.harness_call(p, "status", json!({"session_id": sid})).await {
            Ok(st) => st.get("pid").cloned().unwrap_or(Value::Null),
            Err(e) => {
                tracing::warn!("reflection: no pid for the new session {sid}: {e}");
                Value::Null
            }
        };
        let ask = json!({"project": project, "scope": scope, "session_id": sid, "pid": new_pid});
        let Some(got) = self.scopes_call("claim", ask).await else { return merged(&out, &json!({"claim": "unavailable"})) };
        if ok_or_absent(&got) || truthy(got.get("claimed")) {
            return merged(&out, &json!({"claim": got}));
        }
        let why = text(&got, "reason").map_or_else(|| format!("{project}/{scope} is held by {}", shown(got.get("holder"))), str::to_string);
        json!({"ok": false, "claim": got, "stopped": self.undo_start(p, &sid).await, "reason": why})
    }

    /// Whether the caller may learn how to open a session as a person: a plugin, or a trusted
    /// caller of this node.
    async fn may_open(&self, frame: &Frame) -> bool {
        if frame.plugin.is_some() {
            return true;
        }
        match self.actor(frame).await {
            Some(actor) => self.level(&actor).await == crate::trust::DEFAULT_LEVEL,
            None => frame.session_id.is_none() && !frame.remote,
        }
    }

    /// Every session of every provider. A provider that fails, or that a failed call left marked
    /// down, adds an entry to `errors`, and the verb still answers.
    async fn list_other(&self, frame: &Frame, args: &Value) -> Value {
        let mut fwd = declared(args);
        let brief = truthy(fwd.remove("brief").as_ref());
        let fwd = Value::Object(fwd);
        let (providers, down) = self.providers_and_down().await;
        let asks = providers.iter().map(|p| self.harness_call(p, "list", fwd.clone()));
        let answers = join_all(asks).await;
        let mut errors: Vec<Value> = down
            .iter()
            .map(|p| {
                let at = p.node.as_deref().unwrap_or("this node");
                json!({"harness": p.tool, "node": p.node, "error": format!("{} on {at} failed a call lately; it is skipped for {} s", p.tool, DOWN_FOR.as_secs())})
            })
            .collect();
        let (mut rows, mut extras) = (vec![], Map::new());
        for (p, got) in providers.iter().zip(answers) {
            let got = match got {
                Err(e) => {
                    errors.push(json!({"harness": p.tool, "error": e.to_string()}));
                    continue;
                }
                Ok(got) if is_false(&got, "ok") => {
                    errors.push(merged(&json!({"harness": p.tool}), &got));
                    continue;
                }
                Ok(got) => got,
            };
            let node = p.node.clone().unwrap_or_else(|| self.node.name());
            for r in got.get("sessions").and_then(Value::as_array).cloned().unwrap_or_default() {
                if r.is_object() {
                    rows.push(merged(&r, &json!({"harness": p.tool, "node": node})));
                }
            }
            for key in ["pool", "daemon"] {
                if let Some(v) = got.get(key) {
                    extras.insert(key.into(), v.clone());
                }
            }
        }
        rows = frame.sight.visible_rows(rows);
        // Another node also sees no session that ever entered a private folder, no transcript and
        // no pool.
        if frame.remote {
            rows = awm_plugin_sdk::privacy::visible_rows(rows, true);
            rows.iter_mut().filter_map(Value::as_object_mut).for_each(|r| drop(r.remove("transcript")));
            extras.remove("pool");
        }
        let may_open = self.may_open(frame).await;
        // `trust` is the recorded level, or the row's own for a session with no record.
        let data = self.trust_data().await;
        for r in rows.iter_mut() {
            let level = recorded_in(&data, text(r, "session_id"));
            r["trust"] = level.map_or_else(|| r.get("trust").cloned().unwrap_or(Value::Null), |l| json!(l));
            if let Some(link) = text(r, "link").map(str::to_string) {
                r["rc_url"] = json!(link);
            }
            r["open"] = if may_open { crate::models::houston_of(r) } else { Value::Null };
            for key in ROW_KEYS {
                if r.get(key).is_none() {
                    r[key] = Value::Null;
                }
            }
        }
        if brief {
            rows = rows.iter().map(brief_row).collect();
            extras.clear();
        }
        let mut out = json!({"ok": true, "sessions": rows});
        if !errors.is_empty() {
            out["errors"] = json!(errors);
        }
        merged(&out, &Value::Object(extras))
    }

    /// Whether `target` answers this node, as each provider here that serves `probe` sees it.
    /// The argument is not `node`, which the SDK takes as the node to run the verb on.
    async fn probe(&self, args: &Value) -> Value {
        let node = text(args, "target").map(str::trim).unwrap_or_default().to_string();
        if node.is_empty() {
            return reason("probe needs a target node");
        }
        let probers: Vec<Provider> = self.providers().await.into_iter().filter(|p| p.serves("probe")).collect();
        if probers.is_empty() {
            return reason("no harness plugin on this node serves probe");
        }
        let asks = probers.iter().map(|p| self.harness_call(p, "probe", json!({"node": node})));
        let rows: Vec<Value> = probers
            .iter()
            .zip(join_all(asks).await)
            .map(|(p, got)| match got {
                Ok(v) => merged(&json!({"harness": p.tool}), &v),
                Err(e) => json!({"harness": p.tool, "ok": false, "error": e.to_string()}),
            })
            .collect();
        let best = rows
            .iter()
            .find(|r| r.get("answers") == Some(&json!(true)))
            .or_else(|| rows.iter().find(|r| r.get("answers").is_some_and(Value::is_boolean)))
            .unwrap_or(&rows[0]);
        let mut out = best.clone();
        if rows.len() > 1 {
            out["probes"] = json!(rows);
        }
        out
    }

    async fn stop_other(self: &Arc<Self>, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let (out, named) = self.on_other(frame, args, "stop", "stop_other", json!({"keep": false})).await?;
        let sid = named.get("session_id").and_then(Value::as_str).map(str::to_string);
        Ok(self.after_retire(out, sid.as_deref()).await)
    }

    async fn resume_other(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let to = or_refuse!(required_to(args));
        let (p, named, receiver) = self.steer_target(frame, Some(&to), Some("resume_other")).await?;
        let extra = json!({
            "prompt": self.provider_value(frame, args.get("prompt"), receiver.as_deref()).await,
            "model": args.get("model"), "effort": args.get("effort"),
        });
        let out = self.harness_call(&p, "resume", merged(&Value::Object(named.clone()), &extra)).await?;
        if is_ok(&out) {
            for sid in [named.get("session_id"), out.get("session_id")].into_iter().flatten().filter_map(Value::as_str) {
                self.drop_wait(sid).await;
            }
        }
        Ok(out)
    }

    // --- wait --------------------------------------------------------------------

    async fn wait(&self, frame: &Frame, args: &Value) -> Result<Value, Failure> {
        let raw: Vec<Value> = match args.get("until") {
            Some(Value::String(s)) => s.replace(',', " ").split_whitespace().map(|u| json!(u)).collect(),
            Some(Value::Array(a)) => a.clone(),
            _ => vec![],
        };
        if raw.is_empty() {
            return Ok(reason("until is required: the session ids to wait for"));
        }
        let mut until: Vec<String> = vec![];
        for u in &raw {
            let text_u = u.as_str().map_or_else(|| u.to_string(), |s| s.trim().to_lowercase());
            match u.as_str().and_then(ids::SessionId::checked) {
                Some(id) => {
                    if !until.contains(&id) {
                        until.push(id);
                    }
                }
                _ => {
                    return Ok(reason(&format!(
                        "{} is not an R9 session id; wait takes session ids, as start_other returns them",
                        str_repr(&text_u)
                    )))
                }
            }
        }
        let (p, who) = self.resolve_caller(frame).await?;
        let sid = text(&who, "session_id").unwrap_or_default().to_string();
        if until.contains(&sid) {
            return Ok(reason("a session cannot wait on itself"));
        }
        let mut already = self.retired_here(&until).await;
        already.extend(self.retired_elsewhere(until.clone()).await);
        if until.iter().all(|u| already.contains(u)) {
            return Ok(json!({"ok": true, "waiting": false, "until": until,
                             "reason": "every session in until has already retired; carry on"}));
        }
        let kept = text(&who, "kind") == Some("bg");
        let row = self
            .add_wait(NewWait {
                session_id: sid.clone(),
                until,
                tool: p.tool.clone(),
                kept,
                name: text(&who, "name").unwrap_or_default().into(),
                cwd: text(&who, "cwd").map(str::to_string),
                retired: already,
            })
            .await;
        if !kept {
            return Ok(json!({"ok": true, "waiting": true, "until": row["until"], "retired": row["retired"],
                             "terminal": true, "note": TERMINAL_WAIT}));
        }
        let stop = json!({"session_id": sid, "keep": true, "confirm": true});
        let out = self.harness_call(&p, "stop", stop).await?;
        if !is_ok(&out) {
            self.drop_wait(&sid).await;
            return Ok(merged(&out, &json!({"waiting": false})));
        }
        Ok(merged(&out, &json!({"ok": true, "waiting": true, "until": row["until"], "retired": row["retired"]})))
    }

    async fn retired(&self, args: &Value) -> Value {
        let Some(sid) = args.get("session_id").and_then(Value::as_str).and_then(ids::SessionId::checked) else {
            return reason("session_id is required: an R9 session id");
        };
        json!({"ok": true, "woken": self.retire(&sid, false, |row| self.wake(row)).await})
    }

    async fn retired_among(&self, args: &Value) -> Value {
        let asked: Vec<String> = args
            .get("session_ids")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|s| s.as_str().and_then(ids::SessionId::checked)).collect())
            .unwrap_or_default();
        let mut gone = self.retired_here(&asked).await;
        let unretired: Vec<&String> = asked.iter().filter(|s| !gone.contains(s)).collect();
        let states = join_all(unretired.iter().map(|s| self.session_state(s))).await;
        let known: Vec<&String> = unretired.into_iter().zip(states).filter(|(_, st)| matches!(st.as_deref(), Some("live" | "stopped"))).map(|(s, _)| s).collect();
        gone.sort();
        gone.dedup();
        json!({"ok": true, "retired": gone, "known": known})
    }

    // --- events from the providers -------------------------------------------------

    /// A provider's report: a command with a follow-up ended (`done`, `lost`), or a session
    /// cleared itself (`clear`). Each report also starts a sweep of the tickets.
    pub async fn harness_event(self: &Arc<Self>, args: &Value) -> Value {
        let event = declared(args);
        let out = match event.get("kind").and_then(Value::as_str) {
            Some(kind) if LIFECYCLE.contains(&kind) => {
                if kind == "stopped" {
                    self.kick_report(event.get("session_id").and_then(Value::as_str));
                }
                return self.lifecycle(&event).await;
            }
            Some("clear") => self.cleared(&event).await,
            _ => self.record_event(event).await,
        };
        self.kick_sweep();
        out
    }

    /// A provider's lifecycle report, onto `reflection/sessions`. It is not a ticket, so no
    /// ledger row is kept and a provider never resends one.
    async fn lifecycle(&self, event: &Map<String, Value>) -> Value {
        let field = |k: &str| event.get(k).cloned().unwrap_or(Value::Null);
        let place = self.scope_of(event.get("cwd").and_then(Value::as_str)).await;
        let (project, scope) = place.map_or((None, None), |(p, s)| (Some(p), Some(s)));
        let ts = chrono::DateTime::from_timestamp_millis(self.node.now_ms()).map(|t| t.to_rfc3339());
        let mut out = json!({"event": field("kind"), "session_id": field("session_id"), "name": field("name"),
                             "node": self.node.name(), "project": project, "scope": scope, "kind": field("session_kind"), "ts": ts});
        for key in ["rc_url", "state", "needs", "retired", "pool", "private"] {
            if let Some(v) = event.get(key).filter(|v| truthy(Some(v))) {
                out[key] = v.clone();
            }
        }
        self.node.emit(SESSIONS_TOPIC, out);
        json!({"ok": true})
    }

    /// Name this node's live sessions, by id and by name, to the browser, which closes the seats
    /// of the rest (fleet.md R102). `gone` just stopped, though a provider may still list it. A
    /// burst of kicks costs one report, or two when it lands while one runs.
    pub fn kick_report(self: &Arc<Self>, gone: Option<&str>) {
        self.report_due.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_default().extend(gone.map(str::to_string));
        let app = self.clone();
        self.detach(async move { app.report_live().await });
    }

    /// A list with a provider error is not sent: a missing row would close a live seat.
    async fn report_live(&self) {
        const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
        let _turn = self.reporting.lock().await;
        let Some(gone) = self.report_due.lock().unwrap_or_else(|p| p.into_inner()).take() else { return };
        let out = self.list_other(&Frame::default(), &json!({})).await;
        if out.get("errors").is_some() {
            return;
        }
        let live: Vec<&str> = out["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| awm_plugin_sdk::holders::row_live(r) && !text(r, "session_id").is_some_and(|id| gone.iter().any(|g| g == id)))
            .flat_map(|r| [text(r, "session_id"), text(r, "name")])
            .flatten()
            .collect();
        let args = json!({"live": live});
        let reports = self.gw.nodes_with("browser").into_iter().map(|node| {
            let call = Call::new("browser", "sessions_live", args.clone(), TIMEOUT).node(Some(&node));
            async move {
                if let Err(e) = self.gw.call(call).await {
                    tracing::debug!("reflection: the browser on {node} did not take this node's live sessions: {e}");
                }
            }
        });
        futures_util::future::join_all(reports).await;
    }

    /// A session cleared itself: its new id takes the old one as its parent (sessions.md R13).
    async fn cleared(&self, event: &Map<String, Value>) -> Value {
        let id = |k: &str| event.get(k).and_then(Value::as_str).and_then(ids::SessionId::checked);
        let (Some(new), Some(old)) = (id("session_id"), id("parent")) else {
            return json!({"ok": false, "error": "a clear needs session_id and parent as session ids"});
        };
        let data = self.trust_data().await;
        if let (None, Some(level)) = (recorded_in(&data, Some(&new)), recorded_in(&data, Some(&old))) {
            self.record_trust(&new, &level, &format!("session:{old}")).await;
        }
        json!({"ok": true, "recorded": self.record_parent(&new, &old, "clear").await})
    }

    // --- boot ----------------------------------------------------------------------

    /// What a start does once the service is reachable: read the waits once, waking any whose
    /// sessions retired meanwhile, and sweep the tickets.
    pub async fn boot(self: Arc<Self>) {
        let app = &self;
        let lost = app
            .check_waits(
                |sid| async move { app.state_anywhere(&sid).await },
                |sids| async move { app.retired_elsewhere(sids).await },
                |row| app.wake(row),
            )
            .await;
        if !lost.is_empty() {
            tracing::warn!("reflection: {} waited-on sessions are lost", lost.len());
        }
        self.kick_sweep();
        self.kick_report(None);
    }
}
