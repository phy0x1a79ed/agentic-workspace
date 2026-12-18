//! One recording: hold the dictation's key, pass audio in, pass the words out, release, and
//! leave the input box empty for the next one.
//!
//! Claude's dictation runs in hold mode, where holding space records and the key repeat
//! stopping ends it. Tap mode would submit the text as a message, so it stays off.

use std::future::Future;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::watch;
use tokio::time::{timeout, Instant, Interval, MissedTickBehavior};

use crate::screen::Snapshot;
use crate::term::{Audio, Term};

const CTRL_U: u8 = 0x15;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Claude's own limit of a recording.
    pub longest: Duration,
    /// From pressing the key to the first sign that Claude listens.
    pub start: Duration,
    /// From releasing the key to the final text.
    pub finish: Duration,
    /// A released screen that stays as it is for this long has its final text.
    pub settle: Duration,
    /// The same, when no transcription was seen.
    pub quiet: Duration,
    /// The repeat of a held space.
    pub repeat: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { longest: Duration::from_secs(600), start: Duration::from_secs(5), finish: Duration::from_secs(8), settle: Duration::from_millis(150), quiet: Duration::from_secs(1), repeat: Duration::from_millis(30) }
    }
}

/// What the caller sends.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Audio(Vec<u8>),
    Stop,
    Cancel,
}

pub trait Wire: Send {
    /// The next frame, or None once the caller is gone.
    fn recv(&mut self) -> impl Future<Output = Option<Frame>> + Send;
    fn send(&mut self, msg: Value) -> impl Future<Output = ()> + Send;
}

/// Why a recording gave no text. The codes are the voice socket's (API.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    Busy,
    SignedOut,
    TooLong,
    Silent,
    Cancelled,
    Failed(String),
}

impl Fail {
    pub fn code(&self) -> &'static str {
        match self {
            Fail::Busy => "busy",
            Fail::SignedOut => "signed_out",
            Fail::TooLong => "too_long",
            Fail::Silent => "silent",
            Fail::Cancelled | Fail::Failed(_) => "failed",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Fail::Busy => "another recording runs".into(),
            Fail::SignedOut => "the dictation's sign-in has ended".into(),
            Fail::TooLong => "a recording is at most 10 minutes".into(),
            Fail::Silent => "no speech was heard".into(),
            Fail::Cancelled => "cancelled".into(),
            Fail::Failed(d) => d.clone(),
        }
    }

    pub fn message(&self) -> Value {
        json!({"t": "error", "code": self.code(), "detail": self.detail()})
    }
}

/// Run one recording to its end, sending `ready`, the partials and then the `final` text or the error on `wire`.
/// It sends the end before it empties the box, so the caller does not wait for that.
pub async fn record(term: &impl Term, wire: &mut impl Wire, limits: Limits) -> Result<(), Fail> {
    let mut screen = term.screen();
    if screen.borrow().input.as_deref().is_some_and(|t| !t.is_empty()) {
        clear(term, &mut screen, limits.settle).await;
    }
    let audio = match begin(term, &screen) {
        Ok(audio) => audio,
        Err(f) => {
            wire.send(f.message()).await;
            return Err(f);
        }
    };
    let result = match listen(term, &mut screen, wire, &audio, limits).await {
        Ok(()) => finish(&mut screen, limits).await,
        Err(f) => Err(f),
    };
    wire.send(match &result {
        Ok(text) => json!({"t": "final", "text": text}),
        Err(f) => f.message(),
    })
    .await;
    clear(term, &mut screen, if result.is_ok() { Duration::ZERO } else { limits.quiet }).await;
    result.map(drop)
}

/// Check that the dictation can start a recording, and open its audio pipe.
fn begin(term: &impl Term, screen: &watch::Receiver<Snapshot>) -> Result<Audio, Fail> {
    let now = screen.borrow().clone();
    if now.signed_out {
        return Err(Fail::SignedOut);
    }
    if now.input.is_none() {
        return Err(Fail::Failed("the dictation is not running".into()));
    }
    term.open_audio().map_err(|e| Fail::Failed(format!("no audio pipe: {e}")))
}

