//! What the content of an exhibit says about itself: its named parts, and its links to other exhibits
//! (docs/harness-chat/API.md § Parts and links). It sees what is written in the file, and not what a script makes.
//! Houston's page reads the same marks when it shows them, in `lib/markdown.ts` and `sealed.js`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::util::cut;

const TITLE_MAX: usize = 100;

#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct Part {
    pub id: String,
    pub kind: String,
    pub title: String,
    /// What it points to, as written after `x:`.
    pub links: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Parts {
    pub parts: Vec<Part>,
    /// The links that stand in no part.
    pub links: Vec<String>,
}

impl Parts {
    pub fn all_links(&self) -> impl Iterator<Item = &String> {
        self.links.iter().chain(self.parts.iter().flat_map(|p| &p.links))
    }
}

/// What a file of this name says of itself. None: such a file has no place to say it.
pub fn read(path: &str, text: &str) -> Option<Parts> {
    let document = matches!(ending(path).as_str(), "md" | "markdown");
    if document { Some(of_document(text)) } else { is_page(path).then(|| of_page(text)) }
}

fn ending(path: &str) -> String {
    path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase()
}

pub fn is_page(path: &str) -> bool {
    matches!(ending(path).as_str(), "html" | "htm" | "svg")
}

const LINK: &str = "](x:";

pub fn has_links(text: &str) -> bool {
    text.contains(LINK)
}

/// `text` with the target of every `[…](x:target)` changed. Code stays as written.
pub fn relinked(text: &str, mut change: impl FnMut(&str) -> Result<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        if fenced(line, &mut fence) {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while !rest.is_empty() {
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            if ticks > 0 {
                // A code span runs to the next run of as many ticks.
                let run = &rest[..ticks];
                let end = rest[ticks..].find(run).map_or(ticks, |n| ticks + n + ticks);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            } else if let Some(target) = rest.strip_prefix(LINK) {
                let mut depth = 0;
                let close = target.char_indices().find(|(_, c)| { depth += match c { '(' => 1, ')' => -1, _ => 0 }; depth < 0 }).map(|(i, _)| i);
                let close = close.ok_or("a link to an exhibit has no closing )")?;
                out.push_str(&format!("{LINK}{})", change(target[..close].trim())?));
                rest = &target[close + 1..];
            } else {
                let next = rest.char_indices().skip(1).find(|(_, c)| ['`', ']'].contains(c)).map_or(rest.len(), |(i, _)| i);
                out.push_str(&rest[..next]);
                rest = &rest[next..];
            }
        }
    }
    Ok(out)
}

/// Whether a line belongs to a block of code, which `fence` keeps from line to line.
fn fenced<'a>(line: &str, fence: &mut Option<&'a str>) -> bool {
    let opens = ["```", "~~~"].into_iter().find(|f| line.trim_start().starts_with(f));
    let was = *fence;
    if opens.is_some() && (was.is_none() || was == opens) {
        *fence = if was.is_none() { opens } else { None };
    }
    was.is_some() || opens.is_some()
}

/// The id a heading gets from its words. `slug` in `lib/markdown.ts` must give the same.
fn slug(words: &str) -> String {
    static OUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}\p{M}_ -]").expect("valid regex"));
    OUT.replace_all(&words.to_lowercase(), "").trim().replace(' ', "-")
}

