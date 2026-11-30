//! Whole-graph analysis: symbols and files nothing refers to, symbols many
//! places refer to, and how files depend on each other.
//!
//! The indexer connects a call to a function only when there is one clear
//! match, so "nothing refers to it" can be wrong. Symbols whose name is called
//! somewhere but never resolved are reported apart as `ambiguous`, not as
//! unreferenced.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::{CodebaseGraph, Edge, EdgeKind, Node, NodeKind};
use cudots_core::errors::CudotsError;

/// A symbol with at least this many distinct callers is multi-referenced.
pub const MULTI_REFERENCE_MIN: usize = 3;

/// Called by the language or a framework, never by name in the project.
const IMPLICIT_SYMBOLS: &[&str] = &[
    "main",
    "fmt",
    "from",
    "try_from",
    "from_str",
    "default",
    "drop",
    "deref",
    "deref_mut",
    "clone",
    "eq",
    "partial_cmp",
    "cmp",
    "hash",
    "next",
    "into_iter",
    "as_ref",
    "render",
];

/// Files nothing has to import: they are where execution starts.
const ENTRY_FILES: &[&str] = &[
    "main.rs",
    "lib.rs",
    "build.rs",
    "main.py",
    "__main__.py",
    "__init__.py",
    "index.js",
    "index.ts",
    "main.go",
];

/// A symbol and how many places call it.
#[derive(Debug, Clone)]
pub struct Referenced {
    pub node: Node,
    pub callers: usize,
    pub caller_files: usize,
}

/// `calls` calls from `files[from]` into `files[to]`.
#[derive(Debug, Clone)]
pub struct FileLink {
    pub from: usize,
    pub to: usize,
    pub calls: usize,
}

/// Every file with the calls between files.
#[derive(Debug, Clone, Default)]
pub struct FileGraph {
    pub files: Vec<Node>,
    pub links: Vec<FileLink>,
}

/// An arrow from `nodes[from]` to `nodes[to]`. `contains` links a file to
/// what it defines; the rest are calls and other references, `count` of them.
#[derive(Debug, Clone)]
pub struct NodeLink {
    pub from: usize,
    pub to: usize,
    pub contains: bool,
    pub count: usize,
}

/// Every node, of any kind, with every link between two of them.
#[derive(Debug, Clone, Default)]
pub struct NodeGraph {
    pub nodes: Vec<Node>,
    pub links: Vec<NodeLink>,
}

#[derive(Debug, Clone, Default)]
pub struct GraphAnalysis {
    /// Functions and methods nothing calls, by resolved call or by name.
    pub unreferenced: Vec<Node>,
    /// Functions and methods whose name is called, but no call was resolved
    /// to them. They may be used or unused.
    pub ambiguous: Vec<Node>,
    /// Source files nothing calls into and no `use` path names.
    pub unreferenced_files: Vec<Node>,
    /// Symbols with `MULTI_REFERENCE_MIN` or more callers, most first.
    pub multi_referenced: Vec<Referenced>,
    pub file_graph: FileGraph,
    pub node_graph: NodeGraph,
}

impl CodebaseGraph {
    /// Reads up to `limit` nodes and edges and analyzes them.
    pub fn analyze(&self, limit: usize) -> Result<GraphAnalysis, CudotsError> {
        let nodes = self.get_all_nodes(limit)?;
        let edges = self.get_all_edges(limit)?;
        Ok(analyze(&nodes, &edges))
    }
}

pub fn analyze(nodes: &[Node], edges: &[Edge]) -> GraphAnalysis {
    let by_id: HashMap<&str, &Node> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let is_function = |n: &Node| matches!(n.kind, NodeKind::Function | NodeKind::Method);
    let is_callable = |n: &Node| is_function(n) || n.kind == NodeKind::Test;

    // Distinct callers per target. A function calling itself is not a user.
    // Calls the indexer could not resolve point at the text as written, so
    // their last segment goes into `called_names` instead.
    let mut callers: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut called_names: HashSet<&str> = HashSet::new();
    for edge in edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
        match by_id.get(edge.target_id.as_str()) {
            Some(target) if is_function(target) => {
                let from_callable = by_id
                    .get(edge.source_id.as_str())
                    .is_some_and(|source| is_callable(source));
                if from_callable && edge.source_id != edge.target_id {
                    callers
                        .entry(&edge.target_id)
                        .or_default()
                        .insert(&edge.source_id);
                }
            }
            Some(_) => {}
            None => {
                let name = edge
                    .target_id
                    .rsplit("::")
                    .next()
                    .unwrap_or(&edge.target_id);
                called_names.insert(name);
            }
        }
    }

    let mut unreferenced = Vec::new();
    let mut ambiguous = Vec::new();
    let mut multi_referenced = Vec::new();
    for node in nodes.iter().filter(|n| is_function(n)) {
        let direct = callers.get(node.id.as_str());
        match direct.map_or(0, HashSet::len) {
            0 if IMPLICIT_SYMBOLS.contains(&node.name.as_str()) => {}
            0 if called_names.contains(node.name.as_str()) => ambiguous.push(node.clone()),
            0 => unreferenced.push(node.clone()),
            count if count >= MULTI_REFERENCE_MIN => {
                let caller_files: HashSet<&str> = direct
                    .into_iter()
                    .flatten()
                    .filter_map(|id| by_id.get(id).map(|n| n.path.as_str()))
                    .collect();
                multi_referenced.push(Referenced {
                    node: node.clone(),
                    callers: count,
                    caller_files: caller_files.len(),
                });
            }
            _ => {}
        }
    }
    unreferenced.sort_by(by_location);
    ambiguous.sort_by(by_location);
    multi_referenced.sort_by(|a, b| {
        b.callers
            .cmp(&a.callers)
            .then_with(|| by_location(&a.node, &b.node))
    });

    let file_graph = file_graph(nodes, &callers, &by_id);
    let unreferenced_files = unreferenced_files(&file_graph, edges);

    let node_graph = node_graph(nodes, edges);

    GraphAnalysis {
        unreferenced,
        ambiguous,
        unreferenced_files,
        multi_referenced,
        file_graph,
        node_graph,
    }
}

