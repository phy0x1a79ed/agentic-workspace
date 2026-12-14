//! alcor's Chromes: the shared one with Tony's profile and the service window, started on
//! demand and stopped when idle, and each fresh container a seat asks for.
//!
//! The browser user's rootless Docker runs them all from one image. Each container loads the
//! extension from `/extension` and carries its loopback port 17321 to the Unix socket in
//! `/link`, which this service listens on, so no Chrome opens a debug port (fleet.md R102 item 5).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use awm_cdp::Docker;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::link::Links;

pub const NAME: &str = "awm-chrome";
pub const SEAT_PREFIX: &str = "awm-browser-seat-";
/// How long a starting Chrome may take to connect its extension.
const CONNECT: Duration = Duration::from_secs(60);

/// How to run the shared Chrome, from `browser.json`'s `chrome` table.
#[derive(Debug, Clone)]
pub struct Run {
    pub image: String,
    pub viewer_port: u16,
    pub profile: PathBuf,
    pub idle: Duration,
}

impl Run {
    pub fn from_json(v: &Value) -> Option<Run> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        let n = |k: &str, d: u64| v.get(k).and_then(Value::as_u64).unwrap_or(d);
        Some(Run { image: s("image")?, viewer_port: n("viewer_port", 6080) as u16, profile: s("profile")?.into(), idle: Duration::from_secs(60 * n("idle_minutes", 30)) })
    }
}

/// The mounts every container takes: its profile, its link folder and the extension.
fn mounts(profile: &Path, link: &Path, extension: &Path) -> [String; 6] {
    let v = |from: &Path, to: &str| format!("{}:{to}", from.display());
    ["-v".into(), v(profile, "/profile"), "-v".into(), v(link, "/link"), "-v".into(), format!("{}:ro", v(extension, "/extension"))]
}

pub struct Chrome {
    /// None when something else runs the shared Chrome, as in tests.
    run: Option<Run>,
    /// The browser name the shared Chrome's extension connects as.
    browser: String,
    links: Arc<Links>,
    /// Holds `link/` (the shared Chrome's socket folder), `extension/` and `seats/`.
    dir: PathBuf,
    seat_image: String,
    tony_profile: Option<PathBuf>,
    docker: Docker,
    last_use: std::sync::Mutex<Instant>,
    starting: Mutex<()>,
}

impl Chrome {
    pub fn new(run: Option<Run>, browser: &str, links: Arc<Links>, dir: &Path, seat_image: &str, tony_profile: Option<PathBuf>) -> Chrome {
        Chrome {
            run,
            browser: browser.into(),
            links,
            dir: dir.into(),
            seat_image: seat_image.into(),
            tony_profile,
            docker: Docker::default(),
            last_use: std::sync::Mutex::new(Instant::now()),
            starting: Mutex::new(()),
        }
    }

    pub fn link_socket(&self) -> PathBuf {
        self.dir.join("link").join("link.sock")
    }

    fn extension(&self) -> PathBuf {
        self.dir.join("extension")
    }

    fn seat_dir(&self, short: &str) -> PathBuf {
        self.dir.join("seats").join(short)
    }

    /// Mark the shared Chrome in use, and start it when its extension is not connected.
    pub async fn ensure(&self) -> anyhow::Result<()> {
        *self.last_use.lock().unwrap() = Instant::now();
        let Some(run) = &self.run else { return Ok(()) };
        if self.links.generation(&self.browser).is_some() {
            return Ok(());
        }
        let _one = self.starting.lock().await;
        if self.links.generation(&self.browser).is_some() {
            return Ok(());
        }
        if self.docker.names(NAME).await?.iter().all(|n| n != NAME) {
            tracing::info!("starting the shared Chrome");
            let (viewer, viewer_env) = (format!("127.0.0.1:{0}:{0}", run.viewer_port), format!("VIEWER_PORT={}", run.viewer_port));
            let m = mounts(&run.profile, &self.dir.join("link"), &self.extension());
            let mut args = vec!["run", "-d", "--rm", "--name", NAME, "--shm-size", "1g", "-p", &viewer, "-e", &viewer_env];
            args.extend(m.iter().map(String::as_str));
            args.push(&run.image);
            self.docker.run(&args).await?;
        }
        if !self.links.wait(&self.browser, CONNECT).await {
            anyhow::bail!("the shared Chrome did not connect its awm extension within {}s", CONNECT.as_secs());
        }
        Ok(())
    }

