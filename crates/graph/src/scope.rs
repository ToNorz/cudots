//! One level of the project at a time, for drawing large graphs.
//!
//! A scope is the project, a directory or a file. Its children are the
//! directories and files right inside it, or the symbols a file defines. Every
//! node of the graph is counted under the child that holds it, and calls
//! between two children are summed into one link, so a drawing of a scope
//! stays small however big the project is.

use std::collections::{HashMap, HashSet};

use crate::{GraphAnalysis, Node, NodeKind};

/// Most children shown for one scope; the rest are folded into one `More`.
pub const SCOPE_MAX: usize = 120;
/// Most places outside the scope shown; the rest fold into one "elsewhere".
pub const OUTSIDE_MAX: usize = 24;
/// Sample calls kept per outside place, for the hover text.
const EXAMPLES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Root,
    /// A directory path without a trailing slash, e.g. `crates/gui`.
    Dir(String),
    /// A file path, e.g. `crates/gui/src/main.rs`.
    File(String),
}

impl Scope {
    /// The scopes from the project down to this one, each with its name.
    pub fn trail(&self) -> Vec<(Scope, String)> {
        let mut trail = vec![(Scope::Root, "project".to_string())];
        let path = match self {
            Scope::Root => return trail,
            Scope::Dir(path) | Scope::File(path) => path,
        };
        let parts: Vec<&str> = path.split('/').collect();
        for end in 1..=parts.len() {
            let prefix = parts[..end].join("/");
            let scope = match self {
                Scope::File(_) if end == parts.len() => Scope::File(prefix),
                _ => Scope::Dir(prefix),
            };
            trail.push((scope, parts[end - 1].to_string()));
        }
        trail
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildKind {
    Dir,
    File,
    Symbol,
    /// Stands in for the children that did not fit.
    More,
    /// A directory or file outside the scope that calls into it or is called
    /// from it. Without a `scope` it stands in for the outside places that did
    /// not fit.
    Outside,
}

/// One node of a scope's drawing.
#[derive(Debug, Clone)]
pub struct ScopeChild {
    pub kind: ChildKind,
    pub label: String,
    /// What opening it shows: a directory or file scope. `None` for symbols
    /// and `More`.
    pub scope: Option<Scope>,
    /// The symbol or file node itself.
    pub node: Option<Node>,
    /// Symbols inside it (1 for a symbol).
    pub symbols: usize,
    pub unreferenced: usize,
    pub multi_referenced: usize,
    /// Calls between it and nodes outside the scope.
    pub outside_in: usize,
    pub outside_out: usize,
    /// For an outside place, a few of the calls it stands for, as
    /// `caller -> callee`.
    pub examples: Vec<String>,
}

/// `count` calls from `children[from]` into `children[to]`.
#[derive(Debug, Clone)]
pub struct ScopeLink {
    pub from: usize,
    pub to: usize,
    pub count: usize,
}

#[derive(Debug, Clone)]
pub struct ScopeView {
    /// The scope shown. A directory with a single subdirectory and nothing
    /// else is skipped, so this can be deeper than the one asked for.
    pub scope: Scope,
    pub children: Vec<ScopeChild>,
    pub links: Vec<ScopeLink>,
    /// Children folded into the `More` child, then outside places folded
    /// into "elsewhere", most connected first.
    pub hidden: Vec<ScopeChild>,
}

/// Calls crossing the scope's edge to or from one outside place.
struct Crossing {
    scope: Scope,
    label: String,
    /// Inside child -> calls from it to this place.
    out_of: HashMap<usize, usize>,
    /// Inside child -> calls from this place to it.
    into: HashMap<usize, usize>,
    examples: Vec<String>,
}

impl Crossing {
    fn weight(&self) -> usize {
        self.out_of.values().sum::<usize>() + self.into.values().sum::<usize>()
    }
}

/// The outside places found so far, one per place.
#[derive(Default)]
struct Crossings {
    list: Vec<Crossing>,
    by_place: HashMap<Scope, usize>,
}

impl Crossings {
    /// The place a node at `path`, outside `scope`, is drawn as.
    fn at(
        &mut self,
        scope: &Scope,
        path: &str,
        nodes: &[Node],
        collapsed: &mut HashMap<String, Scope>,
    ) -> &mut Crossing {
        let (place, label) = outside_of(scope, path, nodes, collapsed);
        let list = &mut self.list;
        let index = *self.by_place.entry(place.clone()).or_insert_with(|| {
            list.push(Crossing {
                scope: place,
                label,
                out_of: HashMap::new(),
                into: HashMap::new(),
                examples: Vec::new(),
            });
            list.len() - 1
        });
        &mut self.list[index]
    }
}

impl GraphAnalysis {
    pub fn scope_view(&self, scope: &Scope) -> ScopeView {
        let unreferenced: HashSet<&str> = self.unreferenced.iter().map(|n| n.id.as_str()).collect();
        let multi: HashSet<&str> = self
            .multi_referenced
            .iter()
            .map(|r| r.node.id.as_str())
            .collect();
        let nodes = &self.node_graph.nodes;
        let scope = collapse(scope.clone(), nodes);

        // Which child of the scope holds each node, if any.
        let mut children: Vec<ScopeChild> = Vec::new();
        let mut by_key: HashMap<String, usize> = HashMap::new();
        let mut owner: Vec<Option<usize>> = vec![None; nodes.len()];
        let mut collapsed: HashMap<String, Scope> = HashMap::new();
        for (index, node) in nodes.iter().enumerate() {
            let Some((key, child)) = child_of(&scope, node, nodes, &mut collapsed) else {
                continue;
            };
            let slot = *by_key.entry(key).or_insert_with(|| {
                children.push(child);
                children.len() - 1
            });
            owner[index] = Some(slot);
            let child = &mut children[slot];
            if child.kind == ChildKind::File && node.kind == NodeKind::File {
                child.node = Some(node.clone());
            }
            if node.kind != NodeKind::File {
                child.symbols += 1;
                child.unreferenced += usize::from(unreferenced.contains(node.id.as_str()));
                child.multi_referenced += usize::from(multi.contains(node.id.as_str()));
            }
        }

        let mut counts: HashMap<(usize, usize), usize> = HashMap::new();
        let mut crossings = Crossings::default();
        for link in self.node_graph.links.iter().filter(|l| !l.contains) {
            let example = || format!("{} -> {}", nodes[link.from].name, nodes[link.to].name);
            match (owner[link.from], owner[link.to]) {
                (Some(from), Some(to)) if from != to => {
                    *counts.entry((from, to)).or_default() += link.count;
                }
                (Some(from), None) => {
                    children[from].outside_out += link.count;
                    let place = crossings.at(&scope, &nodes[link.to].path, nodes, &mut collapsed);
                    *place.out_of.entry(from).or_default() += link.count;
                    add_example(&mut place.examples, example());
                }
                (None, Some(to)) => {
                    children[to].outside_in += link.count;
                    let place = crossings.at(&scope, &nodes[link.from].path, nodes, &mut collapsed);
                    *place.into.entry(to).or_default() += link.count;
                    add_example(&mut place.examples, example());
                }
                _ => {}
            }
        }

        let (mut children, mut counts, mut hidden, remap) = fold_extra(children, counts);
        add_outside(
            &mut children,
            &mut counts,
            &mut hidden,
            crossings.list,
            &remap,
        );
        let mut links: Vec<ScopeLink> = counts
            .into_iter()
            .map(|((from, to), count)| ScopeLink { from, to, count })
            .collect();
        links.sort_by_key(|l| (l.from, l.to));
        ScopeView {
            scope,
            children,
            links,
            hidden,
        }
    }
}

/// The path a scope covers, with a trailing slash for directories.
fn prefix(scope: &Scope) -> String {
    match scope {
        Scope::Root => String::new(),
        Scope::Dir(path) => format!("{path}/"),
        Scope::File(path) => path.clone(),
    }
}

/// Goes down while a directory scope holds exactly one subdirectory and no
/// files of its own.
fn collapse(mut scope: Scope, nodes: &[Node]) -> Scope {
    loop {
        if matches!(scope, Scope::File(_)) {
            return scope;
        }
        let base = prefix(&scope);
        let mut entries: HashSet<(&str, bool)> = HashSet::new();
        for node in nodes.iter().filter(|n| n.path.starts_with(&base)) {
            let rest = &node.path[base.len()..];
            match rest.split_once('/') {
                Some((dir, _)) => entries.insert((dir, true)),
                None => entries.insert((rest, false)),
            };
            if entries.len() > 1 {
                return scope;
            }
        }
        match entries.into_iter().next() {
            Some((dir, true)) => scope = Scope::Dir(format!("{base}{dir}")),
            _ => return scope,
        }
    }
}

/// The child of `scope` that holds `node`, keyed so each child is made once.
/// `collapsed` remembers where each subdirectory collapses to, since working
/// it out reads every node.
fn child_of(
    scope: &Scope,
    node: &Node,
    nodes: &[Node],
    collapsed: &mut HashMap<String, Scope>,
) -> Option<(String, ScopeChild)> {
    let blank = |kind, label: String, scope, node| ScopeChild {
        kind,
        label,
        scope,
        node,
        symbols: 0,
        unreferenced: 0,
        multi_referenced: 0,
        outside_in: 0,
        outside_out: 0,
        examples: Vec::new(),
    };
    match scope {
        Scope::File(path) => (node.path == *path && node.kind != NodeKind::File).then(|| {
            (
                node.id.clone(),
                blank(
                    ChildKind::Symbol,
                    node.name.clone(),
                    None,
                    Some(node.clone()),
                ),
            )
        }),
        Scope::Root | Scope::Dir(_) => {
            let base = prefix(scope);
            let rest = node.path.strip_prefix(&base)?;
            Some(match rest.split_once('/') {
                Some((dir, _)) => {
                    let path = format!("{base}{dir}");
                    let inner = collapsed
                        .entry(path.clone())
                        .or_insert_with(|| collapse(Scope::Dir(path), nodes))
                        .clone();
                    let label = prefix(&inner)[base.len()..]
                        .trim_end_matches('/')
                        .to_string();
                    let key = format!("{base}{label}/");
                    (key, blank(ChildKind::Dir, label, Some(inner), None))
                }
                None => {
                    let file = Scope::File(node.path.clone());
                    let child = blank(ChildKind::File, rest.to_string(), Some(file), None);
                    (node.path.clone(), child)
                }
            })
        }
    }
}

type Counts = HashMap<(usize, usize), usize>;

/// Keeps the most connected `SCOPE_MAX - 1` children when there are too many,
/// folds the rest into one `More` child and points their links at it. The
/// children are sorted: directories, then files, then symbols, by name.
/// Also returns where each old index went.
fn fold_extra(
    mut children: Vec<ScopeChild>,
    counts: Counts,
) -> (Vec<ScopeChild>, Counts, Vec<ScopeChild>, Vec<usize>) {
    let order = |a: &ScopeChild, b: &ScopeChild| {
        let rank = |c: &ScopeChild| c.kind as u8;
        (rank(a), &a.label).cmp(&(rank(b), &b.label))
    };
    let mut weight = vec![0; children.len()];
    for (&(from, to), &count) in &counts {
        weight[from] += count;
        weight[to] += count;
    }
    for (child, w) in children.iter().zip(&mut weight) {
        *w += child.outside_in + child.outside_out;
    }

    // Old index -> new index, with everything folded mapped to `More`.
    let mut ranked: Vec<usize> = (0..children.len()).collect();
    ranked.sort_by(|&a, &b| {
        weight[b]
            .cmp(&weight[a])
            .then_with(|| order(&children[a], &children[b]))
    });
    let fits = children.len() <= SCOPE_MAX;
    let keep_count = if fits { children.len() } else { SCOPE_MAX - 1 };
    let (kept, folded) = ranked.split_at(keep_count);
    let mut kept = kept.to_vec();
    kept.sort_by(|&a, &b| order(&children[a], &children[b]));

    let mut remap = vec![0; children.len()];
    for (new, &old) in kept.iter().enumerate() {
        remap[old] = new;
    }
    let more = kept.len();
    for &old in folded {
        remap[old] = more;
    }

    let mut taken: Vec<Option<ScopeChild>> = children.drain(..).map(Some).collect();
    let mut shown: Vec<ScopeChild> = kept.iter().map(|&i| taken[i].take().unwrap()).collect();
    let hidden: Vec<ScopeChild> = folded.iter().map(|&i| taken[i].take().unwrap()).collect();
    if !hidden.is_empty() {
        shown.push(ScopeChild {
            kind: ChildKind::More,
            label: format!("+{} more", hidden.len()),
            scope: None,
            node: None,
            symbols: hidden.iter().map(|c| c.symbols).sum(),
            unreferenced: hidden.iter().map(|c| c.unreferenced).sum(),
            multi_referenced: hidden.iter().map(|c| c.multi_referenced).sum(),
            outside_in: hidden.iter().map(|c| c.outside_in).sum(),
            outside_out: hidden.iter().map(|c| c.outside_out).sum(),
            examples: Vec::new(),
        });
    }

    let mut merged: Counts = HashMap::new();
    for ((from, to), count) in counts {
        let (from, to) = (remap[from], remap[to]);
        if from != to {
            *merged.entry((from, to)).or_default() += count;
        }
    }
    (shown, merged, hidden, remap)
}

fn add_example(examples: &mut Vec<String>, example: String) {
    if examples.len() < EXAMPLES && !examples.contains(&example) {
        examples.push(example);
    }
}

/// Where a node at `path`, outside `scope`, is drawn: the directory or file
/// right inside the deepest directory the two share. From
/// `crates/gui/src/a.rs`, `crates/gui/src/b.rs` is drawn as `b.rs` and
/// `crates/graph/src/c.rs` as `graph/src` (skipping single-child directories).
fn outside_of(
    scope: &Scope,
    path: &str,
    nodes: &[Node],
    collapsed: &mut HashMap<String, Scope>,
) -> (Scope, String) {
    let inside: Vec<&str> = match scope {
        Scope::Root => Vec::new(),
        Scope::Dir(dir) => dir.split('/').collect(),
        Scope::File(file) => {
            let mut parts: Vec<&str> = file.split('/').collect();
            parts.pop();
            parts
        }
    };
    let mut parts: Vec<&str> = path.split('/').collect();
    let file = parts.pop().unwrap_or(path);
    let shared = inside
        .iter()
        .zip(&parts)
        .take_while(|(a, b)| a == b)
        .count();
    let base = parts[..shared]
        .iter()
        .map(|p| format!("{p}/"))
        .collect::<String>();
    if shared < parts.len() {
        let dir = parts[..=shared].join("/");
        let place = collapsed
            .entry(dir.clone())
            .or_insert_with(|| collapse(Scope::Dir(dir), nodes))
            .clone();
        let label = prefix(&place)[base.len()..]
            .trim_end_matches('/')
            .to_string();
        (place, label)
    } else {
        (Scope::File(path.to_string()), file.to_string())
    }
}

/// Appends the most connected outside places as `Outside` children with
/// their links, and folds the rest into one "elsewhere" child.
fn add_outside(
    children: &mut Vec<ScopeChild>,
    counts: &mut Counts,
    hidden: &mut Vec<ScopeChild>,
    mut crossings: Vec<Crossing>,
    remap: &[usize],
) {
    crossings.sort_by(|a, b| {
        b.weight()
            .cmp(&a.weight())
            .then_with(|| a.label.cmp(&b.label))
    });
    let keep = if crossings.len() <= OUTSIDE_MAX {
        crossings.len()
    } else {
        OUTSIDE_MAX - 1
    };
    let elsewhere = children.len() + keep;
    let folded = crossings.len() - keep;
    for (rank, crossing) in crossings.into_iter().enumerate() {
        let index = if rank < keep {
            children.len()
        } else {
            elsewhere
        };
        for (&inside, &count) in &crossing.out_of {
            *counts.entry((remap[inside], index)).or_default() += count;
        }
        for (&inside, &count) in &crossing.into {
            *counts.entry((index, remap[inside])).or_default() += count;
        }
        let child = ScopeChild {
            kind: ChildKind::Outside,
            label: crossing.label,
            scope: Some(crossing.scope),
            node: None,
            symbols: 0,
            unreferenced: 0,
            multi_referenced: 0,
            outside_in: crossing.out_of.values().sum(),
            outside_out: crossing.into.values().sum(),
            examples: crossing.examples,
        };
        if rank < keep {
            children.push(child);
        } else {
            hidden.push(child);
        }
    }
    if folded > 0 {
        let folded_places = &hidden[hidden.len() - folded..];
        children.push(ScopeChild {
            kind: ChildKind::Outside,
            label: format!("+{folded} elsewhere"),
            scope: None,
            node: None,
            symbols: 0,
            unreferenced: 0,
            multi_referenced: 0,
            outside_in: folded_places.iter().map(|c| c.outside_in).sum(),
            outside_out: folded_places.iter().map(|c| c.outside_out).sum(),
            examples: Vec::new(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze, Edge, EdgeKind};

    fn node(id: &str, kind: NodeKind, name: &str, path: &str) -> Node {
        Node {
            id: id.to_string(),
            kind,
            name: name.to_string(),
            path: path.to_string(),
            start_line: Some(1),
            end_line: Some(2),
            metadata: None,
        }
    }

    fn edge(from: &str, to: &str, kind: EdgeKind) -> Edge {
        Edge {
            source_id: from.to_string(),
            target_id: to.to_string(),
            kind,
            provenance: "Resolved".to_string(),
            confidence: 1.0,
        }
    }

    /// A file with functions, each contained by the file, plus the given calls.
    fn project(files: &[(&str, &[&str])], calls: &[(&str, &str)]) -> GraphAnalysis {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        for (path, functions) in files {
            nodes.push(node(path, NodeKind::File, path, path));
            for name in *functions {
                let id = format!("{path}:{name}");
                nodes.push(node(&id, NodeKind::Function, name, path));
                edges.push(edge(path, &id, EdgeKind::Contains));
            }
        }
        for (from, to) in calls {
            edges.push(edge(from, to, EdgeKind::Calls));
        }
        analyze(&nodes, &edges)
    }

    fn labels(view: &ScopeView) -> Vec<&str> {
        view.children.iter().map(|c| c.label.as_str()).collect()
    }

    #[test]
    fn skips_directories_with_one_subdirectory() {
        let analysis = project(
            &[
                ("crates/app/src/lib.rs", &["run"]),
                ("crates/gui/src/main.rs", &["main"]),
                ("crates/gui/src/panel.rs", &["draw"]),
            ],
            &[],
        );
        // The project holds only `crates/`, so the root shows its contents.
        let root = analysis.scope_view(&Scope::Root);
        assert_eq!(root.scope, Scope::Dir("crates".to_string()));
        // Each crate holds only `src/`, so the children skip it too.
        assert_eq!(labels(&root), ["app/src", "gui/src"]);
        assert_eq!(
            root.children[1].scope,
            Some(Scope::Dir("crates/gui/src".to_string()))
        );
        assert_eq!(root.children[1].symbols, 2);
    }

    #[test]
    fn sums_calls_between_children_and_counts_outside_ones() {
        let analysis = project(
            &[
                ("a/x.rs", &["one", "two"]),
                ("a/y.rs", &["three"]),
                ("b/z.rs", &["four"]),
            ],
            &[
                ("a/x.rs:one", "a/y.rs:three"),
                ("a/x.rs:two", "a/y.rs:three"),
                ("a/x.rs:one", "b/z.rs:four"),
                // Inside one child: not drawn.
                ("a/x.rs:one", "a/x.rs:two"),
            ],
        );
        let root = analysis.scope_view(&Scope::Root);
        assert_eq!(labels(&root), ["a", "b"]);
        assert_eq!(root.links.len(), 1);
        assert_eq!(
            (root.links[0].from, root.links[0].to, root.links[0].count),
            (0, 1, 1)
        );

        let a = analysis.scope_view(&Scope::Dir("a".to_string()));
        // `b` is outside `a`, drawn as a place the calls lead to.
        assert_eq!(labels(&a), ["x.rs", "y.rs", "b"]);
        assert_eq!(a.children[2].kind, ChildKind::Outside);
        assert_eq!(a.links.len(), 2);
        assert_eq!((a.links[0].to, a.links[0].count), (1, 2));
        assert_eq!((a.links[1].from, a.links[1].to), (0, 2));
        assert_eq!(a.children[0].outside_out, 1);
        assert!(a.children[0].node.is_some());
    }

    #[test]
    fn a_file_scope_shows_its_symbols() {
        let analysis = project(
            &[("src/x.rs", &["one", "two"]), ("src/y.rs", &["three"])],
            &[
                ("src/x.rs:one", "src/x.rs:two"),
                ("src/y.rs:three", "src/x.rs:one"),
            ],
        );
        let file = analysis.scope_view(&Scope::File("src/x.rs".to_string()));
        // `y.rs` calls in from outside the file.
        assert_eq!(labels(&file), ["one", "two", "y.rs"]);
        assert!(file.children[..2]
            .iter()
            .all(|c| c.kind == ChildKind::Symbol));
        assert_eq!(file.links.len(), 2);
        assert_eq!(file.children[0].outside_in, 1);
        // Nothing calls `three`, so it counts as unreferenced in its file.
        let y = analysis.scope_view(&Scope::Root);
        let y = y.children.iter().find(|c| c.label == "y.rs").unwrap();
        assert_eq!(y.unreferenced, 1);
    }

    #[test]
    fn folds_children_that_do_not_fit() {
        let names: Vec<String> = (0..SCOPE_MAX + 10).map(|i| format!("f{i:03}")).collect();
        let paths: Vec<String> = names.iter().map(|n| format!("src/{n}.rs")).collect();
        let files: Vec<(&str, &[&str])> = paths.iter().map(|p| (p.as_str(), &["f"][..])).collect();
        // The last file is the most called, so it must stay visible.
        let last = paths.last().unwrap();
        let callers: Vec<(String, String)> = paths[..3]
            .iter()
            .map(|p| (format!("{p}:f"), format!("{last}:f")))
            .collect();
        let calls: Vec<(&str, &str)> = callers
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let view = project(&files, &calls).scope_view(&Scope::Root);

        assert_eq!(view.children.len(), SCOPE_MAX);
        assert_eq!(view.hidden.len(), 11);
        let more = view.children.last().unwrap();
        assert_eq!(more.kind, ChildKind::More);
        assert!(view.children.iter().any(|c| c.label == "f129.rs"));
        let total: usize = view.links.iter().map(|l| l.count).sum();
        assert_eq!(total, 3);
    }

    #[test]
    fn calls_leaving_the_scope_lead_to_the_nearest_outside_place() {
        let analysis = project(
            &[
                ("crates/gui/src/panel.rs", &["load", "draw"]),
                ("crates/gui/src/theme.rs", &["color"]),
                ("crates/graph/src/analysis.rs", &["analyze"]),
                ("crates/graph/src/scope.rs", &["view"]),
            ],
            &[
                (
                    "crates/gui/src/panel.rs:load",
                    "crates/graph/src/analysis.rs:analyze",
                ),
                (
                    "crates/gui/src/panel.rs:draw",
                    "crates/graph/src/scope.rs:view",
                ),
                (
                    "crates/gui/src/panel.rs:draw",
                    "crates/gui/src/theme.rs:color",
                ),
                (
                    "crates/graph/src/scope.rs:view",
                    "crates/gui/src/panel.rs:draw",
                ),
            ],
        );

        let file = analysis.scope_view(&Scope::File("crates/gui/src/panel.rs".to_string()));
        assert_eq!(labels(&file), ["draw", "load", "graph/src", "theme.rs"]);
        let graph = &file.children[2];
        assert_eq!(
            graph.scope,
            Some(Scope::Dir("crates/graph/src".to_string()))
        );
        // Two calls out to the graph crate, one back in.
        assert_eq!((graph.outside_in, graph.outside_out), (2, 1));
        assert!(graph.examples.contains(&"load -> analyze".to_string()));
        assert_eq!(
            file.children[3].scope,
            Some(Scope::File("crates/gui/src/theme.rs".to_string()))
        );
        let into_graph: usize = file
            .links
            .iter()
            .filter(|l| l.to == 2)
            .map(|l| l.count)
            .sum();
        let out_of_graph: usize = file
            .links
            .iter()
            .filter(|l| l.from == 2)
            .map(|l| l.count)
            .sum();
        assert_eq!((into_graph, out_of_graph), (2, 1));

        // From the gui directory the graph crate is one outside place.
        let gui = analysis.scope_view(&Scope::Dir("crates/gui/src".to_string()));
        let outside: Vec<&str> = gui
            .children
            .iter()
            .filter(|c| c.kind == ChildKind::Outside)
            .map(|c| c.label.as_str())
            .collect();
        assert_eq!(outside, ["graph/src"]);
    }

    #[test]
    fn folds_outside_places_that_do_not_fit() {
        let paths: Vec<String> = (0..OUTSIDE_MAX + 5)
            .map(|i| format!("lib{i:02}/x.rs"))
            .collect();
        let mut files: Vec<(&str, &[&str])> = vec![("app/main.rs", &["run"][..])];
        files.extend(paths.iter().map(|p| (p.as_str(), &["f"][..])));
        let targets: Vec<String> = paths.iter().map(|p| format!("{p}:f")).collect();
        let calls: Vec<(&str, &str)> = targets
            .iter()
            .map(|t| ("app/main.rs:run", t.as_str()))
            .collect();
        let view = project(&files, &calls).scope_view(&Scope::Dir("app".to_string()));

        let outside: Vec<&ScopeChild> = view
            .children
            .iter()
            .filter(|c| c.kind == ChildKind::Outside)
            .collect();
        assert_eq!(outside.len(), OUTSIDE_MAX);
        let elsewhere = outside.last().unwrap();
        assert_eq!(elsewhere.scope, None);
        assert_eq!(elsewhere.label, "+6 elsewhere");
        assert_eq!(view.hidden.len(), 6);
        let total: usize = view.links.iter().map(|l| l.count).sum();
        assert_eq!(total, OUTSIDE_MAX + 5);
    }

    #[test]
    fn trail_lists_every_level() {
        let trail = Scope::File("crates/gui/main.rs".to_string()).trail();
        let names: Vec<&str> = trail.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["project", "crates", "gui", "main.rs"]);
        assert_eq!(trail[2].0, Scope::Dir("crates/gui".to_string()));
        assert_eq!(trail[3].0, Scope::File("crates/gui/main.rs".to_string()));
    }
}
