//! Second pass of indexing: connect each call to the function it refers to.
//!
//! The first pass saves a call as written in the code, e.g. `Theme::border`.
//! Functions are saved with a full ID, e.g.
//! `crates/gui/src/theme.rs:Theme::border`.
//! This pass adds a second edge that points to the full ID. The original edge
//! is kept, so the links can be rebuilt after any file changes.

use crate::parser::{Language, ON_VALUE};
use cudots_core::errors::CudotsError;
use graph::{CodebaseGraph, Edge, EdgeKind, Node, NodeKind};
use std::collections::HashMap;
use std::path::Path;
use storage::Storage;

/// Marks the edges made by this pass.
const RESOLVED: &str = "Resolved";

pub fn resolve_calls(graph: &CodebaseGraph, storage: &Storage) -> Result<usize, CudotsError> {
    // 1. Remove the links from the last run.
    storage.delete_edges_by_provenance(RESOLVED)?;

    let nodes = graph.get_all_nodes(i64::MAX as usize)?;

    // 2. Build two address books: by ID, and by function name.
    let mut by_id: HashMap<&str, &Node> = HashMap::new();
    let mut by_name: HashMap<&str, Vec<&Node>> = HashMap::new();
    for node in &nodes {
        if matches!(
            node.kind,
            NodeKind::Function | NodeKind::Method | NodeKind::Test
        ) {
            by_id.insert(&node.id, node);
            by_name.entry(&node.name).or_default().push(node);
        }
    }

    // 3. Look up each call and connect it when there is one clear answer.
    let mut created = 0;
    for call in graph.get_all_edges(i64::MAX as usize)? {
        if call.kind != EdgeKind::Calls {
            continue;
        }
        let Some(caller) = by_id.get(call.source_id.as_str()) else {
            continue;
        };
        let on_value = call.provenance == ON_VALUE;
        if let Some((target, confidence)) = find_target(caller, &call.target_id, on_value, &by_name)
        {
            graph.insert_edge(Edge {
                source_id: call.source_id,
                target_id: target.id.clone(),
                kind: EdgeKind::Calls,
                provenance: RESOLVED.to_string(),
                confidence,
            })?;
            created += 1;
        }
    }

    Ok(created)
}

/// Picks the function a call refers to, with how sure we are (0.0 to 1.0).
/// Returns `None` when there is no match or more than one possible match.
fn find_target<'a>(
    caller: &Node,
    written: &str,
    on_value: bool,
    by_name: &HashMap<&str, Vec<&'a Node>>,
) -> Option<(&'a Node, f32)> {
    // `Theme::border` -> owner `Theme`, name `border`.
    let (owner, name) = match written.rsplit_once("::") {
        Some((owner, name)) => (Some(owner), name),
        None => (None, written),
    };

    // A Python call can never mean a Rust function.
    let family = |path: &str| Language::from_path(path).map(Language::family);
    let candidates: Vec<&'a Node> = by_name
        .get(name)?
        .iter()
        .copied()
        .filter(|f| family(&f.path) == family(&caller.path))
        .collect();

    let only = |keep: &dyn Fn(&Node) -> bool| {
        let mut matches = candidates.iter().copied().filter(|f| keep(f));
        match (matches.next(), matches.next()) {
            (Some(one), None) => Some(one),
            _ => None,
        }
    };
    let same_file = |f: &Node| f.path == caller.path;

    // `value.name()` could be any type's method, so being in the same file
    // proves nothing. Connect it only if the project has one such name.
    if on_value {
        return only(&|_| true).map(|f| (f, 0.5));
    }

    match owner {
        // `self.name()`: the same type as the caller.
        Some("Self") => {
            let own = owner_of(caller)?;
            only(&|f| same_file(f) && owner_of(f) == Some(own))
                .map(|f| (f, 0.9))
                .or_else(|| only(&|f| owner_of(f) == Some(own)).map(|f| (f, 0.8)))
        }
        // `Owner::name`: a type or a module. An owner from an outside library
        // matches nothing, so the call stays unconnected.
        Some(owner) => only(&|f| owner_of(f) == Some(owner))
            .or_else(|| only(&|f| owner_of(f).is_none() && is_module(&f.path, owner)))
            .map(|f| (f, 0.8)),
        // A plain name: look in the caller's own file first.
        None => {
            if candidates.iter().any(|f| same_file(f)) {
                only(&same_file)
                    .or_else(|| only(&|f| same_file(f) && owner_of(f).is_none()))
                    .map(|f| (f, 0.9))
            } else {
                only(&|_| true).map(|f| (f, 0.6))
            }
        }
    }
}

/// The type a function belongs to, read from an ID like `file:Type::name`.
fn owner_of(function: &Node) -> Option<&str> {
    let full_name = function
        .id
        .strip_prefix(&function.path)?
        .strip_prefix(':')?;
    let (owner, _) = full_name.rsplit_once("::")?;
    Some(owner)
}

/// True when `owner` is the file's module name, or the name of the crate whose
/// `lib.rs` this is.
fn is_module(path: &str, owner: &str) -> bool {
    Path::new(path)
        .file_stem()
        .is_some_and(|stem| stem == owner)
        || path.ends_with(&format!("{owner}/src/lib.rs"))
}
