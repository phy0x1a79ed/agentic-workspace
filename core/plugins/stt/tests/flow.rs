//! The recording flow against a scripted terminal: the screens Claude shows are the recorded
//! ones' states, set by hand, so the timing runs on paused time.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use stt::record::{Frame, Limits, Wire};
use stt::screen::Snapshot;
use stt::term::{Audio, Config, Term};
use stt::Stt;
use tokio::sync::{mpsc, watch};

struct Fake {
    screen: watch::Sender<Snapshot>,
    keys: Mutex<Vec<u8>>,
    restarted: AtomicBool,
    /// Whether Ctrl+U empties the box.
    clears: bool,
}

impl Fake {
    fn new(clears: bool) -> Arc<Fake> {
        let idle = Snapshot { input: Some(String::new()), ..Snapshot::default() };
        Arc::new(Fake { screen: watch::channel(idle).0, keys: Mutex::default(), restarted: AtomicBool::new(false), clears })
    }

    fn show(&self, f: impl FnOnce(&mut Snapshot)) {
        self.screen.send_modify(f);
    }

    fn listening(&self, text: &str) {
        self.show(|s| (s.input, s.level) = (Some(text.into()), true));
    }

    fn pressed(&self, key: u8) -> usize {
        self.keys.lock().unwrap().iter().filter(|k| **k == key).count()
    }
}

impl Term for Fake {
    fn press(&self, keys: &[u8]) {
        self.keys.lock().unwrap().extend_from_slice(keys);
        if self.clears && keys.contains(&0x15) {
            self.show(|s| (s.input, s.level) = (Some(String::new()), false));
        }
    }

    fn screen(&self) -> watch::Receiver<Snapshot> {
        self.screen.subscribe()
    }

    fn open_audio(&self) -> io::Result<Audio> {
        let (audio, rx) = Audio::channel();
        // The pipe takes what is pushed at once.
        let a = audio.clone();
        tokio::spawn(async move {
            let mut rx = rx;
            while let Some(chunk) = rx.recv().await {
                a.taken(chunk.len());
            }
        });
        Ok(audio)
    }

    fn restart(&self) {
        self.restarted.store(true, Ordering::SeqCst);
    }
}

/// The caller: frames in on a channel, answers collected.
struct Caller {
    frames: mpsc::UnboundedReceiver<Frame>,
    heard: Arc<Mutex<Vec<Value>>>,
}

impl Wire for Caller {
    async fn recv(&mut self) -> Option<Frame> {
        self.frames.recv().await
    }

    async fn send(&mut self, msg: Value) {
        self.heard.lock().unwrap().push(msg);
    }
}

fn caller() -> (Caller, mpsc::UnboundedSender<Frame>, Arc<Mutex<Vec<Value>>>) {
    let (tx, frames) = mpsc::unbounded_channel();
    let heard = Arc::new(Mutex::new(vec![]));
    (Caller { frames, heard: heard.clone() }, tx, heard)
}

fn stt(fake: &Arc<Fake>) -> Arc<Stt<Fake>> {
    let limits = Limits { longest: Duration::from_secs(30), ..Limits::default() };
    let stt = Stt::<Fake>::with(Config { image: String::new(), state: Default::default(), user: None }, limits);
    stt.install(fake.clone());
    stt
}

async fn pause() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

