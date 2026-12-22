//! The gateway's own two tools, which every MCP session lists, and the verbs of `tools` that
//! change a session's list. The gateway serves them and the MCP proxy acts on them.

/// The node's tool: status, services, plugins, install, machines.
pub const GATEWAY: &str = "gateway";
/// The session's tool list: describe, load, unload.
pub const TOOLS: &str = "tools";
pub const LOAD: &str = "load";
pub const UNLOAD: &str = "unload";
/// The header that names the session a request comes from, by its harness process's pid.
pub const SESSION_PID_HEADER: &str = "X-Awm-Session-Pid";
/// The header that carries a session's key. A harness that runs many sessions in one process
/// gives each its own key, because its pid names all of them.
pub const SESSION_KEY_HEADER: &str = "X-Awm-Session-Key";
/// Where a session's tools find its key.
pub const SESSION_KEY_ENV: &str = "AWM_SESSION_KEY";
/// The `_meta` entry that carries the key of one MCP call, from a harness whose sessions share
/// one MCP process. It wins over [`SESSION_KEY_ENV`].
pub const SESSION_KEY_META: &str = "awm/sessionKey";

/// This process's session key, from [`SESSION_KEY_ENV`].
pub fn session_key() -> Option<String> {
    std::env::var(SESSION_KEY_ENV).ok().filter(|k| !k.is_empty())
}
