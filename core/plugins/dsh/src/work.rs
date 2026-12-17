//! The plan under review and the background work of a session: the verbs `plan`, `plan_answer`,
//! `work`, `work_output` and `work_stop`.
//!
//! The fork asks for a plan's review as a question marked `plan-review`, so a plan is a pending ask
//! of [`crate::waiting::Waiting`]. Its todos come with the session's row, its background commands
//! with the `session/jobs` snapshots of `events.mux`, and its subagents from `subagent.list`. The
//! fork lets a client read neither a command's output nor kill a command, only interrupt a
//! continuable subagent's turn.

use awm_harness::contract::args::{bool_lenient, text};
use awm_harness::contract;
use serde_json::{json, Value};

use crate::fork::ForkError;
use crate::sessions::{text_of, unsupported, Sessions, Who};

/// Work that ended, newest first, kept in an answer.
const ENDED_KEPT: usize = 20;

fn work_state(status: &str) -> &'static str {
    match status {
        "completed" => "done",
        "killed" => "stopped",
        "failed" => "failed",
        _ => "running",
    }
}

impl Sessions {
    /// The visible session `args` name, or the refusal to answer.
    async fn visible(&self, args: &Value, who: &Who) -> Result<Result<Value, Value>, ForkError> {
        let row = self.target(args, who).await?;
        Ok(match Self::barred(&row, who) {
            Some(refusal) => Err(refusal),
            None => Ok(row),
        })
    }

    /// The plan that waits for a person: one pending ask that reads as a plan review.
    pub async fn plan(&self, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let row = match self.visible(args, who).await? {
            Ok(row) => row,
            Err(refusal) => return Ok(refusal),
        };
        let found = self.waiting.of(&text_of(&row, "fork_session_id")).into_iter().find_map(|p| Some((p.review()?, p)));
        let plan = found.map(|(review, p)| json!({"id": p.rpc_id, "at": p.at, "text": review.plan, "path": null}));
        Ok(json!({"ok": true, "plan": plan}))
    }

    /// Answer the plan `id` with the fork's own two labels. Rejecting sends the reason as the
    /// answer's free text, which the plan tool hands the agent as feedback.
    pub async fn plan_answer(&self, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let row = match self.visible(args, who).await? {
            Ok(row) => row,
            Err(refusal) => return Ok(refusal),
        };
        let fork_id = text_of(&row, "fork_session_id");
        let asked = text(args.get("id"));
        let waiting = self.waiting.of(&fork_id).into_iter().find_map(|p| Some((p.review()?, p)));
        let Some((review, pending)) = waiting.filter(|(_, p)| asked.as_deref() == Some(p.rpc_id.as_str())) else {
            return Ok(contract::refusal("that plan is not the one waiting any more"));
        };
        let answer = if bool_lenient(args.get("approve"), false) {
            json!({"id": review.question_id, "selected": [review.approve]})
        } else {
            let Some(reason) = text(args.get("reason")).filter(|r| !r.trim().is_empty()) else { return Ok(contract::refusal("rejecting a plan needs a reason")) };
            let Some(decline) = review.decline else { return Ok(contract::refusal("the plan offers no way to reject it")) };
            json!({"id": review.question_id, "selected": [decline], "custom": reason})
        };
        self.fork.respond(&pending.rpc_id, json!({"sessionId": fork_id, "answer": {"answers": [answer]}})).await?;
        Ok(json!({"ok": true, "answered": true}))
    }

    /// The direct subagents of the session `row`, as `(id, mode, running, label)`.
    pub async fn children(&self, row: &Value) -> Result<Vec<(String, String, bool, Option<String>)>, ForkError> {
        let listed = self.fork.rpc("subagent.list", json!({"parentSessionId": text_of(row, "fork_session_id")})).await?;
        let entries = listed["entries"].as_array().into_iter().flatten().filter(|e| e["kind"] == "child");
        Ok(entries
            .filter_map(|e| Some((e["id"].as_str()?.to_string(), e["mode"].as_str()?.to_string(), e["activity"] == "running", e["label"].as_str().map(str::to_string))))
            .collect())
    }

