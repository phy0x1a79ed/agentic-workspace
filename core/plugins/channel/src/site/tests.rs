//! The sites service: its registry's invariants, its store, its gate and its importer.

use std::path::Path;
use std::sync::Arc;

use awm_plugin_sdk::{Caller, Identity, Service, TestService};
use serde_json::{json, Value};

use super::registry::Access;
use super::{import, sites_service, Sites, PORTAL, PUBLIC};

const GATEWAY: &str = "http://127.0.0.1:7819";

fn env() -> awm_plugin_sdk::Env {
    let mut env = awm_plugin_sdk::Env::new("http://127.0.0.1:1", "sites", "mizar", "/tmp");
    env.plugin = "channel".into();
    env
}

/// A front on `node`: the public one when `public`, rooted in `dir`.
fn front(dir: &Path, node: &str, public: bool) -> Arc<Sites> {
    let root = dir.join("www");
    let base = if public { "https://nexus.example" } else { "https://mizar.example:12100" };
    Arc::new(Sites::new(node, public.then_some(root.as_path()), &dir.join("state"), base, GATEWAY).unwrap())
}

async fn service(sites: &Arc<Sites>) -> TestService {
    sites_service(Service::new(env()), sites.clone()).into_test().await.unwrap()
}

/// A session of scope `scope` on `node`, at `trust`.
fn session(node: &str, scope: &str) -> (Caller, Identity) {
    let caller = Caller { node: node.into(), session: Some(format!("cc{scope}")), ..Default::default() };
    let id = Identity { node: node.into(), scope: Some(scope.into()), name: Some(format!("{scope}-session")), trust: Some("trusted".into()), holder: "channel".into(), ..Default::default() };
    (caller, id)
}

async fn call(svc: &TestService, verb: &str, mut args: Value, who: &(Caller, Identity), trust: &str) -> Result<Value, awm_plugin_sdk::VerbError> {
    args["_caller_trust"] = json!(trust);
    svc.call_from("channel", verb, args, who.0.clone(), Some(who.1.clone())).await
}

fn page(dir: &Path, name: &str, body: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p.display().to_string()
}