fn last(heard: &Mutex<Vec<Value>>) -> Value {
    heard.lock().unwrap().last().cloned().unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_recording_sends_ready_partials_and_the_final_text_then_empties_the_box() {
    let fake = Fake::new(true);
    let stt = stt(&fake);
    let (mut wire, tx, heard) = caller();
    let run = tokio::spawn({
        let stt = stt.clone();
        async move { stt.listen(&mut wire, "houston").await }
    });
    pause().await;
    fake.listening("");
    pause().await;
    tx.send(Frame::Audio(vec![1; 3200])).unwrap();
    fake.listening("Hello");
    pause().await;
    fake.listening("Hello there");
    pause().await;
    let held = fake.pressed(b' ');
    assert!(held > 1, "the space is held while recording");
    tx.send(Frame::Stop).unwrap();
    pause().await;
    fake.show(|s| (s.level, s.transcribing) = (false, true));
    pause().await;
    fake.show(|s| (s.transcribing, s.input) = (false, Some("Hello there.".into())));
    run.await.unwrap();
    let said: Vec<Value> = heard.lock().unwrap().clone();
    assert_eq!(said, [json!({"t": "ready"}), json!({"t": "partial", "text": "Hello"}), json!({"t": "partial", "text": "Hello there"}), json!({"t": "final", "text": "Hello there."})]);
    assert!(fake.pressed(0x15) >= 1, "the box is cleared");
    assert!(!fake.restarted.load(Ordering::SeqCst));
    let after = fake.pressed(b' ');
    pause().await;
    assert_eq!(fake.pressed(b' '), after, "the release stops the repeat");
}

/// Drive one recording to a failure and answer what the caller heard last.
async fn fails(fake: &Arc<Fake>, plugin: &str, script: impl AsyncFnOnce(&Fake, &mpsc::UnboundedSender<Frame>)) -> Value {
    let stt = stt(fake);
    let (mut wire, tx, heard) = caller();
    let run = tokio::spawn({
        let stt = stt.clone();
        let plugin = plugin.to_string();
        async move { stt.listen(&mut wire, &plugin).await }
    });
    script(fake, &tx).await;
    run.await.unwrap();
    last(&heard)
}

fn code(v: &Value) -> &str {
    assert_eq!(v["t"], "error", "{v}");
    v["code"].as_str().unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_recording_with_no_speech_is_silent() {
    let fake = Fake::new(true);
    let said = fails(&fake, "houston", async |f, tx| {
        pause().await;
        f.listening("");
        pause().await;
        tx.send(Frame::Stop).unwrap();
        pause().await;
        f.show(|s| (s.level, s.no_audio) = (false, true));
    })
    .await;
    assert_eq!(code(&said), "silent");
}

#[tokio::test(start_paused = true)]
async fn an_ended_sign_in_is_signed_out_before_and_during_a_recording() {
    let fake = Fake::new(true);
    fake.show(|s| s.signed_out = true);
    assert_eq!(code(&fails(&fake, "houston", async |_, _| {}).await), "signed_out");
    assert_eq!(fake.pressed(b' '), 0, "nothing is pressed for a sign-in that has ended");

    let fake = Fake::new(true);
    let said = fails(&fake, "houston", async |f, _| {
        pause().await;
        f.show(|s| s.signed_out = true);
    })
    .await;
    assert_eq!(code(&said), "signed_out");
}

#[tokio::test(start_paused = true)]
async fn a_dictation_that_never_listens_and_one_that_never_ends_fail_by_their_limits() {
    let said = fails(&Fake::new(true), "houston", async |_, _| {}).await;
    assert_eq!(code(&said), "failed");
    let said = fails(&Fake::new(true), "houston", async |f, _| {
        pause().await;
        f.listening("");
    })
    .await;
    assert_eq!(code(&said), "too_long");
}

#[tokio::test(start_paused = true)]
async fn a_cancel_or_a_dropped_caller_ends_with_no_text_and_an_empty_box() {
    let fake = Fake::new(true);
    let said = fails(&fake, "houston", async |f, tx| {
        pause().await;
        f.listening("half a sentence");
        pause().await;
        tx.send(Frame::Cancel).unwrap();
    })
    .await;
    assert_eq!(code(&said), "failed");
    assert!(fake.pressed(0x15) >= 1);
    assert_eq!(fake.screen.borrow().input.as_deref(), Some(""));
}

#[tokio::test(start_paused = true)]
async fn the_late_words_of_a_cancelled_recording_stay_out_of_the_next_one() {
    let fake = Fake::new(true);
    let stt = stt(&fake);
    let open = |stt: Arc<Stt<Fake>>| {
        let (mut wire, tx, heard) = caller();
        (tokio::spawn(async move { stt.listen(&mut wire, "houston").await }), tx, heard)
    };
    let (first, tx, _) = open(stt.clone());
    pause().await;
    fake.listening("old");
    pause().await;
    tx.send(Frame::Cancel).unwrap();
    pause().await;
    // The next recording is asked for while the old one still transcribes.
    let (second, tx, heard) = open(stt.clone());
    fake.show(|s| s.transcribing = true);
    pause().await;
    fake.show(|s| (s.transcribing, s.input) = (false, Some("old words".into())));
    first.await.unwrap();
    pause().await;
    assert_eq!(fake.screen.borrow().input.as_deref(), Some(""));
    assert!(heard.lock().unwrap().is_empty(), "it waits, and hears neither busy nor the old words");
    fake.listening("new");
    pause().await;
    assert_eq!(last(&heard), json!({"t": "partial", "text": "new"}));
    tx.send(Frame::Cancel).unwrap();
    second.await.unwrap();
    // Words that were left in the box in any other way go before a recording starts.
    fake.show(|s| s.input = Some("left over".into()));
    let (third, tx, heard) = open(stt);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fake.screen.borrow().input.as_deref(), Some(""));
    assert!(heard.lock().unwrap().is_empty());
    tx.send(Frame::Cancel).unwrap();
    third.await.unwrap();
    assert!(!fake.restarted.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn a_box_that_will_not_empty_restarts_the_process() {
    let fake = Fake::new(false);
    fails(&fake, "houston", async |f, tx| {
        pause().await;
        f.listening("stuck");
        pause().await;
        tx.send(Frame::Cancel).unwrap();
    })
    .await;
    assert!(fake.restarted.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn one_recording_runs_at_a_time_and_the_gateway_may_not_open_one() {
    let fake = Fake::new(true);
    let stt = stt(&fake);
    let (mut first, tx, _) = caller();
    let run = tokio::spawn({
        let stt = stt.clone();
        async move { stt.listen(&mut first, "houston").await }
    });
    pause().await;
    let (mut second, _tx2, heard) = caller();
    stt.listen(&mut second, "houston").await;
    assert_eq!(code(&last(&heard)), "busy");
    let (mut third, _tx3, heard) = caller();
    stt.listen(&mut third, "gateway").await;
    assert_eq!(code(&last(&heard)), "failed");
    assert_eq!(heard.lock().unwrap().len(), 1);
    tx.send(Frame::Cancel).unwrap();
    run.await.unwrap();
    let (mut again, tx4, heard) = caller();
    let run = tokio::spawn({
        let stt = stt.clone();
        async move { stt.listen(&mut again, "houston").await }
    });
    pause().await;
    tx4.send(Frame::Cancel).unwrap();
    run.await.unwrap();
    assert_ne!(code(&last(&heard)), "busy", "the gate opens again after a recording");
}
