//! What an earlier session hands to a new one: its last journal, its open tasks and the end of its chat
//! (docs/harness-chat/API.md § The handover). `basic continue` and a seeded start both use it.

use std::time::Duration;

use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};

use crate::conv::{self, Failure, ReadQuery, Target};
use crate::http::App;
use crate::tree::parse_post;
use crate::util::{cut, text};

/// The most that an agent gets, in characters.
const TEXT_MAX: usize = 24_000;
const JOURNAL_MAX: usize = 9_000;
const TODOS_MAX: usize = 3_000;
const TIMEOUT: Duration = Duration::from_secs(20);
const PAGE: u64 = 200;
/// How many pages of the chat are read for its last messages. Most of a page is tool calls.
const PAGES_MAX: usize = 5;

/// How a session came to take up another's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// An agent called `basic continue`.
    Continued,
    /// Tony started the session from the other one.
    Seeded,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Note {
    pub title: String,
    pub text: String,
    pub at: i64,
}

/// One message of the chat. `from` is `person` or `agent`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Said {
    pub from: &'static str,
    pub text: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Handover {
    pub node: String,
    pub session_id: String,
    pub title: String,
    pub journal: Option<Note>,
    pub todos: Vec<Value>,
    pub tail: Vec<Said>,
    /// All of it as markdown, which is what an agent gets.
    pub text: String,
}

/// The handover of `from`, for a session on the node `to`, or for Tony's own page when `to` is `from`'s
/// node. A private session gives none to another node. One that left neither a chat nor a journal is `Gone`.
pub async fn of(app: &App, from: &Target, to: &str) -> Result<Handover, Failure> {
    let away = to != from.node;
    let private = || Failure::Refused("a private session gives no handover to another node".into());
    if away && private_here(app, from).await {
        return Err(private());
    }
    let (journal, todos, tail) = tokio::join!(last_journal(app, from), open_tasks(app, from), tail(app, from));
    if away && journal.as_ref().is_some_and(|(_, hidden)| *hidden) {
        return Err(private());
    }
    let journal = journal.map(|(note, _)| note);
    let mut tail = match tail {
        Ok(tail) => tail,
        Err(Failure::Gone | Failure::Unsupported) if journal.is_some() => vec![],
        Err(why) => return Err(why),
    };
    let row = app.sessions.snapshot().sessions.into_iter().find(|s| s.node == from.node && s.id == from.id);
    let title = row.map(|s| s.name).or_else(|| journal.as_ref().map(|j| j.title.clone())).unwrap_or_else(|| from.id.clone());
    let text = compose(&title, from, journal.as_ref(), &todos, &mut tail);
    Ok(Handover { node: from.node.clone(), session_id: from.id.clone(), title, journal, todos, tail, text })
}

/// Record that `child` took up the work of `parent`, with the text it was given.
pub async fn record(app: &App, how: How, child: &Target, parent: &Target, text: &str) -> Result<(), Failure> {
    let link = json!({"session_id": child.id, "parent": parent.id, "how": how, "node": child.node, "text": text});
    app.fleet.call("journal", "session_parent", link, &app.node, TIMEOUT).await.map(|_| ()).map_err(|e| Failure::Mesh(e.to_string()))
}

