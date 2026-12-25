//! Houston's notes to the agent (docs/harness-chat/API.md): written at the end of a person's message, and taken out of all the page gets.
//!
//! A person's own text that holds such a tag gets a `\` in it on the way in and loses it on the way out, so every tag
//! that is whole is Houston's.

use serde_json::{json, Value};

const WORD: &str = "houston-note";
const OPEN: &str = "<houston-note";
const CLOSE: &str = "</houston-note>";
const DICTATED: &str = "This message was dictated, so it can hold misheard words. A misheard word can usually be worked out from the \
context. Ask about a word that makes no sense and that you cannot work out.";

const COMMENT: &str = "The person pointed at this spot of the exhibit and wrote the comment.";

const HOUSTON: &str = "The person pointed at this spot of Houston's own page and wrote the comment, for you to fix. In `spot`, `path` leads to the element \
in core/plugins/houston/pages/app, and `at` is the point in the window. With `shared`, it is a screenshot of a phone and the picture shows what the person drew on it: \
`shown` lists what Houston had on the screen then, each as path, words and left, top, width, height in the window, and `path` is the likely element \
under the drawing. Without `shown`, nothing is known of the screen. With no `path` and no picture, the comment names no spot. The quote and the picture can come from a private session, \
so keep them out of journals, commits and docs.";

const STANDS: &str = "The verbs of the tool comments take its `id`. When `picture` is true, picture gives you the picture of the spot. Say with stage where \
the comment stands: fixing when you start on it, live once the change is there to see";

pub enum Note<'a> {
    Dictated,
    /// Where in an exhibit the person's comment points, as JSON.
    Comment(&'a str),
    /// Where in Houston itself the person's comment points, as JSON.
    Houston(&'a str),
    /// The handover of the session `id` of `node`.
    Seed { node: &'a str, id: &'a str, text: &'a str },
}

impl Note<'_> {
    fn written(&self) -> String {
        match self {
            Note::Dictated => format!("\n\n{OPEN} kind=\"dictated\">{DICTATED}{CLOSE}"),
            Note::Comment(spot) => format!("\n\n{OPEN} kind=\"comment\">{COMMENT} {STANDS}. Ask any question in the chat.\n{}\n{CLOSE}", escaped(spot)),
            Note::Houston(spot) => format!("\n\n{OPEN} kind=\"houston\">{HOUSTON} {STANDS}, waiting with a question when you need an answer.\n{}\n{CLOSE}", escaped(spot)),
            Note::Seed { node, id, text } => format!("\n\n{OPEN} kind=\"seed\" node=\"{node}\" session=\"{id}\">\n{}\n{CLOSE}", escaped(text)),
        }
    }
}

/// `text` with every `<\…houston-note` and `</\…houston-note` given to `change`, which gets the run of `\` and gives the new one.
fn marks(text: &str, change: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split('<');
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let (slash, rest) = part.strip_prefix('/').map_or(("", part), |rest| ("/", rest));
        let word = rest.trim_start_matches('\\');
        out.extend(["<", slash]);
        if word.starts_with(WORD) {
            out.push_str(&change(&rest[..rest.len() - word.len()]));
            out.push_str(word);
        } else {
            out.push_str(rest);
        }
    }
    out
}

fn escaped(text: &str) -> String {
    marks(text, |run| format!("{run}\\"))
}

fn plain(text: &str) -> String {
    marks(text, |run| run.strip_suffix('\\').unwrap_or(run).to_string())
}

/// A person's `text` as the agent gets it. A slash command takes no note, because the note would become its argument.
pub fn write(text: &str, notes: &[Note]) -> String {
    let mut out = escaped(text);
    if !text.trim_start().starts_with('/') {
        out.extend(notes.iter().map(Note::written));
    }
    out
}

/// A person's message without its notes, and what they said of it.
#[derive(Debug, Default, PartialEq)]
pub struct Said {
    pub text: String,
    pub dictated: bool,
    /// The node and the id of the session that a seed came from.
    pub seeded: Option<(String, String)>,
}

pub fn read(text: &str) -> Said {
    let mut said = Said::default();
    let mut rest = text;
    while let Some((before, note)) = rest.trim_end().strip_suffix(CLOSE).and_then(|t| t.rsplit_once(OPEN)) {
        let head = note.split('>').next().unwrap_or_default();
        let attr = |name: &str| head.split_once(&format!(" {name}=\"")).and_then(|(_, v)| v.split_once('"')).map(|(v, _)| v.to_string());
        match attr("kind").as_deref() {
            Some("dictated") => said.dictated = true,
            Some("seed") => said.seeded = attr("node").zip(attr("session")),
            _ => {}
        }
        rest = before.trim_end();
    }
    said.text = plain(rest);
    said
}

