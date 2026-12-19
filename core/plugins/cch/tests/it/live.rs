//! Drives `plan`, `plan_answer` and `work` against a real scratch session. Ignored: it needs
//! `LIVE_JOB` (the session's job id) and `LIVE_SESSION` (its Claude uuid), and `LIVE_ACT` is
//! `none`, `approve` or `reject`. `LIVE_PID`, `LIVE_OUT` and `LIVE_STOP` name the session's process and a work id.

use cch::control::Live;
use cch::lane::Host;
use cch::paths::Paths;
use cch::plan;
use cch::promises::{Pending, Promises};
use cch::sender::ResumeWatch;
use cch::transcript::{self, Tail};
use cch::work::{self, Session};

#[derive(Clone)]
struct Never;

impl ResumeWatch<Tail> for Never {
    async fn arm(&mut self, _: Pending, _: Tail) {}
}

#[tokio::test]
#[ignore = "needs a scratch session"]
async fn the_plan_and_the_work_of_a_scratch_session() {
    let (job, uuid) = (std::env::var("LIVE_JOB").unwrap(), std::env::var("LIVE_SESSION").unwrap());
    let act = std::env::var("LIVE_ACT").unwrap_or_else(|_| "none".into());
    let paths = Paths::from_env();
    let home = paths.home.clone();
    let path = transcript::path_for(&home, &uuid).await;
    let seen = plan::look(&home, &uuid, path.as_deref().unwrap(), true).unwrap();
    println!("plan: {:?}", awm_plan::answer(seen.mode, seen.doc.as_ref()));
    let session = Session { home: &home, uuid: &uuid, transcript: path.as_deref(), job: Some(&job), pid: std::env::var("LIVE_PID").ok().and_then(|p| p.parse().ok()) };
    println!("work: {}", work::answer(&session));
    if let Ok(agent) = std::env::var("LIVE_AGENT") {
        let who = cch::read::Subject { uuid: uuid.clone(), pid: None, job: None, agent: Some(agent) };
        let page = cch::read::serve(&home, who, cch::read::Request::parse(&serde_json::json!({"limit": 20})).unwrap()).await;
        let kinds: Vec<&str> = page["items"].as_array().unwrap().iter().map(|i| i["kind"].as_str().unwrap()).collect();
        println!("agent read: {} {kinds:?} state={} end={}", page["ok"], page["state"], page["end"]);
    }
    if let Ok(id) = std::env::var("LIVE_OUT") {
        println!("output: {}", work::output(&session, &id, None, std::time::Duration::ZERO).await);
    }
    if let Ok(id) = std::env::var("LIVE_STOP") {
        println!("stop: {}", work::stop(&session, &id).await);
        println!("work after: {}", work::answer(&session));
    }
    if act != "none" {
        let fx = Live::new(paths.clone(), Host::live(home.clone(), None), Promises::new(paths.promises_dir()), Never);
        let version = seen.doc.expect("a plan doc").version();
        let out = plan::answer(&fx, &version, act == "approve", "Use a different file name, notes.txt.", Some(&std::env::var("LIVE_REF").unwrap()), None).await;
        println!("answer: {out:?}");
    }
}