    /// Start a fresh container for one seat, with a copy of Tony's profile or a blank one, and
    /// wait for its extension. `short` names its folder and container; its extension connects
    /// as `browser`. Answers the container's name and the task serving its socket.
    pub async fn launch(&self, short: &str, browser: &str, tony: bool) -> anyhow::Result<(String, tokio::task::JoinHandle<()>)> {
        let dir = self.seat_dir(short);
        let (profile, tony_profile) = (dir.join("profile"), self.tony_profile.clone());
        let p = profile.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            if p.exists() {
                std::fs::remove_dir_all(&p)?;
            }
            if tony {
                let t = tony_profile.filter(|t| t.is_dir()).ok_or_else(|| anyhow::anyhow!("no copy of Tony's profile is configured on this browser"))?;
                let started = Instant::now();
                let bytes = copy_profile(&t, &p, Path::new(""))?;
                tracing::info!(mb = bytes >> 20, secs = started.elapsed().as_secs_f32(), "copied Tony's profile for a seat");
            } else {
                std::fs::create_dir_all(&p)?;
            }
            Ok(())
        })
        .await??;
        let serving = self.links.serve_unix(&dir.join("link").join("link.sock"), browser)?;
        let name = container_name(short);
        let m = mounts(&profile, &dir.join("link"), &self.extension());
        let mut args = vec!["run", "-d", "--rm", "--name", &name, "--shm-size", "1g"];
        args.extend(m.iter().map(String::as_str));
        args.push(&self.seat_image);
        let started = self.docker.run(&args).await;
        if started.is_ok() && self.links.wait(browser, CONNECT).await {
            return Ok((name, serving));
        }
        self.stop_seat(&name, short, browser, serving).await;
        started?;
        anyhow::bail!("the seat container {name} did not connect its awm extension within {}s", CONNECT.as_secs())
    }

    /// Stop a seat's container and delete what it left on disk.
    pub async fn stop_seat(&self, name: &str, short: &str, browser: &str, serving: tokio::task::JoinHandle<()>) {
        serving.abort();
        self.links.forget(browser);
        self.docker.remove(name).await;
        let dir = self.seat_dir(short);
        if let Err(e) = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await.unwrap_or(Ok(())) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %e, "could not delete a seat's folder");
            }
        }
    }

    /// Remove every seat container and folder. A restart forgets every seat, so none has an owner.
    pub async fn reap(&self) -> anyhow::Result<()> {
        if self.run.is_none() {
            return Ok(());
        }
        for name in self.docker.names(SEAT_PREFIX).await? {
            tracing::info!(%name, "removing a seat container no seat owns");
            self.docker.remove(&name).await;
        }
        let seats = self.dir.join("seats");
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&seats).and_then(|_| std::fs::create_dir_all(&seats))).await;
        Ok(())
    }

    /// Click the display point as a person would, then pick the `choice`th entry of the list
    /// Chrome opens there. Chrome draws that list outside the page, so only display input
    /// reaches it. `container` is a seat's own, or None for the shared Chrome.
    pub async fn pick_at(&self, container: Option<&str>, x: i64, y: i64, choice: u64) -> anyhow::Result<()> {
        let (x, y, n) = (x.to_string(), y.to_string(), choice.to_string());
        #[rustfmt::skip]
        let args = ["exec", container.unwrap_or(NAME), "xdotool", "mousemove", &x, &y, "click", "1", "sleep", "1",
                    "key", "--delay", "200", "--repeat", &n, "Down", "sleep", "0.3", "key", "Return"];
        self.docker.run(&args).await?;
        Ok(())
    }

    /// Stop the shared Chrome when nothing has used it for the idle period. True when it stopped.
    pub async fn stop_if_idle(&self, seats_on_it: usize) -> bool {
        let Some(run) = &self.run else { return false };
        if seats_on_it > 0 || self.last_use.lock().unwrap().elapsed() < run.idle {
            return false;
        }
        let _one = self.starting.lock().await;
        if self.docker.names(NAME).await.map(|n| n.iter().all(|x| x != NAME)).unwrap_or(true) {
            return false;
        }
        tracing::info!("stopping the idle shared Chrome");
        if let Err(e) = self.docker.run(&["stop", "-t", "20", NAME]).await {
            tracing::warn!(error = %e, "could not stop the shared Chrome");
            return false;
        }
        true
    }
}

