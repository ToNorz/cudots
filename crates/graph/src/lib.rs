mod analysis;
mod scope;

pub use analysis::{
    analyze, FileGraph, FileLink, GraphAnalysis, NodeGraph, NodeLink, Referenced,
    MULTI_REFERENCE_MIN,
};
pub use scope::{ChildKind, Scope, ScopeChild, ScopeLink, ScopeView, OUTSIDE_MAX, SCOPE_MAX};

use cudots_core::errors::CudotsError;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use storage::{DbEdge, DbNode, Storage};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum NodeKind {
    Repository,
    Directory,
    File,
    Module,
    Function,
    Method,
    Class,
    Struct,
    Interface,
    Type,
    Route,
    Test,
    Config,
    Dependency,
    Other(String),
}

impl std::fmt::Display for NodeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Repository => write!(f, "Repository"),
            Self::Directory => write!(f, "Directory"),
            Self::File => write!(f, "File"),
            Self::Module => write!(f, "Module"),
            Self::Function => write!(f, "Function"),
            Self::Method => write!(f, "Method"),
            Self::Class => write!(f, "Class"),
            Self::Struct => write!(f, "Struct"),
            Self::Interface => write!(f, "Interface"),
            Self::Type => write!(f, "Type"),
            Self::Route => write!(f, "Route"),
            Self::Test => write!(f, "Test"),
            Self::Config => write!(f, "Config"),
            Self::Dependency => write!(f, "Dependency"),
            Self::Other(s) => write!(f, "{}", s),
        }
    }
}