fn of_document(text: &str) -> Parts {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ {0,3}#{1,6}\s+(.*?)\s*$").expect("valid regex"));
    static STARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:[-*+]\s|\d+[.)]\s|\|)").expect("valid regex"));
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\{#([\p{L}\p{N}_][\p{L}\p{N}\p{M}_.:-]*)(?:\s+\.([\w-]+))?\}\s*\|?\s*$").expect("valid regex"));
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\((?:x:[^)\n]+|[^)\s]+)\)").expect("valid regex"));

    // The blocks that a mark can end: a heading, a paragraph, an item of a list, a row of a table.
    let mut blocks: Vec<(bool, String)> = vec![];
    let (mut open, mut fence) = (false, None);
    for line in text.lines() {
        let line = line.trim_start_matches(['>', ' ']);
        if fenced(line, &mut fence) || line.trim().is_empty() {
            open = false;
        } else if let Some(h) = HEADING.captures(line) {
            blocks.push((true, h[1].to_string()));
            open = false;
        } else if open && !STARTS.is_match(line) {
            let (_, block) = blocks.last_mut().expect("an open block");
            block.push('\n');
            block.push_str(line);
        } else {
            blocks.push((false, line.to_string()));
            open = true;
        }
    }

    let (mut out, mut section, mut taken) = (Parts::default(), None::<usize>, HashSet::new());
    for (heading, block) in blocks {
        let mark = MARK.captures(&block);
        let body = &block[..mark.as_ref().map_or(block.len(), |m| m.get(0).expect("the match").start())];
        let body = if heading { body.trim_end_matches('#').trim_end() } else { body };
        let words = WORDS.replace_all(body, "$1").split_whitespace().collect::<Vec<_>>().join(" ");
        let mut links = vec![];
        // A link with no end is no link.
        let _ = relinked(body, |to| { links.push(to.to_string()); Ok(String::new()) });
        if !heading && mark.is_none() {
            section.map_or(&mut out.links, |s| &mut out.parts[s].links).append(&mut links);
            continue;
        }
        let (named, kind) = mark.map_or((slug(&words), None), |m| (m[1].to_string(), m.get(2).map(|k| k.as_str().to_string())));
        let id = (0..).map(|n| if n == 0 { named.clone() } else { format!("{named}-{n}") }).find(|id| !taken.contains(id)).expect("a free id");
        taken.insert(id.clone());
        out.parts.push(Part { id, kind: kind.unwrap_or_else(|| if heading { "section" } else { "part" }.into()), title: cut(STARTS.replace(&words, "").trim_matches(['|', ' ']), TITLE_MAX), links });
        if heading {
            section = Some(out.parts.len() - 1);
        }
    }
    out
}

pub struct Tag<'a> {
    pub name: String,
    pub closes: bool,
    attrs: Vec<(String, &'a str)>,
    from: usize,
    to: usize,
}

impl<'a> Tag<'a> {
    pub fn get(&self, name: &str) -> Option<&'a str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }
}

/// A page without its comments and the text of its scripts.
pub fn markup(page: &str) -> String {
    static HIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<!--.*?-->|(<script\b[^>]*>).*?</script>").expect("valid regex"));
    HIDDEN.replace_all(page, "$1").into_owned()
}

