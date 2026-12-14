//! `channel sites-import <index.json> <pages_root> [--dry-run] [--db <path>]`: pages' index into
//! the public front's registry, once, at the cutover.
//!
//! Each page keeps its id as its hash address, its title as its display name, and its seal: a
//! locked page is password access, an open one link access under the key its link already
//! carries. The sealed files stay where pages wrote them, so every link, key and password keeps
//! working. Prints one JSON report on stdout.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use super::registry::{Access, Binding, Registry, Source};
use super::{PAGES_OWNER, PUBLIC};

/// One entry of pages' `index.json`.
#[derive(Deserialize)]
struct Page {
    title: String,
    locked: bool,
    posted_at: String,
    #[serde(default)]
    key: Option<String>,
}

fn id_ok(id: &str) -> bool {
    id.len() == 16 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Import `index` into `registry`, or with `dry` only report what an import would do.
pub fn import(index: &Path, pages_root: &Path, registry: &Registry, dry: bool) -> anyhow::Result<Value> {
    let pages: BTreeMap<String, Page> = serde_json::from_slice(&std::fs::read(index)?)?;
    let (mut imported, mut skipped) = (vec![], vec![]);
    for (id, p) in pages {
        let why = if !id_ok(&id) {
            Some("not a pages id")
        } else if !pages_root.join(format!("{id}.html")).is_file() {
            Some("its sealed file is missing")
        } else if !p.locked && p.key.is_none() {
            Some("an open page with no key in the index")
        } else if registry.get(PAGES_OWNER, &id).is_some() {
            Some("already imported")
        } else if registry.at(PUBLIC, &id).is_some() {
            Some("another site holds its address")
        } else {
            None
        };
        if let Some(why) = why {
            skipped.push(json!({"id": id, "why": why}));
            continue;
        }
        let at = chrono::DateTime::parse_from_rfc3339(&p.posted_at).map(|t| t.timestamp() as f64).unwrap_or_else(|_| crate::db::now());
        let b = Binding {
            owner: PAGES_OWNER.into(),
            name: id.clone(),
            display: p.title.clone(),
            front: PUBLIC.into(),
            address: id.clone(),
            hashed: true,
            source: Source::Static,
            target: String::new(),
            access: if p.locked { Access::Password } else { Access::Link },
            key: if p.locked { None } else { p.key },
            room: None,
            visitors: vec![],
            expires: None,
            revoked: false,
            created: at,
            updated: at,
        };
        if !dry {
            registry.insert(&b)?;
        }
        imported.push(json!({"id": id, "title": p.title, "access": b.access.as_str()}));
    }
    Ok(json!({"dry_run": dry, "imported": imported, "skipped": skipped}))
}

/// The subcommand: its arguments after `sites-import`. Exits 0 with the report, or 2 with usage.
pub fn main(args: &[String]) -> i32 {
    let mut pos = vec![];
    let (mut dry, mut db) = (false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" => dry = true,
            "--db" => db = it.next().map(PathBuf::from),
            _ => pos.push(PathBuf::from(a)),
        }
    }
    let [index, root] = pos.as_slice() else {
        eprintln!("usage: channel sites-import <index.json> <pages_root> [--dry-run] [--db <sites.db>]");
        return 2;
    };
    let db = db.unwrap_or_else(|| awm_plugin_sdk::config::service_dir("sites").join("sites.db"));
    let run = Registry::open(&db).and_then(|r| import(index, root, &r, dry));
    match run {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(e) => {
            eprintln!("sites-import: {e}");
            1
        }
    }
}