    /// One subagent of `row` by id, as `(id, mode, running)`.
    pub async fn child(&self, row: &Value, id: &str) -> Result<Option<(String, String, bool)>, ForkError> {
        Ok(self.children(row).await?.into_iter().find(|c| c.0 == id).map(|(id, mode, running, _)| (id, mode, running)))
    }

    /// The todos, the subagents and the background commands of a session.
    pub async fn work(&self, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let row = match self.visible(args, who).await? {
            Ok(row) => row,
            Err(refusal) => return Ok(refusal),
        };
        let todos: Vec<Value> = row["todos"].as_array().into_iter().flatten().map(|t| json!({"id": t["id"], "text": t["subject"], "state": t["status"]})).collect();
        // Rows with no end sort after those with one, so a subagent that ended counts as the oldest.
        let mut work: Vec<(Option<i64>, Value)> = vec![];
        for (id, mode, running, label) in self.children(&row).await? {
            let state = if running { "running" } else { "done" };
            let stop = running && mode == "continuable";
            work.push((None, json!({"id": id, "kind": "agent", "title": label.unwrap_or_else(|| "subagent".into()), "detail": mode, "state": state,
                                    "started_at": null, "ended_at": null, "can_stop": stop})));
        }
        for job in self.lifecycle.feed.jobs(&text_of(&row, "fork_session_id")).into_iter().filter(|j| j["kind"] != "subagent") {
            let state = work_state(job["status"].as_str().unwrap_or_default());
            let ended = job["finishedAt"].as_i64();
            work.push((ended, json!({"id": job["id"], "kind": "task", "title": job["label"], "detail": job["detail"].as_str().unwrap_or(job["kind"].as_str().unwrap_or_default()),
                                     "state": state, "started_at": job["startedAt"], "ended_at": ended, "can_stop": false})));
        }
        let (mut live, mut ended): (Vec<_>, Vec<_>) = work.into_iter().partition(|(_, w)| w["state"] == "running");
        ended.sort_by_key(|(at, _)| std::cmp::Reverse(at.unwrap_or(0)));
        ended.truncate(ENDED_KEPT);
        live.extend(ended);
        Ok(json!({"ok": true, "todos": todos, "work": live.into_iter().map(|(_, w)| w).collect::<Vec<_>>()}))
    }

    pub fn work_output() -> Value {
        unsupported("show a background command's output: the fork gives a client only the list of its commands")
    }