/// All nodes, sorted by path and line, and one link per pair of nodes with an
/// edge between them. Edges to a node that is not in the graph (an unresolved
/// call, a `use` path) are left out.
fn node_graph(nodes: &[Node], edges: &[Edge]) -> NodeGraph {
    let mut nodes: Vec<Node> = nodes.to_vec();
    nodes.sort_by(by_location);
    let index: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();

    let mut counts: HashMap<(usize, usize, bool), usize> = HashMap::new();
    for edge in edges {
        let (Some(&from), Some(&to)) = (
            index.get(edge.source_id.as_str()),
            index.get(edge.target_id.as_str()),
        ) else {
            continue;
        };
        if from != to {
            let contains = edge.kind == EdgeKind::Contains;
            *counts.entry((from, to, contains)).or_default() += 1;
        }
    }
    let mut links: Vec<NodeLink> = counts
        .into_iter()
        .map(|((from, to, contains), count)| NodeLink {
            from,
            to,
            contains,
            count,
        })
        .collect();
    links.sort_by_key(|l| (l.from, l.to, l.contains));
    NodeGraph { nodes, links }
}

fn by_location(a: &Node, b: &Node) -> std::cmp::Ordering {
    (&a.path, a.start_line, &a.name).cmp(&(&b.path, b.start_line, &b.name))
}

/// Files as nodes, with one link per pair of files that call into each other.
fn file_graph(
    nodes: &[Node],
    callers: &HashMap<&str, HashSet<&str>>,
    by_id: &HashMap<&str, &Node>,
) -> FileGraph {
    let mut files: Vec<Node> = nodes
        .iter()
        .filter(|n| n.kind == NodeKind::File)
        .cloned()
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let index: HashMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.path.as_str(), i))
        .collect();

    let mut counts: HashMap<(usize, usize), usize> = HashMap::new();
    for (target, sources) in callers {
        let Some(&to) = by_id.get(target).and_then(|t| index.get(t.path.as_str())) else {
            continue;
        };
        for source in sources {
            let Some(&from) = by_id.get(source).and_then(|s| index.get(s.path.as_str())) else {
                continue;
            };
            if from != to {
                *counts.entry((from, to)).or_default() += 1;
            }
        }
    }
    let mut links: Vec<FileLink> = counts
        .into_iter()
        .map(|((from, to), calls)| FileLink { from, to, calls })
        .collect();
    links.sort_by_key(|l| (l.from, l.to));
    FileGraph { files, links }
}