#[tokio::test]
async fn two_owners_each_bind_home_and_a_named_address_is_one_per_front() {
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "mizar", false);
    let svc = service(&sites).await;
    let (avatar, music) = (session("mizar", "avatar/main"), session("mizar", "music/main"));
    let a = call(&svc, "bind", json!({"name": "home", "source": "static", "access": "members", "display": "Avatar"}), &avatar, "trusted").await.unwrap();
    let m = call(&svc, "bind", json!({"name": "home", "source": "static", "access": "members", "display": "Music"}), &music, "trusted").await.unwrap();
    assert_eq!((a["owner"].as_str(), m["owner"].as_str()), (Some("avatar/main"), Some("music/main")));
    assert_ne!(a["address"], m["address"], "two bindings, two addresses");
    assert_eq!((a["display"].as_str(), m["display"].as_str()), (Some("Avatar"), Some("Music")));
    assert_eq!(a["front"], PORTAL);

    let named = call(&svc, "bind", json!({"name": "bio", "source": "static", "access": "open", "address": "bio"}), &avatar, "trusted").await.unwrap();
    assert_eq!((named["address"].as_str(), named["link"].as_str()), (Some("bio"), Some("https://mizar.example:12100/s/sites/bio/")));
    let taken = call(&svc, "bind", json!({"name": "bio", "source": "static", "access": "open", "address": "bio"}), &music, "trusted").await.unwrap_err();
    assert!(taken.message.contains("\"bio\" is taken"), "{taken}");
    let again = call(&svc, "bind", json!({"name": "home", "source": "static"}), &avatar, "trusted").await.unwrap_err();
    assert!(again.message.contains("already have a site named \"home\""), "{again}");

    let renamed = call(&svc, "update", json!({"name": "bio", "display": "About me"}), &avatar, "trusted").await.unwrap();
    assert_eq!((renamed["display"].as_str(), renamed["address"].as_str()), (Some("About me"), Some("bio")), "a display name never moves the address");
    let moved = call(&svc, "update", json!({"name": "home", "address": "bio"}), &music, "trusted").await.unwrap_err();
    assert!(moved.message.contains("\"bio\" is taken"), "{moved}");
    let moved = call(&svc, "update", json!({"name": "home", "address": "tunes"}), &music, "trusted").await.unwrap();
    assert_eq!(moved["address"], "tunes");

    crate::tests::no_marks();
    let listed = call(&svc, "list", json!({}), &avatar, "cooperative").await.unwrap();
    assert_eq!(listed["sites"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn only_a_member_session_binds_and_a_portal_takes_only_its_own_node() {
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "mizar", false);
    let svc = service(&sites).await;
    let here = session("mizar", "a/b");
    let low = call(&svc, "bind", json!({"name": "x", "source": "static"}), &here, "untrusted").await.unwrap_err();
    assert!(low.message.contains("untrusted session may not"), "{low}");
    let far = call(&svc, "bind", json!({"name": "x", "source": "static"}), &session("lyra", "a/b"), "trusted").await.unwrap_err();
    assert!(far.message.contains("portal takes binds only from its own sessions"), "{far}");
    let wrong = call(&svc, "bind", json!({"name": "x", "source": "static", "front": "public"}), &here, "trusted").await.unwrap_err();
    assert!(wrong.message.contains("serves the portal front"), "{wrong}");
    let other = call(&svc, "unbind", json!({"name": "x", "owner": "c/d"}), &here, "cooperative").await.unwrap_err();
    assert!(other.message.contains("only a trusted session"), "{other}");

    let public = front(&tmp.path().join("pub"), "deneb", true);
    let psvc = service(&public).await;
    let from_far = call(&psvc, "bind", json!({"name": "x", "source": "static", "front": "public"}), &session("lyra", "a/b"), "cooperative").await.unwrap();
    assert_eq!(from_far["front"], PUBLIC, "any member node binds on the public front");
    let disk = call(&psvc, "bind", json!({"name": "y", "source": "file", "target": "/etc/hostname"}), &here, "cooperative").await.unwrap_err();
    assert!(disk.message.contains("only a trusted session puts a file source on the public front"), "{disk}");
    let gateway = call(&psvc, "bind", json!({"name": "y", "source": "service", "target": "7819"}), &here, "trusted").await.unwrap_err();
    assert!(gateway.message.contains("never fronts the gateway"), "{gateway}");
    let invoke = call(&psvc, "bind", json!({"name": "y", "source": "service", "target": "/invoke"}), &here, "trusted").await.unwrap_err();
    assert!(invoke.message.contains("loopback port"), "{invoke}");
}

#[tokio::test]
async fn a_static_page_is_sealed_where_nginx_serves_it_and_a_replace_never_unlocks_it() {
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "deneb", true);
    let svc = service(&sites).await;
    let me = session("mizar", "a/b");
    let www = tmp.path().join("www");
    assert!(www.join("pages/decoy.html").is_file(), "the decoy nginx serves for a missing page");

    let v = call(&svc, "bind", json!({"name": "report", "source": "static", "file": page(tmp.path(), "r.html", "<p>zq-plain-1</p>")}), &me, "cooperative").await.unwrap();
    let id = v["address"].as_str().unwrap().to_string();
    let link = v["link"].as_str().unwrap();
    let key = link.split_once('#').unwrap().1.to_string();
    assert!(link.starts_with(&format!("https://nexus.example/pages/{id}#")) && id.len() == 16 && key.len() == 8, "{link}");
    let file = www.join(format!("pages/{id}.html"));
    let read = || std::fs::read_to_string(&file).unwrap();
    assert!(!read().contains("zq-plain") && v["static"] == true, "sealed, and served by nginx");

    let replaced = call(&svc, "upload", json!({"name": "report", "file": page(tmp.path(), "r.html", "<p>zq-plain-2</p>")}), &me, "cooperative").await.unwrap();
    assert_eq!(replaced["link"], v["link"], "a replace keeps the link and its key");

    let locked = call(&svc, "update", json!({"name": "report", "access": "password", "password": "pw", "file": page(tmp.path(), "r.html", "<p>zq-plain-3</p>")}), &me, "cooperative").await.unwrap();
    assert_eq!(locked["link"], format!("https://nexus.example/pages/{id}"), "same address, and no key in a password page's link");
    let unlocked = call(&svc, "upload", json!({"name": "report", "file": page(tmp.path(), "r.html", "<p>x</p>")}), &me, "cooperative").await.unwrap_err();
    assert!(unlocked.message.contains("has a password: give it again"), "{unlocked}");
    let silent = call(&svc, "update", json!({"name": "report", "access": "link"}), &me, "cooperative").await.unwrap_err();
    assert!(silent.message.contains("give its content again"), "an unlock is on purpose, with the content: {silent}");
    let repass = call(&svc, "update", json!({"name": "report", "password": "pw2"}), &me, "cooperative").await.unwrap_err();
    assert!(repass.message.contains("a new password seals"), "{repass}");
    call(&svc, "upload", json!({"name": "report", "password": "pw", "file": page(tmp.path(), "r.html", "<p>zq-plain-4</p>")}), &me, "cooperative").await.unwrap();
    assert!(!read().contains("zq-plain"));

    call(&svc, "unbind", json!({"name": "report"}), &me, "cooperative").await.unwrap();
    assert!(!file.exists(), "a closed site's file is gone at once");
    assert_eq!(call(&svc, "show", json!({"name": "report"}), &me, "cooperative").await.unwrap()["state"], "revoked");
    let reopened = call(&svc, "bind", json!({"name": "report", "source": "static"}), &me, "cooperative").await.unwrap();
    assert_ne!(reopened["address"].as_str(), Some(id.as_str()), "a new binding gets a new link");
}

