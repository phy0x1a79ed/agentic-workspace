//! A verb's file arguments, read where the handler runs (mesh-wire § File arguments).

use std::path::Path;

use awm_proto::mesh::MAX_FILE_BYTES;
use base64::Engine;
use serde_json::{json, Value};

use crate::VerbError;

/// Read the path in `file` and each path in `files` into a `files` entry `{filename, b64}`, as
/// a handler that sends the bytes on takes them. Any other `files` entry stays as it is.
pub fn inline(args: &mut Value) -> Result<(), VerbError> {
    let Some(m) = args.as_object_mut() else { return Ok(()) };
    let mut files = match m.remove("files") {
        Some(Value::Array(a)) => a,
        None | Some(Value::Null) => vec![],
        Some(one) => vec![one],
    };
    if let Some(Value::String(path)) = m.remove("file").filter(|f| f.as_str().is_some_and(|s| !s.is_empty())) {
        files.push(Value::String(path));
    }
    let mut total = 0;
    for f in files.iter_mut() {
        if let Value::String(path) = f {
            let bytes = read(Path::new(path.as_str()), &mut total)?;
            let filename = Path::new(path.as_str()).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            *f = json!({"filename": filename, "b64": base64::engine::general_purpose::STANDARD.encode(bytes)});
        }
    }
    if !files.is_empty() {
        m.insert("files".into(), Value::Array(files));
    }
    Ok(())
}

fn read(path: &Path, total: &mut usize) -> Result<Vec<u8>, VerbError> {
    let shown = path.display();
    if !path.is_absolute() {
        return Err(VerbError::value(format!("a file is an absolute path on your node, not {shown}")));
    }
    let meta = std::fs::metadata(path).map_err(|e| VerbError::new("FileNotFoundError", format!("no file {shown}: {e}")))?;
    if !meta.is_file() {
        return Err(VerbError::value(format!("{shown} is not a file")));
    }
    *total += meta.len() as usize;
    if *total > MAX_FILE_BYTES {
        return Err(VerbError::value(format!("the files of this call are over {MAX_FILE_BYTES} bytes")));
    }
    std::fs::read(path).map_err(|e| VerbError::runtime(format!("cannot read {shown}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_become_entries_and_other_entries_stay() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        std::fs::write(&a, "hi").unwrap();
        std::fs::write(&b, "yo").unwrap();
        let mut args = json!({"file": a, "files": [b, {"filename": "n.txt", "text": "t"}]});
        inline(&mut args).unwrap();
        assert_eq!(args, json!({"files": [{"filename": "b.txt", "b64": "eW8="}, {"filename": "n.txt", "text": "t"}, {"filename": "a.txt", "b64": "aGk="}]}));
        assert!(inline(&mut json!({"file": "rel.txt"})).is_err());
        assert!(inline(&mut json!({"files": [dir.path()]})).is_err());
    }
}