/// Hold the key and pass audio in until the caller stops. The repeat of the held space ends with this
/// function, and that is the release.
async fn listen(term: &impl Term, screen: &mut watch::Receiver<Snapshot>, wire: &mut impl Wire, audio: &Audio, limits: Limits) -> Result<(), Fail> {
    let (started, deadline) = (Instant::now(), Instant::now() + limits.longest);
    let mut ready = false;
    let mut last = String::new();
    let mut repeat = tokio::time::interval(limits.repeat);
    repeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let by = if ready { deadline } else { started + limits.start };
        tokio::select! {
            _ = repeat.tick() => term.press(b" "),
            frame = wire.recv() => match frame {
                Some(Frame::Audio(pcm)) => audio.push(pcm),
                Some(Frame::Stop) => {
                    drain(term, audio, &mut repeat, limits).await;
                    return Ok(());
                }
                Some(Frame::Cancel) | None => return Err(Fail::Cancelled),
            },
            changed = screen.changed() => {
                changed.map_err(|_| Fail::Failed("the dictation ended".into()))?;
                let s = screen.borrow_and_update().clone();
                if s.signed_out {
                    return Err(Fail::SignedOut);
                }
                let Some(text) = s.input else { return Err(Fail::Failed("the dictation left its prompt".into())) };
                if !ready && (s.level || !text.is_empty()) {
                    ready = true;
                    wire.send(json!({"t": "ready"})).await;
                }
                if ready && s.level && text != last {
                    wire.send(json!({"t": "partial", "text": text})).await;
                    last = text;
                }
            },
            _ = tokio::time::sleep_until(by) => {
                return Err(if ready { Fail::TooLong } else { Fail::Failed("the dictation did not start listening".into()) });
            }
        }
    }
}

/// Keep holding until the pipe has taken the last words, because the release ends the recording.
async fn drain(term: &impl Term, audio: &Audio, repeat: &mut Interval, limits: Limits) {
    let drained = audio.drained();
    let by = tokio::time::sleep(limits.start);
    tokio::pin!(drained, by);
    loop {
        tokio::select! {
            _ = &mut drained => return,
            _ = &mut by => return,
            _ = repeat.tick() => term.press(b" "),
        }
    }
}

/// After the release: wait for the transcription to land, and take the settled text.
async fn finish(screen: &mut watch::Receiver<Snapshot>, limits: Limits) -> Result<String, Fail> {
    let by = Instant::now() + limits.finish;
    let mut transcribed = false;
    loop {
        let s = screen.borrow_and_update().clone();
        if s.signed_out {
            return Err(Fail::SignedOut);
        }
        if s.no_audio {
            return Err(Fail::Silent);
        }
        transcribed |= s.transcribing;
        let settled = !s.level && !s.transcribing;
        let text = s.input.unwrap_or_default();
        let left = by.saturating_duration_since(Instant::now());
        let wait = match (settled, transcribed) {
            (true, true) => limits.settle,
            (true, false) => limits.quiet,
            _ => left,
        };
        match timeout(wait.min(left), screen.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err(Fail::Failed("the dictation ended".into())),
            Err(_) if settled => return non_empty(text),
            Err(_) => return Err(Fail::Failed("the transcription did not finish".into())),
        }
    }
}

fn non_empty(text: String) -> Result<String, Fail> {
    let text = text.trim().to_string();
    if text.is_empty() { Err(Fail::Silent) } else { Ok(text) }
}

/// Empty the input box, and see it stay empty for `stay`: the last words of a thrown-away recording
/// land after its release. Ctrl+U deletes one wrapped row at a time, so press it for every row.
/// A box that does not settle means the process is in no state to go on, and it restarts.
async fn clear(term: &impl Term, screen: &mut watch::Receiver<Snapshot>, stay: Duration) {
    let by = Instant::now() + Duration::from_secs(10);
    while Instant::now() < by {
        let s = screen.borrow_and_update().clone();
        let Some(text) = s.input else { break };
        if !text.is_empty() {
            term.press(&vec![CTRL_U; text.len() / 100 + 2]);
            if let Ok(Err(_)) = timeout(Duration::from_secs(2), screen.wait_for(|s| s.input.as_deref() == Some(""))).await {
                break;
            }
            continue;
        }
        let settled = !s.level && !s.transcribing;
        match timeout(if settled { stay } else { Duration::from_secs(2) }, screen.changed()).await {
            Err(_) if settled => return,
            Ok(Err(_)) => break,
            _ => {}
        }
    }
    term.restart();
}
