//! The files an entry keeps across restarts, each written whole beside its target and renamed.

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::ErrorKind;
use std::path::Path;

pub fn load<T: DeserializeOwned>(path: &Path) -> std::io::Result<T> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// The value in `path`, or the default when there is none. The next `write` replaces the file, so
/// one this build cannot read is moved aside first.
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
    load(path).unwrap_or_else(|e| {
        if e.kind() == ErrorKind::NotFound {
            return T::default();
        }
        let aside = path.with_extension("unreadable");
        tracing::error!("{}: {e}; moved to {}", path.display(), aside.display());
        let _ = std::fs::rename(path, aside);
        T::default()
    })
}

pub fn write(path: &Path, value: &impl Serialize) {
    let tmp = path.with_extension("tmp");
    let bytes = serde_json::to_vec_pretty(value).expect("kept state serializes");
    let dir = path.parent().map_or(Ok(()), std::fs::create_dir_all);
    if let Err(e) = dir.and_then(|()| std::fs::write(&tmp, bytes)).and_then(|()| std::fs::rename(&tmp, path)) {
        tracing::error!("saving {}: {e}", path.display());
    }
}
