//! The `journals` search source: what search asks in process, and what the `journal_query`
//! and `journal_get` verbs answer over the hub.
//!
//! search ranks threads, as the Python archive did: a thread's first post with a body, tagged
//! journal, message or precedent and not folded, holds the thread's text. A filter that names a
//! kind tag, such as `brief`, lifts the kind clause. `journal_query` ranks posts: every post
//! with a body, comments included, so a caller such as scopes finds the brief in force.
//!
//! The `tag` field holds tag ids. A filter names tags, and the marks name projects, so both are
//! turned into ids here. Every answer applies the caller's sight and says so with `veiled: true`.

use awm_index::grammar::{parse_source, parse_text, SourceFilter, Text};
use awm_index::sql::Veil;
use awm_embed::Embedder;
use awm_index::{Answer, Fields, Index};
use awm_kb_source::{Ask as SourceAsk, Reader, Source, SourceError};
use awm_pycompat::pystr::norm;
use awm_sight::Sight;
use futures_util::future::BoxFuture;
use serde_json::{json, Map, Value};

use crate::posts::{and, has_tag, Names};
use crate::schema::{FOLDED, INDEXED_TAGS, KIND_TAGS, MIGRATED_PREFIX};
use crate::{Fail, Journals, Result};

/// What an answer ranks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Thread first posts, as search and `fetch` with a query rank them.
    Threads,
    /// Every post with a body, as `journal_query` ranks them.
    Posts,
}

fn tag_value(v: &Value, ids: &dyn Fn(&str) -> Option<String>, seen: &mut Vec<String>) -> Value {
    match v {
        Value::String(s) => match ids(s) {
            Some(id) => {
                seen.push(id.clone());
                Value::String(id)
            }
            None => v.clone(),
        },
        Value::Array(a) => Value::Array(a.iter().map(|x| tag_value(x, ids, seen)).collect()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), tag_value(x, ids, seen))).collect()),
        other => other.clone(),
    }
}

/// The filter with each tag name turned into its id; returns the ids it named and whether it
/// names `tag` at all.
fn tag_ids(filter: &Map<String, Value>, ids: &dyn Fn(&str) -> Option<String>, seen: &mut Vec<String>, named: &mut bool) -> Map<String, Value> {
    filter
        .iter()
        .map(|(k, v)| {
            let v = match k.as_str() {
                "tag" => {
                    *named = true;
                    tag_value(v, ids, seen)
                }
                "$and" | "$or" | "$nor" => Value::Array(
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .map(|x| match x {
                            Value::Object(m) => Value::Object(tag_ids(m, ids, seen, named)),
                            o => o.clone(),
                        })
                        .collect(),
                ),
                _ => v.clone(),
            };
            (k.clone(), v)
        })
        .collect()
}

fn kind(id: &str) -> bool {
    KIND_TAGS.contains(&id) || id.starts_with(MIGRATED_PREFIX)
}

fn any_tag(ids: &[&str]) -> String {
    format!("({})", ids.iter().map(|t| has_tag(t)).collect::<Vec<_>>().join(" OR "))
}

/// A verb's `query`, `filter` and `max`.
pub(crate) fn parse_ask(args: &Value, fields: &Fields) -> Result<(Option<Text>, SourceFilter, usize)> {
    let bad = |e: awm_index::QueryError| Fail::value(e.0);
    let given = |k: &str| args.get(k).filter(|v| !v.is_null());
    let text = given("query").map(parse_text).transpose().map_err(bad)?;
    let source = parse_source(args.get("filter").unwrap_or(&json!({})), fields, "journals", "query.journals").map_err(bad)?;
    let max = given("max").map(awm_index::grammar::parse_max).transpose().map_err(bad)?;
    Ok((text, source, max.unwrap_or(awm_index::grammar::DEFAULT_MAX)))
}