#[tokio::test]
async fn a_site_over_its_limits_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "mizar", false);
    let svc = service(&sites).await;
    let me = session("mizar", "a/b");
    let v = call(&svc, "bind", json!({"name": "f", "source": "folder", "access": "members"}), &me, "trusted").await.unwrap();
    let big = tmp.path().join("big.bin");
    std::fs::File::create(&big).unwrap().set_len(super::store::FILE_MAX + 1).unwrap();
    let e = call(&svc, "upload", json!({"name": "f", "file": big.display().to_string()}), &me, "trusted").await.unwrap_err();
    assert!(e.message.contains("at most 24 MiB"), "{e}");
    let tree = tmp.path().join("state/store/tree").join(v["address"].as_str().unwrap());
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::File::create(tree.join("filler")).unwrap().set_len(super::store::SITE_MAX).unwrap();
    let e = call(&svc, "upload", json!({"name": "f", "file": page(tmp.path(), "a.txt", "x")}), &me, "trusted").await.unwrap_err();
    assert!(e.message.contains("at most 256 MiB"), "{e}");
    let e = call(&svc, "upload", json!({"name": "f", "file": page(tmp.path(), "a.txt", "x"), "path": "conf/.env"}), &me, "trusted").await.unwrap_err();
    assert!(e.message.contains("looks like a secret"), "{e}");
    let e = call(&svc, "upload", json!({"name": "f", "file": page(tmp.path(), "a.txt", "x"), "path": "../up"}), &me, "trusted").await.unwrap_err();
    assert!(e.message.contains("plain path segments"), "{e}");
}

// -- the front's HTTP side ------------------------------------------------------------------

struct Http {
    base: String,
    client: reqwest::Client,
}

impl Http {
    async fn serve(sites: &Arc<Sites>) -> Http {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = super::serve::router(sites.clone());
        tokio::spawn(async move { awm_plugin_sdk::axum::serve(listener, router).await });
        Http { base, client: reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap() }
    }

    async fn get(&self, path: &str, sub: Option<&str>, cookie: Option<&str>) -> reqwest::Response {
        let mut r = self.client.get(format!("{}{path}", self.base));
        if let Some(s) = sub {
            r = r.header("x-awm-as", format!("user:{s}"));
        }
        if let Some(c) = cookie {
            r = r.header("cookie", c);
        }
        r.send().await.unwrap()
    }

    async fn status(&self, path: &str, sub: Option<&str>) -> u16 {
        self.get(path, sub, None).await.status().as_u16()
    }
}