pub fn container_name(short: &str) -> String {
    format!("{SEAT_PREFIX}{}", short.to_lowercase().replace('_', "-"))
}

/// The profile folders Chrome rebuilds on its own, by path from the profile root. A copy
/// leaves them out, because together they reach gigabytes and a seat waits on the copy.
///
/// **CAUTION** Never skip `Service Worker/ScriptCache` without `Service Worker/Database`.
/// A registration whose scripts are gone fails every extension's worker, the awm one included.
const REBUILT: [&str; 16] = [
    "OptGuideOnDeviceModel", "optimization_guide_model_store", "component_crx_cache", "Crash Reports",
    "GrShaderCache", "GraphiteDawnCache", "ShaderCache",
    "Default/Cache", "Default/Code Cache", "Default/GPUCache", "Default/DawnGraphiteCache", "Default/DawnWebGPUCache",
    "Default/GrShaderCache", "Default/GraphiteDawnCache", "Default/ShaderCache", "Default/Service Worker/CacheStorage",
];

/// Copy a Chrome profile, keeping symlinks and leaving out its lock files and the folders
/// Chrome rebuilds. `at` is `from`'s path within the profile. Answers the bytes copied.
fn copy_profile(from: &Path, to: &Path, at: &Path) -> std::io::Result<u64> {
    std::fs::create_dir_all(to)?;
    let mut bytes = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let s = name.to_string_lossy();
        let rel = at.join(&name);
        if s.starts_with("Singleton") || s.ends_with(".lock") || REBUILT.iter().any(|r| rel == Path::new(r)) {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&src)?, &dst)?;
        } else if kind.is_dir() {
            bytes += copy_profile(&src, &dst, &rel)?;
        } else {
            bytes += std::fs::copy(&src, &dst)?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_copy_skips_locks_and_keeps_links() {
        let tmp = tempfile::tempdir().unwrap();
        let from = tmp.path().join("p");
        std::fs::create_dir_all(from.join("Default")).unwrap();
        std::fs::write(from.join("Default/Cookies"), "c").unwrap();
        std::fs::write(from.join("SingletonLock"), "").unwrap();
        std::fs::write(from.join("x.lock"), "").unwrap();
        std::os::unix::fs::symlink("Default", from.join("link")).unwrap();
        for d in ["Default/Cache", "Default/Service Worker/CacheStorage", "Default/Service Worker/ScriptCache", "Default/Service Worker/Database", "OptGuideOnDeviceModel", "Default/Extensions/Cache"] {
            std::fs::create_dir_all(from.join(d)).unwrap();
            std::fs::write(from.join(d).join("f"), "x").unwrap();
        }
        let to = tmp.path().join("q");
        copy_profile(&from, &to, Path::new("")).unwrap();
        assert!(to.join("Default/Cookies").exists());
        for gone in ["Default/Cache", "Default/Service Worker/CacheStorage", "OptGuideOnDeviceModel"] {
            assert!(!to.join(gone).exists(), "{gone} should be skipped");
        }
        for kept in ["Default/Service Worker/ScriptCache/f", "Default/Service Worker/Database/f", "Default/Extensions/Cache/f"] {
            assert!(to.join(kept).exists(), "{kept} should be copied");
        }
        assert!(!to.join("SingletonLock").exists() && !to.join("x.lock").exists());
        assert!(std::fs::symlink_metadata(to.join("link")).unwrap().file_type().is_symlink());
    }
}
