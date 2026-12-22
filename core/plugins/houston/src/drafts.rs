//! Unsent chat text shared by Houston browsers, independent of the session's machine.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::conv::Target;
use crate::gate::SUBJECT;
use crate::http::ApiError;

#[derive(Default, Deserialize, Serialize)]
pub struct Draft {
    pub text: String,
    pub version: u64,
}

pub struct Drafts {
    dir: PathBuf,
    writes: Mutex<()>,
}

fn storage_error(_: std::io::Error) -> ApiError {
    ApiError::new(500, "draft_storage", "Houston could not access this draft")
}

impl Drafts {
    pub fn new(state: &Path) -> Self {
        Self { dir: state.join("drafts"), writes: Mutex::new(()) }
    }

    fn path(&self, target: &Target) -> PathBuf {
        let key = format!("{SUBJECT}\0{}\0{}", target.node, target.id);
        self.dir.join(hex::encode(Sha256::digest(key)))
    }

    pub async fn read(&self, target: &Target) -> Result<Draft, ApiError> {
        match fs::read(self.path(target)).await {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| ApiError::new(500, "draft_storage", "Houston could not read this draft")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Draft::default()),
            Err(e) => Err(storage_error(e)),
        }
    }

    /// Keep the revision even after clearing so a delayed write cannot restore a sent draft.
    pub async fn save(&self, target: &Target, mut draft: Draft) -> Result<Draft, ApiError> {
        let _guard = self.writes.lock().await;
        if self.read(target).await?.version != draft.version {
            return Err(ApiError::new(409, "changed", "This draft changed on another page"));
        }
        draft.version += 1;
        let path = self.path(target);
        let tmp = path.with_extension("tmp");
        fs::create_dir_all(&self.dir).await.map_err(storage_error)?;
        let mut out = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).await.map_err(storage_error)?;
        out.write_all(&serde_json::to_vec(&draft).unwrap()).await.map_err(storage_error)?;
        out.flush().await.map_err(storage_error)?;
        out.sync_data().await.map_err(storage_error)?;
        fs::rename(tmp, path).await.map_err(storage_error)?;
        Ok(draft)
    }
}
