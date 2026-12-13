//! `awm edge-serve`: the far end of an ssh login from another node (mesh-wire § The edge).
//!
//! It opens each stream the near gateway asks for: the catalogue link on this node's
//! gateway, vouched for by the edge token in `<AWM_DIR>/edge.token`, or a line tunnel to a
//! local socket.

use std::path::Path;

use awm_trust::edges::{edges_path, EdgeList};

use crate::{awm_dir, gateway_url};

fn node_name() -> String {
    std::env::var("AWM_NODE_NAME").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
        std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
    })
}

/// `awm edge-serve`: a login over an edge runs it, and serves stdin until it closes. A user
/// key's login names its node with `AWM_EDGE_FROM`. A service key's forced command names its node and
/// `--level service`, and sshd puts what the client sent in `SSH_ORIGINAL_COMMAND`, which is
/// never read for either.
pub async fn edge_serve(from: Option<&str>, level: Option<&str>) -> anyhow::Result<i32> {
    let dir = awm_dir();
    let here = node_name();
    let edges = EdgeList::load(&edges_path(&dir))?;
    let original = std::env::var("SSH_ORIGINAL_COMMAND").ok();
    let from = from.map(str::to_string).or_else(|| std::env::var("AWM_EDGE_FROM").ok());
    let login = awm_edge::login(from.as_deref(), level, original.as_deref(), &edges, &here).map_err(anyhow::Error::msg)?;
    let from = login.from;
    awm_edge::serve(tokio::io::stdin(), tokio::io::stdout(), move |path| {
        let (dir, from) = (dir.clone(), from.clone());
        async move { awm_gateway::peer::far_open(&gateway_url(), &dir, &from, &path).await }
    })
    .await;
    Ok(0)
}

/// The gateway with its edges, when the edges file names this node.
pub async fn open_gateway(state: &Path) -> anyhow::Result<std::sync::Arc<awm_gateway::Gateway>> {
    let cfg = awm_gateway::config::Config::load(state)?;
    let path = cfg.edges_path(state);
    let here = cfg.node_name();
    if path.exists() {
        let edges = EdgeList::load(&path)?;
        if edges.nodes.contains_key(&here) {
            let client = awm_edge::EdgeClient::ssh(&here, &edges);
            return awm_gateway::Gateway::open_with(state, cfg, std::sync::Arc::new(client)).await;
        }
    }
    awm_gateway::Gateway::open(state).await
}
