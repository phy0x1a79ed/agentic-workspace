//! The source interface inside kb. search parses the query once, embeds its text once when a
//! named source takes vectors, and asks each named source in parallel. Each source answers from
//! its own LanceDB database and applies the caller's sight itself.

pub mod approval;

use awm_index::fields::Fields;
use awm_index::grammar::{SourceFilter, Text};
use awm_index::sql::{Mark, Veil};
use awm_sight::Sight;
use futures_util::future::BoxFuture;
use serde_json::{Map, Value};

/// The node that keeps a copy of every other node's journal: the one whose role is `standby`.
pub fn cache_node(edges: &awm_plugin_sdk::config::EdgeList) -> Option<String> {
    edges.nodes.iter().find(|(_, n)| n.role == "standby").map(|(name, _)| name.clone())
}

/// Who asks, and what the private marks hide from them.
#[derive(Debug, Clone, Default)]
pub struct Reader {
    /// The node a caller on another node asks from.
    pub node: Option<String>,
    /// The calling session, for read records. `None` for a peer or a plain shell.
    pub session: Option<String>,
    /// The calling session's name, as the gateway stamps it, for a local caller only.
    pub name: Option<String>,
    pub sight: Sight,
}

/// The index filter that keeps a caller to what its sight allows.
pub fn veil(sight: &Sight) -> Veil {
    match sight.marks() {
        _ if sight.is_open() => Veil::None,
        None => Veil::Unreadable,
        Some(marks) => Veil::Marks { marks: marks.iter().map(|m| Mark { project: m.project.clone(), scope: m.scope.clone() }).collect(), tags: None },
    }
}

/// What a source is asked for one query.
#[derive(Debug, Clone)]
pub struct Ask {
    /// The parsed text, or `None` for a query by fields alone.
    pub text: Option<Text>,
    /// The source's filter and sort, validated against its fields.
    pub source: SourceFilter,
    pub max: usize,
    /// The query text's vector, when the source takes vectors and the model is loaded.
    pub vector: Option<Vec<f32>>,
    pub reader: Reader,
}

/// A source's refusal or failure. search shows it in that source's section only.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceError(pub String);

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SourceError {}

impl SourceError {
    pub fn of(e: impl std::fmt::Display) -> Self {
        SourceError(e.to_string())
    }
}

/// One of kb's databases as search sees it.
pub trait Source: Send + Sync {
    /// The name a query uses, such as `journals`.
    fn name(&self) -> &str;
    /// The filter a query that names no source applies to this one, or `None` when such a query
    /// skips it.
    fn default(&self) -> Option<Value>;
    /// The declared fields, and the fields each hit carries.
    fn fields(&self) -> (&Fields, &[String]);
    /// Whether the source ranks by vectors, so search embeds the text for it.
    fn takes_vectors(&self) -> bool;
    /// Whether search asks the source only for a trusted caller on this node, as for a tool
    /// the trust gate refuses whole below trusted.
    fn trusted_only(&self) -> bool {
        false
    }
    /// `{exact, related?}` for one ask.
    fn query(&self, ask: Ask) -> BoxFuture<'_, Result<Value, SourceError>>;
    /// One document whole, or `None` when it is absent or hidden from the reader.
    fn get<'a>(&'a self, id: &'a str, reader: &'a Reader) -> BoxFuture<'a, Result<Option<Map<String, Value>>, SourceError>>;
    /// The source's own counts and state, for `search status`.
    fn status(&self) -> BoxFuture<'_, Value>;
}