impl From<&str> for NodeKind {
    fn from(s: &str) -> Self {
        match s {
            "Repository" => Self::Repository,
            "Directory" => Self::Directory,
            "File" => Self::File,
            "Module" => Self::Module,
            "Function" => Self::Function,
            "Method" => Self::Method,
            "Class" => Self::Class,
            "Struct" => Self::Struct,
            "Interface" => Self::Interface,
            "Type" => Self::Type,
            "Route" => Self::Route,
            "Test" => Self::Test,
            "Config" => Self::Config,
            "Dependency" => Self::Dependency,
            other => Self::Other(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum EdgeKind {
    Contains,
    Imports,
    Exports,
    Calls,
    References,
    Implements,
    Extends,
    RoutesTo,
    Tests,
    DependsOn,
    PotentiallyAffects,
    Other(String),
}

impl std::fmt::Display for EdgeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Contains => write!(f, "Contains"),
            Self::Imports => write!(f, "Imports"),
            Self::Exports => write!(f, "Exports"),
            Self::Calls => write!(f, "Calls"),
            Self::References => write!(f, "References"),
            Self::Implements => write!(f, "Implements"),
            Self::Extends => write!(f, "Extends"),
            Self::RoutesTo => write!(f, "RoutesTo"),
            Self::Tests => write!(f, "Tests"),
            Self::DependsOn => write!(f, "DependsOn"),
            Self::PotentiallyAffects => write!(f, "PotentiallyAffects"),
            Self::Other(s) => write!(f, "{}", s),
        }
    }
}

impl From<&str> for EdgeKind {
    fn from(s: &str) -> Self {
        match s {
            "Contains" => Self::Contains,
            "Imports" => Self::Imports,
            "Exports" => Self::Exports,
            "Calls" => Self::Calls,
            "References" => Self::References,
            "Implements" => Self::Implements,
            "Extends" => Self::Extends,
            "RoutesTo" => Self::RoutesTo,
            "Tests" => Self::Tests,
            "DependsOn" => Self::DependsOn,
            "PotentiallyAffects" => Self::PotentiallyAffects,
            other => Self::Other(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub kind: NodeKind,
    pub name: String,
    pub path: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub metadata: Option<serde_json::Value>,
}

impl From<DbNode> for Node {
    fn from(db: DbNode) -> Self {
        let metadata = db.metadata.and_then(|m| serde_json::from_str(&m).ok());
        Self {
            id: db.id,
            kind: NodeKind::from(db.kind.as_str()),
            name: db.name,
            path: db.path,
            start_line: db.start_line,
            end_line: db.end_line,
            metadata,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Edge {
    pub source_id: String,
    pub target_id: String,
    pub kind: EdgeKind,
    pub provenance: String,
    pub confidence: f32,
}

impl From<DbEdge> for Edge {
    fn from(db: DbEdge) -> Self {
        Self {
            source_id: db.source_id,
            target_id: db.target_id,
            kind: EdgeKind::from(db.kind.as_str()),
            provenance: db.provenance,
            confidence: db.confidence,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectOverview {
    pub total_nodes: usize,
    pub total_files: usize,
    pub files: Vec<String>,
    pub modules: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Neighborhood {
    pub root: Node,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

pub struct CodebaseGraph {
    storage: Arc<Storage>,
}

impl CodebaseGraph {
    pub fn new(storage: Arc<Storage>) -> Self {
        Self { storage }
    }

    pub fn insert_node(&self, node: Node) -> Result<(), CudotsError> {
        let meta_str = node.metadata.map(|m| m.to_string());
        let db_node = DbNode {
            id: node.id,
            kind: node.kind.to_string(),
            name: node.name,
            path: node.path,
            start_line: node.start_line,
            end_line: node.end_line,
            metadata: meta_str,
        };
        self.storage.insert_node(&db_node)
    }

    pub fn insert_edge(&self, edge: Edge) -> Result<(), CudotsError> {
        let db_edge = DbEdge {
            source_id: edge.source_id,
            target_id: edge.target_id,
            kind: edge.kind.to_string(),
            provenance: edge.provenance,
            confidence: edge.confidence,
        };
        self.storage.insert_edge(&db_edge)
    }

    pub fn get_project_overview(&self) -> Result<ProjectOverview, CudotsError> {
        let nodes = self.storage.get_all_nodes(1000)?;
        let total_nodes = nodes.len();
        let mut files = HashSet::new();
        let mut modules = HashSet::new();

        for n in &nodes {
            match n.kind.as_str() {
                "File" => {
                    files.insert(n.path.clone());
                }
                "Module" => {
                    modules.insert(n.name.clone());
                }
                _ => {}
            }
        }

        let mut files_vec: Vec<_> = files.into_iter().collect();
        files_vec.sort();
        let mut modules_vec: Vec<_> = modules.into_iter().collect();
        modules_vec.sort();

        Ok(ProjectOverview {
            total_nodes,
            total_files: files_vec.len(),
            files: files_vec,
            modules: modules_vec,
        })
    }

    pub fn find_symbol(&self, name: &str) -> Result<Vec<Node>, CudotsError> {
        let db_nodes = self.storage.find_nodes_by_name(name)?;
        Ok(db_nodes.into_iter().map(Node::from).collect())
    }

    pub fn get_node(&self, id: &str) -> Result<Option<Node>, CudotsError> {
        let node_opt = self.storage.get_node(id)?;
        Ok(node_opt.map(Node::from))
    }

    pub fn get_all_nodes(&self, limit: usize) -> Result<Vec<Node>, CudotsError> {
        let db_nodes = self.storage.get_all_nodes(limit)?;
        Ok(db_nodes.into_iter().map(Node::from).collect())
    }

    pub fn get_all_edges(&self, limit: usize) -> Result<Vec<Edge>, CudotsError> {
        let db_edges = self.storage.get_all_edges(limit)?;
        Ok(db_edges.into_iter().map(Edge::from).collect())
    }

    pub fn get_callers(&self, symbol_id: &str) -> Result<Vec<Node>, CudotsError> {
        let incoming = self.storage.get_incoming_edges(symbol_id)?;
        let mut callers = Vec::new();

        for edge in incoming {
            if edge.kind == "Calls" {
                if let Some(node) = self.storage.get_node(&edge.source_id)? {
                    callers.push(Node::from(node));
                }
            }
        }

        Ok(callers)
    }

    pub fn get_callees(&self, symbol_id: &str) -> Result<Vec<Node>, CudotsError> {
        let outgoing = self.storage.get_outgoing_edges(symbol_id)?;
        let mut callees = Vec::new();

        for edge in outgoing {
            if edge.kind == "Calls" {
                if let Some(node) = self.storage.get_node(&edge.target_id)? {
                    callees.push(Node::from(node));
                }
            }
        }

        Ok(callees)
    }

    pub fn get_imports(&self, file_path: &str) -> Result<Vec<Node>, CudotsError> {
        let outgoing = self.storage.get_outgoing_edges(file_path)?;
        let mut imports = Vec::new();

        for edge in outgoing {
            if edge.kind == "Imports" {
                if let Some(node) = self.storage.get_node(&edge.target_id)? {
                    imports.push(Node::from(node));
                }
            }
        }

        Ok(imports)
    }

    pub fn expand_neighborhood(
        &self,
        root_id: &str,
        max_depth: usize,
        max_nodes: usize,
    ) -> Result<Neighborhood, CudotsError> {
        let root_db = self.storage.get_node(root_id)?.ok_or_else(|| {
            CudotsError::ConfigError(format!("Root node '{}' not found", root_id))
        })?;
        let root = Node::from(root_db);

        let mut visited = HashSet::new();
        visited.insert(root_id.to_string());

        let mut queue = VecDeque::new();
        queue.push_back((root_id.to_string(), 0));

        let mut result_nodes = Vec::new();
        let mut result_edges = Vec::new();

        while let Some((curr_id, depth)) = queue.pop_front() {
            if depth >= max_depth || visited.len() >= max_nodes {
                continue;
            }

            // Outgoing edges
            let outgoing = self.storage.get_outgoing_edges(&curr_id)?;
            for edge in outgoing {
                result_edges.push(Edge::from(edge.clone()));
                if !visited.contains(&edge.target_id) && visited.len() < max_nodes {
                    visited.insert(edge.target_id.clone());
                    if let Some(target_node) = self.storage.get_node(&edge.target_id)? {
                        result_nodes.push(Node::from(target_node));
                        queue.push_back((edge.target_id, depth + 1));
                    }
                }
            }

            // Incoming edges
            let incoming = self.storage.get_incoming_edges(&curr_id)?;
            for edge in incoming {
                result_edges.push(Edge::from(edge.clone()));
                if !visited.contains(&edge.source_id) && visited.len() < max_nodes {
                    visited.insert(edge.source_id.clone());
                    if let Some(source_node) = self.storage.get_node(&edge.source_id)? {
                        result_nodes.push(Node::from(source_node));
                        queue.push_back((edge.source_id, depth + 1));
                    }
                }
            }
        }

        Ok(Neighborhood {
            root,
            nodes: result_nodes,
            edges: result_edges,
        })
    }

    pub fn get_impacted_nodes(
        &self,
        target_id_or_path: &str,
        max_depth: usize,
    ) -> Result<Vec<Node>, CudotsError> {
        let mut seed_nodes = Vec::new();
        if let Some(node) = self.storage.get_node(target_id_or_path)? {
            seed_nodes.push(Node::from(node));
        } else {
            let by_name = self.storage.find_nodes_by_name(target_id_or_path)?;
            for n in by_name {
                if n.path == target_id_or_path
                    || n.id == target_id_or_path
                    || n.name == target_id_or_path
                {
                    seed_nodes.push(Node::from(n));
                }
            }
        }

        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        for seed in &seed_nodes {
            visited.insert(seed.id.clone());
            queue.push_back((seed.id.clone(), 0));
        }

        let mut impacted = Vec::new();
        while let Some((curr_id, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            let incoming = self.storage.get_incoming_edges(&curr_id)?;
            for edge in incoming {
                if !visited.contains(&edge.source_id) {
                    visited.insert(edge.source_id.clone());
                    if let Some(src_node) = self.storage.get_node(&edge.source_id)? {
                        let node = Node::from(src_node);
                        impacted.push(node);
                        queue.push_back((edge.source_id, depth + 1));
                    }
                }
            }
        }

        Ok(impacted)
    }

    pub fn export_graph_json(&self) -> Result<serde_json::Value, CudotsError> {
        let nodes = self.get_all_nodes(10000)?;
        let edges = self.get_all_edges(50000)?;
        Ok(serde_json::json!({
            "nodes": nodes,
            "edges": edges,
        }))
    }

    pub fn export_graph_dot(&self) -> Result<String, CudotsError> {
        let nodes = self.get_all_nodes(5000)?;
        let edges = self.get_all_edges(10000)?;
        let mut dot = String::from("digraph CodebaseGraph {\n  rankdir=LR;\n  node [shape=box, style=rounded, fontname=\"Helvetica\"];\n  edge [fontname=\"Helvetica\", fontsize=10];\n\n");
        for n in nodes {
            let label = format!("{}\\n({})", n.name.replace('\"', "\\\""), n.kind);
            dot.push_str(&format!(
                "  \"{}\" [label=\"{}\"];\n",
                n.id.replace('\"', "\\\""),
                label
            ));
        }
        for e in edges {
            dot.push_str(&format!(
                "  \"{}\" -> \"{}\" [label=\"{}\"];\n",
                e.source_id.replace('\"', "\\\""),
                e.target_id.replace('\"', "\\\""),
                e.kind
            ));
        }
        dot.push_str("}\n");
        Ok(dot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_codebase_graph_operations() {
        let storage = Arc::new(Storage::in_memory().unwrap());
        let graph = CodebaseGraph::new(storage);

        let n_file = Node {
            id: "src/main.rs".to_string(),
            kind: NodeKind::File,
            name: "main.rs".to_string(),
            path: "src/main.rs".to_string(),
            start_line: None,
            end_line: None,
            metadata: None,
        };

        let n_func = Node {
            id: "src/main.rs:run".to_string(),
            kind: NodeKind::Function,
            name: "run".to_string(),
            path: "src/main.rs".to_string(),
            start_line: Some(10),
            end_line: Some(25),
            metadata: None,
        };

        let n_callee = Node {
            id: "src/main.rs:helper".to_string(),
            kind: NodeKind::Function,
            name: "helper".to_string(),
            path: "src/main.rs".to_string(),
            start_line: Some(30),
            end_line: Some(40),
            metadata: None,
        };

        graph.insert_node(n_file).unwrap();
        graph.insert_node(n_func).unwrap();
        graph.insert_node(n_callee).unwrap();

        let edge = Edge {
            source_id: "src/main.rs:run".to_string(),
            target_id: "src/main.rs:helper".to_string(),
            kind: EdgeKind::Calls,
            provenance: "Static".to_string(),
            confidence: 1.0,
        };
        graph.insert_edge(edge).unwrap();

        let overview = graph.get_project_overview().unwrap();
        assert_eq!(overview.total_files, 1);
        assert_eq!(overview.files, vec!["src/main.rs"]);

        let callees = graph.get_callees("src/main.rs:run").unwrap();
        assert_eq!(callees.len(), 1);
        assert_eq!(callees[0].name, "helper");

        let callers = graph.get_callers("src/main.rs:helper").unwrap();
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].name, "run");

        let neighborhood = graph.expand_neighborhood("src/main.rs:run", 2, 10).unwrap();
        assert_eq!(neighborhood.nodes.len(), 1);
        assert_eq!(neighborhood.nodes[0].name, "helper");

        let impacted = graph.get_impacted_nodes("src/main.rs:helper", 2).unwrap();
        assert_eq!(impacted.len(), 1);
        assert_eq!(impacted[0].name, "run");

        let json_export = graph.export_graph_json().unwrap();
        assert!(json_export.get("nodes").is_some());
        assert!(json_export.get("edges").is_some());

        let dot_export = graph.export_graph_dot().unwrap();
        assert!(dot_export.contains("digraph CodebaseGraph"));
    }
}
