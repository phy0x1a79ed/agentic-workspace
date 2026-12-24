//! Which sessions are about the same things, and the order that puts alike projects and alike families side by side.
//!
//! Likeness is the cosine of two sessions' vectors after the average of what they are compared
//! within is taken off, or everything in one project sounds alike. A recorded link adds to it.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

pub type Vectors = HashMap<String, Vec<f32>>;

/// Two groups are as alike as their closest pairs of sessions.
const CLOSEST: usize = 3;
/// How many starting points the sort tries.
const STARTS: usize = 12;
/// The likeness from which two sessions are shown as alike.
const ALIKE_MIN: f32 = 0.45;
const ALIKE_MAX: usize = 5;

/// A session as the sort sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    /// Empty for a session with no project.
    pub project: String,
    /// The first session of its family.
    pub root: String,
    pub parent: Option<String>,
}

/// The kept order: a project or a family keeps its place while a new one slots in beside its closest match.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub sorted_at: i64,
    pub projects: Vec<String>,
    /// Sessions and not roots, so that a family stays where it is when its first session leaves the window.
    pub sessions: Vec<String>,
}

impl Order {
    /// Whether every project and family of `items` has a place.
    pub fn holds(&self, items: &[Item]) -> bool {
        let (projects, sessions): (HashSet<&String>, HashSet<&String>) = (self.projects.iter().collect(), self.sessions.iter().collect());
        let placed: HashSet<&str> = items.iter().filter(|i| sessions.contains(&i.id)).map(|i| i.root.as_str()).collect();
        items.iter().all(|i| projects.contains(&i.project) && placed.contains(i.root.as_str()))
    }

    /// The projects of `items` round the circle, and the families inside them by their roots. What has no place yet comes last.
    pub fn of(&self, items: &[Item]) -> (Vec<String>, Vec<String>) {
        let places = |list: &[String]| -> HashMap<String, usize> { list.iter().enumerate().map(|(n, x)| (x.clone(), n)).collect() };
        let (projects, sessions) = (places(&self.projects), places(&self.sessions));
        let mut shown: BTreeMap<&str, usize> = BTreeMap::new();
        let mut roots: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for i in items {
            let ring = projects.get(&i.project).copied().unwrap_or(usize::MAX);
            shown.insert(&i.project, ring);
            let place = roots.entry(&i.root).or_insert((ring, usize::MAX));
            place.1 = place.1.min(sessions.get(&i.id).copied().unwrap_or(usize::MAX));
        }
        let mut shown: Vec<(usize, &str)> = shown.into_iter().map(|(p, at)| (at, p)).collect();
        shown.sort();
        let ring: HashMap<&str, usize> = shown.iter().enumerate().map(|(n, (_, p))| (*p, n)).collect();
        let project: HashMap<&str, &str> = items.iter().map(|i| (i.root.as_str(), i.project.as_str())).collect();
        let mut roots: Vec<(usize, usize, &str)> = roots.into_iter().map(|(root, (_, at))| (ring[project[root]], at, root)).collect();
        roots.sort();
        (shown.into_iter().map(|(_, p)| p.to_string()).collect(), roots.into_iter().map(|(.., r)| r.to_string()).collect())
    }
}

/// The likeness of every two of some things, by their index.
struct Matrix {
    n: usize,
    cells: Vec<f32>,
}

impl Matrix {
    fn new(n: usize) -> Matrix {
        Matrix { n, cells: vec![0.0; n * n] }
    }

    fn get(&self, a: usize, b: usize) -> f32 {
        self.cells[a * self.n + b]
    }

    fn set(&mut self, a: usize, b: usize, to: f32) {
        self.cells[a * self.n + b] = to;
        self.cells[b * self.n + a] = to;
    }
}

/// How often each two sessions are linked, by their ids in order.
pub type Links = HashMap<(String, String), usize>;

pub fn pair(a: &str, b: &str) -> (String, String) {
    if a < b { (a.into(), b.into()) } else { (b.into(), a.into()) }
}

fn mean<'a>(vectors: impl Iterator<Item = &'a Vec<f32>>) -> Option<Vec<f32>> {
    let (mut sum, mut n) = (Vec::new(), 0.0f32);
    for v in vectors {
        sum.resize(v.len(), 0.0);
        sum.iter_mut().zip(v).for_each(|(s, x)| *s += x);
        n += 1.0;
    }
    (n > 0.0).then(|| sum.into_iter().map(|s| s / n).collect())
}

