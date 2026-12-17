//! Where loadout reads and writes. This is the one place that reads the environment.

use std::path::{Path, PathBuf};

use awm_plugin_sdk::Env;

#[derive(Debug, Clone)]
pub struct Paths {
    /// Claude's home: the source of the shared instructions and skills.
    pub claude: PathBuf,
    pub codex: PathBuf,
    /// The DeepSeek harness's `$DSH_HOME`.
    pub dsh: PathBuf,
    pub workspace: PathBuf,
    /// Sync state, previous copies and the sync log.
    pub state: PathBuf,
    /// The plugin's own folder: `harness/` and `corrections/` ship in it.
    pub plugin: PathBuf,
}

impl Paths {
    /// `LOADOUT_HOME` stands in for `$HOME`. `CODEX_HOME` and `DSH_HOME` move one harness.
    pub fn from_env(env: &Env) -> Self {
        let var = |n: &str| std::env::var_os(n).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty());
        let home = var("LOADOUT_HOME").or_else(|| var("HOME")).unwrap_or_else(|| PathBuf::from("/"));
        let workspace = awm_plugin_sdk::config::canonical_workspace();
        let plugin = env.plugin_dir.clone().filter(|p| p.join("harness").is_dir()).unwrap_or_else(|| workspace.join("core/plugins/loadout"));
        Self {
            claude: home.join(".claude"),
            codex: var("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            dsh: var("DSH_HOME").unwrap_or_else(|| env.awm_dir.join("services/dsh/home")),
            workspace,
            state: env.state_dir(),
            plugin,
        }
    }

    /// Everything under one root, for tests.
    #[cfg(test)]
    pub fn under(root: &Path) -> Self {
        Self {
            claude: root.join(".claude"),
            codex: root.join(".codex"),
            dsh: root.join("dsh-home"),
            workspace: root.join("workspace"),
            state: root.join("state"),
            plugin: root.join("plugin"),
        }
    }

    pub fn global_instructions(&self) -> PathBuf {
        self.claude.join("CLAUDE.md")
    }

    pub fn skills(&self) -> PathBuf {
        self.claude.join("skills")
    }

    /// The home of a harness by its platform code.
    pub fn harness_home(&self, harness: &str) -> Option<&Path> {
        match harness {
            "cc" => Some(&self.claude),
            "cx" => Some(&self.codex),
            "ds" => Some(&self.dsh),
            _ => None,
        }
    }

    /// The file a harness reads its rendered global instructions from.
    pub fn rendered(&self, harness: &str) -> Option<PathBuf> {
        match harness {
            "cx" => Some(self.codex.join("AGENTS.md")),
            "ds" => Some(self.dsh.join("global-instructions.md")),
            _ => None,
        }
    }

    /// The file that holds a harness's installed hooks.
    pub fn hooks(&self, harness: &str) -> Option<PathBuf> {
        match harness {
            "cc" => Some(self.claude.join("settings.json")),
            "cx" => Some(self.codex.join("hooks.json")),
            "ds" => Some(self.dsh.join("hooks.json")),
            _ => None,
        }
    }
}

#[cfg(test)]
pub fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
