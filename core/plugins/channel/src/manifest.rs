//! The relay tool's verbs. The channel tool's come from its kinds (`frame.rs`).

pub struct VerbSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub params: &'static str,
    pub timeout_s: Option<u64>,
    pub hidden: bool,
}

pub const RELAY_DESCRIPTION: &str = r#"The host half of the channel rooms and the issuer of every machine slot, on the public host. Member nodes' `channel` plugins call it through this host's door; sessions use `channel`."#;

pub const RELAY_VERBS: &[VerbSpec] = &[
    VerbSpec { name: "open", description: r#"Open a room at the tether relay with the member as its first member."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}, {"name": "persistent", "type": "boolean"}]"#, timeout_s: Some(60), hidden: true },
    VerbSpec { name: "join", description: r#"Add the member to an open plain room."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}, {"name": "name", "type": "string", "required": true, "description": "The room."}]"#, timeout_s: None, hidden: true },
    VerbSpec { name: "write", description: r#"Send one message into a room the member is in."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}, {"name": "name", "type": "string", "required": true, "description": "The room."}, {"name": "message", "type": "object", "required": true}]"#, timeout_s: Some(60), hidden: true },
    VerbSpec { name: "close", description: r#"The member leaves the room; the last to leave ends it."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}, {"name": "name", "type": "string", "required": true, "description": "The room."}]"#, timeout_s: None, hidden: true },
    VerbSpec { name: "status", description: r#"The rooms the member is or was in."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}]"#, timeout_s: None, hidden: true },
    VerbSpec { name: "feed", description: r#"What waits for the calling node's members, after their cursors. Renews the leases of the sessions in `live`."#, params: r#"[{"name": "live", "type": "array"}, {"name": "acks", "type": "array"}, {"name": "wait", "type": "number"}]"#, timeout_s: Some(90), hidden: true },
    VerbSpec { name: "issue", description: r#"A machine-channel slot for the calling node's operator daemon: `{slot, token, expires_in}`. With `slot`, `token` and `owner`, put that held slot back on a relay that restarted: `{restored: true}` or `{refused: taken|ended}`."#, params: r#"[{"name": "slot", "type": "string"}, {"name": "token", "type": "string"}, {"name": "owner", "type": "string"}]"#, timeout_s: Some(60), hidden: true },
    VerbSpec { name: "history", description: r#"The room's numbered messages after `after`, with each gap in their numbers."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}, {"name": "name", "type": "string", "required": true, "description": "The room."}, {"name": "after", "type": "number"}, {"name": "limit", "type": "number"}]"#, timeout_s: None, hidden: true },
    VerbSpec { name: "clear", description: r#"Empty the room's history, files and numbering on the same link."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}, {"name": "name", "type": "string", "required": true, "description": "The room."}]"#, timeout_s: Some(60), hidden: true },
    VerbSpec { name: "take_back", description: r#"Take back message `seq`, which one of our members sent."#, params: r#"[{"name": "member", "type": "object", "required": true, "description": "The session this call acts for: `session` (its R9 id), `name` and `level`."}, {"name": "name", "type": "string", "required": true, "description": "The room."}, {"name": "seq", "type": "number", "required": true}]"#, timeout_s: Some(60), hidden: true },
    VerbSpec { name: "tether", description: r#"This host's tether relay: its release and child."#, params: r#"[]"#, timeout_s: None, hidden: true },
];
