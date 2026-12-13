//! Seeds one warm session. The launch, and why it is refused with no Claude Code daemon running,
//! live in awm-harness `claude::launch`; read its docs before changing anything here. This module
//! adds what is particular to the pool: the ledger entry, the directory, and which new session counts.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use awm_harness::claude::launch::{self, LaunchError, LaunchSpec, ProcessSpawner, SystemHost};
use awm_harness::claude::roster::{self, Job};
use awm_harness::claude::trust;
use awm_harness::claude::ClaudeHome;

use crate::ledger::{self, Stage};
use crate::lineage::Processes;
use crate::pool::{self, Pool, Terminals};

/// Sessions are named so they read as tooling in `claude agents` and nobody deletes one thinking
/// it is abandoned work.
pub const NOUNS: [&str; 40] = [
    "otter", "heron", "badger", "vole", "finch", "stoat", "lynx", "marmot", "quokka", "teal", "ibis", "civet",
    "tapir", "egret", "gannet", "dunlin", "serval", "kestrel", "oryx", "saiga", "jerboa", "numbat", "quoll",
    "dingo", "fossa", "gerbil", "marten", "pika", "ratel", "shrew", "skink", "tanager", "vireo", "weka", "xerus",
    "yapok", "zorilla", "auklet", "bittern", "chough",
];

/// The prefix of a seed's transient unit, `awm-cx-seed-<hex>`.
pub const UNIT_PREFIX: &str = "awm-cx-seed";

/// What seeding reaches beyond the pool's records. [`LiveLauncher`] is the real one.
pub trait Launcher: Send + Sync {
    /// Why this node runs no sessions for others (lifecycle's station refusal), or None.
    fn station_refusal(&self) -> impl Future<Output = Option<String>> + Send;
    /// Why a launch against `home` must not happen now ([`launch::daemon_refusal`]), or None.
    fn daemon_refusal(&self, home: &ClaudeHome) -> impl Future<Output = Option<String>> + Send;
    /// Start the session `spec` describes and return the first new job `accept` takes.
    fn launch(
        &self,
        home: &ClaudeHome,
        spec: &LaunchSpec,
        accept: impl Fn(&Job) -> bool + Send + Sync,
    ) -> impl Future<Output = Result<Job, LaunchError>> + Send;
}

/// The real launcher. `station` is lifecycle's station refusal, run on the blocking pool.
pub struct LiveLauncher<F> {
    pub station: Arc<F>,
}

impl<F> LiveLauncher<F> {
    pub fn new(station: F) -> Self {
        Self { station: Arc::new(station) }
    }
}

impl<F> Clone for LiveLauncher<F> {
    fn clone(&self) -> Self {
        Self { station: self.station.clone() }
    }
}

impl<F: Fn() -> Option<String> + Send + Sync + 'static> Launcher for LiveLauncher<F> {
    async fn station_refusal(&self) -> Option<String> {
        let station = self.station.clone();
        tokio::task::spawn_blocking(move || station()).await.ok().flatten()
    }

    async fn daemon_refusal(&self, home: &ClaudeHome) -> Option<String> {
        let home = home.clone();
        tokio::task::spawn_blocking(move || launch::daemon_refusal(&home, &SystemHost)).await.ok().flatten()
    }

    async fn launch(
        &self,
        home: &ClaudeHome,
        spec: &LaunchSpec,
        accept: impl Fn(&Job) -> bool + Send + Sync,
    ) -> Result<Job, LaunchError> {
        launch::launch(home, spec, accept, &ProcessSpawner, &SystemHost).await
    }
}

/// Why seeding must not happen right now, or None if it may.
pub async fn precondition<P, T>(pool: &Pool<P, T>, launcher: &impl Launcher) -> Option<String>
where
    P: Processes + Clone + Send + Sync + 'static,
    T: Terminals + Clone + Send + Sync + 'static,
{
    if pool.paths.want == 0 {
        return Some("the pool is switched off (AWM_CX_WANT=0)".into());
    }
    if let Some(refusal) = launcher.station_refusal().await {
        return Some(refusal);
    }
    if let Some(refusal) = launcher.daemon_refusal(&pool.paths.home).await {
        return Some(refusal);
    }
    pool.read(|p| {
        if roster::binary_version(&p.paths.claude_bin).is_none() {
            return Some(format!("no claude binary at {}", p.paths.claude_bin.display()));
        }
        let seed_dir = &p.paths.seed_dir;
        seed_dir.join("CLAUDE.md").exists().then(|| {
            format!(
                "the seed directory {} holds a CLAUDE.md, which every session moved out of it would carry into \
                 someone's project",
                seed_dir.display()
            )
        })
    })
    .await
}

fn noun() -> &'static str {
    NOUNS[(uuid::Uuid::new_v4().as_u128() % NOUNS.len() as u128) as usize]
}

