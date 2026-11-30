pub mod parser;
mod resolve;

use cudots_core::errors::CudotsError;
use graph::{CodebaseGraph, Edge, Node, NodeKind};
use parser::Language;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use storage::Storage;
use walkdir::WalkDir;

/// Change this when the parser changes, so unchanged files are read again.
const PARSER_VERSION: &str = "tree-sitter-1";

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

    /// Hidden folders, dependencies and build output.
    fn is_ignored_name(name: &str) -> bool {
        (name.starts_with('.') && name != ".")
            || matches!(
                name,
                "target"
                    | "node_modules"
                    | "vendor"
                    | "venv"
                    | "env"
                    | "virtualenv"
                    | "__pycache__"
                    | "deps"
                    | "packages"
                    | "Pods"
                    | "Carthage"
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
            )
    }

    pub fn is_ignored_path(path: &Path) -> bool {
        let in_ignored_folder = path
            .components()
            .any(|c| Self::is_ignored_name(&c.as_os_str().to_string_lossy()));

        // Only source code files go in the codebase graph.
        in_ignored_folder || !Self::is_source_file(path)
    }

    pub fn compute_file_hash(path: &Path) -> Result<String, CudotsError> {
        let content = fs::read(path).map_err(|e| {
            CudotsError::ConfigError(format!(
                "Failed to read file for hashing {}: {}",
                path.display(),
                e
            ))
        })?;
        let mut hasher = Sha256::new();
        hasher.update(&content);
        Ok(format!("{:x}", hasher.finalize()))
    }

    pub fn index_workspace(&self, workspace_root: &Path) -> Result<IndexStats, CudotsError> {
        let mut stats = IndexStats::default();

        let walker = WalkDir::new(workspace_root)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || !e.file_type().is_dir()
                    || !Self::is_ignored_name(&e.file_name().to_string_lossy())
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
                Ok(h) => format!("{PARSER_VERSION}:{h}"),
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

        // Second pass: every file is saved now, so calls can be connected.
        stats.edges_created += resolve::resolve_calls(&self.graph, &self.storage)?;

        Ok(stats)
    }

    pub fn index_file(
        &self,
        full_path: &Path,
        rel_path: &str,
    ) -> Result<(Vec<Node>, Vec<Edge>), CudotsError> {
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

        // 2. Functions, types and calls
        if let Some(language) = Language::from_path(rel_path) {
            parser::parse_file(language, rel_path, &content, &mut nodes, &mut edges).map_err(
                |e| CudotsError::ConfigError(format!("Failed to parse {}: {}", rel_path, e)),
            )?;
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
    fn test_calls_are_connected_across_files_and_survive_reindex() {
        let dir = tempdir().unwrap();
        let storage = Arc::new(Storage::open(dir.path().join("test.db")).unwrap());
        let graph = Arc::new(CodebaseGraph::new(storage.clone()));
        let indexer = Indexer::new(storage, graph.clone());

        fs::write(dir.path().join("math.rs"), "pub fn add_numbers() {}\n").unwrap();
        fs::write(
            dir.path().join("main.rs"),
            "fn main() {\n    add_numbers();\n}\n",
        )
        .unwrap();
        indexer.index_workspace(dir.path()).unwrap();

        let callers = graph.get_callers("math.rs:add_numbers").unwrap();
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].id, "main.rs:main");

        // Only math.rs changes. The link from main.rs must come back.
        fs::write(dir.path().join("math.rs"), "\npub fn add_numbers() {}\n").unwrap();
        indexer.index_workspace(dir.path()).unwrap();

        let callees = graph.get_callees("main.rs:main").unwrap();
        assert_eq!(callees.len(), 1);
        assert_eq!(callees[0].id, "math.rs:add_numbers");
    }

    #[test]
    fn test_every_language_connects_a_call() {
        // Each file defines `helper` and a `start` function that calls it.
        let samples = [
            ("a.rs", "fn helper() {}\nfn start(\n) {\n    helper();\n}\n"),
            (
                "a.py",
                "def helper():\n    pass\ndef start():\n    helper()\n",
            ),
            (
                "a.js",
                "function helper() {}\nconst start = () => { helper(); };\n",
            ),
            (
                "a.ts",
                "function helper(): void {}\nfunction start(): void { helper(); }\n",
            ),
            (
                "a.tsx",
                "function helper() {}\nfunction start() { helper(); return <div />; }\n",
            ),
            (
                "a.go",
                "package a\nfunc helper() {}\nfunc start() { helper() }\n",
            ),
            (
                "A.java",
                "class A { void helper() {} void start() { helper(); } }\n",
            ),
            (
                "a.c",
                "void helper(void) {}\nvoid start(void) { helper(); }\n",
            ),
            (
                "a.cpp",
                "class A { void helper() {} void start() { this->helper(); } };\n",
            ),
            (
                "a.cs",
                "class A { void helper() {} void start() { helper(); } }\n",
            ),
            ("a.rb", "def helper\nend\ndef start\n  helper()\nend\n"),
            (
                "a.php",
                "<?php\nfunction helper() {}\nfunction start() { helper(); }\n",
            ),
            ("a.swift", "func helper() {}\nfunc start() { helper() }\n"),
            ("a.kt", "fun helper() {}\nfun start() { helper() }\n"),
            (
                "a.scala",
                "object A { def helper(): Unit = {}\n def start(): Unit = { helper() } }\n",
            ),
        ];

        for (file, source) in samples {
            let dir = tempdir().unwrap();
            let storage = Arc::new(Storage::in_memory().unwrap());
            let graph = Arc::new(CodebaseGraph::new(storage.clone()));
            fs::write(dir.path().join(file), source).unwrap();
            Indexer::new(storage, graph.clone())
                .index_workspace(dir.path())
                .unwrap();

            let helper = graph
                .find_symbol("helper")
                .unwrap()
                .into_iter()
                .find(|n| n.name == "helper")
                .unwrap_or_else(|| panic!("{file}: helper was not found"));
            let callers = graph.get_callers(&helper.id).unwrap();
            assert!(
                callers.iter().any(|c| c.name == "start"),
                "{file}: start should call helper"
            );
        }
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