pub fn tags(markup: &str) -> impl Iterator<Item = Tag<'_>> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<(/?)([a-z][a-z0-9:-]*)((?:"[^"]*"|'[^']*'|[^>"'])*)>"#).expect("valid regex"));
    static ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)(?:^|[\s"'])([a-z:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#).expect("valid regex"));
    TAG.captures_iter(markup).map(|c| {
        let (whole, attrs) = (c.get(0).expect("the match"), c.get(3).map_or("", |m| m.as_str()));
        let attrs = ATTR.captures_iter(attrs).map(|a| (a[1].to_ascii_lowercase(), a.get(2).or(a.get(3)).or(a.get(4)).map_or("", |m| m.as_str()))).collect();
        Tag { name: c[2].to_ascii_lowercase(), closes: &c[1] == "/", attrs, from: whole.start(), to: whole.end() }
    })
}

/// Elements that hold nothing, so that no end tag follows.
const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "script", "source", "track", "wbr"];

fn plain(text: &str) -> String {
    let text = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&nbsp;", " "), ("&amp;", "&")].iter().fold(text.to_string(), |t, (from, to)| t.replace(from, to));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn of_page(page: &str) -> Parts {
    static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"houston\.open\(\s*(?:"x:([^"\n]+)"|'x:([^'\n]+)'|`x:([^`$\n]+)`)"#).expect("valid regex"));
    static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").expect("valid regex"));
    let markup = markup(page);
    let mut out = Parts::default();
    // The open elements, each with the part it makes and where its content starts.
    let mut open: Vec<(String, Option<usize>, usize)> = vec![];
    let title = |part: &mut Part, body: &str| if part.title.is_empty() { part.title = cut(&plain(&ANY_TAG.replace_all(body, " ")), TITLE_MAX) };
    for tag in tags(&markup) {
        if tag.closes {
            let Some(at) = open.iter().rposition(|(name, ..)| *name == tag.name) else { continue };
            for (_, part, from) in open.drain(at..) {
                part.into_iter().for_each(|p| title(&mut out.parts[p], &markup[from..tag.from]));
            }
            continue;
        }
        let part = tag.get("data-part").filter(|id| !id.trim().is_empty()).map(|id| {
            let said = |name: &str| tag.get(name).map(plain);
            let kind = said("data-kind").unwrap_or_else(|| "part".into());
            out.parts.push(Part { id: plain(id), kind, title: said("data-title").or(said("aria-label")).unwrap_or_default(), links: vec![] });
            out.parts.len() - 1
        });
        let to = [tag.get("data-x"), tag.get("href"), tag.get("xlink:href")].into_iter().flatten().find_map(|to| to.trim().strip_prefix("x:"));
        if let Some(to) = to {
            let within = part.or_else(|| open.iter().rev().find_map(|(_, p, _)| *p));
            within.map_or(&mut out.links, |p| &mut out.parts[p].links).push(plain(to));
        }
        if !VOID.contains(&tag.name.as_str()) && !markup[tag.from..tag.to].ends_with("/>") {
            open.push((tag.name, part, tag.to));
        }
    }
    out.links.extend(CALL.captures_iter(page).filter_map(|c| c.get(1).or(c.get(2)).or(c.get(3)).map(|m| m.as_str().trim().to_string())));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(parts: &Parts) -> Vec<String> {
        let one = |p: &Part| format!("{} {} {:?} {}", p.id, p.kind, p.title, p.links.join(" "));
        parts.parts.iter().map(one).chain([format!("+ {}", parts.links.join(" "))]).map(|l| l.trim().to_string()).collect()
    }

    #[test]
    fn links_change_outside_code_only() {
        let up = |t: &str| relinked(t, |p| if p == "no" { Err("gone".into()) } else { Ok(p.to_uppercase()) });
        for (text, want) in [
            ("See [the é plot](x:fig/a (2)) and [b](x:b), [c](https://c).", "See [the é plot](x:FIG/A (2)) and [b](x:B), [c](https://c)."),
            ("`[a](x:a)` [a](x:a) ``[`](x:a)``", "`[a](x:a)` [a](x:A) ``[`](x:a)``"),
            ("```\n[a](x:a)\n~~~\n```\n[a](x:a)", "```\n[a](x:a)\n~~~\n```\n[a](x:A)"),
            ("é [é](x:a)é", "é [é](x:A)é"),
            ("a ` lone tick [a](x:a)\n", "a ` lone tick [a](x:A)\n"),
        ] {
            assert_eq!(up(text).unwrap(), want);
        }
        assert!(up("[a](x:no)").is_err() && up("[a](x:open").is_err());
    }

    /// `lib/markdown.test.ts` gives the same ids to headings.
    #[test]
    fn a_document_names_its_headings_and_what_it_marks() {
        let text = "[Lead](x:Lead)\n\n# The *Garden*, 2.0 #\n\nBeds in [Figure 2a](x:Figures/Yield (raw)#a) grew.\n\n## Methods\n## Methods\n## Été {#summer .season}\n\n\
More sun gives\nmore [fruit](x:fruit). {#sun .fact}\n\n- one\n- two {#two}\n\n| Bed | Sun |\n|---|---|\n| West | 6.5 {#west} |\n\n```\n# code {#no}\n```\n> Quoted {#said .quote}\n";
        assert_eq!(lines(&of_document(text)), [
            "the-garden-20 section \"The *Garden*, 2.0\" Figures/Yield (raw)#a",
            "methods section \"Methods\"",
            "methods-1 section \"Methods\"",
            "summer season \"Été\"",
            "sun fact \"More sun gives more fruit.\" fruit",
            "two part \"two\"",
            "west part \"West | 6.5\"",
            "said quote \"Quoted\"",
            "+ Lead",
        ]);
    }

    #[test]
    fn a_page_names_its_marked_elements_and_their_links() {
        let page = r##"<!doctype html><body><h1>Yield</h1><!-- <p data-part="no"> --><a href="x:Notes/Intro">intro</a><a href="https://x">out</a>
<section data-part="a" data-kind="panel" data-title="Sun &amp; fruit"><svg><rect data-part="bar-w" aria-label="West" data-x="x:Table#west"/><rect data-x="x:Table#east"/></svg><br></section>
<table><tr data-part='west'><td>West<td><b>6.5</b> h</tr></table>
<script>let s = '<p data-part="made">'; on(() => houston.open("x:Table#all")); houston.open(`x:Table#${id}`)</script></body>"##;
        assert_eq!(lines(&of_page(page)), [
            "a panel \"Sun & fruit\" Table#east",
            "bar-w part \"West\" Table#west",
            "west part \"West 6.5 h\"",
            "+ Notes/Intro Table#all",
        ]);
    }
}
