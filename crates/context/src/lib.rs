use conets_core::errors::ConetsError;
use graph::CodebaseGraph;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    // Standard rule of thumb: ~4 characters per token
    (text.len() + 3) / 4
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceSnippet {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub code: String,
    pub score: f32,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextItem {
    pub title: String,
    pub content: String,
    pub score: f32,
    pub tokens: usize,
    pub provenance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssembledContext {
    pub items: Vec<ContextItem>,
    pub total_tokens: usize,
    pub budget: usize,
    pub omitted_count: usize,
    pub budget_pressure: bool,
}

impl AssembledContext {
    pub fn to_prompt_text(&self) -> String {
        if self.items.is_empty() {
            return String::new();
        }

        let mut out = String::new();
        out.push_str("### Retrieved Codebase Context (Evidence-Backed)\n\n");

        for item in &self.items {
            out.push_str(&format!(
                "#### {} [Provenance: {}]\n```\n{}\n```\n\n",
                item.title, item.provenance, item.content
            ));
        }

        if self.omitted_count > 0 {
            out.push_str(&format!(
                "> Note: {} additional context item(s) were omitted due to the token budget limit ({} tokens).\n\n",
                self.omitted_count, self.budget
            ));
        }

        out
    }
}

pub struct ContextPipeline {
    graph: Arc<CodebaseGraph>,
    workspace_dir: String,
}

impl ContextPipeline {
    pub fn new(graph: Arc<CodebaseGraph>, workspace_dir: String) -> Self {
        Self {
            graph,
            workspace_dir,
        }
    }

    pub fn is_greeting(query: &str) -> bool {
        let trimmed = query.trim().to_lowercase();
        let cleaned: String = trimmed
            .chars()
            .filter(|c| c.is_alphabetic() || c.is_whitespace())
            .collect();
        let words: Vec<&str> = cleaned.split_whitespace().collect();
        if words.is_empty() {
            return true;
        }
        const GREETING_WORDS: &[&str] = &[
            "hey",
            "hi",
            "hello",
            "howdy",
            "yo",
            "sup",
            "greetings",
            "good",
            "morning",
            "afternoon",
            "evening",
        ];
        if words.iter().all(|w| GREETING_WORDS.contains(w)) {
            return true;
        }
        if words.len() <= 3 && (words[0] == "hey" || words[0] == "hi" || words[0] == "hello") {
            return true;
        }
        false
    }

    pub fn extract_keywords(query: &str) -> Vec<String> {
        let stop_words: HashSet<&str> = [
            "the",
            "is",
            "at",
            "which",
            "on",
            "a",
            "an",
            "and",
            "or",
            "in",
            "to",
            "for",
            "of",
            "what",
            "how",
            "why",
            "where",
            "list",
            "show",
            "get",
            "find",
            "all",
            "use",
            "codebase",
            "graph",
            "project",
            "crate",
            "file",
            "files",
            "struct",
            "structs",
            "function",
            "functions",
            "can",
            "you",
            "please",
            "me",
            "tell",
            "describe",
            "with",
            "yes",
            "no",
            "ok",
            "okay",
            "sure",
            "yep",
            "nope",
            "yeah",
            "y",
            "n",
            "do",
            "it",
            "go",
            "ahead",
            "proceed",
            "continue",
            "done",
            "next",
            "thanks",
            "thank",
            "hey",
            "hi",
            "hello",
            "howdy",
            "yo",
            "sup",
            "greetings",
            "morning",
            "afternoon",
            "evening",
            "who",
            "are",
            "am",
            "whats",
            "what's",
            "there",
            "i",
            "my",
            "we",
            "our",
        ]
        .into_iter()
        .collect();

        query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|w| w.len() >= 2 && !stop_words.contains(w.to_lowercase().as_str()))
            .map(|w| w.to_string())
            .collect()
    }

    pub fn retrieve(&self, query: &str, budget: usize) -> Result<AssembledContext, ConetsError> {
        if Self::is_greeting(query) {
            return Ok(AssembledContext {
                items: vec![],
                total_tokens: 0,
                budget,
                omitted_count: 0,
                budget_pressure: false,
            });
        }

        let keywords = Self::extract_keywords(query);
        if keywords.is_empty() {
            return Ok(AssembledContext {
                items: vec![],
                total_tokens: 0,
                budget,
                omitted_count: 0,
                budget_pressure: false,
            });
        }
        let mut raw_snippets: Vec<SourceSnippet> = Vec::new();
        let mut graph_facts: Vec<ContextItem> = Vec::new();

        let workspace_path = Path::new(&self.workspace_dir);

        // 1. Symbol & Structural Graph Lookup
        for kw in &keywords {
            if let Ok(nodes) = self.graph.find_symbol(kw) {
                for node in nodes {
                    let start = node.start_line.unwrap_or(1) as usize;
                    let end = node.end_line.map(|l| l as usize).unwrap_or(start + 25);

                    // Read source lines
                    if let Ok(code) = self.read_snippet_lines(&node.path, start, end) {
                        raw_snippets.push(SourceSnippet {
                            path: node.path.clone(),
                            start_line: start,
                            end_line: end,
                            code,
                            score: 1.0,
                            reason: format!(
                                "Symbol definition for '{}' ({})",
                                node.name,
                                node.kind.to_string()
                            ),
                        });
                    }

                    // Look up callers & callees
                    if let Ok(callers) = self.graph.get_callers(&node.id) {
                        if !callers.is_empty() {
                            let caller_names: Vec<_> =
                                callers.iter().map(|c| c.name.clone()).collect();
                            let content =
                                format!("Callers of {}: {}", node.name, caller_names.join(", "));
                            let tokens = estimate_tokens(&content);
                            graph_facts.push(ContextItem {
                                title: format!("Callers: {}", node.name),
                                content,
                                score: 0.85,
                                tokens,
                                provenance: format!("CodebaseGraph edges for {}", node.id),
                            });
                        }
                    }

                    if let Ok(callees) = self.graph.get_callees(&node.id) {
                        if !callees.is_empty() {
                            let callee_names: Vec<_> =
                                callees.iter().map(|c| c.name.clone()).collect();
                            let content =
                                format!("Callees of {}: {}", node.name, callee_names.join(", "));
                            let tokens = estimate_tokens(&content);
                            graph_facts.push(ContextItem {
                                title: format!("Callees: {}", node.name),
                                content,
                                score: 0.85,
                                tokens,
                                provenance: format!("CodebaseGraph edges for {}", node.id),
                            });
                        }
                    }
                }
            }
        }

        // 2. Lexical Search (Pruned to avoid traversing target/, .git/, etc.)
        for kw in &keywords {
            let mut matches_count = 0;
            for entry in walkdir::WalkDir::new(workspace_path)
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
                        if name == "target"
                            || name == "node_modules"
                            || name == "dist"
                            || name == "build"
                            || name == ".conets"
                            || name == ".git"
                        {
                            return false;
                        }
                    }
                    true
                })
                .filter_map(|e| e.ok())
            {
                if matches_count >= 5 {
                    break;
                }
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                // Skip binary files and large files (> 500KB)
                if let Ok(metadata) = entry.metadata() {
                    if metadata.len() > 500 * 1024 {
                        continue;
                    }
                }
                let rel_path = path
                    .strip_prefix(workspace_path)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .to_string();

                if let Ok(content) = fs::read_to_string(path) {
                    let lines: Vec<&str> = content.lines().collect();
                    let line_count = lines.len();
                    for (line_idx, line) in lines.iter().enumerate() {
                        if line.contains(kw.as_str()) {
                            let line_num = line_idx + 1;
                            let start = line_num.saturating_sub(4).max(1);
                            let end = (line_num + 5).min(line_count);

                            if let Ok(code) = self.read_snippet_lines(&rel_path, start, end) {
                                raw_snippets.push(SourceSnippet {
                                    path: rel_path.clone(),
                                    start_line: start,
                                    end_line: end,
                                    code,
                                    score: 0.6,
                                    reason: format!("Lexical match for keyword '{}'", kw),
                                });
                                matches_count += 1;
                                break;
                            }
                        }
                    }
                }
            }
        }

        // 3. Deduplication & Range Merging
        let merged_snippets = self.merge_overlapping_snippets(raw_snippets);

        // 4. Assemble Candidate Items
        let mut candidates: Vec<ContextItem> = Vec::new();

        for s in merged_snippets {
            let title = format!("{}:{}..{}", s.path, s.start_line, s.end_line);
            let tokens = estimate_tokens(&s.code);
            candidates.push(ContextItem {
                title,
                content: s.code,
                score: s.score,
                tokens,
                provenance: s.reason,
            });
        }

        candidates.extend(graph_facts);

        // Sort descending by score
        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // 5. Budget Allocation & Packing
        let mut items = Vec::new();
        let mut used_tokens = 0;
        let mut omitted_count = 0;

        for item in candidates {
            if used_tokens + item.tokens <= budget {
                used_tokens += item.tokens;
                items.push(item);
            } else {
                omitted_count += 1;
            }
        }

        let budget_pressure = omitted_count > 0;

        Ok(AssembledContext {
            items,
            total_tokens: used_tokens,
            budget,
            omitted_count,
            budget_pressure,
        })
    }

    fn read_snippet_lines(
        &self,
        rel_path: &str,
        start_line: usize,
        end_line: usize,
    ) -> Result<String, ConetsError> {
        let full_path = Path::new(&self.workspace_dir).join(rel_path);
        let content = fs::read_to_string(&full_path)
            .map_err(|e| ConetsError::ToolError(format!("Failed to read {}: {}", rel_path, e)))?;

        let lines: Vec<&str> = content.lines().collect();
        let total = lines.len();
        let s = start_line.saturating_sub(1);
        let e = end_line.min(total);

        if s < e {
            Ok(lines[s..e].join("\n"))
        } else {
            Ok(String::new())
        }
    }

    fn merge_overlapping_snippets(&self, snippets: Vec<SourceSnippet>) -> Vec<SourceSnippet> {
        let mut by_path: HashMap<String, Vec<SourceSnippet>> = HashMap::new();
        for s in snippets {
            by_path.entry(s.path.clone()).or_default().push(s);
        }

        let mut out = Vec::new();

        for (path, mut file_snippets) in by_path {
            file_snippets.sort_by_key(|s| s.start_line);

            let mut current: Option<SourceSnippet> = None;

            for next in file_snippets {
                match current {
                    None => {
                        current = Some(next);
                    }
                    Some(mut curr) => {
                        // Check overlap or adjacent within 4 lines
                        if next.start_line <= curr.end_line + 4 {
                            curr.end_line = curr.end_line.max(next.end_line);
                            curr.score = curr.score.max(next.score);
                            curr.reason = format!("{}; {}", curr.reason, next.reason);
                            if let Ok(code) =
                                self.read_snippet_lines(&path, curr.start_line, curr.end_line)
                            {
                                curr.code = code;
                            }
                            current = Some(curr);
                        } else {
                            out.push(curr);
                            current = Some(next);
                        }
                    }
                }
            }

            if let Some(curr) = current {
                out.push(curr);
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graph::{CodebaseGraph, Node, NodeKind};
    use storage::Storage;

    #[test]
    fn test_token_estimation() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("hello world"), 3);
    }

    #[test]
    fn test_extract_keywords() {
        let kws = ContextPipeline::extract_keywords("Find what structs are in providers crate");
        assert!(kws.contains(&"providers".to_string()));
    }

    #[test]
    fn test_is_greeting() {
        assert!(ContextPipeline::is_greeting("hey"));
        assert!(ContextPipeline::is_greeting("hello!"));
        assert!(ContextPipeline::is_greeting("hi there"));
        assert!(!ContextPipeline::is_greeting("find callers of execute"));
        assert!(!ContextPipeline::is_greeting("yes"));
    }

    #[test]
    fn test_context_retrieval_and_budgeting() {
        let temp_dir = tempfile::tempdir().unwrap();
        let src_dir = temp_dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();

        let file_path = src_dir.join("lib.rs");
        fs::write(
            &file_path,
            r#"
pub struct EngineConfig {
    pub workers: usize,
}

pub fn start_engine() {
    println!("engine started");
}
"#,
        )
        .unwrap();

        let db_path = temp_dir.path().join("graph.db");
        let storage = Arc::new(Storage::open(db_path).unwrap());
        let graph = Arc::new(CodebaseGraph::new(storage));

        graph
            .insert_node(Node {
                id: "sym:start_engine".to_string(),
                name: "start_engine".to_string(),
                kind: NodeKind::Function,
                path: "src/lib.rs".to_string(),
                start_line: Some(6),
                end_line: Some(8),
                metadata: None,
            })
            .unwrap();

        let pipeline = ContextPipeline::new(graph, temp_dir.path().to_string_lossy().to_string());

        let result = pipeline.retrieve("start_engine", 1000).unwrap();
        assert!(!result.items.is_empty());
        assert!(result.total_tokens <= 1000);

        let prompt_text = result.to_prompt_text();
        assert!(prompt_text.contains("Retrieved Codebase Context"));
        assert!(prompt_text.contains("start_engine"));
    }
}
