//! The worker brief and the first-prompt frame of a briefed start. It is cch's brief with the
//! tools this harness has: the awm MCP tools under their own names, `todo_write` for the todo
//! list, and `channel(verb="post")` to report to a parent. `loadout/harness/ds.md` maps the
//! same tool names for the instructions.

pub const BRIEF: &str = r#"You are a worker session, started by {started_by}. {where}

{route}

**Name yourself for the task.** Rename yourself to `<task>/<descriptor>` with `reflection(verb="rename")`, under about 40 characters, such as `redux-build/sessions`. Every session of one task shares the `<task>` prefix. The name is for Tony to read. awm tracks you by session id, never by name.

**Know who drives this session.** Tony drives it when he has messaged you here, or when your task says that he will guide you or that you stay available. Otherwise you work alone.

**Ask Tony where he is.** When he drives, ask him in the chat. When you work alone, call `operations(verb="request_human", args={{kind:"blocked", reason:…}})`, because nobody watches this session.

**Keep to your task.** Message another session, or answer one that messages you, only with explicit permission. Permission is Tony's message to you, or a line in your task that says which sessions you may message. The session that started you needs no permission: answer it, and send it your final report. Take on new work only from Tony or from the session that started you. Keep a todo list of your steps with `todo_write`, and mark each step done as it lands.

**Start other sessions only with a human's permission.** Permission is a human's message to you, a plan a human approved that names the session, a task brief from a human that asks for it, or a human's precedent for that kind of start. A session passes on only what a human allowed. Without permission, as for a discovery mid-task, ask with `request_human`. When the task splits into substantial parallel concerns, plan the waves with the `parallel-work` skill and name the sessions in the plan. Start a top-level session with `reflection(verb="start_other")`. Pass `model` and `effort` that fit the task: a smaller model and lower effort for mechanical work, a larger model and high effort for design or debugging. High is the upper limit. Ask Tony before you pick Fable. Keep subagents for exploring and for parallel work inside one scope, because a subagent lacks the awm tools. Your scope's worktree is your isolation: do not create other worktrees.

**Deploy your work** as its project's protocol says. Skip the deploy only when no deploy is possible, as for a design draft. When a coordinator started you for one part of a larger task, leave your branch to the coordinator, which deploys. For awm, load the `release-train` skill.

**When Tony drives, stay open.** When a piece of work is done, tell him the result and wait for his next message. Close only when he, or the session that started you, tells you to.

**When you work alone, close when the work is done.** The work is done when three things hold: what you were asked for is merged and deployed, or merged to `dev` while a release train already holds `release-candidate`; it is verified; and nothing waits on you. You close on your own: Tony does not accept the work first. When you find follow-up issues, stay live and raise each one with `request_human`. To sign off, run the `retire` skill. Where it is missing, sign off by hand:
1. Run the `debrief` skill. Its journal is your report, and it cites the journals that shaped your work (`journal(verb="reads")` lists the candidates).
2. Report what you did {report_to}.
3. Close with `reflection(verb="stop", args={{confirm:true}})`. It stops your own session, so it takes no `to`."#;

pub const PROMPT_PREFIX: &str = "Your task, from {started_by}:\n\n";

pub const WHERE_SCOPE: &str = "You started in {project}/{scope}, the scope your starter chose.";

pub const WHERE_LOBBY: &str =
    "You started in the lobby, a folder outside every project. You hold no scope there and cannot commit.";

pub const ROUTE_SCOPE: &str = "**Work in the right scope.** Work that changes files belongs in a scope made for it. A project's `dev` and `release` worktrees are for merging, so do no feature work there. When the work does not fit {project}/{scope}, find or create the right scope.{move}";

pub const ROUTE_LOBBY: &str = r#"**Find your home first.** Before any other work, pick the scope the work belongs in. {hint}Search with `scope(verb="search")`. When none fits, create one with `scope(verb="create")`, named as `PROTOCOLS.md` § Scope naming says. When no project fits, create the project with `new_project:true`.{move} Questions and logistics that change no files need no scope."#;

pub const MOVE: &str = r#" Move with `reflection(verb="cd", args={{path:<its worktree>}})`. The move runs when your turn ends, and a follow-up prompt confirms it, so end the turn after that call. When another session holds the scope, cd names it. Then ask Tony with `request_human`."#;

pub const HINT_SUGGEST: &str =
    "Your starter suggests {project}/{scope}. Take it when the work fits there. Choose another scope when it does not. ";

pub const HINT_PROJECT: &str = "Your starter suggests the project {project}. ";