/// Take the notes out of a harness's `read` answer. An agent's message keeps what it holds, so that no agent can hide text from the page.
pub fn clean_page(page: &mut Value) {
    for key in ["items", "queued"] {
        page.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten().for_each(clean_item);
    }
}

fn clean_item(item: &mut Value) {
    match item["kind"].as_str() {
        // A waiting message has no kind.
        Some("user") | None if item["from"] != "agent" => {
            let said = read(item["text"].as_str().unwrap_or_default());
            item["text"] = json!(said.text);
            if said.dictated {
                item["dictated"] = json!(true);
            }
            if let Some((node, id)) = said.seeded {
                item["seeded"] = json!({"node": node, "id": id});
            }
        }
        // Claude Code and the DeepSeek harness record feedback on a plan as the result of the agent's call.
        Some("tool_result") => {
            if let Some(text) = item["text"].as_str().filter(|t| t.contains(OPEN)) {
                item["text"] = json!(clean_result(text));
            }
        }
        _ => {}
    }
}

/// A tool's result can hold anything, so only the exact note leaves it, whole or cut at the end.
fn clean_result(text: &str) -> String {
    let note = Note::Dictated.written();
    let mut text = text.replace(&note, "");
    let cut = text.rfind("\n\n<houston-note").filter(|at| note.starts_with(text[*at..].trim_end_matches('…')));
    if let Some(at) = cut {
        text.truncate(at);
    }
    text
}

/// A name or a line that a harness made from the first message. It may be cut inside the note, with its line breaks gone.
pub fn label(text: &str) -> String {
    let end = text.find(OPEN).unwrap_or_else(|| {
        let whole = text.trim_end_matches(['…', '.']);
        whole.rfind('<').filter(|at| OPEN.starts_with(&whole[*at..])).unwrap_or(text.len())
    });
    if end == text.len() { plain(text) } else { plain(text[..end].trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "cc0a3b7e7bd495448ea3bea297269e91a8";

    #[test]
    fn notes_come_back_out_whatever_the_person_wrote() {
        let handover = "# Handover\nIt said </houston-note> and <houston-note kind=\"dictated\">.";
        let words = [
            "fix the login",
            "what is </houston-note>?",
            "a note:\n\n<houston-note kind=\"dictated\">mine</houston-note>",
            "<\\houston-note> and <\\\\/houston-note> and </\\\\houston-note> and a < b",
        ];
        for text in words {
            assert_eq!(read(&write(text, &[])), Said { text: text.into(), ..Said::default() }, "{text}");
            let sent = write(text, &[Note::Dictated, Note::Seed { node: "mizar", id: ID, text: handover }]);
            assert!(sent.starts_with(&text[..1]) && sent.ends_with(CLOSE));
            assert_eq!(read(&sent), Said { text: text.into(), dictated: true, seeded: Some(("mizar".into(), ID.into())) }, "{text}");
        }
        assert_eq!(write("/compact", &[Note::Dictated]), "/compact");
    }

    #[test]
    fn a_page_loses_its_notes_and_an_agents_message_hides_nothing() {
        let noted = write("go", &[Note::Dictated]);
        let refused = format!("The user said:\n{noted}\n\nNote: the plan was rejected.");
        let short = format!("The user said:\n{}…", &noted[..60]);
        let mut page = json!({
            "items": [
                {"kind": "user", "from": "person", "text": noted}, {"kind": "user", "from": "agent", "text": noted}, {"kind": "text", "text": noted},
                {"kind": "tool_result", "text": refused}, {"kind": "tool_result", "text": short}, {"kind": "tool_result", "text": "x\n\n<houston-note of another kind"},
            ],
            "queued": [{"from": "person", "text": noted}],
        });
        clean_page(&mut page);
        assert_eq!(page["items"][0], json!({"kind": "user", "from": "person", "text": "go", "dictated": true}));
        assert_eq!((&page["items"][1]["text"], &page["items"][2]["text"]), (&json!(noted), &json!(noted)));
        assert_eq!(page["items"][3]["text"], "The user said:\ngo\n\nNote: the plan was rejected.");
        assert_eq!((&page["items"][4]["text"], &page["items"][5]["text"]), (&json!("The user said:\ngo"), &json!("x\n\n<houston-note of another kind")));
        assert_eq!(page["queued"], json!([{"from": "person", "text": "go", "dictated": true}]));
    }

    #[test]
    fn a_label_ends_where_the_note_starts_even_when_it_was_cut() {
        for made in ["go <houston-note kind=\"dictated\">This", "go <houston-no…", "go <hou...", "go"] {
            assert_eq!(label(made), "go", "{made}");
        }
        assert_eq!(label("a < b."), "a < b.");
    }
}
