//! The edge list, a node's `edges.yml` (fleet.md R87, R96, R98).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub const EDGES_FILE_ENV: &str = "AWM_EDGES_FILE";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Lan,
    Tailscale,
    Zerotier,
    Internet,
}

/// Which key an edge's caller logs in with (fleet.md R92). A user key is a shell login as
/// Tony. A service key runs the forced command that the target's `authorized_keys` names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKey {
    #[default]
    User,
    Service,
}

/// One directed edge: the network it rides, the key it logs in with, and the port and account
/// a login takes when they are not ssh's defaults. edges.yml writes it as the bare network name,
/// or as `{network: <net>, key: service, port: 2201, user: awm}`. It grants no tools: each
/// host's caller lists do (mesh/edges).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub network: Network,
    pub key: EdgeKey,
    pub port: Option<u16>,
    pub user: Option<String>,
}

impl<'de> Deserialize<'de> for Edge {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Full {
            network: Network,
            #[serde(default)]
            key: EdgeKey,
            #[serde(default)]
            port: Option<u16>,
            #[serde(default)]
            user: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Bare(Network),
            Full(Full),
        }
        Ok(match Form::deserialize(d)? {
            Form::Bare(network) => Edge { network, key: EdgeKey::User, port: None, user: None },
            Form::Full(Full { network, key, port, user }) => Edge { network, key, port, user },
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Node {
    pub role: String,
    /// `false` marks a node outside Ansible's coverage. Absent is not `false`.
    #[serde(default)]
    pub managed: Option<bool>,
    /// `true` marks an unmanaged node that runs awm. An unmanaged node without it is never dialed,
    /// which keeps a call off the HPC login nodes, where failed logins lock the account.
    #[serde(default)]
    pub runs_awm: Option<bool>,
    #[serde(default)]
    pub addresses: BTreeMap<String, Option<String>>,
    /// The node does not exist yet. Nothing it names takes effect.
    #[serde(default)]
    pub planned: bool,
    /// The node key's public half, which signs its token links (identity.md).
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EdgeList {
    #[serde(default)]
    pub nodes: BTreeMap<String, Node>,
    #[serde(default)]
    pub edges: BTreeMap<String, BTreeMap<String, Edge>>,
}

const ROLES: [&str; 9] = [
    "laptop", "desktop", "homebase", "standby", "retiring", "work", "station", "backup", "admin",
];

/// `AWM_EDGES_FILE`, else `<awm_dir>/edges.yml`.
pub fn edges_path(awm_dir: &Path) -> PathBuf {
    match std::env::var(EDGES_FILE_ENV) {
        Ok(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
        _ => awm_dir.join("edges.yml"),
    }
}

impl EdgeList {
    /// Parse and check. A missing file is an empty fleet.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).with_context(|| path.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| path.display().to_string()),
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        let list: EdgeList = serde_yaml::from_str(text)?;
        for (name, node) in &list.nodes {
            if !ROLES.contains(&node.role.as_str()) {
                bail!("node {name} role {:?} is not one of {ROLES:?}", node.role);
            }
        }
        for (src, targets) in &list.edges {
            if !list.nodes.contains_key(src) {
                bail!("edge from unknown node {src}");
            }
            for dst in targets.keys() {
                if !list.nodes.contains_key(dst) {
                    bail!("edge {src} -> unknown node {dst}");
                }
                if dst == src {
                    bail!("self edge on {src}");
                }
            }
        }
        Ok(list)
    }

    /// Whether `src` holds an edge to `dst`. A node always reaches itself.
    pub fn reaches(&self, src: &str, dst: &str) -> bool {
        src == dst || self.edges.get(src).is_some_and(|t| t.contains_key(dst))
    }

    pub fn reachable_from(&self, src: &str) -> Vec<String> {
        self.edges.get(src).map(|t| t.keys().cloned().collect()).unwrap_or_default()
    }

    /// Whether `node` has the role `retiring`. No outgoing call dials such a node.
    pub fn retiring(&self, node: &str) -> bool {
        self.nodes.get(node).is_some_and(|n| n.role == "retiring")
    }

    /// Whether `node` is unmanaged and not marked `runs_awm: true`, so no call dials it.
    pub fn undialable(&self, node: &str) -> bool {
        self.nodes.get(node).is_some_and(|n| n.managed == Some(false) && n.runs_awm != Some(true))
    }

    /// The nodes `src` may dial: its edges, less every retiring node and every undialable node.
    pub fn dialable_from(&self, src: &str) -> Vec<String> {
        self.reachable_from(src).into_iter().filter(|n| !self.retiring(n) && !self.undialable(n)).collect()
    }

    pub fn reached_by(&self, dst: &str) -> Vec<String> {
        self.edges
            .iter()
            .filter(|(_, t)| t.contains_key(dst))
            .map(|(s, _)| s.clone())
            .collect()
    }

    pub fn edge(&self, src: &str, dst: &str) -> Option<&Edge> {
        self.edges.get(src).and_then(|t| t.get(dst))
    }

    pub fn network(&self, src: &str, dst: &str) -> Option<Network> {
        self.edge(src, dst).map(|e| e.network)
    }

    /// The key the edge from `src` to `dst` logs in with, when that edge exists.
    pub fn key(&self, src: &str, dst: &str) -> Option<EdgeKey> {
        self.edge(src, dst).map(|e| e.key)
    }

    /// Each node's public key, for the nodes that name one.
    pub fn node_keys(&self) -> std::collections::BTreeMap<String, String> {
        self.nodes.iter().filter_map(|(n, node)| node.key.clone().map(|k| (n.clone(), k))).collect()
    }

    /// The address a login to `dst` over `network` dials. An `internet` edge dials the node's
    /// `public` address.
    pub fn address(&self, dst: &str, network: Network) -> Option<String> {
        let key = match network {
            Network::Lan => "lan",
            Network::Tailscale => "tailscale",
            Network::Zerotier => "zerotier",
            Network::Internet => "public",
        };
        self.nodes.get(dst)?.addresses.get(key)?.clone()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const FIXTURE: &str = r#"
nodes:
  laptop: {role: laptop, managed: true}
  home:   {role: homebase, managed: true, addresses: {lan: 10.0.0.2}}
  spare:  {role: standby}
  work:   {role: work}
  relay:  {role: station}
edges:
  laptop: {home: tailscale, work: tailscale, relay: internet}
  home:   {laptop: tailscale, spare: lan, work: tailscale, relay: internet}
  spare:  {home: lan}
"#;

    #[test]
    fn edges_are_directional() {
        let e = EdgeList::parse(FIXTURE).unwrap();
        assert!(e.reaches("home", "work"));
        assert!(!e.reaches("work", "home"));
        assert!(e.reaches("relay", "relay"));
        assert_eq!(e.reached_by("spare"), vec!["home"]);
        assert_eq!(e.network("home", "spare"), Some(Network::Lan));
        assert_eq!(e.network("spare", "work"), None);
    }

    #[test]
    fn retiring_nodes_are_not_dialed_but_still_trusted() {
        let e = EdgeList::parse(
            "nodes:\n  home: {role: homebase}\n  old: {role: retiring}\n  work: {role: work}\n\
             edges:\n  home: {old: lan, work: lan}\n  old: {home: lan}\n",
        )
        .unwrap();
        assert!(e.retiring("old"));
        assert!(!e.retiring("work"));
        assert_eq!(e.reachable_from("home"), vec!["old", "work"]);
        assert_eq!(e.dialable_from("home"), vec!["work"]);
        assert!(e.reaches("home", "old"));
        assert_eq!(e.reached_by("home"), vec!["old"]);
    }

    #[test]
    fn a_node_that_runs_no_awm_is_not_dialable() {
        let e = EdgeList::parse(
            "nodes:\n  home: {role: homebase, managed: true}\n  hpc: {role: station, managed: false}\n  work: {role: work}\n  \
             lab: {role: work, managed: false, runs_awm: true}\n\
             edges:\n  home: {hpc: internet, work: lan, lab: tailscale}\n",
        )
        .unwrap();
        assert!(e.undialable("hpc") && !e.undialable("work") && !e.undialable("home") && !e.undialable("lab"));
        assert_eq!(e.reachable_from("home"), vec!["hpc", "lab", "work"]);
        assert_eq!(e.dialable_from("home"), vec!["lab", "work"]);
    }

    #[test]
    fn bad_lists_refuse() {
        assert!(EdgeList::parse("nodes: {a: {role: homebase}}\nedges: {a: {b: lan}}\n").is_err());
        assert!(EdgeList::parse("nodes: {a: {role: homebase}, b: {role: work}}\nedges: {a: {b: pigeon}}\n").is_err());
        assert!(EdgeList::parse("nodes: {a: {role: king}}\n").is_err());
    }

    #[test]
    fn an_edge_is_a_network_name_or_a_map_with_its_key() {
        let e = EdgeList::parse(
            "nodes:\n  altair: {role: station}\n  alcor: {role: standby, key: abc, addresses: {tailscale: 100.1.1.1}}\n  mizar: {role: homebase}\n\
             edges:\n  altair: {alcor: {network: tailscale, key: service, port: 2201, user: awm}, mizar: tailscale}\n  mizar: {alcor: {network: lan}}\n",
        )
        .unwrap();
        assert_eq!(e.network("altair", "alcor"), Some(Network::Tailscale));
        assert_eq!(e.key("altair", "alcor"), Some(EdgeKey::Service));
        assert_eq!(e.key("altair", "mizar"), Some(EdgeKey::User), "the bare form is a user-key edge");
        assert_eq!(e.key("mizar", "alcor"), Some(EdgeKey::User), "a map without a key is a user-key edge");
        assert_eq!(e.network("mizar", "alcor"), Some(Network::Lan));
        let edge = e.edge("altair", "alcor").unwrap();
        assert_eq!((edge.port, edge.user.as_deref()), (Some(2201), Some("awm")));
        assert_eq!(e.address("alcor", Network::Tailscale).as_deref(), Some("100.1.1.1"));
        assert_eq!(e.node_keys(), [("alcor".to_string(), "abc".to_string())].into());
        let bad = "nodes: {a: {role: homebase}, b: {role: work}}\nedges: {a: {b: ";
        assert!(EdgeList::parse(&format!("{bad}{{network: lan, key: admin}}}}}}\n")).is_err(), "no admin edge");
        assert!(EdgeList::parse(&format!("{bad}{{key: service}}}}}}\n")).is_err(), "the map needs its network");
        assert!(EdgeList::parse(&format!("{bad}{{network: lan, kee: service}}}}}}\n")).is_err(), "a misspelt key is refused");
        assert!(EdgeList::parse(&format!("{bad}{{network: lan, key: service, tools: [search]}}}}}}\n")).is_err(), "an edge grants no tools");
    }

}