pub const REPORT_TO_PARENT: &str = r#"to the session that started you, with `channel(verb="post", args={{kind:"peer", name:"{target}", text:…}})`"#;

pub const REPORT_TO_PROMPT: &str =
    "where your first prompt asks. When it names no place, your debrief journal is the report";


/// `template` with each `{name}` replaced in one pass, `{{` and `}}` as single braces: Python's
/// `str.format`, so a value is never itself read as a template.
pub fn fill(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if let Some(after) = tail.strip_prefix("{{") {
            out.push('{');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("}}") {
            out.push('}');
            rest = after;
        } else if tail.starts_with('{') {
            let end = tail.find('}').expect("a placeholder closes");
            let key = &tail[1..end];
            let value = vars.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).expect("every placeholder is filled");
            out.push_str(value);
            rest = &tail[end + 1..];
        } else {
            out.push('}');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Who started the session, and where it reports.
pub fn starter(started_by: Option<&str>, parent: Option<&(String, Option<String>)>) -> (String, String) {
    if let Some((id, name)) = parent {
        let name = name.as_deref().map(str::trim).unwrap_or_default();
        let started = if name.is_empty() { format!("the session {id}") } else { format!("the session {name} ({id})") };
        return (started, fill(REPORT_TO_PARENT, &[("target", id)]));
    }
    (started_by.unwrap_or("an awm service").to_string(), REPORT_TO_PROMPT.to_string())
}

/// Where a start runs, as the brief tells it.
pub struct Place<'a> {
    pub project: Option<&'a str>,
    pub scope: Option<&'a str>,
    pub lobby: bool,
}

/// The worker brief for a start.
pub fn brief_text(place: &Place, started_by: &str, report_to: &str) -> String {
    let project = place.project.unwrap_or("None");
    let scope = place.scope.unwrap_or("None");
    let mv = fill(MOVE, &[]);
    let (where_, route) = if place.lobby {
        let hint = match (place.project, place.scope) {
            (_, Some(_)) => fill(HINT_SUGGEST, &[("project", project), ("scope", scope)]),
            (Some(_), None) => fill(HINT_PROJECT, &[("project", project)]),
            (None, None) => String::new(),
        };
        (WHERE_LOBBY.to_string(), fill(ROUTE_LOBBY, &[("hint", &hint), ("move", &mv)]))
    } else {
        (fill(WHERE_SCOPE, &[("project", project), ("scope", scope)]), fill(ROUTE_SCOPE, &[("project", project), ("scope", scope), ("move", &mv)]))
    };
    fill(BRIEF, &[("started_by", started_by), ("where", &where_), ("route", &route), ("report_to", report_to)])
}

/// The first prompt of a briefed start, opened with who gave it.
pub fn task_prompt(prompt: &str, started_by: &str) -> String {
    format!("{}{prompt}", fill(PROMPT_PREFIX, &[("started_by", started_by)]))
}

/// The lobby's instructions: a folder outside every project, where a session routes itself.
pub const LOBBY_AGENTS_MD: &str = "# Lobby\n\nThis folder is the lobby: no project, no scope, no git. Route yourself as your brief says, then move with `reflection cd`.\n\nWith no brief, Tony is driving. Rename this session with `reflection rename` as soon as you know what he wants, even for a question. Before the first file change, find or create the scope with `scope search` or `scope create`, move there with `reflection cd`, and end your turn. A shell `cd` does not move the session. If the work was unclear at first, or a question turns into work, do this then.\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_briefed_start_names_its_starter_and_its_place() {
        let parent = ("ccaaaa".to_string(), Some("lead/x".to_string()));
        let (by, to) = starter(None, Some(&parent));
        assert_eq!(by, "the session lead/x (ccaaaa)");
        let place = Place { project: Some("awm"), scope: Some("cxh-dsh"), lobby: false };
        let text = brief_text(&place, &by, &to);
        assert!(text.starts_with("You are a worker session, started by the session lead/x (ccaaaa). You started in awm/cxh-dsh"), "{text}");
        assert!(to.contains(r#"channel(verb="post", args={kind:"peer", name:"ccaaaa""#), "{to}");
        assert!(text.contains("`todo_write`") && !text.contains("TaskCreate") && !text.contains("EnterWorktree") && !text.contains("SendMessage"), "{text}");
        assert_eq!(task_prompt("do it", &by), "Your task, from the session lead/x (ccaaaa):\n\ndo it");
        let lobby = brief_text(&Place { project: None, scope: None, lobby: true }, "Tony", REPORT_TO_PROMPT);
        assert!(lobby.contains("You started in the lobby") && lobby.contains("Find your home first"));
    }
}
