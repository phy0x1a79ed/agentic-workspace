//! What Claude Code's screen says about the dictation, read from a virtual terminal.
//!
//! The terminal is tall and wide, so a long dictation wraps inside the input box without
//! scrolling it off the screen. The box is the row that starts with `❯` right below a rule,
//! and runs to the next rule.

pub const ROWS: u16 = 300;
pub const COLS: u16 = 200;

/// The glyphs of the level meter that Claude draws at the end of the box while it records.
const LEVEL: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// The words Claude shows when its sign-in is missing or has ended.
const SIGNED_OUT: [&str; 5] = ["Select login method", "Not logged in", "Please run /login", "Run /login", "Let's get started"];

/// Claude draws its idle suggestion in the empty box.
fn is_placeholder(text: &str) -> bool {
    text.starts_with("Try \"") && text.ends_with('"')
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    /// The whole input box as one line, empty when it holds nothing. None while no box is on
    /// the screen: a start-up, a dialog or a crash.
    pub input: Option<String>,
    /// The level meter is on: the dictation listens.
    pub level: bool,
    pub transcribing: bool,
    pub no_audio: bool,
    pub signed_out: bool,
    pub dialog: Option<Dialog>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    /// "Do you trust this folder", with whether "Yes" is the selected answer.
    Trust { yes_selected: bool },
    Other,
}

pub fn read(screen: &vt100::Screen) -> Snapshot {
    let rows: Vec<String> = screen.rows(0, COLS).map(|r| r.trim_end().to_string()).collect();
    let any = |needle: &str| rows.iter().any(|r| r.contains(needle));
    let mut snap = Snapshot {
        transcribing: any("Transcribing"),
        no_audio: any("No audio detected"),
        signed_out: SIGNED_OUT.iter().any(|w| any(w)),
        ..Snapshot::default()
    };
    let start = (1..rows.len()).rev().find(|&i| rows[i].starts_with('❯') && rows[i - 1].starts_with('─'));
    let Some(start) = start else {
        snap.dialog = dialog(&rows);
        return snap;
    };
    let words: Vec<&str> = std::iter::once(rows[start].trim_start_matches('❯'))
        .chain(rows[start + 1..].iter().take_while(|r| !r.starts_with('─')).map(String::as_str))
        .map(|r| r.trim_matches(|c: char| c.is_whitespace() || c == '\u{a0}'))
        .filter(|r| !r.is_empty())
        .collect();
    let mut text = words.join(" ");
    if let Some(stripped) = text.strip_suffix(LEVEL) {
        text = stripped.trim_end().to_string();
        snap.level = true;
    }
    snap.input = Some(if is_placeholder(&text) { String::new() } else { text });
    snap
}

fn dialog(rows: &[String]) -> Option<Dialog> {
    if let Some(yes) = rows.iter().find(|r| r.contains("Yes, I trust this folder")) {
        return Some(Dialog::Trust { yes_selected: yes.trim_start().starts_with('❯') });
    }
    let prompt = ["enter to confirm", "esc to cancel", "esc to close"];
    rows.iter().any(|r| prompt.iter().any(|p| r.to_lowercase().contains(p))).then_some(Dialog::Other)
}

