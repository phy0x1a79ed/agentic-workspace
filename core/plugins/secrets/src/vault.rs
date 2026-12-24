//! One shared place of the vault, read through Bitwarden's own client `bw`. Each place is an
//! organization with its own keys and its own vault user, so a leak of one user's keys leaves
//! the other place closed. Tony's private vault has no user here.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// The secretary uses it with no tap.
    Everyday,
    /// Every use needs Tony's passkey.
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Login,
    Card,
}

/// An item as an agent may see it, plus the id and revision the desk keys its records by.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub kind: Kind,
    pub level: Level,
    /// The hosts of a login's saved addresses.
    pub hosts: Vec<String>,
}

/// One use's secret. It has no Debug, so no log line can print it.
pub struct Secret(pub Value);

pub trait Vault: Send + Sync {
    fn items(&self) -> BoxFuture<'_, Result<Vec<Item>, String>>;
    /// The secret as the last `items` found it.
    fn secret<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Secret, String>>;
}

/// The item of one `bw` row, or None for a kind no agent uses, such as a note.
pub fn item_of(row: &Value, level: Level) -> Option<Item> {
    let kind = match row["type"].as_i64()? {
        1 => Kind::Login,
        3 => Kind::Card,
        _ => return None,
    };
    let host = |u: &Value| url::Url::parse(u["uri"].as_str()?).ok()?.host_str().map(str::to_string);
    Some(Item {
        id: row["id"].as_str()?.into(),
        revision: row["revisionDate"].as_str().unwrap_or_default().into(),
        name: row["name"].as_str()?.into(),
        kind,
        // A card asks in every place.
        level: if kind == Kind::Card { Level::Ask } else { level },
        hosts: row["login"]["uris"].as_array().into_iter().flatten().filter_map(host).collect(),
    })
}

/// The fields a fill needs, out of one `bw get item` answer.
pub fn secret_of(row: &Value) -> Result<Secret, String> {
    match row["type"].as_i64() {
        Some(1) => {
            let (user, pass) = (row["login"]["username"].as_str().unwrap_or_default(), row["login"]["password"].as_str().unwrap_or_default());
            if pass.is_empty() {
                return Err("that login holds no password".into());
            }
            Ok(Secret(json!({"username": user, "password": pass})))
        }
        Some(3) => {
            let c = &row["card"];
            Ok(Secret(json!({"holder": c["cardholderName"], "number": c["number"], "exp_month": c["expMonth"], "exp_year": c["expYear"], "code": c["code"]})))
        }
        _ => Err("that item is neither a login nor a card".into()),
    }
}

pub struct Bw {
    level: Level,
    bw: PathBuf,
    server: String,
    data: PathBuf,
    /// The unlocked session's key. The lock also keeps two runs of `bw` off one data folder.
    session: Mutex<Option<String>>,
}

impl Bw {
    pub fn new(level: Level, cfg: &Config, dir: &Path) -> Bw {
        let name = if level == Level::Everyday { "everyday" } else { "ask" };
        Bw { level, bw: cfg.bw.clone(), server: cfg.server.clone(), data: dir.join("bw").join(name), session: Mutex::default() }
    }

    fn credential(&self, what: &str) -> Result<String, String> {
        let name = format!("AWM_SECRETS_{}_{what}", if self.level == Level::Everyday { "EVERYDAY" } else { "ASK" });
        awm_plugin_sdk::config::secret(&name).ok_or_else(|| format!("{name} is not set"))
    }

    /// Run `bw`. Its error text names no secret, because every secret travels in the environment.
    async fn run(&self, args: &[&str], env: &[(&str, String)]) -> Result<String, String> {
        let work = tokio::process::Command::new(&self.bw)
            .args(args)
            .arg("--nointeraction")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.data)
            .env("BITWARDENCLI_APPDATA_DIR", &self.data)
            .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(Duration::from_secs(45), work).await.map_err(|_| format!("bw {} ran past 45 s", args[0]))?.map_err(|e| format!("bw: {e}"))?;
        if !out.status.success() {
            return Err(format!("bw {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()));
        }
        String::from_utf8(out.stdout).map_err(|_| format!("bw {} answered no text", args[0]))
    }

    async fn unlock(&self) -> Result<String, String> {
        std::fs::create_dir_all(&self.data).map_err(|e| format!("{}: {e}", self.data.display()))?;
        let status: Value = serde_json::from_str(self.run(&["status"], &[]).await?.trim()).unwrap_or(Value::Null);
        if status["status"] == "unauthenticated" {
            self.run(&["config", "server", &self.server], &[]).await?;
            self.run(&["login", "--apikey"], &[("BW_CLIENTID", self.credential("CLIENT_ID")?), ("BW_CLIENTSECRET", self.credential("CLIENT_SECRET")?)]).await?;
        }
        Ok(self.run(&["unlock", "--passwordenv", "BW_PASSWORD", "--raw"], &[("BW_PASSWORD", self.credential("PASSWORD")?)]).await?.trim().to_string())
    }

    /// Run a reading command, after a `sync` when asked. A session that no longer opens the vault is unlocked again once.
    async fn read(&self, sync: bool, args: &[&str]) -> Result<Value, String> {
        let mut held = self.session.lock().await;
        for fresh in [false, true] {
            if held.is_none() || fresh {
                *held = Some(self.unlock().await?);
            }
            let env = [("BW_SESSION", held.clone().unwrap_or_default())];
            let synced = if sync { self.run(&["sync"], &env).await.map(|_| ()) } else { Ok(()) };
            let got = match synced {
                Ok(()) => self.run(args, &env).await,
                Err(e) => Err(e),
            };
            match got {
                Ok(text) => return serde_json::from_str(&text).map_err(|_| format!("bw {} answered no JSON", args[0])),
                Err(e) if fresh => return Err(e),
                Err(_) => {}
            }
        }
        unreachable!("the second pass returns")
    }
}

impl Vault for Bw {
    fn items(&self) -> BoxFuture<'_, Result<Vec<Item>, String>> {
        Box::pin(async move { Ok(self.read(true, &["list", "items"]).await?.as_array().into_iter().flatten().filter_map(|r| item_of(r, self.level)).collect()) })
    }

    fn secret<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Secret, String>> {
        Box::pin(async move { secret_of(&self.read(false, &["get", "item", id]).await?) })
    }
}
