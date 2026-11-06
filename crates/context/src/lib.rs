use cudots_core::errors::CudotsError;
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
    text.len().div_ceil(4)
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
        out.push_str("### Retrieved Codebase Context (Evidence-Backed)\n");
        out.push_str(
            "Use these snippets only when they help the workspace task. Ignore them when they do not.\n\n",
        );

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

/// How a user turn should be handled before the model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    /// Greeting or small talk. Answer directly.
    Conversational,
    /// A general question that does not ask about this workspace.
    General,
    /// A short confirmation of a pending workspace action.
    Continuation,
    /// A workspace command such as git push. Tools stay available, but the
    /// repo is not searched first.
    Command,
    /// The user is asking about or changing this workspace.
    Project,
}

impl TurnKind {
    /// Project turns are the only ones that preload codebase snippets.
    pub fn retrieves_context(self) -> bool {
        matches!(self, TurnKind::Project)
    }

    /// General questions and greetings are answered with no tools, so the
    /// model cannot wander into a workspace search.
    pub fn enables_tools(self) -> bool {
        matches!(
            self,
            TurnKind::Project | TurnKind::Continuation | TurnKind::Command
        )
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

    /// Classify a turn before retrieval. General questions do not search the workspace.
    pub fn classify_turn(query: &str) -> TurnKind {
        let trimmed = query.trim();
        if trimmed.is_empty() || Self::is_greeting(trimmed) {
            return TurnKind::Conversational;
        }

        let words = normalize_words(trimmed);
        if words.is_empty() {
            return TurnKind::Conversational;
        }
        if is_continuation(&words) || is_missed_action(&words, trimmed) {
            return TurnKind::Continuation;
        }
        if has_project_signal(trimmed, &words) {
            return TurnKind::Project;
        }
        // "push my local changes to git" is a workspace command. It needs
        // git_commit / execute_command, not a code search and not a refusal.
        if is_vcs_request(&words) {
            return TurnKind::Command;
        }
        if is_question(&words, trimmed) {
            return TurnKind::General;
        }
        // Imperative workspace requests ("add a dark theme") still search.
        // Anything else with no project signal is answered directly.
        if is_action_request(&words) {
            return TurnKind::Project;
        }
        TurnKind::General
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

    pub fn retrieve(&self, query: &str, budget: usize) -> Result<AssembledContext, CudotsError> {
        if !Self::classify_turn(query).retrieves_context() {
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
                                node.name, node.kind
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
                            || name == ".cudots"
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
    ) -> Result<String, CudotsError> {
        let full_path = Path::new(&self.workspace_dir).join(rel_path);
        let content = fs::read_to_string(&full_path)
            .map_err(|e| CudotsError::ToolError(format!("Failed to read {}: {}", rel_path, e)))?;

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

fn normalize_words(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '\'')
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

fn is_continuation(words: &[String]) -> bool {
    if words.is_empty() || words.len() > 6 {
        return false;
    }
    const CONTINUATION: &[&str] = &[
        "yes", "no", "ok", "okay", "sure", "yep", "nope", "yeah", "y", "n", "do", "it", "go",
        "ahead", "proceed", "continue", "done", "next", "please",
    ];
    words
        .iter()
        .all(|word| CONTINUATION.contains(&word.as_str()))
}

fn is_missed_action(words: &[String], raw: &str) -> bool {
    if words.is_empty() || words.len() > 24 || is_question(words, raw) {
        return false;
    }
    let joined = words.join(" ");
    let lower = raw.to_lowercase();
    [
        "didnt",
        "didn't",
        "did not",
        "kept saying",
        "just saying",
        "not done",
        "try again",
        "you just",
        "still you",
    ]
    .iter()
    .any(|phrase| joined.contains(phrase) || lower.contains(phrase))
}

fn is_question(words: &[String], raw: &str) -> bool {
    if raw.contains('?') {
        return true;
    }
    const STARTS: &[&str] = &[
        "what", "whats", "what's", "why", "how", "who", "when", "where", "which", "do", "does",
        "did", "can", "could", "would", "should", "is", "are", "am", "will", "was", "were", "tell",
        "explain", "describe", "define",
    ];
    words
        .first()
        .is_some_and(|word| STARTS.contains(&word.as_str()))
}

fn is_explanatory(words: &[String]) -> bool {
    words.iter().any(|word| {
        matches!(
            word.as_str(),
            "how" | "what" | "whats" | "what's" | "why" | "who" | "explain" | "describe" | "define"
        )
    })
}

fn is_action_request(words: &[String]) -> bool {
    const SKIP: &[&str] = &["please", "kindly", "just", "now"];
    let significant = words.iter().find(|word| !SKIP.contains(&word.as_str()));
    if let Some(word) = significant {
        if is_action_verb(word) && !is_explanatory(words) {
            return true;
        }
    }

    let joined = words.join(" ");
    for prefix in ["can you", "could you", "would you", "will you", "please"] {
        let Some(rest) = joined.strip_prefix(prefix) else {
            continue;
        };
        if let Some(verb) = rest.split_whitespace().next() {
            if is_action_verb(verb) {
                return true;
            }
        }
    }
    false
}

fn is_vcs_request(words: &[String]) -> bool {
    if is_explanatory(words) {
        return false;
    }
    let has_git = words.iter().any(|word| word == "git");
    const VCS_VERBS: &[&str] = &[
        "push", "pull", "commit", "stage", "stash", "checkout", "merge", "rebase", "clone",
        "fetch", "publish",
    ];
    let has_vcs_verb = words.iter().any(|word| VCS_VERBS.contains(&word.as_str()));
    let has_vcs_noun = words.iter().any(|word| {
        matches!(
            word.as_str(),
            "changes"
                | "change"
                | "local"
                | "remote"
                | "origin"
                | "branch"
                | "repo"
                | "repository"
                | "message"
                | "commit"
                | "commits"
        )
    });
    (has_git && (has_vcs_verb || has_vcs_noun)) || (has_vcs_verb && has_vcs_noun)
}

fn is_action_verb(word: &str) -> bool {
    const ACTIONS: &[&str] = &[
        "implement",
        "refactor",
        "fix",
        "edit",
        "patch",
        "commit",
        "index",
        "debug",
        "modify",
        "rename",
        "delete",
        "remove",
        "search",
        "grep",
        "find",
        "locate",
        "open",
        "read",
        "write",
        "create",
        "add",
        "update",
        "change",
        "build",
        "compile",
        "inspect",
        "analyze",
        "run",
        "show",
        "list",
        "make",
    ];
    ACTIONS.contains(&word)
}

fn is_code_noun(word: &str) -> bool {
    const NOUNS: &[&str] = &[
        "function",
        "functions",
        "struct",
        "structs",
        "enum",
        "enums",
        "trait",
        "traits",
        "module",
        "modules",
        "crate",
        "crates",
        "symbol",
        "symbols",
        "method",
        "methods",
        "interface",
        "file",
        "files",
        "directory",
        "folder",
        "commit",
        "diff",
        "patch",
        "lint",
        "cargo",
        "codebase",
        "workspace",
        "repository",
        "repo",
        "parser",
        "callers",
        "callees",
    ];
    NOUNS.contains(&word)
}

fn has_project_signal(raw: &str, words: &[String]) -> bool {
    let lower = raw.to_lowercase();
    const PHRASES: &[&str] = &[
        "this project",
        "this repo",
        "this repository",
        "this codebase",
        "the codebase",
        "the workspace",
        "this workspace",
        "our codebase",
        "our code",
        "in the code",
        "in this code",
        "source code",
        "this file",
        "that file",
        "codebase graph",
        "callers of",
        "callees of",
        "working tree",
    ];
    if PHRASES.iter().any(|phrase| lower.contains(phrase)) {
        return true;
    }
    if raw_has_code_artifact(raw) {
        return true;
    }
    let has_action = words.iter().any(|word| is_action_verb(word));
    let has_noun = words.iter().any(|word| is_code_noun(word));
    // "how do I commit in git" is a general question. "commit" is both a verb
    // and a noun, so an explanatory question must not count as a workspace task.
    if has_action && has_noun && !is_explanatory(words) {
        return true;
    }
    // "where is the parser" names a workspace thing. "where is Paris" does not.
    if words.first().is_some_and(|word| word == "where") && has_noun {
        return true;
    }
    is_action_request(words)
}

fn raw_has_code_artifact(raw: &str) -> bool {
    if raw.contains('`') || raw.contains("::") {
        return true;
    }
    for token in raw.split_whitespace() {
        let token = token.trim_matches(|c: char| {
            !c.is_ascii_alphanumeric() && c != '_' && c != '.' && c != '/' && c != '\\' && c != ':'
        });
        if token.is_empty() || token.contains("://") {
            continue;
        }
        if token.contains('/') || token.contains('\\') {
            return true;
        }
        if is_source_filename(token) || is_snake_case(token) || is_camel_case(token) {
            return true;
        }
    }
    false
}

fn is_source_filename(token: &str) -> bool {
    let token = token.trim_end_matches('.');
    const EXTS: &[&str] = &[
        "rs", "toml", "md", "json", "py", "js", "ts", "tsx", "jsx", "go", "java", "c", "h", "cpp",
        "hpp", "css", "html", "yml", "yaml", "lock", "sh", "txt",
    ];
    EXTS.iter().any(|ext| token.ends_with(&format!(".{ext}")))
}

fn is_snake_case(token: &str) -> bool {
    let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    token.contains('_')
        && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && token.chars().any(|c| c.is_ascii_alphabetic())
}

fn is_camel_case(token: &str) -> bool {
    let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let chars: Vec<char> = token.chars().collect();
    if chars.len() < 3 || !chars[0].is_uppercase() {
        return false;
    }
    let upper = chars.iter().filter(|c| c.is_uppercase()).count();
    let lower = chars.iter().filter(|c| c.is_lowercase()).count();
    upper >= 2 && lower >= 1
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
    fn test_classify_turn_keeps_general_questions_out_of_the_project() {
        assert_eq!(
            ContextPipeline::classify_turn("do you have multi agentic work"),
            TurnKind::General
        );
        assert_eq!(
            ContextPipeline::classify_turn("what is a mutex?"),
            TurnKind::General
        );
        assert_eq!(
            ContextPipeline::classify_turn("explain rust ownership"),
            TurnKind::General
        );
        assert_eq!(
            ContextPipeline::classify_turn("how do I fix a borrow checker error"),
            TurnKind::General
        );
        assert_eq!(
            ContextPipeline::classify_turn("who are you"),
            TurnKind::General
        );
        assert_eq!(
            ContextPipeline::classify_turn("show me how rust works"),
            TurnKind::General
        );
        assert!(!TurnKind::General.retrieves_context());
        assert!(!TurnKind::General.enables_tools());
    }

    #[test]
    fn test_classify_turn_still_routes_workspace_tasks() {
        assert_eq!(
            ContextPipeline::classify_turn("hey"),
            TurnKind::Conversational
        );
        assert_eq!(
            ContextPipeline::classify_turn("yes"),
            TurnKind::Continuation
        );
        assert_eq!(
            ContextPipeline::classify_turn("go ahead"),
            TurnKind::Continuation
        );
        assert!(TurnKind::Continuation.enables_tools());
        assert!(!TurnKind::Continuation.retrieves_context());

        assert_eq!(
            ContextPipeline::classify_turn("find callers of execute"),
            TurnKind::Project
        );
        assert_eq!(
            ContextPipeline::classify_turn("edit src/lib.rs"),
            TurnKind::Project
        );
        assert_eq!(
            ContextPipeline::classify_turn("what does ContextPipeline::retrieve do"),
            TurnKind::Project
        );
        assert_eq!(
            ContextPipeline::classify_turn("can you fix the parser"),
            TurnKind::Project
        );
        assert_eq!(
            ContextPipeline::classify_turn("add a test for start_engine"),
            TurnKind::Project
        );
        assert_eq!(
            ContextPipeline::classify_turn("where is the parser"),
            TurnKind::Project
        );
        assert!(TurnKind::Project.retrieves_context());
        assert!(TurnKind::Project.enables_tools());

        let push =
            "push my local changes to git with message fixed prompt ui and improved system prompt";
        assert_eq!(ContextPipeline::classify_turn(push), TurnKind::Command);
        assert_eq!(
            ContextPipeline::classify_turn(
                "push my local chnages to git with message fixed prompt ui and improved system prompt"
            ),
            TurnKind::Command
        );
        assert!(TurnKind::Command.enables_tools());
        assert!(!TurnKind::Command.retrieves_context());
        assert_eq!(
            ContextPipeline::classify_turn("you didnt do"),
            TurnKind::Continuation
        );
        assert_eq!(
            ContextPipeline::classify_turn("still you didnt do you just kept saying"),
            TurnKind::Continuation
        );
        assert!(TurnKind::Continuation.enables_tools());
        assert_eq!(
            ContextPipeline::classify_turn("what is git?"),
            TurnKind::General
        );
        assert_eq!(
            ContextPipeline::classify_turn("how do I commit in git"),
            TurnKind::General
        );
    }

    #[test]
    fn test_general_question_does_not_search_the_workspace() {
        let temp_dir = tempfile::tempdir().unwrap();
        fs::write(
            temp_dir.path().join("notes.txt"),
            "multi agentic work in the repo",
        )
        .unwrap();

        let db_path = temp_dir.path().join("graph.db");
        let storage = Arc::new(Storage::open(db_path).unwrap());
        let graph = Arc::new(CodebaseGraph::new(storage));
        let pipeline = ContextPipeline::new(graph, temp_dir.path().to_string_lossy().to_string());

        let result = pipeline
            .retrieve("do you have multi agentic work", 3000)
            .unwrap();
        assert!(result.items.is_empty());
        assert!(result.to_prompt_text().is_empty());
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