/// The session `id` on the node that holds its chat, running or ended.
pub async fn locate(app: &App, id: &str) -> Option<Target> {
    let nodes = app.sessions.known_nodes();
    let running = app.sessions.snapshot().sessions.into_iter().find(|s| s.id == id).map(|s| s.node);
    if let Some(found) = running.or_else(|| app.tree.seen_on(id)).and_then(|node| Target::new(&nodes, &node, id).ok()) {
        return Some(found);
    }
    let last = ReadQuery { limit: Some(1), ..ReadQuery::default() };
    let targets: Vec<Target> = nodes.iter().filter_map(|node| Target::new(&nodes, node, id).ok()).collect();
    let mut asks: FuturesUnordered<_> = targets.into_iter().map(|t| async { conv::read(app.fleet.as_ref(), &t, &last).await.is_ok().then_some(t) }).collect();
    while let Some(found) = asks.next().await {
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Whether a private mark of this node covers one of its own sessions. Every other node refuses Houston itself.
async fn private_here(app: &App, t: &Target) -> bool {
    if t.node != app.node {
        return false;
    }
    if app.sessions.snapshot().sessions.iter().any(|s| s.id == t.id && s.private) {
        return true;
    }
    match conv::harness(app.fleet.as_ref(), t, "private", json!({}), TIMEOUT).await {
        Ok(answer) => answer.get("private") != Some(&Value::Bool(false)),
        Err(Failure::Unsupported) => app.tree.hides_session(&t.id),
        Err(_) => true,
    }
}

/// The session's newest journal, and whether it lies in a private project of this node.
async fn last_journal(app: &App, t: &Target) -> Option<(Note, bool)> {
    let mut nodes = vec![app.node.clone(), t.node.clone()];
    nodes.dedup();
    let ask = |node: String| async move {
        let args = json!({"session": t.id, "tags": "journal", "limit": 1, "order": "desc"});
        let answer = app.fleet.call("journal", "fetch", args, &node, TIMEOUT).await.ok()?;
        let row = answer.get("posts")?.get(0)?;
        let post = parse_post(row, &node).filter(|p| p.session == t.id)?;
        let note = Note { title: post.title.unwrap_or(post.first_line), text: text(row, "body")?, at: post.at };
        Some((note, app.tree.hides(&post.project, &post.scope)))
    };
    join_all(nodes.into_iter().map(ask)).await.into_iter().flatten().max_by_key(|(n, _)| n.at)
}

async fn open_tasks(app: &App, t: &Target) -> Vec<Value> {
    let work = conv::harness(app.fleet.as_ref(), t, "work", json!({}), TIMEOUT).await.unwrap_or_default();
    let todos = work.get("todos").and_then(Value::as_array).cloned().unwrap_or_default();
    todos.into_iter().filter(|t| t.get("state").and_then(Value::as_str) != Some("completed")).collect()
}

/// A message of the chat. Tool calls, notices and what a harness put in are none.
fn said(item: &Value) -> Option<Said> {
    let (words, at) = (text(item, "text")?, item.get("at").and_then(Value::as_i64).unwrap_or(0));
    let (from, words) = match (item.get("kind")?.as_str()?, item.get("from").and_then(Value::as_str)) {
        ("text", _) => ("agent", words),
        ("user", Some("person")) => ("person", words),
        ("user", Some("agent")) => ("agent", format!("(a message from {}) {words}", text(item, "sender").unwrap_or_else(|| "another agent".into()))),
        _ => return None,
    };
    Some(Said { from, text: words, at })
}

/// The last messages, oldest first: enough to fill a handover.
async fn tail(app: &App, t: &Target) -> Result<Vec<Said>, Failure> {
    let (mut out, mut before, mut length) = (Vec::<Said>::new(), None, 0);
    for page in 0..PAGES_MAX {
        let query = ReadQuery { before: before.take(), limit: Some(PAGE), ..ReadQuery::default() };
        let answer = match conv::read(app.fleet.as_ref(), t, &query).await {
            Ok(answer) => answer,
            Err(why) if page == 0 => return Err(why),
            Err(_) => break,
        };
        let mut older: Vec<Said> = answer.get("items").and_then(Value::as_array).into_iter().flatten().filter_map(said).collect();
        length += older.iter().map(|s| s.text.chars().count()).sum::<usize>();
        older.append(&mut out);
        out = older;
        before = text(&answer, "start");
        if length > TEXT_MAX || before.is_none() {
            break;
        }
    }
    Ok(out)
}

fn clock(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// The markdown of a handover. `tail` keeps only the newest messages, whole, that fit in it.
fn compose(title: &str, from: &Target, journal: Option<&Note>, todos: &[Value], tail: &mut Vec<Said>) -> String {
    let mut out = format!("# Handover: {}\n\nWhat session `{}` on {} left behind.\n", cut(title, 200), from.id, from.node);
    if let Some(j) = journal {
        out += &format!("\n## Its last journal, {}\n\n{}\n", clock(j.at), cut(&j.text, JOURNAL_MAX));
    }
    if !todos.is_empty() {
        let line = |t: &Value| format!("- {}{}", text(t, "text").unwrap_or_default(), if t["state"] == "in_progress" { " (in progress)" } else { "" });
        out += &format!("\n## Its open tasks\n\n{}\n", cut(&todos.iter().map(line).collect::<Vec<_>>().join("\n"), TODOS_MAX));
    }
    let head = "\n## The end of its chat\n";
    let mut room = TEXT_MAX - out.chars().count() - head.chars().count();
    let block = |s: &Said, words: &str| format!("\n**{}, {}**\n\n{words}\n", if s.from == "person" { "Tony" } else { "Agent" }, clock(s.at));
    let mut kept = vec![];
    for s in tail.iter().rev() {
        let mut b = block(s, &s.text);
        if b.chars().count() > room {
            if !kept.is_empty() {
                break;
            }
            // One message longer than the whole room is all there is to give.
            b = block(s, &cut(&s.text, room.saturating_sub(block(s, "").chars().count() + 1)));
        }
        room -= b.chars().count();
        kept.push(b);
    }
    tail.drain(..tail.len() - kept.len());
    if !kept.is_empty() {
        out += head;
        out.extend(kept.into_iter().rev());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    fn target() -> Target {
        Target::new(&["mizar".into()], "mizar", ID).unwrap()
    }

    #[test]
    fn a_handover_keeps_the_newest_whole_messages_and_stays_within_its_length() {
        let item = |n: i64, kind: &str, from: &str, len: usize| json!({"id": n, "at": n, "kind": kind, "from": from, "sender": "peer", "text": format!("m{n} {}", "é".repeat(len))});
        let items = [item(1, "user", "person", 9000), item(2, "text", "", 5000), item(3, "tool", "", 10), item(4, "user", "system", 10), item(5, "user", "agent", 3000), item(6, "user", "person", 3)];
        let mut tail: Vec<Said> = items.iter().filter_map(said).collect();
        assert_eq!(tail.iter().map(|s| s.from).collect::<Vec<_>>(), ["person", "agent", "agent", "person"]);
        let journal = Note { title: "Done".into(), text: "j".repeat(20_000), at: 0 };
        let todos = [json!({"id": "1", "text": "Ship it", "state": "in_progress"})];
        let text = compose("a name", &target(), Some(&journal), &todos, &mut tail);
        assert!(text.chars().count() <= TEXT_MAX, "{}", text.chars().count());
        assert!(text.contains("- Ship it (in progress)") && text.contains("(a message from peer) m5"));
        assert_eq!(tail.iter().map(|s| s.at).collect::<Vec<_>>(), [2, 5, 6], "the older message does not fit whole");
        assert!(!text.contains("m1 "));

        let mut huge = vec![Said { from: "agent", text: "x".repeat(50_000), at: 1 }];
        let text = compose("a name", &target(), Some(&journal), &todos, &mut huge);
        assert!(text.chars().count() <= TEXT_MAX && text.ends_with("x…\n") && huge.len() == 1);
    }
}
