//! Stable and experimental builds of an installed plugin (mesh-wire § Builds).
//!
//! The loaded folder under `installed/` is the newest build. An update keeps the build it
//! replaced as a snapshot under `<AWM_DIR>/builds/<plugin>/<version>/`, which runs beside it
//! as the stable build until the new one earns promotion. `version` is the folder's stamp.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use awm_proto::mesh::{read_json, write_json, Build, Paths};
use serde::{Deserialize, Serialize};

use crate::loader::LoadResult;

/// Successful experimental calls that earn promotion.
pub const PROMOTE_AFTER: u32 = 20;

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
    /// Successful experimental calls, by verb.
    pub uses: BTreeMap<String, u32>,
    /// The verbs the stable build answered while the experimental one was on trial.
    pub answered: BTreeSet<String>,
    /// False holds promotion: the cutover sets it until its live checks pass.
    pub ok: bool,
    /// The one build an exclusive plugin runs.
    pub active: Build,
}

impl Default for PluginBuilds {
    fn default() -> Self {
        Self { stable: Ref::default(), experimental: None, uses: BTreeMap::new(), answered: BTreeSet::new(), ok: true, active: Build::Experimental }
    }
}

impl PluginBuilds {
    /// Make `stable` the stable build and start the trial count again.
    fn set_stable(&mut self, stable: Ref) {
        self.stable = stable;
        self.uses.clear();
        self.answered.clear();
    }

    fn due(&self) -> bool {
        self.experimental.is_some()
            && self.ok
            && self.uses.values().sum::<u32>() >= PROMOTE_AFTER
            && self.answered.iter().all(|v| self.uses.contains_key(v))
    }
}

pub struct Builds {
    path: PathBuf,
    snapshots: PathBuf,
    all: Mutex<BTreeMap<String, PluginBuilds>>,
}

