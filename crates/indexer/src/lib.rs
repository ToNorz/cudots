pub mod rust_parser;

use conets_core::errors::ConetsError;
use graph::{CodebaseGraph, Edge, Node, NodeKind};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use storage::Storage;
use walkdir::WalkDir;

#[derive(Debug, Clone, Default)]
pub struct IndexStats {
    pub files_scanned: usize,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub nodes_created: usize,
    pub edges_created: usize,
}

pub struct Indexer {
    storage: Arc<Storage>,
    graph: Arc<CodebaseGraph>,
}

impl Indexer {
    pub fn new(storage: Arc<Storage>, graph: Arc<CodebaseGraph>) -> Self {
        Self { storage, graph }
    }

    pub fn is_source_file(path: &Path) -> bool {
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            matches!(
                ext,
                "rs" | "ts"
                    | "tsx"
                    | "js"
                    | "jsx"
                    | "py"
                    | "go"
                    | "java"
                    | "c"
                    | "cpp"
                    | "cc"
                    | "cxx"
                    | "h"
                    | "hpp"
                    | "cs"
                    | "rb"
                    | "php"
                    | "swift"
                    | "kt"
                    | "scala"
            )
        } else {
            false
        }
    }

    pub fn is_ignored_path(path: &Path) -> bool {
        let components: Vec<_> = path
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect();
        for comp in &components {
            if comp.starts_with('.') && comp != "." {
                return true;
            }
            let comp_str = comp.as_ref();
            if matches!(
                comp_str,
                "target"
                    | "node_modules"
                    | "vendor"
                    | "venv"
                    | ".venv"
                    | "env"
                    | ".env"
                    | "virtualenv"
                    | "__pycache__"
                    | ".pytest_cache"
                    | ".mypy_cache"
                    | "deps"
                    | "packages"
                    | "Pods"
                    | "Carthage"
                    | ".cargo"
                    | ".cunets"
                    | ".conets"
                    | "site-packages"
                    | "bower_components"
                    | "third_party"
                    | "extern"
                    | "external"
                    | "dist"
                    | "build"
                    | "out"
                    | "bin"
                    | "obj"
                    | ".git"
            ) {
                return true;
            }
        }

        let path_str = path.to_string_lossy();
        if path_str.ends_with(".db")
            || path_str.ends_with(".db-shm")
            || path_str.ends_with(".db-wal")
            || path_str.ends_with(".sqlite")
            || path_str.ends_with(".lock")
            || path_str.ends_with("-lock.json")
            || path_str.ends_with(".lockb")
        {
            return true;
        }

        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if matches!(
            file_name.as_str(),
            "Cargo.lock"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "bun.lockb"
                | "poetry.lock"
                | "Pipfile.lock"
                | "composer.lock"
        ) {
            return true;
        }

        // Only index actual source code files in the codebase graph
        if !Self::is_source_file(path) {
            return true;
        }

        false
    }

    pub fn compute_file_hash(path: &Path) -> Result<String, ConetsError> {
        let content = fs::read(path).map_err(|e| {
            ConetsError::ConfigError(format!(
                "Failed to read file for hashing {}: {}",
                path.display(),
                e
            ))
        })?;
        let mut hasher = Sha256::new();
        hasher.update(&content);
        Ok(format!("{:x}", hasher.finalize()))
    }

    pub fn index_workspace(&self, workspace_root: &Path) -> Result<IndexStats, ConetsError> {
        let mut stats = IndexStats::default();

        let walker = WalkDir::new(workspace_root)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                if e.file_type().is_dir() {
                    if name.starts_with('.') {
                        return false;
                    }
                    if matches!(
                        name.as_ref(),
                        "target"
                            | "node_modules"
                            | "vendor"
                            | "venv"
                            | ".venv"
                            | "env"
                            | "virtualenv"
                            | "__pycache__"
                            | "deps"
                            | "packages"
                            | "Pods"
                            | "Carthage"
                            | ".cargo"
                            | ".cunets"
                            | ".conets"
                            | "dist"
                            | "build"
                            | "out"
                            | "bin"
                            | "obj"
                            | "third_party"
                            | "external"
                    ) {
                        return false;
                    }
                }
                true
            })
            .filter_map(|e| e.ok());

        for entry in walker {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            let rel_path = path
                .strip_prefix(workspace_root)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();

            if Self::is_ignored_path(Path::new(&rel_path)) {
                continue;
            }

            stats.files_scanned += 1;

            let hash = match Self::compute_file_hash(path) {
                Ok(h) => h,
                Err(_) => continue,
            };

            let prev_hash = self.storage.get_file_hash(&rel_path)?;
            if Some(&hash) == prev_hash.as_ref() {
                stats.files_skipped += 1;
                continue;
            }

            // Invalidate stale graph data for this file
            self.storage.delete_nodes_and_edges_for_path(&rel_path)?;

            // Parse and insert nodes & edges
            let (nodes, edges) = self.index_file(path, &rel_path)?;
            for n in nodes {
                self.graph.insert_node(n)?;
                stats.nodes_created += 1;
            }
            for e in edges {
                self.graph.insert_edge(e)?;
                stats.edges_created += 1;
            }

            self.storage.set_file_hash(&rel_path, &hash)?;
            stats.files_indexed += 1;
        }

        Ok(stats)
    }

    pub fn index_file(
        &self,
        full_path: &Path,
        rel_path: &str,
    ) -> Result<(Vec<Node>, Vec<Edge>), ConetsError> {
        let content = match fs::read_to_string(full_path) {
            Ok(c) => c,
            Err(_) => return Ok((Vec::new(), Vec::new())),
        };

        let mut nodes = Vec::new();
        let mut edges = Vec::new();

        // 1. File node for the source code file
        nodes.push(Node {
            id: rel_path.to_string(),
            name: Path::new(rel_path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            kind: NodeKind::File,
            path: rel_path.to_string(),
            start_line: Some(1),
            end_line: Some(content.lines().count() as u32),
            metadata: None,
        });

        // 2. Language-specific parsing
        if rel_path.ends_with(".rs") {
            rust_parser::parse_rust_file(rel_path, &content, &mut nodes, &mut edges);
        }

        Ok((nodes, edges))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn test_indexer_flow() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let storage = Arc::new(Storage::open(db_path).unwrap());
        let graph = Arc::new(CodebaseGraph::new(storage.clone()));
        let indexer = Indexer::new(storage, graph.clone());

        let file_path = dir.path().join("main.rs");
        let mut file = File::create(&file_path).unwrap();
        writeln!(
            file,
            r#"
            fn add(a: i32, b: i32) -> i32 {{
                a + b
            }}

            fn main() {{
                add(1, 2);
            }}
            "#
        )
        .unwrap();

        let stats = indexer.index_workspace(dir.path()).unwrap();
        assert_eq!(stats.files_scanned, 1);
        assert_eq!(stats.files_indexed, 1);
        assert!(stats.nodes_created >= 2);

        // Run index again: file hash matches, should be skipped
        let stats2 = indexer.index_workspace(dir.path()).unwrap();
        assert_eq!(stats2.files_scanned, 1);
        assert_eq!(stats2.files_indexed, 0);
        assert_eq!(stats2.files_skipped, 1);
    }

    #[test]
    fn test_indexer_filters_dependencies_and_junk_calls() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let storage = Arc::new(Storage::open(db_path).unwrap());
        let graph = Arc::new(CodebaseGraph::new(storage.clone()));
        let indexer = Indexer::new(storage, graph.clone());

        // Create ignored dependency files
        let vendor_dir = dir.path().join("vendor");
        fs::create_dir(&vendor_dir).unwrap();
        fs::write(vendor_dir.join("lib.rs"), "pub fn vendor_fn() {}").unwrap();
        fs::write(dir.path().join("Cargo.lock"), "# lockfile").unwrap();
        fs::write(dir.path().join("README.md"), "# Readme").unwrap();

        // Create real source file with junk calls and external imports
        let file_path = dir.path().join("service.rs");
        let mut file = File::create(&file_path).unwrap();
        writeln!(
            file,
            r#"
            use std::sync::Arc;
            use crate::other::helper;

            pub fn process_data(val: &str) -> String {{
                let s = val.to_string();
                let u = s.clone();
                helper();
                u
            }}
            "#
        )
        .unwrap();

        let stats = indexer.index_workspace(dir.path()).unwrap();
        // vendor/lib.rs, Cargo.lock, README.md must be ignored, only service.rs scanned & indexed
        assert_eq!(stats.files_scanned, 1);
        assert_eq!(stats.files_indexed, 1);

        // Verify std::sync::Arc is NOT imported, but crate::other::helper IS
        let (_nodes, edges) = indexer.index_file(&file_path, "service.rs").unwrap();
        assert!(!edges.iter().any(|e| e.target_id.contains("std::sync::Arc")));
        assert!(edges.iter().any(|e| e.target_id == "crate::other::helper"));

        // Verify to_string and clone are NOT in Calls edges, but helper IS
        let call_targets: Vec<_> = edges
            .iter()
            .filter(|e| e.kind == graph::EdgeKind::Calls)
            .map(|e| e.target_id.as_str())
            .collect();
        assert!(!call_targets.contains(&"to_string"));
        assert!(!call_targets.contains(&"clone"));
        assert!(call_targets.contains(&"helper"));
    }
}
