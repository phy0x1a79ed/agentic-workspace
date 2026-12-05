//! The pages service: unlisted public pages. Each page is encrypted under its password or under a
//! key its link carries, and nginx serves the files, so a page stays up while this service is down.

mod seal;
mod store;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use awm_plugin_sdk::{Call, Level, Service, VerbError};
use base64::Engine;
use serde_json::{json, Value};

use store::{Page, Store};

const TOOL: &str = "pages";

struct App {
    store: Mutex<Store>,
    /// The public address of the pages' folder, with no trailing slash.
    url: String,
}

fn refuse(e: impl std::fmt::Display) -> VerbError {
    VerbError::value(e.to_string())
}

impl App {
    fn view(&self, id: &str, p: &Page) -> Value {
        let key = p.key.as_ref().map(|k| format!("#{k}")).unwrap_or_default();
        json!({"id": id, "link": format!("{}/{id}{key}", self.url), "title": p.title, "password": p.locked, "posted_at": p.posted_at})
    }

    fn handle(&self, call: Call) -> Result<Value, VerbError> {
        // The list holds every link, and a link is the key to its page.
        if call.level() == Level::Untrusted {
            return Err(VerbError::permission("an untrusted session may not use pages"));
        }
        let mut store = self.store.lock().expect("no verb panics with the store");
        match call.verb.as_str() {
            "post" => {
                let file = call.args.pointer("/files/0").ok_or_else(|| refuse("`file` is the HTML file's absolute path on your node"))?;
                let b64 = file["b64"].as_str().ok_or_else(|| refuse("your gateway did not read `file`; call pages from a session"))?;
                let html = base64::engine::general_purpose::STANDARD.decode(b64).map_err(refuse)?;
                let html = String::from_utf8(html).map_err(|_| refuse("the file is not UTF-8 HTML"))?;
                let name = file["filename"].as_str().unwrap_or("page");
                let id = call.str_arg("id").filter(|s| !s.is_empty());
                let title = call.str_arg("title").filter(|s| !s.is_empty()).unwrap_or(name);
                let id = store.post(id, title, &html, call.str_arg("password")).map_err(refuse)?;
                Ok(self.view(&id, store.page(&id).map_err(refuse)?))
            }
            "list" => Ok(json!({"pages": store.pages().iter().map(|(id, p)| self.view(id, p)).collect::<Vec<_>>()})),
            "remove" => {
                let id: String = call.req("id")?;
                store.remove(&id).map_err(refuse)?;
                Ok(json!({"removed": id}))
            }
            other => Err(refuse(format!("unknown verb {other}"))),
        }
    }
}

const VERBS: &[(&str, &str, &str)] = &[
    ("post", "Put an HTML file on the public web at a random link, which anyone who has it can open. Answers with the link, whose part after # is the key that opens a page with no password. Give `id` to replace a page at the same link.", r#"[{"name": "file", "type": "string", "description": "Required: the HTML file's absolute path on your node. One self-contained file, at most 24 MB."}, {"name": "title", "type": "string", "description": "What `list` calls the page. Visitors do not see it. Default the file's name."}, {"name": "password", "type": "string", "description": "Visitors must type this to read the page. Make it long: anyone with the link can guess at it offline. Nothing keeps a copy."}, {"name": "id", "type": "string", "description": "The page to replace."}, {"name": "files", "type": "array", "description": "Your gateway fills this from `file`. Leave it out."}]"#),
    ("list", "Every posted page with its link.", r#"[]"#),
    ("remove", "Take a page down. Its link stops working.", r#"[{"name": "id", "type": "string", "required": true, "description": "The page's id."}]"#),
];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    awm_plugin_sdk::telemetry::init();
    let mut svc = Service::from_env()?;
    let root = PathBuf::from(std::env::var("PAGES_ROOT")?);
    let index = awm_plugin_sdk::config::service_dir(TOOL).join("index.json");
    std::fs::create_dir_all(index.parent().expect("a file in the service's folder"))?;
    let url = format!("{}/pages", std::env::var("AWM_EDGE_URL")?.trim_end_matches('/'));
    let store = Store::open(root, index)?;
    store.write_decoy()?;
    let app = Arc::new(App { store: Mutex::new(store), url });
    svc = svc.api("description", json!("Unlisted public web pages, for work Tony hands to people outside. `post` puts an HTML file online and answers with its link."));
    for (name, description, params) in VERBS {
        let app = app.clone();
        svc = svc.verb(TOOL, name, description, serde_json::from_str(params)?, move |call: Call| {
            let app = app.clone();
            async move { app.handle(call) }
        });
    }
    svc.run().await
}

#[cfg(test)]
mod tests {
    /// The gateway rewrites `file` into `files` before the gateway and the SDK check the
    /// arguments, so `post` declares both and requires neither.
    #[test]
    fn post_takes_the_files_the_gateway_inlines() {
        let params: serde_json::Value = serde_json::from_str(super::VERBS[0].2).unwrap();
        let declared = |name: &str| params.as_array().unwrap().iter().find(|p| p["name"] == name).cloned();
        for name in ["file", "files"] {
            let p = declared(name).unwrap_or_else(|| panic!("post does not declare {name}"));
            assert_ne!(p["required"], true, "the SDK refuses a post whose {name} the gateway moved");
        }
    }
}
