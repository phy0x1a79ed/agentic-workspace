//! A node's stored state from before the mesh loads after the cutover (lane T18). The files
//! are today's shapes: the cutover restarts every node on them and rewrites none.

use std::sync::Arc;

use awm_gateway::config::Config;
use awm_gateway::Gateway;
use serde_json::json;

#[tokio::test]
async fn the_state_of_a_pre_mesh_node_loads() {
    let dir = tempfile::tempdir().unwrap();
    let (state, roots) = (dir.path().join(".awm"), dir.path().join("roots"));
    let write = |path: std::path::PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let plugin = |dir: std::path::PathBuf, name: &str| {
        write(dir.join("awm-plugin.toml"), &format!("[plugin]\nname = '{name}'\nversion = '0.1.0'\n\n[[service]]\nname = '{name}'\n\n[[tool]]\nname = '{name}'\nverbs = ['get']\n"));
        write(dir.join("run.sh"), "exit 0\n");
    };
    plugin(roots.join("journal"), "journal");
    plugin(roots.join("off"), "off");
    plugin(state.join("installed/music"), "music");
    write(state.join("config.toml"), &format!("node = \"mizar\"\nlisten = \"127.0.0.1:0\"\nworkspace = {:?}\ncore_roots = [{:?}]\n", dir.path(), roots));
    write(state.join("installed.toml"), "[[plugin]]\nname = \"music\"\nsource = \"folder:/x/music\"\ncommit = \"f2ed8e1f9e2a1b7e3754320207d5a00b463df744\"\ninstalled_at = \"2026-12-03T09:08:43Z\"\n");
    write(state.join("enabled.json"), &json!({"off": false}).to_string());
    write(state.join("peer-tools.json"), &json!({"alcor": [{"name": "2fa", "major": 1, "plugin": "2fa"}]}).to_string());
    write(state.join("services.json"), &json!({"boot_id": "old-boot", "services": {"journal": {"pid": 1, "pgid": 1, "start_time": 5, "service_id": "e5b3", "exits": [], "tripped": false, "env": {}}}}).to_string());
    write(state.join("edges.yml"), "nodes:\n  mizar: {role: homebase, managed: true, addresses: {tailscale: 100.1.1.1}}\n  alcor: {role: standby, managed: true}\n\
         edges:\n  mizar: {alcor: {network: tailscale, key: service}}\n\
         singleton_doors:\n  alcor: {port: 2201, network: tailscale, user: tony}\n\
         singletons:\n  - {tool: 2fa, host: alcor, callers: [mizar]}\n");

    let cfg = Config::load(&state).unwrap();
    let gw = Gateway::open_with(&state, cfg, Arc::new(awm_gateway::peer::NoEdges)).await.unwrap();
    let load = gw.read_load();
    let names: Vec<&str> = load.plugins.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["journal", "off", "music"], "core and installed plugins load: {:?}", load.refused);
    let off = load.plugins.iter().find(|p| p.name == "off").unwrap();
    assert!(!off.services[0].enabled, "enabled.json still switches a service off");
    assert!(load.refused.is_empty(), "{:?}", load.refused);
    drop(load);
    assert!(gw.owner("2fa").is_none(), "peer-tools.json is no longer read: a peer's tools come over its edge");
    assert!(state.join("run/catalogue.json").is_file(), "the catalogue is written beside the old files");
}
