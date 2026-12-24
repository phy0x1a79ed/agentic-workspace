//! Where a provider's jobs run. The provider turns every compute step into a shell script; a
//! backend writes it to the work dir as `run.sh` and runs it. `Local` runs them detached on this
//! host; the Slurm backend runs them as job-array tasks on a cluster.

use async_trait::async_trait;
use outsource_proto::{PromiseId, Resources, RunStats};
use serde_json::Value;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct JobSpec {
    pub promise: PromiseId,
    /// Gets `run.sh`. The script writes its outputs here. The backend writes `exit` here when the
    /// script ends, as `End::parse` reads it, so a restarted provider can recover the result.
    pub workdir: PathBuf,
    /// The content of `run.sh`.
    pub script: String,
    /// What was granted: `cpus` is exact.
    pub res: Resources,
    /// The command that runs `run.sh` in the work dir, the provider's `wrap` filled in.
    pub cmd: String,
    /// Expected seconds of the run on this backend.
    pub runtime_s: f64,
}

/// How a job ended: its exit code, -1 when it left none, and why the scheduler ended it, if it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub code: i32,
    pub reason: Option<String>,
}

impl End {
    /// What an `exit` file says: the code, then the reason after a space when there is one.
    pub fn parse(text: &str) -> Option<End> {
        let text = text.trim();
        let (code, reason) = text.split_once(' ').map_or((text, None), |(c, r)| (c, Some(r.to_string())));
        Some(End { code: code.parse().ok()?, reason })
    }
}

/// A job that ended. Each backend sends these on the channel it was built with, once per
/// launched job.
pub type Done = (PromiseId, End);
pub type DoneTx = mpsc::UnboundedSender<Done>;

/// The command that runs a job's `run.sh` when the provider has no `wrap`.
pub const RUN_SH: &str = "sh ./run.sh";

/// The shell line a backend runs for a job in its work dir: `cmd` into `log`, then its exit code
/// into `exit`, written atomically. Where GNU `time` exists it leaves `stats`
/// (`maxrss_kb user_s sys_s wall_s`) beside `exit`; elsewhere the job runs unmeasured. `note` is
/// shell text expanded after the code on the same line, for a reason.
pub fn run_line(cmd: &str, note: &str) -> String {
    format!("{{ if [ -x /usr/bin/time ]; then /usr/bin/time -f '%M %U %S %e' -o stats {cmd}; else {cmd}; fi; }} >log 2>&1; echo \"$?{note}\" > exit.tmp && mv exit.tmp exit")
}

/// `template` with each `{name}` replaced by its value in `vars`; a name with no value is an error.
pub fn fill(template: &str, vars: &std::collections::BTreeMap<String, String>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        let j = rest[i..].find('}').ok_or_else(|| format!("{template:?}: unclosed {{"))? + i;
        let name = &rest[i + 1..j];
        out += &rest[..i];
        out += vars.get(name).ok_or_else(|| format!("{template:?}: nothing fills {{{name}}}"))?;
        rest = &rest[j + 1..];
    }
    Ok(out + rest)
}

/// The values a template may name: every consumable the job was granted, by name.
pub fn template_vars(res: &Resources) -> std::collections::BTreeMap<String, String> {
    res.asked().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The run stats in the text of a `stats` file; `None` when it holds no figures.
pub fn parse_stats(text: &str) -> Option<RunStats> {
    let f: Vec<&str> = text.lines().last()?.split_whitespace().collect();
    let [rss, user, sys, wall] = f[..] else { return None };
    Some(RunStats {
        max_rss_kb: rss.parse().ok(),
        cpu_s: user.parse::<f64>().ok().zip(sys.parse::<f64>().ok()).map(|(u, s)| u + s),
        wall_s: wall.parse().ok(),
        ..Default::default()
    })
}

/// Writes `value` as JSON through a temp file and a rename, so a crash never leaves half a file.
pub fn write_json(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(value)?)?;
    std::fs::rename(tmp, path)
}

#[async_trait]
pub trait Backend: Send + Sync {
    /// Seconds until a job with these resources could start: queue wait plus any batching wait.
    async fn start_eta(&self, res: &Resources) -> f64;
    /// Share of the allocated cores this job would use; 1 unless the backend rounds up.
    fn utilization(&self, _res: &Resources) -> f64 {
        1.0
    }
    /// Whether jobs share this host's cores, so the provider grants from what its running jobs
    /// leave free. A cluster backend schedules each job onto its own allocation.
    fn pooled(&self) -> bool {
        true
    }
    /// The load of the cluster account the jobs run on, as `Provider::summary` shows it: what was last
    /// read, never a wait. `None` for a host, whose load its own machine shows.
    fn load(&self) -> Option<Value> {
        None
    }
    /// Hands the job over. Returns at once; completion arrives as a `Done`.
    async fn launch(&self, job: JobSpec) -> anyhow::Result<()>;
    /// Sign of life for a running job, from what the backend already knows (process alive,
    /// cached Slurm state). Never a trigger.
    async fn life(&self, promise: &str) -> Value;
    /// Stops the job. No `Done` follows.
    async fn kill(&self, promise: &str);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_text_parses_to_run_stats_and_absence_is_none() {
        assert_eq!(parse_stats(""), None);
        // GNU time puts a note on a failing command before the figures.
        assert_eq!(
            parse_stats("Command exited with non-zero status 1\n2048 1.25 0.25 3.5\n"),
            Some(RunStats { max_rss_kb: Some(2048), cpu_s: Some(1.5), wall_s: Some(3.5), ..Default::default() })
        );
        assert_eq!(parse_stats("garbage"), None);
    }

    #[test]
    fn templates_fill_every_name_or_refuse() {
        let vars = [("cmd".to_string(), "sh ./run.sh".to_string()), ("gpu".to_string(), "1".to_string())].into();
        assert_eq!(fill("~/gpu.sh --gres=gpu:{gpu} {cmd}", &vars).unwrap(), "~/gpu.sh --gres=gpu:1 sh ./run.sh");
        assert!(fill("--mem={mem_mb}M", &vars).unwrap_err().contains("{mem_mb}"));
        assert!(fill("{cmd", &vars).is_err());
    }
}