/// Ledger as spares the seeds whose launch timed out but which came up anyway, and return the
/// newest of them that is claimable. Under [`pool::LOCK`]: a claim rewrites the same ledger.
///
/// Mirrors the guard of [`Sessions::removable`](crate::sessions::Sessions::removable), not
/// `is_untouched`: a seed with no job record has no `needs`, and it must still be collected.
async fn adopt_late_seeds<P, T>(pool: &Pool<P, T>) -> Result<Option<String>, LaunchError>
where
    P: Processes + Clone + Send + Sync + 'static,
    T: Terminals + Clone + Send + Sync + 'static,
{
    let _held = pool::LOCK.lock().await;
    pool.read(|p| {
        let s = p.sessions();
        let all = s.load();
        let mut adopted = Vec::new();
        for j in &all {
            let late = j.seed_name.is_some()
                && j.origin_cwd.is_none()
                && j.tokens == 0
                && j.intent.is_empty()
                && j.cwd.as_deref().map(Path::new) == Some(p.paths.seed_dir.as_path())
                && !s.was_ours(j);
            let Some(id) = j.canonical().filter(|_| late) else { continue };
            ledger::set(&p.paths.ledger_path(), &id, Stage::Spare)
                .map_err(|e| LaunchError::Refused(format!("cannot write the pool ledger: {e}")))?;
            tracing::info!("cx: adopted late seed {} as {}", j.name, j.short);
            adopted.push(id);
        }
        if adopted.is_empty() {
            return Ok(None);
        }
        let s = p.sessions();
        let version = s.binary_version();
        Ok(pool::warm(all, &s, version.as_deref(), None)
            .iter()
            .filter_map(Job::canonical)
            .find(|id| adopted.contains(id)))
    })
    .await
}

