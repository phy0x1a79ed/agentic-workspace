//! `search icons`: Tabler's icons by meaning, for Houston's exhibits. The vectors are made once per icon file and model,
//! after the start, and kept in `services/kb/`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::Context;
use awm_embed::Embedder;
use awm_plugin_sdk::{Call, Service, VerbError};
use serde_json::{json, Value};

const LIMIT: usize = 12;
const LIMIT_MAX: usize = 50;
/// What a word of the query adds when it is a whole word of the icon's name or one of its tags.
const WORD: f32 = 0.08;
/// Encoded at once. Between batches a search may have the model.
const BATCH: usize = 128;

pub struct Icons {
    model: Option<Arc<dyn Embedder>>,
    dir: PathBuf,
    vectors: OnceLock<Vec<f32>>,
}

impl Icons {
    pub fn new(awm_dir: &Path, model: Option<Arc<dyn Embedder>>) -> Arc<Icons> {
        Arc::new(Icons { model, dir: awm_dir.join("services/kb"), vectors: OnceLock::new() })
    }

    /// Read the vectors, or make and keep them.
    pub fn load(&self) -> anyhow::Result<()> {
        let model = self.model.as_ref().context("no model")?;
        let id = format!("{}\0{}", model.name(), awm_icons::DATA);
        let file = self.dir.join(format!("icons-{:016x}.f32", fnv(id.as_bytes())));
        let len = awm_icons::all().len() * model.dim();
        let kept = std::fs::read(&file).ok().and_then(|b| awm_embed::embed::from_blob(&b)).filter(|v| v.len() == len);
        let vectors = match kept {
            Some(vectors) => vectors,
            None => {
                let texts: Vec<String> = awm_icons::all().iter().map(|i| format!("{}. {}. {}", i.name.replace('-', " "), i.category, i.tags)).collect();
                let mut vectors = Vec::with_capacity(len);
                for batch in texts.chunks(BATCH) {
                    let batch: Vec<&str> = batch.iter().map(String::as_str).collect();
                    vectors.extend(model.encode(&batch).map_err(|e| anyhow::anyhow!("{e}"))?.into_iter().flatten());
                }
                std::fs::create_dir_all(&self.dir)?;
                let tmp = file.with_extension("tmp");
                std::fs::write(&tmp, awm_embed::embed::to_blob(&vectors))?;
                std::fs::rename(&tmp, &file)?;
                vectors
            }
        };
        let _ = self.vectors.set(vectors);
        Ok(())
    }

    fn find(&self, query: &str, limit: usize) -> Result<Value, String> {
        let (Some(model), Some(vectors)) = (&self.model, self.vectors.get()) else {
            return Err("the icon search is not ready yet. An icon you name exactly still works".into());
        };
        let asked = model.encode_query(query).map_err(|e| e.to_string())?;
        let words: Vec<String> = query.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(str::to_string).collect();
        let score = |(icon, v): (&'static awm_icons::Icon, &[f32])| {
            let near: f32 = asked.iter().zip(v).map(|(a, b)| a * b).sum();
            let said = words.iter().filter(|w| icon.name.split('-').chain(icon.tags.split(' ')).any(|t| t == w.as_str())).count();
            (near + WORD * said as f32, icon)
        };
        let mut found: Vec<_> = awm_icons::all().iter().zip(vectors.chunks_exact(model.dim())).map(score).collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(json!(found.iter().take(limit).map(|(_, i)| json!({"name": i.name, "category": i.category})).collect::<Vec<_>>()))
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

pub fn register(svc: Service, icons: Arc<Icons>) -> Service {
    let params = json!([{"name": "query", "required": true, "description": "What the icon stands for."}, {"name": "limit", "type": "integer", "required": false}]);
    svc.verb("search", "icons", "Tabler's icons that fit a description, best first. For Houston, whose tool `exhibits` offers it.", params, move |call: Call| {
        let icons = icons.clone();
        async move {
            let query: String = call.req("query")?;
            let limit = call.arg::<usize>("limit")?.unwrap_or(LIMIT).clamp(1, LIMIT_MAX);
            let found = tokio::task::spawn_blocking(move || icons.find(&query, limit)).await.map_err(|e| VerbError::runtime(e.to_string()))?;
            Ok::<_, VerbError>(found.map_or_else(|why| json!({"ok": false, "error": why}), |icons| json!({"ok": true, "icons": icons})))
        }
    })
    .surfaces(["cli", "http"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_waits_for_its_vectors_and_reads_them_again() {
        let dir = tempfile::tempdir().unwrap();
        let stub = Arc::new(awm_embed::Stub::default());
        let icons = Icons::new(dir.path(), Some(stub.clone()));
        assert!(icons.find("houseplant pot", 3).unwrap_err().contains("not ready"));
        icons.load().unwrap();
        let names: Vec<Value> = icons.find("houseplant pot", 3).unwrap().as_array().unwrap().iter().map(|i| i["name"].clone()).collect();
        assert!(names.contains(&json!("plant")), "{names:?}");
        let made = stub.encoded.load(std::sync::atomic::Ordering::Relaxed);
        Icons::new(dir.path(), Some(stub.clone())).load().unwrap();
        assert_eq!(stub.encoded.load(std::sync::atomic::Ordering::Relaxed), made, "the kept file is used");
    }
}