    /// Interrupt a continuable subagent's turn. A background command cannot be stopped from
    /// outside.
    pub async fn work_stop(&self, args: &Value, who: &Who) -> Result<Value, ForkError> {
        let row = match self.visible(args, who).await? {
            Ok(row) => row,
            Err(refusal) => return Ok(refusal),
        };
        let Some(id) = text(args.get("id")) else { return Ok(contract::refusal("work_stop needs an id")) };
        let fork_id = text_of(&row, "fork_session_id");
        match self.child(&row, &id).await? {
            Some((child, mode, true)) if mode == "continuable" => {
                self.fork.rpc("subagent.interrupt", json!({"parentSessionId": fork_id, "childSessionId": child, "mode": mode})).await?;
                Ok(json!({"ok": true, "stopped": true}))
            }
            Some(_) => Ok(unsupported("stop a subagent that is not a continuable one at work")),
            None if self.lifecycle.feed.jobs(&fork_id).iter().any(|j| j["id"] == id.as_str()) => {
                Ok(unsupported("stop a background command: the fork gives a client no way to kill one"))
            }
            None => Ok(contract::refusal(format!("no work {id}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{item as listed, FORK, R9};
    use crate::sessions::tests::{world, World};

    fn ask(rpc_id: &str, question: Value) -> Value {
        json!({"type": "server-request", "rpcId": rpc_id, "method": "question/requested", "payload": {"sessionId": FORK, "questions": [question]}})
    }

    fn plan_question() -> Value {
        json!({"id": "plan-review", "question": "Approve this plan and leave plan mode?", "detail": "# Tidy\n1. step", "header": "Plan review",
               "options": [{"label": "Approve"}, {"label": "Keep planning"}], "intent": {"kind": "plan-review", "approve": "Approve"}})
    }

    fn jobs(items: Value) -> Value {
        json!({"type": "server-request", "method": "session/jobs", "payload": {"sessionId": FORK, "jobs": items}})
    }

    async fn call(w: &World, verb: &str, args: Value) -> Value {
        let mut args = args;
        args["session_id"] = json!(R9);
        let who = Who::default();
        match verb {
            "plan" => w.s.plan(&args, &who).await,
            "plan_answer" => w.s.plan_answer(&args, &who).await,
            "work" => w.s.work(&args, &who).await,
            _ => w.s.work_stop(&args, &who).await,
        }
        .unwrap()
    }

    #[tokio::test]
    async fn a_plan_waits_as_a_waiting_session_and_each_answer_goes_back_in_the_forks_own_labels() {
        let w = world(vec![listed("list_idle")]).await;
        assert_eq!(call(&w, "plan", json!({})).await["plan"], Value::Null);
        w.s.lifecycle.frame(&ask("rpc-1", plan_question()));
        assert_eq!(w.s.rows().await.unwrap()[0]["state"], "waiting");
        let plan = call(&w, "plan", json!({})).await["plan"].clone();
        assert_eq!((plan["id"].clone(), plan["text"].clone(), plan["path"].clone()), (json!("rpc-1"), json!("# Tidy\n1. step"), Value::Null));

        let refused = |out: &Value| out["ok"] == false && out["unsupported"].is_null();
        assert!(refused(&call(&w, "plan_answer", json!({"id": "rpc-0", "approve": true})).await), "an id that is not the waiting plan");
        assert!(refused(&call(&w, "plan_answer", json!({"id": "rpc-1", "approve": false, "reason": "  "})).await), "a rejection without a reason");
        assert!(w.stub.with(|g| g.responses.is_empty()), "a refusal changes nothing");

        assert_eq!(call(&w, "plan_answer", json!({"id": "rpc-1", "approve": false, "reason": "split step 1"})).await, json!({"ok": true, "answered": true}));
        assert_eq!(call(&w, "plan_answer", json!({"id": "rpc-1", "approve": true})).await["ok"], true);
        let sent: Vec<Value> = w.stub.with(|g| g.responses.iter().map(|r| r["result"]["value"]["answer"]["answers"][0].clone()).collect());
        assert_eq!(sent[0], json!({"id": "plan-review", "selected": ["Keep planning"], "custom": "split step 1"}));
        assert_eq!(sent[1], json!({"id": "plan-review", "selected": ["Approve"]}));
        assert_eq!(w.stub.with(|g| g.responses[0]["rpcId"].clone()), "rpc-1");
    }

    #[tokio::test]
    async fn a_question_that_is_not_a_plan_review_is_no_plan() {
        let w = world(vec![listed("list_idle")]).await;
        let mut plain = plan_question();
        plain.as_object_mut().unwrap().remove("intent");
        w.s.lifecycle.frame(&ask("rpc-2", plain));
        assert_eq!(call(&w, "plan", json!({})).await["plan"], Value::Null);
    }

    #[tokio::test]
    async fn work_lists_todos_subagents_and_commands_and_stops_only_what_the_fork_lets_it() {
        let mut item = listed("list_idle");
        item["projections"]["values"]["todos"] = json!([{"content": "write it", "status": "in_progress"}, {"content": "test it", "status": "pending"}]);
        let w = world(vec![item]).await;
        w.stub.with(|g| {
            g.children = vec![
                json!({"kind": "child", "id": "session-c1", "mode": "continuable", "activity": "running", "hasChildren": false, "label": "reviewer"}),
                json!({"kind": "child", "id": "session-c2", "mode": "one-shot", "activity": "running", "hasChildren": false}),
                json!({"kind": "child", "id": "session-c3", "mode": "one-shot", "activity": "inactive", "hasChildren": false}),
                json!({"kind": "diagnostic", "id": "session-c4", "reason": "corrupt"}),
            ]
        });
        let job = |id: &str, status: &str, started: i64, finished: Option<i64>| {
            let mut j = json!({"id": id, "kind": "bash", "label": format!("run {id}"), "status": status, "startedAt": started});
            if let Some(f) = finished {
                j["finishedAt"] = json!(f);
            }
            j
        };
        let mut all = vec![job("bash-1", "running", 10, None), job("bash-2", "completed", 11, Some(30)), job("bash-3", "killed", 12, Some(40))];
        all.extend((4..30).map(|n| job(&format!("bash-{n}"), "failed", 13, Some(100 + n))));
        all.push(json!({"id": "subagent-1", "kind": "subagent", "label": "dup", "status": "running", "startedAt": 1}));
        w.s.lifecycle.frame(&jobs(json!(all)));

        let out = call(&w, "work", json!({})).await;
        assert_eq!(out["todos"], json!([{"id": "1", "text": "write it", "state": "in_progress"}, {"id": "2", "text": "test it", "state": "pending"}]));
        let work = out["work"].as_array().unwrap();
        let ids: Vec<&str> = work.iter().map(|x| x["id"].as_str().unwrap()).collect();
        assert_eq!(ids[..3], ["session-c1", "session-c2", "bash-1"], "everything running first, and no subagent job twice");
        assert_eq!(work.len(), 3 + 20, "the newest 20 that ended");
        assert_eq!(ids[3], "bash-29", "newest first");
        let by = |id: &str| work.iter().find(|x| x["id"] == id).cloned().unwrap();
        assert_eq!((by("session-c1")["can_stop"].clone(), by("session-c2")["can_stop"].clone(), by("bash-1")["can_stop"].clone()), (json!(true), json!(false), json!(false)));
        assert_eq!((by("session-c1")["kind"].clone(), by("session-c1")["title"].clone(), by("bash-1")["kind"].clone()), (json!("agent"), json!("reviewer"), json!("task")));

        assert_eq!(call(&w, "work_stop", json!({"id": "session-c1"})).await, json!({"ok": true, "stopped": true}));
        assert_eq!(w.stub.last(), ("subagent.interrupt".into(), json!({"parentSessionId": FORK, "childSessionId": "session-c1", "mode": "continuable"})));
        for id in ["session-c2", "bash-1"] {
            assert_eq!(call(&w, "work_stop", json!({"id": id})).await["unsupported"], true, "{id}");
        }
        assert_eq!(w.stub.count("subagent.interrupt"), 1);
        let unknown = call(&w, "work_stop", json!({"id": "nope"})).await;
        assert_eq!((unknown["ok"].clone(), unknown["unsupported"].clone()), (json!(false), Value::Null));
        assert_eq!(Sessions::work_output()["unsupported"], true);
    }

    #[tokio::test]
    async fn a_subagent_reads_through_its_parent_and_a_stranger_reads_nothing() {
        let w = world(vec![listed("list_idle")]).await;
        let said = |seq: i64, text: &str| {
            json!({"event": {"type": "user/message", "seq": seq, "time": 1, "surfaceOp": "append",
                             "data": {"content": [{"type": "text", "text": text}], "source": {"kind": "user"}, "role": "user"}}})
        };
        w.stub.with(|g| {
            g.children = vec![json!({"kind": "child", "id": "session-c1", "mode": "continuable", "activity": "running", "hasChildren": false, "label": "reviewer"})];
            g.child_history = vec![said(1, "do the review")];
        });
        let args = |agent: &str| json!({"session_id": R9, "agent": agent});
        let page = w.s.read(&args("session-c1"), &Who::default()).await.unwrap();
        assert_eq!((page["items"][0]["text"].clone(), page["state"].clone()), (json!("do the review"), json!("busy")));
        assert!(page["end"].as_str().unwrap().starts_with("session-c1:"), "the cursor names the child");
        let (method, payload) = w.stub.calls().into_iter().find(|(m, _)| m == "subagent.history").unwrap();
        assert_eq!(method, "subagent.history");
        assert_eq!((payload["parentSessionId"].clone(), payload["mode"].clone()), (json!(FORK), json!("continuable")));
        let stranger = w.s.read(&args("session-zz"), &Who::default()).await.unwrap();
        assert_eq!(stranger["ok"], false);
    }
}