impl Builds {
    pub fn open(state: &Path) -> Self {
        let path = Paths::new(state).builds();
        let all = read_json(&path);
        Self { path, snapshots: state.join("builds"), all: Mutex::new(all) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, PluginBuilds>> {
        self.all.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The kept copy of `from` as `version`: copied once, then reused.
    fn snapshot(&self, plugin: &str, version: &str, from: &Path) -> std::io::Result<Ref> {
        let dir = self.snapshots.join(plugin).join(version);
        if !dir.exists() {
            crate::install::copy_tree(from, &dir)?;
        }
        Ok(Ref { version: version.to_string(), dir })
    }

    fn save(&self, all: &BTreeMap<String, PluginBuilds>) {
        if let Err(e) = write_json(&self.path, all) {
            tracing::error!("{}: {e}", self.path.display());
        }
    }

    pub fn get(&self, plugin: &str) -> Option<PluginBuilds> {
        self.lock().get(plugin).cloned()
    }

    /// Before `next` replaces `live`, keep `live` as the stable build. A build already on trial
    /// keeps the stable build it had, unless `next` serves other tools than it.
    pub fn keep_stable(&self, plugin: &str, live: &Path, version: &str, next: &Path) -> std::io::Result<()> {
        let mut all = self.lock();
        let entry = all.entry(plugin.to_string()).or_default();
        let stable = if entry.experimental.is_none() || tools_of(&entry.stable.dir) != tools_of(next) {
            self.snapshot(plugin, version, live)?
        } else {
            entry.stable.clone()
        };
        entry.set_stable(stable);
        entry.active = Build::Experimental;
        self.save(&all);
        Ok(())
    }

    /// The new build is in place: it is the experimental one.
    pub fn set_experimental(&self, plugin: &str, version: &str, dir: &Path) {
        let mut all = self.lock();
        let Some(entry) = all.get_mut(plugin) else { return };
        entry.experimental = (entry.stable.version != version).then(|| Ref { version: version.to_string(), dir: dir.to_path_buf() });
        self.save(&all);
    }

    pub fn forget(&self, plugin: &str) {
        let mut all = self.lock();
        if all.remove(plugin).is_some() {
            self.save(&all);
        }
        let _ = std::fs::remove_dir_all(self.snapshots.join(plugin));
    }

    /// Count an answer from `build`. True when the experimental build has earned promotion.
    pub fn answered(&self, plugin: &str, verb: &str, build: Build) -> bool {
        let mut all = self.lock();
        let Some(entry) = all.get_mut(plugin).filter(|e| e.experimental.is_some()) else { return false };
        match build {
            Build::Experimental => *entry.uses.entry(verb.to_string()).or_default() += 1,
            Build::Stable => {
                if !entry.answered.insert(verb.to_string()) {
                    return false;
                }
            }
        }
        let due = entry.due();
        self.save(&all);
        due
    }

    /// The experimental build becomes stable. Its stable snapshot is the live folder's copy.
    pub fn promote(&self, plugin: &str) -> std::io::Result<()> {
        let mut all = self.lock();
        let Some(entry) = all.get_mut(plugin) else { return Ok(()) };
        let Some(next) = entry.experimental.take() else { return Ok(()) };
        entry.set_stable(self.snapshot(plugin, &next.version, &next.dir)?);
        entry.active = Build::Stable;
        self.save(&all);
        Ok(())
    }

    /// `gateway swap`: make a kept `version` the stable build. The live folder stays the
    /// experimental one when it differs.
    pub fn swap(&self, plugin: &str, version: &str, live: &Path, live_version: &str) -> Result<(), String> {
        if !self.snapshots.join(plugin).join(version).is_dir() && version != live_version {
            return Err(format!("no kept version {version:?} of {plugin}"));
        }
        let mut all = self.lock();
        let entry = all.entry(plugin.to_string()).or_default();
        entry.set_stable(self.snapshot(plugin, version, live).map_err(|e| e.to_string())?);
        entry.experimental = (version != live_version).then(|| Ref { version: live_version.to_string(), dir: live.to_path_buf() });
        self.save(&all);
        Ok(())
    }

    /// `gateway stable`: an exclusive plugin runs its stable build for every caller.
    pub fn pin_stable(&self, plugin: &str) -> Result<(), String> {
        let mut all = self.lock();
        let entry = all.get_mut(plugin).filter(|e| e.experimental.is_some()).ok_or_else(|| format!("{plugin} has no second build"))?;
        entry.active = Build::Stable;
        self.save(&all);
        Ok(())
    }

    /// Give each plugin on trial its second build: a stable spec per service, run from the kept
    /// snapshot. An exclusive plugin runs only its active build.
    pub fn add_twins(&self, load: &mut LoadResult) {
        let all = self.lock();
        for p in &mut load.plugins {
            let Some(b) = all.get(&p.name).filter(|b| b.experimental.is_some() && b.stable.dir.is_dir()) else { continue };
            // Both builds must serve the same tools: a rename replaces the plugin outright.
            if tools_of(&b.stable.dir) != Some(p.tools.iter().map(|t| t.name.clone()).collect()) {
                tracing::warn!("{}: the kept stable build serves other tools; running the new build alone", p.name);
                continue;
            }
            let stable = |s: &crate::loader::ServiceSpec| {
                let mut twin = s.clone();
                twin.build = Build::Stable;
                twin.cwd = b.stable.dir.join(s.cwd.strip_prefix(&s.plugin_dir).unwrap_or(Path::new("")));
                twin.plugin_dir = b.stable.dir.clone();
                twin
            };
            if p.exclusive {
                if b.active == Build::Stable {
                    p.services = p.services.iter().map(stable).collect();
                } else {
                    p.services.iter_mut().for_each(|s| s.build = Build::Experimental);
                }
                continue;
            }
            let twins: Vec<_> = p.services.iter().map(stable).collect();
            p.services.iter_mut().for_each(|s| s.build = Build::Experimental);
            p.services.extend(twins);
        }
    }
}

/// The tools a plugin folder's manifest declares.
fn tools_of(dir: &Path) -> Option<BTreeSet<String>> {
    let text = std::fs::read_to_string(dir.join(awm_proto::MANIFEST_FILE)).ok()?;
    let m = awm_proto::manifest::Manifest::parse(&text).ok()?;
    Some(m.tool.iter().map(|t| t.name.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_runs_beside_the_kept_build_and_earns_promotion() {
        let t = tempfile::tempdir().unwrap();
        let live = t.path().join("installed/p");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(live.join("run.sh"), "old\n").unwrap();
        let builds = Builds::open(t.path());
        builds.keep_stable("p", &live, "v1", &live).unwrap();
        std::fs::write(live.join("run.sh"), "new\n").unwrap();
        builds.set_experimental("p", "v2", &live);
        let b = builds.get("p").unwrap();
        assert_eq!(std::fs::read_to_string(b.stable.dir.join("run.sh")).unwrap(), "old\n");
        assert_eq!(b.experimental.unwrap().version, "v2");

        assert!(!builds.answered("p", "rare", Build::Stable));
        for _ in 0..PROMOTE_AFTER {
            assert!(!builds.answered("p", "common", Build::Experimental), "the stable build answered `rare`, not yet covered");
        }
        assert!(builds.answered("p", "rare", Build::Experimental));
        builds.promote("p").unwrap();
        let b = Builds::open(t.path()).get("p").unwrap();
        assert_eq!((b.stable.version.as_str(), b.experimental.is_none()), ("v2", true), "promotion persists");
        assert!(!builds.answered("p", "common", Build::Experimental), "a plugin off trial counts nothing");

        builds.swap("p", "v1", &live, "v2").unwrap();
        let b = builds.get("p").unwrap();
        assert_eq!((b.stable.version.as_str(), b.experimental.map(|e| e.version)), ("v1", Some("v2".into())));
        assert!(builds.swap("p", "v9", &live, "v2").is_err());
    }

    #[test]
    fn ok_false_holds_promotion() {
        let t = tempfile::tempdir().unwrap();
        let live = t.path().join("p");
        std::fs::create_dir_all(&live).unwrap();
        let builds = Builds::open(t.path());
        builds.keep_stable("p", &live, "v1", &live).unwrap();
        builds.set_experimental("p", "v2", &live);
        builds.lock().get_mut("p").unwrap().ok = false;
        assert!((0..PROMOTE_AFTER + 5).all(|_| !builds.answered("p", "v", Build::Experimental)));
    }
}