/// `v` without `centre`, at length one. None when nothing is left.
fn apart(v: &[f32], centre: &[f32]) -> Option<Vec<f32>> {
    let off: Vec<f32> = v.iter().zip(centre).map(|(x, c)| x - c).collect();
    let length = off.iter().map(|x| x * x).sum::<f32>().sqrt();
    (length > 1e-6).then(|| off.into_iter().map(|x| x / length).collect())
}

/// What everything is sorted from.
pub struct Known<'a> {
    pub items: &'a [Item],
    pub links: &'a Links,
    pub vectors: &'a Vectors,
}

impl Known<'_> {
    /// The vector of a session, or of the nearest one it came from.
    fn vector(&self, at: usize, by_id: &HashMap<&str, usize>) -> Option<&Vec<f32>> {
        let up = std::iter::successors(Some(at), |i| self.items[*i].parent.as_deref().and_then(|p| by_id.get(p).copied()));
        up.take(self.items.len()).find_map(|i| self.vectors.get(&self.items[i].id))
    }

    /// The likeness of the sessions `of` with `centre` taken off, and what their links add.
    fn matrix(&self, of: &[usize], centre: &[f32], by_id: &HashMap<&str, usize>) -> Matrix {
        let vectors: Vec<Option<Vec<f32>>> = of.iter().map(|i| apart(self.vector(*i, by_id)?, centre)).collect();
        let mut m = Matrix::new(of.len());
        for a in 0..of.len() {
            for b in 0..a {
                let cosine = match (&vectors[a], &vectors[b]) {
                    (Some(x), Some(y)) => x.iter().zip(y).map(|(x, y)| x * y).sum(),
                    _ => 0.0,
                };
                m.set(a, b, cosine);
            }
        }
        let place: HashMap<&str, usize> = of.iter().enumerate().map(|(n, i)| (self.items[*i].id.as_str(), n)).collect();
        for ((a, b), n) in self.links {
            if let (Some(a), Some(b)) = (place.get(a.as_str()), place.get(b.as_str())) {
                m.set(*a, *b, m.get(*a, *b) + (0.1 + 0.1 * *n as f32).min(0.3));
            }
        }
        m
    }

    /// Give every project and family a place: all of them anew when `full`, else only the ones without one.
    /// Also the pairs that are alike, older or newer first, with their score.
    pub fn sort(&self, kept: &Order, full: bool) -> (Order, Vec<(String, String, f32)>) {
        let by_id: HashMap<&str, usize> = self.items.iter().enumerate().map(|(n, i)| (i.id.as_str(), n)).collect();
        let Some(centre) = mean(self.items.iter().filter_map(|i| self.vectors.get(&i.id))) else { return (kept.clone(), vec![]) };
        let every: Vec<usize> = (0..self.items.len()).collect();
        let whole = self.matrix(&every, &centre, &by_id);
        let mut projects: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (n, i) in self.items.iter().enumerate() {
            projects.entry(&i.project).or_default().push(n);
        }
        let mut order = if full { Order::default() } else { kept.clone() };
        let groups: Vec<Vec<usize>> = projects.values().cloned().collect();
        let names: Vec<Vec<&str>> = projects.keys().map(|p| vec![*p]).collect();
        arrange(&mut order.projects, &names, &between(&whole, &groups), full, true);

        let mut alike = vec![];
        for within in &groups {
            let own = mean(within.iter().filter_map(|i| self.vectors.get(&self.items[*i].id))).filter(|_| within.len() > 2);
            let m = self.matrix(within, own.as_ref().unwrap_or(&centre), &by_id);
            let mut families: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
            for (n, i) in within.iter().enumerate() {
                families.entry(&self.items[*i].root).or_default().push(n);
            }
            let groups: Vec<Vec<usize>> = families.into_values().collect();
            let ids: Vec<Vec<&str>> = groups.iter().map(|g| g.iter().map(|n| self.items[within[*n]].id.as_str()).collect()).collect();
            arrange(&mut order.sessions, &ids, &between(&m, &groups), full, false);
            alike.extend(self.close(within, |a, b| m.get(a, b), |_, _| true));
        }
        alike.extend(self.close(&every, |a, b| whole.get(a, b), |a, b| self.items[a].project != self.items[b].project));
        (order, self.strongest(alike))
    }

    /// The pairs of `of` in two families, each with its own vector and no link, that are alike.
    fn close(&self, of: &[usize], score: impl Fn(usize, usize) -> f32, wanted: impl Fn(usize, usize) -> bool) -> Vec<(f32, usize, usize)> {
        let own: Vec<usize> = (0..of.len()).filter(|n| self.vectors.contains_key(&self.items[of[*n]].id)).collect();
        let mut out = vec![];
        for (k, a) in own.iter().enumerate() {
            for b in &own[..k] {
                let (x, y) = (of[*a], of[*b]);
                let s = score(*a, *b);
                if s >= ALIKE_MIN && wanted(x, y) && self.items[x].root != self.items[y].root && !self.links.contains_key(&pair(&self.items[x].id, &self.items[y].id)) {
                    out.push((s.min(1.0), x, y));
                }
            }
        }
        out
    }

    /// The best pairs, with no session in more than [`ALIKE_MAX`] of them.
    fn strongest(&self, mut pairs: Vec<(f32, usize, usize)>) -> Vec<(String, String, f32)> {
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut held: HashMap<usize, usize> = HashMap::new();
        let mut out = vec![];
        for (score, a, b) in pairs {
            if [a, b].iter().any(|i| held.get(i).is_some_and(|n| *n >= ALIKE_MAX)) {
                continue;
            }
            [a, b].iter().for_each(|i| *held.entry(*i).or_default() += 1);
            out.push((self.items[a].id.clone(), self.items[b].id.clone(), score));
        }
        out
    }
}

