//! The property vocabulary that every entry and provider shares, merged by union. Its consumable
//! keys name what an offer's `resources` count instead of what a type describes: the seeded ones
//! live in code, the ones added at run time in a file of their own beside the vocabulary, so the
//! vocabulary file keeps the shape every build reads. The scoring presets are kept the same way:
//! the seeded ones in code, the added ones in `presets.json`. The ready images are in `images.json`.

use crate::{PropSet, Resources, VocabArgs};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Property {
    pub description: String,
    /// `None` accepts any value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    /// Unix milliseconds of the description's last change; the newer description wins a merge.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub updated: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

pub type Properties = BTreeMap<String, Property>;

/// A named set of weights over the scoring axes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub description: String,
    pub weights: BTreeMap<String, f64>,
    /// Unix milliseconds of its last change; the newer one wins a merge.
    #[serde(default)]
    pub updated: u64,
}

/// A container image that offers name instead of spelling out its address.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub description: String,
    pub container: String,
    /// Unix milliseconds of its last change; the newer one wins a merge.
    #[serde(default)]
    pub updated: u64,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn seeded_presets() -> BTreeMap<String, Preset> {
    use crate::scoring::{SEED, TIME, UTILIZATION};
    SEED.iter()
        .map(|(name, description, w)| {
            let weights = [TIME, UTILIZATION].iter().zip(w).map(|(a, v)| (a.to_string(), *v)).collect();
            (name.to_string(), Preset { description: description.to_string(), weights, updated: 0 })
        })
        .collect()
}

#[derive(Debug, Default)]
pub struct Vocab {
    keys: Properties,
    /// Keys marked consumable at run time. A mark stays for good.
    marked: BTreeSet<String>,
    /// Presets added at run time.
    presets: BTreeMap<String, Preset>,
    images: BTreeMap<String, Image>,
    file: Option<PathBuf>,
}

const SEED: [(&str, &str); 5] = [
    ("db", "name of a reference database or sequence collection, e.g. uniref50"),
    ("release", "version or date of a database release, e.g. 2024_01"),
    ("tool", "software the material belongs to or was made by"),
    ("version", "version of the tool or dataset"),
    ("format", "file format, e.g. fasta"),
];

const CONSUMABLES: [(&str, &str); 3] = [
    ("cpus", "cpu cores"),
    ("mem_mb", "memory in MB"),
    ("gpu", "GPU devices"),
];

/// Names an error offers.
const SUGGEST: usize = 3;

impl Vocab {
    pub fn seeded() -> Vocab {
        let keys = SEED.iter().chain(&CONSUMABLES).map(|(k, d)| (k.to_string(), Property { description: d.to_string(), values: None, updated: 0 })).collect();
        Vocab { keys, ..Vocab::default() }
    }

    /// Loads `file`, and the consumable marks beside it, over the seed (its keys win), and saves
    /// every later change there.
    pub fn keep(&mut self, file: PathBuf) -> std::io::Result<()> {
        if let Some(keys) = read_json::<Properties>(&file)? {
            self.keys.extend(keys);
        }
        self.marked.extend(read_json::<BTreeSet<String>>(&marks_file(&file))?.unwrap_or_default());
        self.presets.extend(read_json::<BTreeMap<String, Preset>>(&presets_file(&file))?.unwrap_or_default());
        self.images.extend(read_json::<BTreeMap<String, Image>>(&images_file(&file))?.unwrap_or_default());
        self.file = Some(file);
        Ok(())
    }

    pub fn list(&self) -> Value {
        let consumables: Vec<&String> = self.keys.keys().filter(|k| self.is_consumable(k)).collect();
        let mut presets = seeded_presets();
        presets.extend(self.presets.clone());
        json!({ "properties": self.keys, "consumables": consumables, "presets": presets, "images": self.images })
    }

    /// The whole vocabulary as one entry or provider sends it to another.
    pub fn args(&self) -> VocabArgs {
        VocabArgs { properties: self.keys.clone(), consumables: self.marked.clone(), presets: self.presets.clone(), images: self.images.clone() }
    }

