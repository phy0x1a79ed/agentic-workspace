//! The Unix socket that hands secrets to the browser plugin. The kernel names the caller's
//! account, so a process that only knows the browser's name or token gets nothing. One JSON
//! line in, one out: `{op: take|site|refused, …Use}`, and `{secret}`,
//! `{wait, url}`, `{ok}` or `{refused}`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::desk::{Answer, Desk, Use};

const MAX_LINE: u64 = 64 << 10;

pub fn bind(path: &Path) -> anyhow::Result<UnixListener> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    // Any account may connect. The peer's uid decides, not the file's mode.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
    Ok(listener)
}

pub async fn serve(listener: UnixListener, desk: Arc<Desk>, uid: u32) -> anyhow::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let desk = desk.clone();
        tokio::spawn(async move {
            if let Err(e) = answer(stream, &desk, uid).await {
                tracing::warn!("the door dropped a call: {e}");
            }
        });
    }
}

async fn answer(stream: UnixStream, desk: &Desk, uid: u32) -> anyhow::Result<()> {
    let peer = stream.peer_cred()?.uid();
    let (r, mut w) = stream.into_split();
    let out = if peer != uid {
        tracing::warn!("the door refused uid {peer}");
        json!({"refused": "only the browser plugin's account collects a secret"})
    } else {
        let mut line = String::new();
        BufReader::new(r.take(MAX_LINE)).read_line(&mut line).await?;
        handle(desk, serde_json::from_str(line.trim()).unwrap_or(Value::Null)).await
    };
    w.write_all(format!("{out}\n").as_bytes()).await?;
    Ok(())
}

async fn handle(desk: &Desk, call: Value) -> Value {
    let op = call["op"].as_str().unwrap_or_default().to_string();
    let u: Use = match serde_json::from_value(call) {
        Ok(u) => u,
        Err(e) => return json!({"refused": format!("bad call: {e}")}),
    };
    match op.as_str() {
        "take" => match desk.take(&u).await {
            Answer::Secret(item, s) => json!({"secret": s.0, "kind": item.kind}),
            Answer::Wait { request, url } => json!({"wait": request, "url": url}),
            Answer::Refused(why) => json!({"refused": why}),
        },
        "site" => match desk.site(&u).await {
            Ok(()) => json!({"ok": true}),
            Err(e) => json!({"refused": e}),
        },
        "refused" => match desk.refused(&u).await {
            Ok(()) => json!({"ok": true}),
            Err(e) => json!({"refused": e}),
        },
        _ => json!({"refused": "op is take, site or refused"}),
    }
}