/// How alike each two groups are: the mean of their closest pairs.
fn between(m: &Matrix, groups: &[Vec<usize>]) -> Matrix {
    let mut out = Matrix::new(groups.len());
    for a in 0..groups.len() {
        for b in 0..a {
            let mut pairs: Vec<f32> = groups[a].iter().flat_map(|x| groups[b].iter().map(|y| m.get(*x, *y))).collect();
            pairs.sort_by(|x, y| y.total_cmp(x));
            pairs.truncate(CLOSEST);
            out.set(a, b, pairs.iter().sum::<f32>() / pairs.len() as f32);
        }
    }
    out
}

/// Bring `groups` into `list`: sorted anew when `full`, else each group with no member in it beside its closest match.
fn arrange(list: &mut Vec<String>, groups: &[Vec<&str>], alike: &Matrix, full: bool, ring: bool) {
    let mut order: Vec<usize> = if full {
        walk(alike, ring)
    } else {
        let places: HashMap<&str, usize> = list.iter().enumerate().map(|(n, x)| (x.as_str(), n)).collect();
        let place = |g: usize| groups[g].iter().filter_map(|x| places.get(x)).min().copied();
        let mut placed: Vec<(usize, usize)> = (0..groups.len()).filter_map(|g| Some((place(g)?, g))).collect();
        placed.sort();
        placed.into_iter().map(|(_, g)| g).collect()
    };
    let held: HashSet<usize> = order.iter().copied().collect();
    (0..groups.len()).filter(|g| !held.contains(g)).for_each(|g| slot(&mut order, g, alike));

    let mut known: HashSet<String> = list.iter().cloned().collect();
    let mut at = 0;
    for g in order {
        if let Some(first) = list.iter().position(|x| groups[g].contains(&x.as_str())) {
            at = first + 1;
        }
        for member in &groups[g] {
            if known.insert(member.to_string()) {
                list.insert(at, member.to_string());
                at += 1;
            }
        }
    }
}

/// Put `new` beside its closest match, on the side whose neighbour it parts least. With no match it goes last.
fn slot(order: &mut Vec<usize>, new: usize, alike: &Matrix) {
    let Some((at, best)) = order.iter().copied().enumerate().max_by(|a, b| alike.get(new, a.1).total_cmp(&alike.get(new, b.1))).filter(|(_, g)| alike.get(new, *g) > 0.0) else {
        order.push(new);
        return;
    };
    let gain = |side: Option<&usize>| side.map_or(0.0, |o| alike.get(new, *o) - alike.get(best, *o));
    let before = gain(at.checked_sub(1).and_then(|n| order.get(n)));
    let after = gain(order.get(at + 1));
    order.insert(if before > after { at } else { at + 1 }, new);
}

