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
