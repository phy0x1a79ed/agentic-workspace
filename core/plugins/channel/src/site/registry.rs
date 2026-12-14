//! The bindings one node's front serves, in `services/sites/sites.db`.
//!
//! A binding is keyed by its owner and its name, never the bare name: two owners may each bind
//! `home`. A live address is unique on its front. A closed binding keeps its row, marked revoked,
//! so `get` can say it was closed; its address is free again.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, Row};
use serde_json::{json, Value};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS bindings (
    owner    TEXT NOT NULL,
    name     TEXT NOT NULL,
    display  TEXT NOT NULL,
    front    TEXT NOT NULL,
    address  TEXT NOT NULL,
    hashed   INTEGER NOT NULL,
    source   TEXT NOT NULL,
    target   TEXT NOT NULL DEFAULT '',
    access   TEXT NOT NULL,
    key      TEXT,
    room     TEXT,
    visitors TEXT NOT NULL DEFAULT '[]',
    expires  REAL,
    revoked  INTEGER NOT NULL DEFAULT 0,
    created  REAL NOT NULL,
    updated  REAL NOT NULL,
    PRIMARY KEY (owner, name)
);
CREATE UNIQUE INDEX IF NOT EXISTS live_address ON bindings (front, address) WHERE revoked = 0;
";

macro_rules! names {
    ($ty:ident { $($v:ident = $s:literal),* $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $ty { $($v),* }
        impl $ty {
            pub const ALL: &'static [&'static str] = &[$($s),*];
            pub fn as_str(self) -> &'static str {
                match self { $($ty::$v => $s),* }
            }
            pub fn parse(s: &str) -> Option<Self> {
                match s { $($s => Some($ty::$v),)* _ => None }
            }
        }
    };
}

names!(Source { Static = "static", Folder = "folder", File = "file", Service = "service" });
names!(Access { Tony = "tony", Members = "members", Link = "link", Password = "password", Visitor = "visitor", Room = "room", Open = "open" });

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub owner: String,
    pub name: String,
    pub display: String,
    pub front: String,
    pub address: String,
    /// A random address, unlisted, as opposed to one the owner chose.
    pub hashed: bool,
    pub source: Source,
    /// A file source's path, or a service source's port or gateway path.
    pub target: String,
    pub access: Access,
    /// The key a link-access page is sealed under, which its link carries after `#`.
    pub key: Option<String>,
    /// The room whose link key opens a room-access site.
    pub room: Option<String>,
    pub visitors: Vec<String>,
    pub expires: Option<f64>,
    pub revoked: bool,
    pub created: f64,
    pub updated: f64,
}

impl Binding {
    pub fn live(&self, now: f64) -> bool {
        !self.revoked && self.expires.is_none_or(|e| e > now)
    }

    pub fn state(&self, now: f64) -> &'static str {
        if self.revoked {
            "revoked"
        } else if !self.live(now) {
            "expired"
        } else {
            "live"
        }
    }

    fn of(r: &Row<'_>) -> rusqlite::Result<Binding> {
        let text = |i: usize| r.get::<_, String>(i);
        let bad = |i: usize, what: &str| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, format!("unknown {what}").into());
        Ok(Binding {
            owner: text(0)?,
            name: text(1)?,
            display: text(2)?,
            front: text(3)?,
            address: text(4)?,
            hashed: r.get::<_, i64>(5)? != 0,
            source: Source::parse(&text(6)?).ok_or_else(|| bad(6, "source"))?,
            target: text(7)?,
            access: Access::parse(&text(8)?).ok_or_else(|| bad(8, "access"))?,
            key: r.get(9)?,
            room: r.get(10)?,
            visitors: serde_json::from_str(&text(11)?).unwrap_or_default(),
            expires: r.get(12)?,
            revoked: r.get::<_, i64>(13)? != 0,
            created: r.get(14)?,
            updated: r.get(15)?,
        })
    }

    /// The row as `list` and `get` show it, before the front adds its link.
    pub fn view(&self, now: f64) -> Value {
        json!({
            "owner": self.owner, "name": self.name, "display": self.display, "front": self.front,
            "address": self.address, "hashed": self.hashed, "source": self.source.as_str(), "target": self.target,
            "access": self.access.as_str(), "room": self.room, "visitors": self.visitors, "expires": self.expires,
            "state": self.state(now), "created": self.created, "updated": self.updated,
        })
    }
}