#[tokio::test]
async fn each_access_opens_its_site_to_whom_it_names() {
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "deneb", true);
    let svc = service(&sites).await;
    let http = Http::serve(&sites).await;
    let me = session("mizar", "a/b");
    let html = page(tmp.path(), "i.html", "<h1>hi</h1>");
    let mut at = std::collections::HashMap::new();
    for (name, access, extra) in [
        ("t", "tony", json!({})),
        ("m", "members", json!({})),
        ("v", "visitor", json!({"visitors": ["sam"]})),
        ("r", "room", json!({"room": "acre-anchor-kettle"})),
        ("o", "open", json!({"address": "bio"})),
    ] {
        let mut args = json!({"name": name, "source": "folder", "access": access});
        args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let v = call(&svc, "bind", args, &me, "trusted").await.unwrap();
        call(&svc, "upload", json!({"name": name, "file": html, "path": "index.html"}), &me, "trusted").await.unwrap();
        at.insert(name, (format!("/{}/", v["address"].as_str().unwrap()), v));
    }
    let (t, m, v, r) = (&at["t"].0, &at["m"].0, &at["v"].0, &at["r"].0);
    assert_eq!((http.status(t, None).await, http.status(t, Some("sam")).await, http.status(t, Some("tony")).await), (401, 404, 200));
    assert_eq!((http.status(m, None).await, http.status(m, Some("peer:lyra")).await, http.status(m, Some("sam")).await), (401, 404, 200));
    assert_eq!((http.status(v, Some("max")).await, http.status(v, Some("guest:sam")).await, http.status(v, Some("tony")).await), (404, 200, 200));
    assert_eq!(http.status(r, None).await, 404, "a room site needs the room's key");
    let opened = http.get(&format!("{r}?key=acre-anchor-kettle"), None, None).await;
    assert_eq!(opened.status(), 200);
    assert_eq!(at["r"].1["link"], format!("https://nexus.example/s/sites{r}?key=acre-anchor-kettle"));
    let ticket = opened.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    assert_eq!(http.get(r, None, Some(&ticket)).await.status(), 200, "the ticket opens the site's other files");
    assert_eq!(http.get(m, None, Some(&ticket)).await.status(), 401, "and no other site");

    let o = http.get("/bio/", None, None).await;
    assert_eq!(o.status(), 200);
    assert_eq!(o.headers()["content-security-policy"].to_str().unwrap().split(' ').next(), Some("sandbox"), "raw content on the public front gets an opaque origin");
    assert_eq!(o.headers()["x-robots-tag"], "noindex, nofollow, noarchive");
    assert!(tmp.path().join("www/sites/bio/index.html").is_file(), "an open folder is nginx's to serve");
    assert_eq!(at["o"].1["link"], "https://nexus.example/sites/bio/");
    assert_eq!(http.status("/bio", None).await, 308, "a folder without its slash");
    assert!(!tmp.path().join("www/sites").join(at["m"].1["address"].as_str().unwrap()).exists(), "a gated site's files stay with the service");

    call(&svc, "unbind", json!({"name": "o"}), &me, "trusted").await.unwrap();
    assert_eq!(http.status("/bio/", None).await, 404);
    assert!(!tmp.path().join("www/sites/bio").exists());

    let mut b = sites.registry.get("a/b", "m").unwrap();
    b.expires = Some(crate::db::now() - 1.0);
    sites.registry.update(&b).unwrap();
    assert_eq!(http.status(m, Some("sam")).await, 404, "an expired site answers as a closed one");
    sites.sweep();
    assert_eq!(call(&svc, "show", json!({"name": "m"}), &me, "trusted").await.unwrap()["state"], "revoked");
    assert_eq!(sites.registry.get("a/b", "t").unwrap().access, Access::Tony);
}

#[tokio::test]
async fn a_file_on_disk_is_served_in_place_with_its_secrets_masked() {
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "mizar", false);
    let svc = service(&sites).await;
    let http = Http::serve(&sites).await;
    let me = session("mizar", "a/b");
    let disk = tmp.path().join("disk");
    std::fs::create_dir_all(disk.join(".ssh")).unwrap();
    std::fs::write(disk.join("fig.png"), b"\x89PNG").unwrap();
    std::fs::write(disk.join(".env"), "TOKEN=x").unwrap();
    std::fs::write(disk.join(".ssh/id_ed25519"), "key").unwrap();
    std::fs::write(disk.join("id_rsa"), "key").unwrap();
    std::os::unix::fs::symlink("/etc/hostname", disk.join("out")).unwrap();
    let v = call(&svc, "bind", json!({"name": "figs", "source": "file", "target": disk.display().to_string(), "access": "members"}), &me, "trusted").await.unwrap();
    let base = format!("/{}", v["address"].as_str().unwrap());
    let fig = http.get(&format!("{base}/fig.png"), Some("tony"), None).await;
    assert_eq!((fig.status().as_u16(), fig.headers()["content-type"].to_str().unwrap()), (200, "image/png"));
    assert!(fig.headers().get("content-security-policy").is_none(), "a portal page runs at the portal's origin, as plugin pages do");
    for masked in [".env", ".ssh/id_ed25519", "id_rsa", "out", "nope"] {
        assert_eq!(http.status(&format!("{base}/{masked}"), Some("tony")).await, 404, "{masked}");
    }
    assert_eq!(std::fs::read(tmp.path().join("disk/fig.png")).unwrap(), b"\x89PNG", "served in place, never copied");
    let secret = call(&svc, "bind", json!({"name": "keys", "source": "file", "target": disk.join(".ssh").display().to_string()}), &me, "trusted").await.unwrap_err();
    assert!(secret.message.contains("looks like a secret"), "{secret}");
}