/// A terminal that Claude's output is replayed into.
pub fn terminal() -> vt100::Parser {
    vt100::Parser::new(ROWS, COLS, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real streams of the container, from its start up. The first holds one short dictation,
    /// cleared with Ctrl+U, and a long one that wraps over several rows, with a single Ctrl+U
    /// on it. The second is a start with no sign-in. The speech is synthetic.
    const DICTATION: &[u8] = include_bytes!("../tests/screens/dictation.raw");
    const SIGNED_OUT_START: &[u8] = include_bytes!("../tests/screens/signed_out.raw");

    const LONG: &str = "The quick brown fox jumps over the lazy dog near the riverbank. Please schedule a meeting with the design team for Thursday afternoon. The temperature today is 23 degrees and the sky is clear. Remember to update the configuration file before restarting the server. My favorite fruits are pineapple, banana, and fresh blueberries. 742 people attended the conference in Vancouver. Could you summarize the main findings of the report in 3 sentences? The package should arrive on Tuesday unless the weather delays the shipment. Turn off the lights, lock the front door, and set the alarm before leaving. Thank you very much for your help with this project today. Next week we will review the budget and plan the next quarter.";

    /// Every screen the stream passes through, a few bytes at a time, so a repaint torn in two shows too.
    fn replay(stream: &[u8]) -> Vec<Snapshot> {
        let mut term = terminal();
        let mut seen: Vec<Snapshot> = vec![];
        for byte in stream.chunks(7) {
            term.process(byte);
            let now = read(term.screen());
            if seen.last() != Some(&now) {
                seen.push(now);
            }
        }
        seen
    }

    fn texts(seen: &[Snapshot]) -> Vec<&str> {
        seen.iter().filter_map(|s| s.input.as_deref()).collect()
    }

    #[test]
    fn a_short_dictation_goes_from_empty_to_words_to_final_and_back_to_empty() {
        let seen = replay(DICTATION);
        let words = "Please say the word pineapple and then the word banana.";
        let listening = seen.iter().position(|s| s.level && s.input.as_deref() == Some("")).expect("the level meter shows in an empty box");
        let transcribing = seen.iter().position(|s| s.transcribing && s.input.as_deref() == Some(words)).expect("the words stay while Claude tidies them");
        let settled = transcribing + seen[transcribing..].iter().position(|s| !s.level && !s.transcribing && s.input.as_deref() == Some(words)).expect("the final text shows without the meter");
        let cleared = settled + seen[settled..].iter().position(|s| s.input.as_deref() == Some("") && !s.level).expect("the box empties after Ctrl+U");
        assert!(listening < transcribing && transcribing < settled && settled < cleared);
        assert!(seen.iter().all(|s| !s.signed_out && s.dialog.is_none()));
    }

    #[test]
    fn a_long_dictation_wraps_in_the_box_and_reads_as_one_line() {
        let seen = replay(DICTATION);
        let at = seen.iter().position(|s| s.input.as_deref() == Some(LONG) && !s.level).expect("the whole wrapped box is read");
        // Ctrl+U takes one wrapped row off the end, and what is left is still read whole.
        let left = texts(&seen[at..]).into_iter().rfind(|t| !t.is_empty() && t.len() < LONG.len()).expect("a box with the last row gone");
        assert!(LONG.starts_with(left.trim_end()), "{left}");
        assert!(left.len() > LONG.len() / 2);
    }

    #[test]
    fn the_level_meter_is_not_part_of_the_text() {
        let seen = replay(DICTATION);
        assert!(texts(&seen).iter().all(|t| !t.ends_with(LEVEL)));
        assert!(seen.iter().any(|s| s.level && s.input.as_deref() == Some("Please say")));
    }

    #[test]
    fn the_suggestion_in_an_empty_box_is_no_text() {
        let seen = replay(DICTATION);
        assert!(seen.iter().filter(|s| s.input.is_some()).take(1).all(|s| s.input.as_deref() == Some("")));
    }

    #[test]
    fn a_start_without_a_sign_in_reads_as_signed_out() {
        let seen = replay(SIGNED_OUT_START);
        assert!(seen.iter().any(|s| s.signed_out));
        assert!(seen.iter().all(|s| s.input.is_none()));
    }

    fn screen_of(lines: &[&str]) -> Snapshot {
        let mut term = terminal();
        term.process(lines.join("\r\n").as_bytes());
        read(term.screen())
    }

    #[test]
    fn dialogs_are_told_apart_and_the_trust_answer_is_found() {
        let rule = "─".repeat(40);
        let trust = |yes: &str, no: &str| screen_of(&["Accessing workspace:", "/work", "Quick safety check: Is this a project you created or one you trust?", no, yes, "enter to confirm · esc to cancel"]).dialog;
        assert_eq!(trust("  Yes, I trust this folder", "❯ No, exit"), Some(Dialog::Trust { yes_selected: false }));
        assert_eq!(trust("❯ Yes, I trust this folder", "  No, exit"), Some(Dialog::Trust { yes_selected: true }));
        let other = screen_of(&["Auto will now compact near 400k tokens.", "❯ Apply (all models)", "  Keep 1M", "enter to confirm · esc to close"]);
        assert_eq!((other.dialog, other.input), (Some(Dialog::Other), None));
        // A selected option is not the input box: only a row right below a rule is.
        let boxed = screen_of(&[&rule, "❯ hello there", &rule]);
        assert_eq!((boxed.dialog, boxed.input.as_deref()), (None, Some("hello there")));
    }

    #[test]
    fn silence_and_transcribing_are_read_from_the_footer() {
        let rule = "─".repeat(40);
        let s = screen_of(&[&rule, "❯ ", &rule, "  No audio detected from microphone."]);
        assert!(s.no_audio && !s.transcribing);
        let s = screen_of(&[&rule, "❯ words", &rule, "                    Transcribing…"]);
        assert!(s.transcribing && s.input.as_deref() == Some("words"));
    }
}