/// A file is referenced when another file calls into it, or when a project
/// `use` path names its module (`crate::models::Thing` names `models`).
fn unreferenced_files(graph: &FileGraph, edges: &[Edge]) -> Vec<Node> {
    let called: HashSet<usize> = graph.links.iter().map(|l| l.to).collect();
    let imported: HashSet<&str> = edges
        .iter()
        .filter(|e| e.kind == EdgeKind::Imports)
        .flat_map(|e| e.target_id.split("::"))
        .filter(|segment| !matches!(*segment, "crate" | "super" | "self"))
        .collect();

    graph
        .files
        .iter()
        .enumerate()
        .filter(|(index, file)| {
            let path = Path::new(&file.path);
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let in_tests = path.components().any(|c| c.as_os_str() == "tests");
            let module = match path.file_stem().and_then(|s| s.to_str()) {
                Some("mod") => path.parent().and_then(|p| p.file_name()),
                stem => stem.map(std::ffi::OsStr::new),
            }
            .and_then(|m| m.to_str())
            .unwrap_or("");
            !called.contains(index)
                && !in_tests
                && !ENTRY_FILES.contains(&name)
                && !imported.contains(module)
        })
        .map(|(_, file)| file.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn function(path: &str, name: &str) -> Node {
        node(&format!("{path}:{name}"), NodeKind::Function, name, path)
    }

    fn file(path: &str) -> Node {
        node(path, NodeKind::File, path, path)
    }

    fn call(from: &str, to: &str) -> Edge {
        Edge {
            source_id: from.to_string(),
            target_id: to.to_string(),
            kind: EdgeKind::Calls,
            provenance: "Resolved".to_string(),
            confidence: 0.9,
        }
    }

    fn names(nodes: &[Node]) -> Vec<&str> {
        nodes.iter().map(|n| n.name.as_str()).collect()
    }

    #[test]
    fn finds_unreferenced_and_ambiguous_symbols() {
        let nodes = vec![
            file("src/a.rs"),
            function("src/a.rs", "entry"),
            function("src/a.rs", "used"),
            function("src/a.rs", "dead"),
            function("src/a.rs", "maybe"),
            function("src/a.rs", "main"),
        ];
        let edges = vec![
            call("src/a.rs:entry", "src/a.rs:used"),
            // Could not be resolved: points at the name as written.
            call("src/a.rs:entry", "Thing::maybe"),
            // Recursion does not make a function used.
            call("src/a.rs:dead", "src/a.rs:dead"),
        ];
        let analysis = analyze(&nodes, &edges);
        assert_eq!(names(&analysis.unreferenced), ["dead", "entry"]);
        assert_eq!(names(&analysis.ambiguous), ["maybe"]);
    }

    #[test]
    fn node_graph_links_every_kind_of_node() {
        let mut edges = vec![
            call("src/a.rs:run", "src/a.rs:help"),
            // Points at text, not a node: left out.
            call("src/a.rs:run", "Thing::elsewhere"),
        ];
        for id in ["src/a.rs:run", "src/a.rs:help", "src/a.rs:Thing"] {
            edges.push(Edge {
                source_id: "src/a.rs".to_string(),
                target_id: id.to_string(),
                kind: EdgeKind::Contains,
                provenance: "Static".to_string(),
                confidence: 1.0,
            });
        }
        let nodes = vec![
            file("src/a.rs"),
            function("src/a.rs", "run"),
            function("src/a.rs", "help"),
            node("src/a.rs:Thing", NodeKind::Struct, "Thing", "src/a.rs"),
        ];
        let graph = analyze(&nodes, &edges).node_graph;
        assert_eq!(graph.nodes.len(), 4);
        assert_eq!(graph.links.len(), 4);
        assert_eq!(graph.links.iter().filter(|l| l.contains).count(), 3);
        let calls: Vec<_> = graph.links.iter().filter(|l| !l.contains).collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(graph.nodes[calls[0].from].name, "run");
        assert_eq!(graph.nodes[calls[0].to].name, "help");
    }

    #[test]
    fn finds_multi_referenced_symbols() {
        let nodes = vec![
            function("src/a.rs", "a1"),
            function("src/a.rs", "a2"),
            function("src/b.rs", "b1"),
            function("src/c.rs", "hub"),
            function("src/c.rs", "twice"),
        ];
        let edges = vec![
            call("src/a.rs:a1", "src/c.rs:hub"),
            call("src/a.rs:a2", "src/c.rs:hub"),
            call("src/b.rs:b1", "src/c.rs:hub"),
            // The same caller twice counts once.
            call("src/a.rs:a1", "src/c.rs:twice"),
            call("src/a.rs:a1", "src/c.rs:twice"),
        ];
        let analysis = analyze(&nodes, &edges);
        assert_eq!(analysis.multi_referenced.len(), 1);
        let hub = &analysis.multi_referenced[0];
        assert_eq!(hub.node.name, "hub");
        assert_eq!((hub.callers, hub.caller_files), (3, 2));
    }

    #[test]
    fn builds_file_links_and_finds_unreferenced_files() {
        let nodes = vec![
            file("src/lib.rs"),
            file("src/a.rs"),
            file("src/b.rs"),
            file("src/orphan.rs"),
            file("src/models/mod.rs"),
            file("tests/it.rs"),
            function("src/a.rs", "run"),
            function("src/b.rs", "help"),
        ];
        let mut edges = vec![call("src/a.rs:run", "src/b.rs:help")];
        edges.push(Edge {
            source_id: "src/lib.rs".to_string(),
            target_id: "crate::models::Thing".to_string(),
            kind: EdgeKind::Imports,
            provenance: "Static".to_string(),
            confidence: 1.0,
        });
        let analysis = analyze(&nodes, &edges);

        let graph = &analysis.file_graph;
        assert_eq!(graph.links.len(), 1);
        let link = &graph.links[0];
        assert_eq!(graph.files[link.from].path, "src/a.rs");
        assert_eq!(graph.files[link.to].path, "src/b.rs");
        // `a.rs` is never called into or imported; `lib.rs` and `tests/` are
        // entry points, `models/mod.rs` is named by a `use` path.
        assert_eq!(
            names(&analysis.unreferenced_files),
            ["src/a.rs", "src/orphan.rs"]
        );
    }
}