/// Why a binding could not be written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Clash {
    #[error("you already have a site named {0:?}; patch it, or close it first")]
    Name(String),
    #[error("the address {0:?} is taken on this front")]
    Address(String),
    #[error("the site registry failed: {0}")]
    Db(String),
}

pub struct Registry {
    db: Mutex<Connection>,
}

const COLUMNS: &str = "owner, name, display, front, address, hashed, source, target, access, key, room, visitors, expires, revoked, created, updated";

impl Registry {
    pub fn open(path: &Path) -> anyhow::Result<Registry> {
        let db = crate::db::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.execute_batch(SCHEMA)?;
        Ok(Registry { db: Mutex::new(db) })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn rows(&self, sql: &str, args: impl rusqlite::Params) -> Vec<Binding> {
        let db = self.conn();
        let Ok(mut st) = db.prepare(&format!("SELECT {COLUMNS} FROM bindings {sql}")) else { return vec![] };
        st.query_map(args, Binding::of).map(|rows| rows.filter_map(Result::ok).collect()).unwrap_or_default()
    }

    pub fn get(&self, owner: &str, name: &str) -> Option<Binding> {
        self.rows("WHERE owner = ?1 AND name = ?2", params![owner, name]).pop()
    }

    /// The live binding at `address` on `front`, expired or not.
    pub fn at(&self, front: &str, address: &str) -> Option<Binding> {
        self.rows("WHERE front = ?1 AND address = ?2 AND revoked = 0", params![front, address]).pop()
    }

    /// Every binding that is not revoked, oldest first.
    pub fn open_bindings(&self) -> Vec<Binding> {
        self.rows("WHERE revoked = 0 ORDER BY created", [])
    }

    /// A new binding. A revoked one of the same owner and name gives way to it.
    pub fn insert(&self, b: &Binding) -> Result<(), Clash> {
        if self.get(&b.owner, &b.name).is_some_and(|old| !old.revoked) {
            return Err(Clash::Name(b.name.clone()));
        }
        self.check_address(b)?;
        self.write(b)
    }

    /// Rewrite a binding in place, address included.
    pub fn update(&self, b: &Binding) -> Result<(), Clash> {
        self.check_address(b)?;
        self.write(b)
    }

    fn check_address(&self, b: &Binding) -> Result<(), Clash> {
        match self.at(&b.front, &b.address) {
            Some(other) if other.owner != b.owner || other.name != b.name => Err(Clash::Address(b.address.clone())),
            _ => Ok(()),
        }
    }

    fn write(&self, b: &Binding) -> Result<(), Clash> {
        let visitors = serde_json::to_string(&b.visitors).unwrap_or_else(|_| "[]".into());
        self.conn()
            .execute(
                &format!("INSERT OR REPLACE INTO bindings ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"),
                params![
                    b.owner, b.name, b.display, b.front, b.address, b.hashed as i64, b.source.as_str(), b.target, b.access.as_str(),
                    b.key, b.room, visitors, b.expires, b.revoked as i64, b.created, b.updated
                ],
            )
            .map(|_| ())
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => Clash::Address(b.address.clone()),
                e => Clash::Db(e.to_string()),
            })
    }

    pub fn revoke(&self, owner: &str, name: &str, now: f64) -> rusqlite::Result<bool> {
        self.conn().execute("UPDATE bindings SET revoked = 1, updated = ?3 WHERE owner = ?1 AND name = ?2 AND revoked = 0", params![owner, name, now]).map(|n| n > 0)
    }
}
