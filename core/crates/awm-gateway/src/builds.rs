//! Stable and experimental builds of a plugin (mesh-wire § Builds).
//!
//! A build can be kept only through its snapshot at `<AWM_DIR>/builds/<plugin>/<version>/`. An
//! install takes one of the build it installs, and a load one of each pinned core build, with its
//! binary, and of each unpinned Python plugin, by its git tree. A build that arrives runs beside
//! the stable one when that has a snapshot, so a build no mesh gateway snapshotted, such as a
//! pre-mesh one, never runs as a twin.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use awm_proto::mesh::{read_json, write_json, Build, Paths};
use serde::{Deserialize, Serialize};

use crate::lifecycle::pin_field;
use crate::loader::LoadResult;

/// Answers from the experimental build that earn promotion.
pub const PROMOTE_AFTER: u32 = 20;
/// A core snapshot's folder for its binary, which its `run.sh` runs as `$AWM_BIN_DIR/<plugin>`.
const BIN: &str = ".bin";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ref {
    pub version: String,
    #[serde(rename = "ref")]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginBuilds {
    pub stable: Ref,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experimental: Option<Ref>,
    /// The experimental build's answers, by function.
    pub uses: BTreeMap<String, u32>,
    /// The functions the stable build answered while stable. The experimental build answers each
    /// before it is promoted.
    pub answered: BTreeSet<String>,
    /// False holds promotion: the experimental build failed a call or exited, or `gateway stable`.
    pub ok: bool,
    /// The one build an exclusive plugin runs.
    pub active: Build,
    /// An exclusive plugin's experimental build earned promotion. It lands at the next release,
    /// restart or `gateway swap`, so a running exclusive plugin never restarts unattended.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

impl Default for PluginBuilds {
    fn default() -> Self {
        Self { stable: Ref::default(), experimental: None, uses: BTreeMap::new(), answered: BTreeSet::new(), ok: true, active: Build::Experimental, pending: false }
    }
}

impl PluginBuilds {
    fn set_stable(&mut self, stable: Ref) {
        self.stable = stable;
        self.experimental = None;
        self.answered.clear();
        self.trial();
    }

    fn trial(&mut self) {
        self.uses.clear();
        self.ok = true;
        self.active = Build::Experimental;
        self.pending = false;
    }

    fn due(&self) -> bool {
        self.experimental.is_some()
            && self.ok
            && self.uses.values().sum::<u32>() >= PROMOTE_AFTER
            && self.answered.iter().all(|v| self.uses.contains_key(v))
    }

    fn keeps(&self, version: &str) -> bool {
        self.stable.version == version || self.experimental.as_ref().is_some_and(|e| e.version == version)
    }
}

pub struct Builds {
    path: PathBuf,
    state: PathBuf,
    all: Mutex<BTreeMap<String, PluginBuilds>>,
    /// Core builds whose binary differed from their pin, by plugin: `(version, mtime)`. The
    /// binary is hashed again when either moves.
    unmatched: Mutex<HashMap<String, (String, SystemTime)>>,
}

impl Builds {
    pub fn open(state: &Path) -> Self {
        let path = Paths::new(state).builds();
        let all = read_json(&path);
        Self { path, state: state.to_path_buf(), all: Mutex::new(all), unmatched: Mutex::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, PluginBuilds>> {
        self.all.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn dir(&self, plugin: &str, version: &str) -> PathBuf {
        self.state.join("builds").join(plugin).join(version)
    }

    fn save(&self, all: &BTreeMap<String, PluginBuilds>) {
        if let Err(e) = write_json(&self.path, all) {
            tracing::error!("{}: {e}", self.path.display());
        }
    }

    pub fn get(&self, plugin: &str) -> Option<PluginBuilds> {
        self.lock().get(plugin).cloned()
    }

    /// Copy `from`, with `bin` as its binary, to the snapshot of `version`, once.
    pub(crate) fn snapshot(&self, plugin: &str, version: &str, from: &Path, bin: Option<&Path>) -> std::io::Result<()> {
        let dir = self.dir(plugin, version);
        if dir.exists() {
            return Ok(());
        }
        let partial = dir.with_file_name(format!(".{version}.partial"));
        let _ = std::fs::remove_dir_all(&partial);
        crate::install::copy_tree(from, &partial)?;
        if let Some(bin) = bin {
            std::fs::create_dir_all(partial.join(BIN))?;
            std::fs::copy(bin, partial.join(BIN).join(plugin))?;
        }
        std::fs::rename(&partial, &dir)
    }

    /// Delete the snapshots `b` no longer keeps.
    fn prune(&self, plugin: &str, b: Option<&PluginBuilds>) {
        let Ok(entries) = std::fs::read_dir(self.state.join("builds").join(plugin)) else { return };
        for e in entries.flatten() {
            if !b.is_some_and(|b| e.file_name().to_str().is_some_and(|v| b.keeps(v))) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }

    /// Build `version` of `plugin` is live at `dir`. A new one runs as the experimental build
    /// when the stable build has a snapshot, and replaces it otherwise.
    /// True when the builds changed.
    fn arrive(&self, all: &mut BTreeMap<String, PluginBuilds>, plugin: &str, version: &str, dir: &Path) -> bool {
        let b = all.entry(plugin.to_string()).or_default();
        if b.stable.version == version {
            if b.experimental.take().is_none() {
                return false;
            }
            b.pending = false;
        } else if b.keeps(version) {
            return false;
        } else {
            // A release lands a held promotion before its own build arrives.
            if b.pending {
                if let Err(e) = self.promote_in(plugin, b) {
                    tracing::warn!("{plugin}: the pending promotion failed: {e}");
                }
            }
            let stable = &b.stable.dir;
            // A changed tool set keeps the previous build too: a stable call to a tool only the
            // new build serves refuses (DECISIONS mesh/builds).
            if !b.stable.version.is_empty() && stable.is_dir() {
                b.experimental = Some(Ref { version: version.to_string(), dir: dir.to_path_buf() });
                b.trial();
            } else {
                b.set_stable(Ref { version: version.to_string(), dir: self.dir(plugin, version) });
            }
        }
        self.prune(plugin, Some(b));
        true
    }

    /// `gateway install` put build `version` of `plugin` live at `dir`.
    pub fn install(&self, plugin: &str, version: &str, dir: &Path) -> std::io::Result<()> {
        let mut all = self.lock();
        self.snapshot(plugin, version, dir, None)?;
        self.arrive(&mut all, plugin, version, dir);
        self.save(&all);
        Ok(())
    }

    /// Put back `plugin`'s builds as `was` holds them, None for no builds.
    pub fn restore(&self, plugin: &str, was: Option<PluginBuilds>) {
        let mut all = self.lock();
        self.prune(plugin, was.as_ref());
        match was {
            Some(b) => all.insert(plugin.to_string(), b),
            None => all.remove(plugin),
        };
        self.save(&all);
    }

    /// Whether the core binary at `bin` is the one `pin` names.
    fn bin_matches(&self, plugin: &str, version: &str, bin: &Path, pin: &Path) -> bool {
        let Ok(mtime) = std::fs::metadata(bin).and_then(|m| m.modified()) else { return false };
        let seen = (version.to_string(), mtime);
        let mut unmatched = self.unmatched.lock().unwrap_or_else(|p| p.into_inner());
        if unmatched.get(plugin) == Some(&seen) {
            return false;
        }
        let matches = std::fs::read(bin).ok().map(|b| awm_trust::mesh::sha256_hex(&b)) == pin_field(pin, "sha256");
        if !matches {
            unmatched.insert(plugin.to_string(), seen);
        }
        matches
    }

    /// Count an answer to `function` from `build`. True when the experimental build has earned
    /// promotion.
    pub fn answered(&self, plugin: &str, function: &str, build: Build) -> bool {
        let mut all = self.lock();
        let Some(b) = all.get_mut(plugin) else { return false };
        match build {
            Build::Stable if b.answered.insert(function.to_string()) => {}
            // A held or pending build counts nothing more, so builds.json changes only with a count.
            Build::Experimental if b.experimental.is_some() && b.ok && !b.pending => *b.uses.entry(function.to_string()).or_default() += 1,
            _ => return false,
        }
        let due = b.due();
        self.save(&all);
        due
    }

    /// A call to `build` failed in transport, or it exited: an experimental build is held.
    pub fn failed(&self, plugin: &str, build: Build) {
        let mut all = self.lock();
        let Some(b) = all.get_mut(plugin).filter(|b| build == Build::Experimental && b.experimental.is_some() && b.ok) else { return };
        b.ok = false;
        tracing::warn!("{plugin}: the experimental build failed; its promotion is held");
        self.save(&all);
    }

    /// The experimental build becomes the stable one, from its snapshot. True when it did.
    pub fn promote(&self, plugin: &str) -> std::io::Result<bool> {
        let mut all = self.lock();
        let Some(b) = all.get_mut(plugin) else { return Ok(false) };
        let promoted = self.promote_in(plugin, b)?;
        if promoted {
            self.save(&all);
        }
        Ok(promoted)
    }

    fn promote_in(&self, plugin: &str, b: &mut PluginBuilds) -> std::io::Result<bool> {
        let Some(next) = b.experimental.clone() else { return Ok(false) };
        let dir = self.dir(plugin, &next.version);
        if !dir.is_dir() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} has no snapshot", dir.display())));
        }
        b.set_stable(Ref { version: next.version, dir });
        self.prune(plugin, Some(b));
        Ok(true)
    }

    /// Hold `plugin`'s earned promotion until its next release, restart or `gateway swap`.
    pub fn hold_pending(&self, plugin: &str) {
        let mut all = self.lock();
        if let Some(b) = all.get_mut(plugin).filter(|b| !b.pending) {
            b.pending = true;
            self.save(&all);
        }
    }

    /// Land the held promotions of `plugins`, or of every plugin with None.
    pub fn apply_pending(&self, plugins: Option<&[String]>) {
        let held: Vec<String> = self.lock().iter().filter(|(n, b)| b.pending && plugins.is_none_or(|ps| ps.contains(n))).map(|(n, _)| n.clone()).collect();
        for plugin in held {
            match self.promote(&plugin) {
                Ok(_) => tracing::info!("{plugin}: the held promotion landed; the experimental build is now stable"),
                Err(e) => tracing::error!("{plugin}: the held promotion failed: {e}"),
            }
        }
    }

    /// `gateway swap`: `version` is the stable build. The experimental version promotes it now.
    /// The stable version starts the trial again, which lifts a hold.
    pub fn swap(&self, plugin: &str, version: &str) -> Result<(), String> {
        {
            let mut all = self.lock();
            let b = all.get_mut(plugin).filter(|b| b.experimental.is_some()).ok_or_else(|| format!("{plugin} has no second build"))?;
            if b.stable.version == version {
                b.trial();
                self.save(&all);
                return Ok(());
            }
            if !b.keeps(version) {
                return Err(format!("no kept version {version:?} of {plugin}"));
            }
        }
        self.promote(plugin).map(drop).map_err(|e| e.to_string())
    }

    /// `gateway stable`: the stable build answers every caller of an exclusive plugin, and
    /// promotion is held.
    pub fn pin_stable(&self, plugin: &str) -> Result<(), String> {
        let mut all = self.lock();
        let b = all.get_mut(plugin).filter(|b| b.experimental.is_some()).ok_or_else(|| format!("{plugin} has no second build"))?;
        b.active = Build::Stable;
        (b.ok, b.pending) = (false, false);
        self.save(&all);
        Ok(())
    }

    /// Track each core build: a pinned one by its pin, snapshot with its binary from
    /// `<AWM_DIR>/bin`, and an unpinned Python one by its folder's git tree. Then give each plugin
    /// on trial its second build: a stable spec per service, run from the stable snapshot. An
    /// exclusive plugin runs only its active build.
    pub fn add_twins(&self, load: &mut LoadResult, pins: &Path) {
        let mut all = self.lock();
        let mut changed = false;
        for p in load.plugins.iter().filter(|p| p.core) {
            let pin = pins.join(format!("{}.pin", p.name));
            let (version, bin) = match pin_field(&pin, "version") {
                Some(version) => (version, Some(self.state.join("bin").join(&p.name))),
                // A Rust plugin's binary is outside its folder, so only a pin can keep it.
                None if p.dir.join("Cargo.toml").exists() => continue,
                None => match clean_tree(&p.dir) {
                    Some(tree) => (tree, None),
                    None => continue,
                },
            };
            let kept = bin.as_ref().is_none_or(|bin| self.bin_matches(&p.name, &version, bin, &pin));
            if !self.dir(&p.name, &version).is_dir() && kept {
                if let Err(e) = self.snapshot(&p.name, &version, &p.dir, bin.as_deref()) {
                    tracing::warn!("{}: no snapshot of build {version}: {e}", p.name);
                }
            }
            changed |= self.arrive(&mut all, &p.name, &version, &p.dir);
        }
        if changed {
            self.save(&all);
        }
        for p in &mut load.plugins {
            let Some(b) = all.get(&p.name).filter(|b| b.experimental.is_some() && b.stable.dir.is_dir()) else { continue };
            let Some(kept) = manifest_of(&b.stable.dir) else { continue };
            // A twin serves only what the kept build declared: a service it lacks has none, and
            // a tool it lacks stays off its spec, so the catalogue lists no stable build for it.
            let stable = |s: &crate::loader::ServiceSpec| {
                kept.service.iter().any(|k| k.name == s.name).then(|| {
                    let mut twin = s.clone();
                    twin.build = Build::Stable;
                    twin.cwd = b.stable.dir.join(s.cwd.strip_prefix(&s.plugin_dir).unwrap_or(Path::new("")));
                    twin.plugin_dir = b.stable.dir.clone();
                    twin.tools.retain(|t| kept.tool.iter().any(|k| &k.name == t));
                    twin
                })
            };
            if p.exclusive {
                if b.active == Build::Stable {
                    p.services = p.services.iter().filter_map(stable).collect();
                } else {
                    p.services.iter_mut().for_each(|s| s.build = Build::Experimental);
                }
                continue;
            }
            let twins: Vec<_> = p.services.iter().filter_map(stable).collect();
            p.services.iter_mut().for_each(|s| s.build = Build::Experimental);
            p.services.extend(twins);
        }
    }
}

/// The folder a service's `$AWM_BIN_DIR` names: its core snapshot's own binary, else `<AWM_DIR>/bin`.
pub fn bin_dir(state: &Path, plugin_dir: &Path) -> PathBuf {
    Some(plugin_dir.join(BIN)).filter(|d| d.is_dir()).unwrap_or_else(|| state.join("bin"))
}

/// The git tree of `dir` at HEAD, when no tracked file in it has changed since.
fn clean_tree(dir: &Path) -> Option<String> {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let tree = git(&["rev-parse", "HEAD:./"])?;
    git(&["status", "--porcelain", "--untracked-files=no", "--", "."])?.is_empty().then_some(tree)
}

/// A plugin folder's manifest.
fn manifest_of(dir: &Path) -> Option<awm_proto::manifest::Manifest> {
    awm_proto::manifest::Manifest::parse(&std::fs::read_to_string(dir.join(awm_proto::MANIFEST_FILE)).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(dir: &Path, tool: &str, run: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(awm_proto::MANIFEST_FILE), format!("[plugin]\nname = \"p\"\n[[service]]\nname = \"p\"\n[[tool]]\nname = \"{tool}\"\nverbs = [\"get\"]\n")).unwrap();
        std::fs::write(dir.join("run.sh"), run).unwrap();
    }

    fn versions(builds: &Builds) -> (String, Option<String>) {
        let b = builds.get("p").unwrap();
        (b.stable.version, b.experimental.map(|e| e.version))
    }

    #[test]
    fn an_install_runs_beside_the_kept_build_and_earns_promotion() {
        let t = tempfile::tempdir().unwrap();
        let live = t.path().join("installed/p");
        let builds = Builds::open(t.path());
        folder(&live, "p", "old\n");
        builds.install("p", "v1", &live).unwrap();
        assert_eq!(versions(&builds), ("v1".into(), None), "a first install, as over a pre-mesh folder, keeps nothing");
        folder(&live, "p", "new\n");
        builds.install("p", "v2", &live).unwrap();
        let b = builds.get("p").unwrap();
        assert_eq!(std::fs::read_to_string(b.stable.dir.join("run.sh")).unwrap(), "old\n");
        assert_eq!(versions(&builds), ("v1".into(), Some("v2".into())));

        assert!(!builds.answered("p", "rare", Build::Stable));
        for _ in 0..PROMOTE_AFTER {
            assert!(!builds.answered("p", "common", Build::Experimental), "the stable build answered `rare`, not yet covered");
        }
        assert!(builds.answered("p", "rare", Build::Experimental));
        assert!(builds.promote("p").unwrap());
        assert!(!builds.promote("p").unwrap(), "nothing left to promote, so nothing reloads");
        assert_eq!(versions(&Builds::open(t.path())), ("v2".into(), None), "promotion persists");
        assert!(!t.path().join("builds/p/v1").exists(), "the superseded snapshot is pruned");
        assert!(!builds.answered("p", "common", Build::Experimental), "a plugin off trial counts nothing");

        folder(&live, "p-renamed", "renamed\n");
        builds.install("p", "v3", &live).unwrap();
        assert_eq!(versions(&builds), ("v2".into(), Some("v3".into())), "a build that serves other tools keeps the previous one as stable");
    }

    #[test]
    fn a_transport_failure_or_gateway_stable_holds_promotion_and_swap_lifts_it() {
        let t = tempfile::tempdir().unwrap();
        let live = t.path().join("p");
        let builds = Builds::open(t.path());
        folder(&live, "p", "1\n");
        builds.install("p", "v1", &live).unwrap();
        folder(&live, "p", "2\n");
        builds.install("p", "v2", &live).unwrap();
        builds.failed("p", Build::Stable);
        builds.failed("p", Build::Experimental);
        let held = std::fs::read_to_string(t.path().join("builds.json")).unwrap();
        assert!((0..PROMOTE_AFTER + 5).all(|_| !builds.answered("p", "v", Build::Experimental)));
        assert_eq!(std::fs::read_to_string(t.path().join("builds.json")).unwrap(), held, "a held build's answers write nothing");
        builds.swap("p", "v1").unwrap();
        assert!((0..PROMOTE_AFTER).any(|_| builds.answered("p", "v", Build::Experimental)), "swap to the stable version starts the trial again");
        builds.pin_stable("p").unwrap();
        assert!(!builds.answered("p", "v", Build::Experimental));
        assert!(builds.swap("p", "v9").is_err());
        builds.swap("p", "v2").unwrap();
        assert_eq!(versions(&builds), ("v2".into(), None), "swap to the experimental version promotes it");
    }

    #[test]
    fn a_held_exclusive_promotion_lands_only_at_a_release_or_restart() {
        let t = tempfile::tempdir().unwrap();
        let live = t.path().join("p");
        let builds = Builds::open(t.path());
        for (v, run) in [("v1", "1\n"), ("v2", "2\n")] {
            folder(&live, "p", run);
            builds.install("p", v, &live).unwrap();
        }
        builds.hold_pending("p");
        assert!(Builds::open(t.path()).get("p").unwrap().pending, "the hold persists across a gateway restart");
        assert!(!builds.answered("p", "v", Build::Experimental), "a pending build counts nothing more");
        builds.apply_pending(Some(&["other".to_string()]));
        assert_eq!(versions(&builds), ("v1".into(), Some("v2".into())), "a restart of another plugin leaves it");
        builds.apply_pending(Some(&["p".to_string()]));
        assert_eq!(versions(&builds), ("v2".into(), None), "its own restart lands it");

        folder(&live, "p", "3\n");
        builds.install("p", "v3", &live).unwrap();
        builds.hold_pending("p");
        folder(&live, "p", "4\n");
        builds.install("p", "v4", &live).unwrap();
        assert_eq!(versions(&builds), ("v3".into(), Some("v4".into())), "a release lands it before its own build arrives");
        assert!(!builds.get("p").unwrap().pending);
    }
}