/// The groups in an order whose neighbours are most alike: the nearest next one from several starts, then
/// stretches turned round while that helps. On a ring the last one is beside the first.
fn walk(alike: &Matrix, ring: bool) -> Vec<usize> {
    let n = alike.n;
    let ring = ring && n > 2;
    let mut best: Option<(f32, Vec<usize>)> = None;
    for start in 0..n.min(STARTS) {
        let mut order = vec![start];
        let mut left: Vec<usize> = (0..n).filter(|g| *g != start).collect();
        while let Some(at) = (0..left.len()).max_by(|a, b| alike.get(order[order.len() - 1], left[*a]).total_cmp(&alike.get(order[order.len() - 1], left[*b]))) {
            order.push(left.swap_remove(at));
        }
        let link = |g: usize, beside: Option<usize>| beside.map_or(0.0, |o| alike.get(g, o));
        let mut turned = true;
        while turned {
            turned = false;
            for a in 0..n {
                for b in (a + 1..n).filter(|b| !(ring && b - a == n - 1)) {
                    let before = if a > 0 { Some(order[a - 1]) } else { ring.then(|| order[n - 1]) };
                    let after = if b + 1 < n { Some(order[b + 1]) } else { ring.then(|| order[0]) };
                    let (first, last) = (order[a], order[b]);
                    if link(last, before) + link(first, after) > link(first, before) + link(last, after) + 1e-6 {
                        order[a..=b].reverse();
                        turned = true;
                    }
                }
            }
        }
        let score = order.windows(2).map(|w| alike.get(w[0], w[1])).sum::<f32>() + if ring { alike.get(order[n - 1], order[0]) } else { 0.0 };
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, order));
        }
    }
    best.map(|(_, order)| order).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, project: &str, root: &str) -> Item {
        Item { id: id.into(), project: project.into(), root: root.into(), parent: (id != root).then(|| root.into()) }
    }

    /// Sessions whose vector is their angle on a circle, in degrees.
    fn at(angles: &[(&str, f32)]) -> Vectors {
        angles.iter().map(|(id, a)| (id.to_string(), vec![a.to_radians().cos(), a.to_radians().sin()])).collect()
    }

    #[test]
    fn a_full_sort_puts_alike_families_side_by_side_and_a_new_one_slots_in_without_moving_them() {
        let items: Vec<Item> = ["a", "b", "c", "d"].iter().map(|id| item(id, "p", id)).collect();
        let vectors = at(&[("a", 0.0), ("c", 20.0), ("b", 180.0), ("d", 200.0), ("e", 30.0)]);
        let links = Links::new();
        let (order, _) = Known { items: &items, links: &links, vectors: &vectors }.sort(&Order::default(), true);
        let place = |o: &Order, id: &str| o.sessions.iter().position(|s| s == id).unwrap();
        assert_eq!((place(&order, "a").abs_diff(place(&order, "c")), place(&order, "b").abs_diff(place(&order, "d"))), (1, 1), "{order:?}");

        // `a` left the window, `f` followed it, and `e` is new.
        let later = [item("f", "p", "f"), item("b", "p", "b"), item("c", "p", "c"), item("d", "p", "d"), item("e", "p", "e")];
        assert!(order.holds(&items) && !order.holds(&later));
        let (next, _) = Known { items: &later, links: &links, vectors: &vectors }.sort(&order, false);
        assert!(next.holds(&later));
        assert_eq!(place(&next, "e").abs_diff(place(&next, "c")), 1, "{next:?}");
        let old: Vec<&String> = next.sessions.iter().filter(|s| order.sessions.contains(s)).collect();
        assert_eq!(old, order.sessions.iter().collect::<Vec<_>>(), "nothing moved");
    }

    #[test]
    fn a_family_keeps_its_place_when_its_first_session_goes() {
        let order = Order { sorted_at: 0, projects: vec!["q".into(), "p".into()], sessions: ["x", "a", "b", "y"].map(String::from).to_vec() };
        let items = [item("y", "p", "y"), item("b", "p", "b"), item("x", "p", "x"), item("n", "p", "n"), item("z", "q", "z")];
        assert_eq!(order.of(&items), (vec!["q".into(), "p".into()], ["z", "x", "b", "y", "n"].map(String::from).to_vec()));
    }

    #[test]
    fn alike_links_only_two_families_with_no_other_link_and_no_more_than_five_a_session() {
        let ids: Vec<String> = (0..8).map(|n| format!("s{n}")).collect();
        let mut items: Vec<Item> = ids.iter().map(|id| item(id, "p", id)).collect();
        items.extend([item("s9", "p", "s0"), item("far", "p", "far")]);
        let mut angles: Vec<(&str, f32)> = ids.iter().enumerate().map(|(n, id)| (id.as_str(), n as f32)).collect();
        angles.extend([("s9", 0.5), ("far", 180.0)]);
        let links = Links::from([(pair("s1", "s2"), 1)]);
        let (_, alike) = Known { items: &items, links: &links, vectors: &at(&angles) }.sort(&Order::default(), true);
        let of = |id: &str| alike.iter().filter(|(a, b, _)| a == id || b == id).count();
        assert!(ids.iter().all(|id| (1..=ALIKE_MAX).contains(&of(id))) && of("far") == 0, "{alike:?}");
        assert!(!alike.iter().any(|(a, b, _)| [pair("s1", "s2"), pair("s0", "s9")].contains(&pair(a, b))));
        assert!(alike.iter().all(|(.., s)| (ALIKE_MIN..=1.0).contains(s)));
    }
}