#[tokio::test]
async fn a_service_site_forwards_with_the_user_and_none_of_the_callers_credentials() {
    use awm_plugin_sdk::axum::{http::HeaderMap, routing::get, Router};
    let up = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = up.local_addr().unwrap().port();
    let app = Router::new().route(
        "/{*rest}",
        get(|h: HeaderMap, uri: awm_plugin_sdk::axum::http::Uri| async move {
            format!("{} as={} cookie={}", uri, h.get("x-awm-as").and_then(|v| v.to_str().ok()).unwrap_or("-"), h.get("cookie").is_some())
        }),
    );
    tokio::spawn(async move { awm_plugin_sdk::axum::serve(up, app).await });
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "mizar", false);
    let svc = service(&sites).await;
    let http = Http::serve(&sites).await;
    let v = call(&svc, "bind", json!({"name": "app", "source": "service", "target": format!("port:{port}"), "access": "members"}), &session("mizar", "a/b"), "trusted").await.unwrap();
    let body = http.get(&format!("/{}/api/x?y=1", v["address"].as_str().unwrap()), Some("tony"), Some("awm_session=s")).await.text().await.unwrap();
    assert_eq!(body, "/api/x?y=1 as=user:tony cookie=false");
}

#[test]
fn pages_index_imports_with_each_link_key_and_password() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("pages");
    std::fs::create_dir_all(&root).unwrap();
    for id in ["pKrmOMI1fX3sOqVm", "Abcdefgh12345678"] {
        std::fs::write(root.join(format!("{id}.html")), "sealed").unwrap();
    }
    let index = tmp.path().join("index.json");
    std::fs::write(
        &index,
        json!({
            "pKrmOMI1fX3sOqVm": {"title": "Purify", "locked": true, "posted_at": "2026-12-05T06:57:48.581026093+00:00"},
            "Abcdefgh12345678": {"title": "Open one", "locked": false, "posted_at": "2026-12-06T00:00:00+00:00", "key": "k3y-abcd"},
            "Missing123456789": {"title": "Gone", "locked": true, "posted_at": "2026-12-06T00:00:00+00:00"},
        })
        .to_string(),
    )
    .unwrap();
    let sites = front(tmp.path(), "deneb", true);
    let dry = import::import(&index, &root, &sites.registry, true).unwrap();
    assert_eq!((dry["imported"].as_array().unwrap().len(), dry["skipped"][0]["id"].as_str()), (2, Some("Missing123456789")));
    assert!(sites.registry.open_bindings().is_empty(), "a dry run writes nothing");
    import::import(&index, &root, &sites.registry, false).unwrap();
    let locked = sites.registry.get(super::PAGES_OWNER, "pKrmOMI1fX3sOqVm").unwrap();
    assert_eq!((locked.access, locked.display.as_str(), sites.link(&locked)), (Access::Password, "Purify", "https://nexus.example/pages/pKrmOMI1fX3sOqVm".to_string()));
    let open = sites.registry.get(super::PAGES_OWNER, "Abcdefgh12345678").unwrap();
    assert_eq!(sites.link(&open), "https://nexus.example/pages/Abcdefgh12345678#k3y-abcd", "the old link, key and all");
    assert_eq!(std::fs::read_to_string(root.join("Abcdefgh12345678.html")).unwrap(), "sealed", "the sealed files stay as pages wrote them");
    let again = import::import(&index, &root, &sites.registry, false).unwrap();
    assert_eq!(again["imported"], json!([]), "an import runs once");
}

#[test]
fn list_shows_each_plugin_page_as_a_binding_its_plugin_owns() {
    let tmp = tempfile::tempdir().unwrap();
    let sites = front(tmp.path(), "deneb", true);
    let cards = json!({"cards": [
        {"plugin": "avatar", "page": "home", "display": "Avatar", "href": "/p/avatar/home/", "tags": ["art"], "project": "hush", "scope": "dev"},
        {"plugin": "music", "page": "home", "display": null, "href": "/p/music/home/", "tags": []},
        {"plugin": "trilium", "page": "trilium", "display": null, "href": "/p/trilium/trilium/", "tags": []},
    ]});
    let rows = sites.rows(&cards)["sites"].as_array().unwrap().clone();
    let keyed: Vec<(String, String, Value)> = rows.iter().map(|r| (r["owner"].as_str().unwrap().into(), r["name"].as_str().unwrap().into(), r["tags"].clone())).collect();
    assert_eq!((rows[0]["project"].as_str(), rows[0]["scope"].as_str()), (Some("hush"), Some("dev")), "where the plugin belongs, for the reader's veil");
    assert_eq!(keyed[0], ("avatar".into(), "home".into(), json!(["art"])));
    assert_eq!(keyed[1], ("music".into(), "home".into(), json!([])), "two plugins' `home` pages are two bindings");
    assert_eq!((rows[2]["source"].as_str(), rows[2]["link"].as_str()), (Some("service"), Some("https://nexus.example/p/trilium/trilium/")), "the vault's public page is a service site");
}
