//! A real run against the container, with synthetic clips. It needs Docker, the image and a sign-in
//! folder, so it only runs when asked:
//!
//!     STT_REAL=1 STT_STATE=<dir> STT_IMAGE=<image> STT_CLIPS=a.raw,b.raw cargo test --test real -- --nocapture

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use stt::record::{Frame, Wire};
use stt::term::Config;
use stt::Stt;
use tokio::sync::mpsc;

/// Plays a clip in real time, then stops, and logs when each answer came.
struct Clip {
    audio: mpsc::UnboundedReceiver<Frame>,
    seen: Vec<(f64, Value)>,
    t0: Instant,
}

impl Wire for Clip {
    async fn recv(&mut self) -> Option<Frame> {
        self.audio.recv().await
    }

    async fn send(&mut self, msg: Value) {
        let at = self.t0.elapsed().as_secs_f64();
        println!("{at:7.2}s {msg}");
        self.seen.push((at, msg));
    }
}

async fn play(stt: &Stt, pcm: &[u8], tail_s: f64) -> Vec<(f64, Value)> {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut wire = Clip { audio: rx, seen: vec![], t0: Instant::now() };
    let pcm = pcm.to_vec();
    let t0 = wire.t0;
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        for chunk in pcm.chunks(3200) {
            tick.tick().await;
            let _ = tx.send(Frame::Audio(chunk.to_vec()));
        }
        for _ in 0..(tail_s * 10.0) as usize {
            tick.tick().await;
            let _ = tx.send(Frame::Audio(vec![0; 3200]));
        }
        println!("{:7.2}s stop sent", t0.elapsed().as_secs_f64());
        let _ = tx.send(Frame::Stop);
    });
    stt.listen(&mut wire, "houston").await;
    wire.seen
}

async fn stats(label: &str) {
    let out = tokio::process::Command::new("docker").args(["stats", "--no-stream", "--format", "{{.CPUPerc}} {{.MemUsage}}", "awm-stt"]).output().await.unwrap();
    println!("{label}: {}", String::from_utf8_lossy(&out.stdout).trim());
}

#[tokio::test]
#[ignore = "needs Docker, the image and the sign-in folder"]
async fn real_dictation() {
    if std::env::var("STT_REAL").is_err() {
        return;
    }
    let var = |k: &str| std::env::var(k).ok();
    let cfg = Config { image: var("STT_IMAGE").unwrap(), state: PathBuf::from(var("STT_STATE").unwrap()), user: var("STT_DOCKER_USER") };
    let stt: Arc<Stt> = Stt::new(cfg);
    let booted = Instant::now();
    tokio::spawn(stt.clone().supervise());
    // The first listen waits for the process to start.
    let clips: Vec<PathBuf> = var("STT_CLIPS").unwrap().split(',').map(PathBuf::from).collect();
    let first = std::fs::read(&clips[0]).unwrap();
    let mut rounds = vec![];
    for (i, clip) in clips.iter().cycle().take(clips.len() * 2).enumerate() {
        let pcm = if i == 0 { first.clone() } else { std::fs::read(clip).unwrap() };
        println!("-- recording {i}: {} ({} s)", clip.display(), pcm.len() / 32000);
        let seen = play(&stt, &pcm, 1.0).await;
        if i == 0 {
            println!("time from start to the first answer: {:.1}s (includes boot)", booted.elapsed().as_secs_f64());
            stats("memory after the first recording").await;
        }
        rounds.push(seen);
    }
    println!("-- three seconds of silence");
    let quiet = play(&stt, &vec![0u8; 96_000], 0.5).await;
    println!("-- the process is killed, and the next recording waits for its restart");
    let _ = tokio::process::Command::new("docker").args(["kill", "awm-stt"]).output().await;
    // A recording that starts in the instant before the exit is seen fails: the caller tries again.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = play(&stt, &first, 1.0).await;
    println!("{}", stt.status().await);
    stats("memory at the end").await;
    assert_eq!(quiet.last().unwrap().1["code"], json!("silent"), "{quiet:?}");
    assert_eq!(after.last().unwrap().1["t"], json!("final"), "{after:?}");
    for seen in &rounds {
        assert_eq!(seen.last().unwrap().1["t"], json!("final"), "{seen:?}");
    }
}