/// One journal's posts as a search reads them: this node's own, or a copy of another node's.
pub(crate) struct Shelf<'a> {
    pub index: &'a Index,
    /// The names of the tags its posts carry.
    pub names: &'a Names,
    pub embedder: Option<&'a dyn Embedder>,
}

impl Shelf<'_> {
    /// The caller's veil with the tag clause as ids: each tag named for a private project.
    fn veil_ids(&self, sight: &Sight) -> Veil {
        match awm_kb_source::veil(sight) {
            Veil::Marks { marks, .. } => {
                let mut ids: Vec<String> = self.names.iter().filter(|(_, n)| sight.hides_tag(n)).map(|(i, _)| i.clone()).collect();
                ids.sort();
                Veil::Marks { marks, tags: Some(ids) }
            }
            other => other,
        }
    }

    /// `{exact, related?}` for one ask of this source.
    pub async fn answer(&self, text: Option<&Text>, source: &SourceFilter, sight: &Sight, max: usize, vector: Option<Vec<f32>>, scope: Scope) -> Result<Answer> {
        let lower: std::collections::HashMap<String, String> = self.names.iter().map(|(i, n)| (n.to_lowercase(), i.clone())).collect();
        let lookup = |n: &str| lower.get(&norm(n)).cloned();
        let (mut seen, mut named) = (Vec::new(), false);
        let filter = tag_ids(&source.filter, &lookup, &mut seen, &mut named);
        let source = SourceFilter { filter, sort: source.sort.clone() };
        let veil = self.veil_ids(sight);
        let vector = match (vector, text.and_then(|t| t.about.as_deref()), self.embedder) {
            (Some(v), _, _) => Some(v),
            (None, Some(about), Some(e)) => e.encode(&[about]).ok().and_then(|mut v| v.pop()),
            _ => None,
        };
        let mut ask = awm_index::Ask::new(&self.index.spec.fields, text, &source, &veil, max, vector).map_err(|e| Fail::value(e.0))?;
        let mut parts = vec![ask.cond.clone(), format!("NOT {}", has_tag(FOLDED))];
        let mut entry_only = vec!["body != ''".to_string()];
        match scope {
            Scope::Threads => {
                entry_only.push("thread IS NULL".into());
                if !seen.iter().any(|t| kind(t)) {
                    parts.push(any_tag(&INDEXED_TAGS));
                }
            }
            Scope::Posts => {
                if !named {
                    parts.push(any_tag(&INDEXED_TAGS));
                }
            }
        }
        ask.chunk_cond = Some(and(&parts));
        parts.extend(entry_only);
        ask.cond = and(&parts);
        Ok(self.index.answer(&ask).await?)
    }

    /// One post as a search document, or None when it is absent or hidden from the caller.
    pub async fn document(&self, id: &str, sight: &Sight) -> Result<Option<Map<String, Value>>> {
        let cond = awm_index::sql::veil_sql(&self.index.spec.fields, &self.veil_ids(sight));
        let Some(doc) = self.index.document(id, &cond).await? else { return Ok(None) };
        let mut out = Map::new();
        out.insert("id".into(), json!(id));
        for k in ["title", "text", "ts", "project", "scope", "replies_to"] {
            if let Some(v) = doc.get(k).filter(|v| !(v.is_null() || v.as_str() == Some("") || v.as_array().is_some_and(Vec::is_empty))) {
                out.insert(k.into(), v.clone());
            }
        }
        let ids = doc.get("tag").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        let mut tags: Vec<&String> = ids.filter_map(|t| self.names.get(t)).collect();
        tags.sort_by_key(|n| n.to_lowercase());
        tags.dedup();
        if !tags.is_empty() {
            out.insert("tag".into(), json!(tags));
        }
        Ok(Some(out))
    }
}

impl Journals {
    /// What a search's reader may see here: everything when it occupies a standing seat.
    async fn reader_sight(&self, reader: &Reader) -> Sight {
        if reader.node.is_none() && self.standing(reader.name.as_deref(), reader.session.as_deref()).await { Sight::service() } else { reader.sight.clone() }
    }

