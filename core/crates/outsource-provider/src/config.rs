//! Provider settings: identity, capacity, routes to other providers and pricing defaults.

use crate::host::Host;
use outsource_proto::{Ingress, PropSet, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub id: ProviderId,
    /// Holds `state.json`, always on this host. Empty means `~/.outsource/<id>`.
    pub state_dir: PathBuf,
    /// ssh destination that holds the work dirs and instances; every file operation and placement
    /// runs there. Empty means this host.
    pub ssh: Option<String>,
    /// Where work dirs go, on the `ssh` host; held materials and pulled environments go beside it.
    /// Empty means `<state_dir>/work`.
    pub work_dir: PathBuf,
    /// Registered properties; an offer's place type must be a subset of them.
    pub props: PropSet,
    pub versions: [u32; 2],
    /// Concurrent jobs a backend that does not share this host's cores (Slurm) prices its queue against.
    pub slots: u32,
    /// The most cpus and memory one job may ask for; a bigger offer is declined. Absent means this
    /// host's, or no limit when `ssh` names another host.
    pub cpus: Option<u32>,
    pub mem_mb: Option<u64>,
    /// How many of each consumable one job may have here, e.g. `gpu = 1`, over `cpus` and
    /// `mem_mb`; an offer that asks for one this provider does not list is declined.
    pub consumables: BTreeMap<String, u64>,
    /// The lowest offer clearance this provider takes (levels in the offer verb's schema).
    pub clearance: u32,
    /// Whether a job here reaches the internet. Absent means yes on this host, no over `ssh`.
    pub internet: Option<bool>,
    pub placement_only: bool,
    /// Whether a job runs as a user who cannot read this host's files, so its inputs are copied
    /// into its work dir instead of linked (`capped-space/setup.sh`).
    pub isolated: bool,
    /// Provider id to `[user@]host` for rsync over ssh. Empty or `local` means the same filesystem.
    pub routes: BTreeMap<ProviderId, String>,
    /// Bytes per second over a non-local route, for pricing moves. Benchmarked once at setup.
    pub bandwidth: f64,
    /// Fixed seconds per non-local transfer.
    pub route_overhead_s: f64,
    /// Shell lines every job runs first: module loads, a conda env, apptainer set-up.
    pub prelude: Vec<String>,
    /// The command a job that counts a resource runs as, by the resource's name, with `{cmd}` the
    /// job itself, e.g. `gpu = "~/gen3d/gpu.sh {cmd}"`. Every job counts `cpus`. Any resource the
    /// offer counts fills `{<name>}`, and `{cpus}` the cores granted.
    pub wrap: BTreeMap<String, String>,
    /// Used instead of searching PATH and `~/.cargo/bin`; a missing file means no cargo.
    pub cargo: Option<PathBuf>,
    /// Used instead of searching PATH; a missing file means no apptainer, so env jobs are declined.
    pub apptainer: Option<PathBuf>,
    /// `APPTAINER_TMPDIR` for image pulls, on the `ssh` host. Absent means beside the images. Name a
    /// local disk where the shared one corrupts pulls: on sockeye's Lustre, a pull whose temp and
    /// cache both sit there writes a truncated image.
    pub apptainer_tmp: Option<PathBuf>,
    /// Options added to `apptainer exec` for a job that counts a consumable, by name, e.g. `gpu = "--nv"`.
    pub apptainer_flags: BTreeMap<String, String>,
    /// Seconds a bid adds for pulling an environment that is not cached.
    pub env_pull_secs: f64,
    /// Set by the process that fronts this cluster over `ssh`, never read from the file.
    #[serde(skip)]
    pub ingress: Option<Ingress>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        ProviderConfig {
            id: String::new(),
            state_dir: PathBuf::new(),
            ssh: None,
            work_dir: PathBuf::new(),
            props: PropSet::new(),
            versions: [outsource_proto::SUPPORTED[0], outsource_proto::SUPPORTED[1]],
            slots: 4,
            cpus: None,
            mem_mb: None,
            consumables: BTreeMap::new(),
            clearance: 0,
            internet: None,
            placement_only: false,
            isolated: false,
            routes: BTreeMap::new(),
            bandwidth: 100e6,
            route_overhead_s: 1.0,
            prelude: Vec::new(),
            wrap: BTreeMap::new(),
            cargo: None,
            apptainer: None,
            apptainer_tmp: None,
            apptainer_flags: BTreeMap::new(),
            env_pull_secs: 120.0,
            ingress: None,
        }
    }
}

impl ProviderConfig {
    pub fn new(id: &str) -> Self {
        ProviderConfig { id: id.into(), ..Default::default() }
    }

    pub fn resolved_state_dir(&self) -> PathBuf {
        if !self.state_dir.as_os_str().is_empty() {
            return self.state_dir.clone();
        }
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".outsource").join(&self.id)
    }

    pub fn host(&self) -> Host {
        Host::new(self.ssh.clone())
    }
}