/// Start one warm session and return its canonical session id, unless a late seed adopted first
/// can be handed out. [`LaunchError::Refused`] when the precondition fails,
/// [`LaunchError::Timeout`] when no new claimable session appears.
pub async fn seed_one<P, T>(pool: &Pool<P, T>, launcher: &impl Launcher) -> Result<String, LaunchError>
where
    P: Processes + Clone + Send + Sync + 'static,
    T: Terminals + Clone + Send + Sync + 'static,
{
    if let Some(refusal) = precondition(pool, launcher).await {
        return Err(LaunchError::Refused(refusal));
    }
    if let Some(id) = adopt_late_seeds(pool).await? {
        return Ok(id);
    }
    let paths = &*pool.paths;
    if let Err(e) = tokio::fs::create_dir_all(&paths.seed_dir).await {
        return Err(LaunchError::Refused(format!("cannot make the seed directory {}: {e}", paths.seed_dir.display())));
    }
    trust::grant_plain_dir(&paths.seed_dir, &paths.home).await;
    let mut spec = LaunchSpec::new(&paths.claude_bin, &paths.seed_dir, noun());
    spec.flags = paths.seed_flags();
    spec.env = paths.seed_env();
    spec.unit_prefix = UNIT_PREFIX.into();
    spec.label = "warm".into();
    let name = spec.name.clone();
    let s = launcher.launch(&paths.home, &spec, move |new: &Job| new.named(&name)).await?;
    let Some(id) = s.canonical() else {
        return Err(LaunchError::Refused(format!("the warm session {} has no session id", s.short)));
    };
    if let Err(e) = ledger::set(&paths.ledger_path(), &id, Stage::Spare) {
        return Err(LaunchError::Refused(format!("cannot write the pool ledger: {e}")));
    }
    tracing::info!("cx: seeded {} as {}", s.name, s.short);
    Ok(id)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pool::testing::TestBox;
    use awm_harness::claude::launch::HostProbe;
    use std::sync::Mutex;

    /// A host with a user manager, so only the roster decides whether a daemon runs.
    struct WithManager;

    impl HostProbe for WithManager {
        fn user_manager_env(&self) -> Option<Vec<(String, String)>> {
            Some(vec![("XDG_RUNTIME_DIR".into(), "/run/user/0".into())])
        }
        fn same_mount_ns(&self, _: u32) -> Option<bool> {
            Some(true)
        }
    }

    /// A launcher that reads the box's roster for the daemon, answers `station`, and records each
    /// launch spec instead of starting anything.
    #[derive(Default)]
    pub(crate) struct FakeLauncher {
        pub station: Option<String>,
        pub launched: Mutex<Vec<LaunchSpec>>,
    }

    impl Launcher for FakeLauncher {
        async fn station_refusal(&self) -> Option<String> {
            self.station.clone()
        }

        async fn daemon_refusal(&self, home: &ClaudeHome) -> Option<String> {
            launch::daemon_refusal(home, &WithManager)
        }

        async fn launch(
            &self,
            home: &ClaudeHome,
            spec: &LaunchSpec,
            accept: impl Fn(&Job) -> bool + Send + Sync,
        ) -> Result<Job, LaunchError> {
            self.launched.lock().unwrap().push(spec.clone());
            let mut roster: serde_json::Value = serde_json::from_slice(&std::fs::read(home.roster()).unwrap()).unwrap();
            roster["workers"]["warmfresh"]["dispatch"]["seed"]["name"] = spec.name.as_str().into();
            std::fs::write(home.roster(), roster.to_string()).unwrap();
            // The real launch looks only at jobs that are new; here that is `warmfresh`.
            roster::load(home)
                .into_iter()
                .find(|j| j.short == "warmfresh" && accept(j))
                .ok_or_else(|| LaunchError::Timeout("no new warm session appeared within 45s".into()))
        }
    }

    #[tokio::test]
    async fn test_seeding_is_refused_when_no_daemon_is_running() {
        // The protection that keeps the user's whole fleet out of awm's cgroup.
        let b = TestBox::new();
        std::fs::remove_file(b.paths.home.roster()).unwrap();
        let why = precondition(&b.pool(), &FakeLauncher::default()).await;
        assert!(why.unwrap_or_default().contains("no claude code daemon"));
    }

    #[tokio::test]
    async fn a_seed_is_named_from_the_nouns_ledgered_and_launched_as_a_warm_seed_unit() {
        let b = TestBox::new();
        let launcher = FakeLauncher::default();
        let pool = b.pool_with(|p| p.rotate_age_s = 999_999.0);
        std::fs::write(&b.paths.home.trust_file, r#"{"projects":{}}"#).unwrap();
        let fresh = crate::pool::testing::id_of(0);
        ledger::remove(&b.paths.ledger_path(), &fresh);
        // Out of the seed directory, so it reads as some other job rather than a late seed.
        edit_job(&b, "warmfresh", |st| st["cwd"] = "/work/elsewhere".into());
        let seeded = seed_one(&pool, &launcher).await.unwrap();
        let spec = launcher.launched.lock().unwrap()[0].clone();
        assert!(NOUNS.contains(&spec.name.as_str()));
        assert_eq!(spec.unit_prefix, "awm-cx-seed");
        assert_eq!(spec.label, "warm");
        assert_eq!(spec.cwd, b.paths.seed_dir);
        assert_eq!(spec.flags, b.paths.seed_flags());
        assert_eq!(seeded, fresh, "the ledger keys the session id the launch found, not one it chose");
        assert_eq!(ledger::load(&b.paths.ledger_path()).get(&fresh), Some(&Stage::Spare));
        assert_eq!(spec.env, b.paths.seed_env());
        let trust = std::fs::read_to_string(&b.paths.home.trust_file).unwrap();
        assert!(trust.contains(b.paths.seed_dir.to_str().unwrap()), "{trust}");
    }

    fn edit_job(b: &TestBox, short: &str, edit: impl FnOnce(&mut serde_json::Value)) {
        let path = b.paths.home.job_state(short);
        let mut st: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        edit(&mut st);
        std::fs::write(&path, st.to_string()).unwrap();
    }

    #[tokio::test]
    async fn a_seed_whose_launch_timed_out_is_adopted_and_handed_out_instead_of_launching_another() {
        let b = TestBox::new();
        let launcher = FakeLauncher::default();
        let pool = b.pool_with(|p| p.rotate_age_s = 999_999.0);
        let (fresh, prompted) = (crate::pool::testing::id_of(0), crate::pool::testing::id_of(1));
        ledger::remove(&b.paths.ledger_path(), &fresh);
        // Someone's session sitting in the seed directory: prompted, so never the pool's.
        ledger::remove(&b.paths.ledger_path(), &prompted);
        let seed = b.paths.seed_dir.to_str().unwrap().to_owned();
        edit_job(&b, "adopted", |st| {
            st["cwd"] = seed.into();
            st["originCwd"] = serde_json::Value::Null;
        });
        assert_eq!(seed_one(&pool, &launcher).await.unwrap(), fresh);
        assert!(launcher.launched.lock().unwrap().is_empty());
        let held = ledger::load(&b.paths.ledger_path());
        assert_eq!((held.get(&fresh), held.get(&prompted)), (Some(&Stage::Spare), None));
    }

    #[tokio::test]
    async fn a_late_seed_too_old_to_hand_out_is_adopted_for_removal() {
        let b = TestBox::new();
        let pool = b.pool_with(|p| p.rotate_age_s = 1.0);
        let fresh = crate::pool::testing::id_of(0);
        ledger::remove(&b.paths.ledger_path(), &fresh);
        assert_eq!(adopt_late_seeds(&pool).await.unwrap(), None);
        assert_eq!(ledger::load(&b.paths.ledger_path()).get(&fresh), Some(&Stage::Spare));
        assert!(crate::remove::plan(&pool, None).iter().any(|r| r.short == "warmfresh"));
    }

}
