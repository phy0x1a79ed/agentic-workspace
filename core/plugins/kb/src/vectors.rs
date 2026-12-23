//! `journal vectors`: one vector per session, for Houston, which places alike sessions side by side.

use std::collections::HashMap;
use std::sync::Arc;

use awm_kb_journals::{Journals, Who};
use awm_kb_transcripts::App;
use awm_plugin_sdk::ids::{Platform, SessionId};
use awm_plugin_sdk::{Call, Service, VerbError};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Map, Value};

/// How far into a transcript its first message is looked for.
const LINES: usize = 20;
/// How much of that message the model reads.
const HEAD: usize = 1500;

pub fn register(svc: Service, journals: Arc<Journals>, transcripts: Arc<App>) -> Service {
    let about = "The average vector of each session's journals, for a service that sorts sessions by likeness: {dim, vectors: {<id>: <base64 of little-endian f32>}}. \
A session with no journal is placed by the first message of its transcript, and is absent when the index holds none. For plugins, not agents.";
    let params = json!([{"name": "sessions", "type": "array", "required": true, "description": "Session ids."}]);
    svc.verb("journal", "vectors", about, params, move |call: Call| {
        let (journals, transcripts) = (journals.clone(), transcripts.clone());
        async move {
            if !allowed(&Who::from_call(&call)) {
                return Err(VerbError::new("PermissionError", "only a plugin on this node, or Houston, reads session vectors"));
            }
            let named: Vec<String> = call.req("sessions")?;
            let sessions: Vec<String> = named.iter().filter_map(|s| SessionId::checked(s)).collect();
            answer(&journals, &transcripts, &sessions, &call).await.map_err(|e| VerbError::new("RuntimeError", e.to_string()))
        }
    })
    .surfaces(["cli", "http"])
    .timeout(std::time::Duration::from_secs(60))
}

fn allowed(who: &Who) -> bool {
    who.plugin.is_some() && who.reads_history()
}

async fn answer(journals: &Journals, transcripts: &App, sessions: &[String], call: &Call) -> anyhow::Result<Value> {
    let sight = awm_sight::Sight::of(call);
    let mut vectors = journals.session_vectors(sessions, &sight).await?;
    if let Some(model) = journals.embedder() {
        let bare: Vec<&String> = sessions.iter().filter(|s| !vectors.contains_key(*s)).collect();
        let said: Vec<(&String, String)> = first_messages(transcripts, &bare, &sight).await.unwrap_or_else(|e| {
            tracing::info!("kb: no first messages from the transcripts: {e:#}");
            vec![]
        });
        let texts: Vec<&str> = said.iter().map(|(_, t)| t.as_str()).collect();
        let made = tokio::task::block_in_place(|| model.encode(&texts))?;
        vectors.extend(said.iter().map(|(s, _)| s.to_string()).zip(made));
    }
    let dim = vectors.values().next().map_or(0, Vec::len);
    let packed: Map<String, Value> = vectors.into_iter().map(|(s, v)| (s, json!(packed(&v)))).collect();
    Ok(json!({"dim": dim, "vectors": packed}))
}

fn packed(vector: &[f32]) -> String {
    STANDARD.encode(vector.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>())
}

/// The first message of each session whose transcript the caller may see. A line that opens with a
/// tag is the harness's own.
async fn first_messages<'a>(app: &App, sessions: &[&'a String], sight: &awm_sight::Sight) -> anyhow::Result<Vec<(&'a String, String)>> {
    let index = app.ix().map_err(|e| anyhow::anyhow!(e.message))?;
    if sessions.is_empty() {
        return Ok(vec![]);
    }
    let Some(shown) = index.narrow(None, sight).await? else { return Ok(vec![]) };
    let lines = |s: &str| (1..=LINES).map(|n| format!("{}:{n}", archived(s))).collect::<Vec<_>>();
    let texts: HashMap<String, String> = index.texts(&sessions.iter().flat_map(|s| lines(s)).collect::<Vec<_>>()).await?;
    let mut out = vec![];
    for s in sessions {
        let Some((line, text)) = lines(s).into_iter().find_map(|l| texts.get(&l).filter(|t| !t.trim_start().starts_with('<')).map(|t| (l, t))) else { continue };
        if index.index.document(&line, &shown).await?.is_some() {
            out.push((*s, text.chars().take(HEAD).collect()));
        }
    }
    Ok(out)
}

/// The id under which the archive keeps a session: Claude Code's own, or the R9 id of a mirrored one.
fn archived(session: &str) -> String {
    match SessionId::parse(session) {
        Ok(id) if id.platform() == Platform::Claude => id.harness_native(),
        _ => session.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vector_goes_out_as_little_endian_floats() {
        assert_eq!(packed(&[1.0, -2.0]), "AACAPwAAAMA=");
    }

    #[test]
    fn no_agent_and_no_other_nodes_plugin_reads_vectors() {
        let who = |plugin: Option<&str>, remote: Option<&str>| Who { plugin: plugin.map(str::to_string), remote: remote.map(str::to_string), ..Who::service() };
        let cases = [(None, None, false), (Some("houston"), None, true), (Some("other"), None, true), (Some("houston"), Some("away"), true), (Some("other"), Some("away"), false)];
        for (plugin, remote, want) in cases {
            assert_eq!(allowed(&who(plugin, remote)), want, "{plugin:?} {remote:?}");
        }
    }

    #[test]
    fn a_claude_session_is_archived_under_its_own_id() {
        assert_eq!(archived("cc0a3b7e7bd495448ea3bea297269e91a8"), "0a3b7e7b-d495-448e-a3be-a297269e91a8");
        assert_eq!(archived("cx0a3b7e7bd495448ea3bea297269e91a8"), "cx0a3b7e7bd495448ea3bea297269e91a8");
    }
}