    /// `{exact, related?}` for one ask of this node's journal.
    pub async fn answer(&self, text: Option<&Text>, source: &SourceFilter, sight: &Sight, max: usize, vector: Option<Vec<f32>>, scope: Scope) -> Result<Answer> {
        let (names, embedder) = (self.tag_names()?, self.embedder());
        Shelf { index: &self.index, names: &names, embedder: embedder.as_deref() }.answer(text, source, sight, max, vector, scope).await
    }

    /// The `journal_query` verb: the search grammar's `query` text and the journals filter.
    pub async fn query_verb(&self, args: &Value, sight: &Sight) -> Result<Value> {
        let (text, source, max) = parse_ask(args, &self.index.spec.fields)?;
        let answer = self.answer(text.as_ref(), &source, sight, max, None, Scope::Posts).await?;
        let mut out = answer.to_json();
        let ids: Vec<String> = answer.exact.iter().chain(answer.related.iter().flatten()).filter_map(|h| h["id"].as_str().map(str::to_string)).collect();
        let posts = self.posts_by_id(&ids).await?;
        for section in ["exact", "related"] {
            if let Some(hits) = out.get_mut(section).and_then(Value::as_array_mut) {
                for h in hits {
                    if let Some(p) = h["id"].as_str().and_then(|i| posts.get(i)) {
                        h["project"] = json!(p.project);
                        h["scope"] = json!(p.scope);
                    }
                }
            }
        }
        out["veiled"] = json!(true);
        Ok(out)
    }

    /// One post as a search document, recorded as opened by `session`.
    pub async fn document(&self, id: &str, sight: &Sight, session: Option<&str>) -> Result<Option<Map<String, Value>>> {
        let names = self.tag_names()?;
        let doc = Shelf { index: &self.index, names: &names, embedder: None }.document(id, sight).await?;
        if let (Some(_), Some(_)) = (&doc, session) {
            self.record_reads(session, self.get_post(id).await?.as_slice(), true)?;
        }
        Ok(doc)
    }

    /// Counts for `search status`.
    pub async fn source_status(&self) -> Value {
        let posts = self.index.count(None).await.unwrap_or(0);
        let waiting = self.index.count(Some("_chunked IS NULL")).await.unwrap_or(0);
        let sections: Vec<String> = self.index.sections().iter().map(|s| s.key.clone()).collect();
        json!({"posts": posts, "waiting": waiting, "sections": sections, "cutover": self.cutover.to_json()})
    }
}

impl Source for Journals {
    fn name(&self) -> &str {
        crate::posts::SOURCE
    }

    fn default(&self) -> Option<Value> {
        Some(json!({}))
    }

    fn fields(&self) -> (&Fields, &[String]) {
        (&self.index.spec.fields, &self.index.spec.hit)
    }

    fn takes_vectors(&self) -> bool {
        true
    }

    fn query(&self, ask: SourceAsk) -> BoxFuture<'_, Result<Value, SourceError>> {
        Box::pin(async move {
            let sight = self.reader_sight(&ask.reader).await;
            let answer = self
                .answer(ask.text.as_ref(), &ask.source, &sight, ask.max, ask.vector, Scope::Threads)
                .await
                .map_err(|e| SourceError(e.message))?;
            let mut out = answer.to_json();
            out["veiled"] = json!(true);
            Ok(out)
        })
    }

    fn get<'a>(&'a self, id: &'a str, reader: &'a Reader) -> BoxFuture<'a, Result<Option<Map<String, Value>>, SourceError>> {
        Box::pin(async move { self.document(id, &self.reader_sight(reader).await, reader.session.as_deref()).await.map_err(|e| SourceError(e.message)) })
    }

    fn status(&self) -> BoxFuture<'_, Value> {
        Box::pin(self.source_status())
    }
}