    /// The weights of preset `name`, seeded or added.
    pub fn preset(&self, name: &str) -> Option<BTreeMap<String, f64>> {
        self.presets.get(name).cloned().or_else(|| seeded_presets().remove(name)).map(|p| p.weights)
    }

    /// Adds preset `name`, or replaces one added before; a seeded preset stays as it is.
    pub fn add_preset(&mut self, name: &str, description: &str, weights: BTreeMap<String, f64>) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(format!("preset name {name:?} must be one word"));
        }
        if seeded_presets().contains_key(name) {
            return Err(format!("{name} is a seeded preset; add yours under another name"));
        }
        check_weights(&weights)?;
        self.presets.insert(name.into(), Preset { description: description.into(), weights, updated: now_ms() });
        self.save()
    }

    /// Names the image at `container`, or points a name added before at another one.
    pub fn add_image(&mut self, name: &str, description: &str, container: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.contains(|c: char| c.is_whitespace() || c == ':' || c == '/') {
            return Err(format!("image name {name:?} must be one word with no ':' or '/'"));
        }
        if !container.contains("://") {
            return Err(format!("container {container:?} must be a full address such as docker://quay.io/org/name:1.0"));
        }
        self.images.insert(name.into(), Image { description: description.into(), container: container.into(), updated: now_ms() });
        self.save()
    }

    pub fn keys(&self) -> &Properties {
        &self.keys
    }

    pub fn is_consumable(&self, key: &str) -> bool {
        CONSUMABLES.iter().any(|c| c.0 == key) || self.marked.contains(key)
    }

    /// Joins `other` in: keys, values and consumable marks by union, a list closes an open key,
    /// the newer description wins. Returns whether anything changed.
    pub fn merge(&mut self, other: &VocabArgs) -> Result<bool, String> {
        let before = (self.keys.clone(), self.marked.clone(), self.presets.clone(), self.images.clone());
        for (name, theirs) in &other.presets {
            let newer = self.presets.get(name).is_none_or(|mine| (theirs.updated, &theirs.description) > (mine.updated, &mine.description));
            if newer && !seeded_presets().contains_key(name) && check_weights(&theirs.weights).is_ok() {
                self.presets.insert(name.clone(), theirs.clone());
            }
        }
        for (name, theirs) in &other.images {
            if self.images.get(name).is_none_or(|mine| (theirs.updated, &theirs.container) > (mine.updated, &mine.container)) {
                self.images.insert(name.clone(), theirs.clone());
            }
        }
        self.marked.extend(other.consumables.iter().filter(|k| !CONSUMABLES.iter().any(|c| c.0 == k.as_str())).cloned());
        for (k, theirs) in &other.properties {
            let Some(mine) = self.keys.get_mut(k) else {
                self.keys.insert(k.clone(), theirs.clone());
                continue;
            };
            if (theirs.updated, &theirs.description) > (mine.updated, &mine.description) {
                mine.description = theirs.description.clone();
                mine.updated = theirs.updated;
            }
            if let Some(vs) = &theirs.values {
                let list = mine.values.get_or_insert_with(Vec::new);
                list.extend(vs.iter().filter(|v| !list.contains(v)).cloned().collect::<Vec<_>>());
                list.sort();
            }
        }
        if (&self.keys, &self.marked, &self.presets, &self.images) == (&before.0, &before.1, &before.2, &before.3) {
            return Ok(false);
        }
        self.save().map(|()| true)
    }

    /// Adds `name` or extends it: the description is replaced, `values` join the allowed list, and
    /// `consumable` marks it a consumable for good.
    pub fn add(&mut self, name: &str, description: &str, values: Option<&[String]>, consumable: bool) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(format!("property name {name:?} must be one word"));
        }
        if consumable && !self.is_consumable(name) {
            self.marked.insert(name.to_string());
        }
        let prop = self.keys.entry(name.to_string()).or_insert_with(|| Property { description: String::new(), values: None, updated: 0 });
        prop.description = description.to_string();
        prop.updated = now_ms();
        if let Some(vs) = values {
            let list = prop.values.get_or_insert_with(Vec::new);
            for v in vs.iter().map(|v| v.trim().to_lowercase()).filter(|v| !v.is_empty()) {
                if !list.contains(&v) {
                    list.push(v);
                }
            }
            list.sort();
        }
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        let write = |path: &Path, bytes: Vec<u8>| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, path)
        };
        let all = || -> std::io::Result<()> {
            write(file, serde_json::to_vec_pretty(&self.keys)?)?;
            write(&marks_file(file), serde_json::to_vec_pretty(&self.marked)?)?;
            write(&presets_file(file), serde_json::to_vec_pretty(&self.presets)?)?;
            write(&images_file(file), serde_json::to_vec_pretty(&self.images)?)
        };
        all().map_err(|e| format!("vocabulary saved in memory only: {}: {e}", file.display()))
    }

    /// Accepts a type whose keys are known and whose values are lowercase and in their key's list.
    pub fn check(&self, ty: &PropSet) -> Result<(), String> {
        for (k, v) in ty {
            let Some(prop) = self.keys.get(k).filter(|_| !self.is_consumable(k)) else {
                return Err(format!("unknown property {k:?}; closest known: {}; see `properties`, add with `property_add`", self.closest(k, self.names(false))));
            };
            if *v != v.to_lowercase() {
                return Err(format!("property {k}={v:?} must be lowercase"));
            }
            if let Some(list) = prop.values.as_ref().filter(|l| !l.contains(v)) {
                return Err(format!("{v:?} is not a value of {k}; closest allowed: {}; extend with `property_add`", self.closest(v, list.iter())));
            }
        }
        Ok(())
    }

    /// Accepts resources that count only consumable keys.
    pub fn check_resources(&self, res: &Resources) -> Result<(), String> {
        match res.0.keys().find(|k| !(self.keys.contains_key(*k) && self.is_consumable(k))) {
            Some(k) => Err(format!(
                "unknown consumable {k:?}; closest known: {}; see `properties`, add with `property_add` and consumable true",
                self.closest(k, self.names(true))
            )),
            None => Ok(()),
        }
    }

    fn names(&self, consumable: bool) -> impl Iterator<Item = &String> {
        self.keys.keys().filter(move |k| self.is_consumable(k) == consumable)
    }

    fn closest<'a>(&self, word: &str, names: impl Iterator<Item = &'a String>) -> String {
        let mut by: Vec<(usize, &String)> = names.map(|n| (edit_distance(word, n), n)).collect();
        by.sort();
        by.iter().take(SUGGEST).map(|(_, n)| format!("{n:?}")).collect::<Vec<_>>().join(", ")
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diag = std::mem::replace(&mut row[0], i + 1);
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j] + 1).min(row[j + 1] + 1).min(diag + usize::from(ca != *cb));
            diag = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

/// Accepts weights that name only scoring axes, each finite and not negative.
pub fn check_weights(weights: &BTreeMap<String, f64>) -> Result<(), String> {
    use crate::scoring::AXES;
    for (axis, w) in weights {
        if !AXES.contains(&axis.as_str()) {
            return Err(format!("unknown scoring axis {axis:?}; the axes are {}", AXES.join(", ")));
        }
        if !w.is_finite() || *w < 0.0 {
            return Err(format!("weight {axis}={w} must be a number 0 or more"));
        }
    }
    Ok(())
}

/// `presets.json` beside the vocabulary file.
fn presets_file(vocab: &Path) -> PathBuf {
    vocab.with_file_name("presets.json")
}

/// `images.json` beside the vocabulary file.
fn images_file(vocab: &Path) -> PathBuf {
    vocab.with_file_name("images.json")
}

/// `consumables.json` beside the vocabulary file.
fn marks_file(vocab: &Path) -> PathBuf {
    vocab.with_file_name("consumables.json")
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> std::io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
