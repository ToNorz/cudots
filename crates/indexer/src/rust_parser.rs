use graph::{Edge, EdgeKind, Node, NodeKind};

const JUNK_CALL_TARGETS: &[&str] = &[
    "to_string",
    "to_string_lossy",
    "to_lowercase",
    "to_uppercase",
    "to_owned",
    "as_str",
    "as_ref",
    "as_mut",
    "as_bytes",
    "as_slice",
    "as_deref",
    "into",
    "from",
    "clone",
    "clone_from",
    "copy",
    "unwrap",
    "unwrap_or",
    "unwrap_or_else",
    "unwrap_or_default",
    "expect",
    "expect_err",
    "ok",
    "err",
    "is_ok",
    "is_err",
    "is_some",
    "is_none",
    "push",
    "push_str",
    "pop",
    "insert",
    "remove",
    "clear",
    "len",
    "is_empty",
    "get",
    "get_mut",
    "contains",
    "contains_key",
    "iter",
    "iter_mut",
    "into_iter",
    "map",
    "filter",
    "find",
    "collect",
    "take",
    "skip",
    "chain",
    "zip",
    "enumerate",
    "fold",
    "for_each",
    "any",
    "all",
    "count",
    "sum",
    "max",
    "min",
    "map_err",
    "and_then",
    "or_else",
    "strip_prefix",
    "strip_suffix",
    "format",
    "print",
    "println",
    "eprint",
    "eprintln",
    "write",
    "writeln",
    "split",
    "split_whitespace",
    "trim",
    "trim_start",
    "trim_end",
    "trim_matches",
    "replace",
    "lines",
    "chars",
    "bytes",
    "starts_with",
    "ends_with",
    "join",
    "extend",
    "drain",
    "retain",
    "truncate",
    "resize",
    "default",
    "new",
    "with_capacity",
    "capacity",
    "reserve",
    "Arc::new",
    "Rc::new",
    "Box::new",
    "Vec::new",
    "String::new",
    "Path::new",
    "HashMap::new",
    "HashSet::new",
    "spawn",
    "sleep",
    "send",
    "recv",
    "lock",
    "read",
    "flush",
    "execute",
    "prepare",
    "cfg",
    "derive",
    "allow",
    "warn",
    "deny",
    "inline",
    "test",
    "doc",
    "saturating_add",
    "saturating_sub",
    "clamp",
    "add_modifier",
    "Span::styled",
    "Line::from",
    "Block::default",
    "Style::default",
    "Layout::default",
    "Paragraph::new",
    "Option",
    "Result",
    "Vec",
    "String",
    "Self",
];

const KEYWORDS: &[&str] = &[
    "if", "else", "match", "while", "for", "loop", "return", "break", "continue", "let", "mut",
    "ref", "const", "static", "async", "await", "move", "dyn", "impl", "trait", "type", "where",
    "use", "pub", "mod", "extern", "crate", "super", "self", "Some", "None", "Ok", "Err", "true",
    "false",
];

fn is_valid_function_call(token: &str) -> bool {
    if token.len() < 3 {
        return false;
    }

    if !token.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return false;
    }

    if KEYWORDS.contains(&token) {
        return false;
    }

    if JUNK_CALL_TARGETS.contains(&token) {
        return false;
    }

    if token.starts_with("CunetsError::")
        || token.starts_with("CunetsError::")
        || token.starts_with("std::")
        || token.starts_with("core::")
    {
        return false;
    }

    true
}

pub fn parse_rust_file(
    rel_path: &str,
    content: &str,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) {
    let file_id = rel_path.to_string();
    let lines: Vec<&str> = content.lines().collect();

    let mut current_fn: Option<(String, u32)> = None;
    let mut current_fn_brace_depth: i32 = 0;

    for (idx, line) in lines.iter().enumerate() {
        let line_num = (idx + 1) as u32;
        let trimmed = line.trim();

        // Imports (use ...)
        if trimmed.starts_with("use ") && trimmed.ends_with(';') {
            let import_target = trimmed
                .trim_start_matches("use ")
                .trim_end_matches(';')
                .trim();

            // Filter out external standard library modules and 3rd-party crates
            if import_target.starts_with("std::")
                || import_target.starts_with("core::")
                || import_target.starts_with("alloc::")
            {
                continue;
            }

            // Only link internal workspace module imports
            if import_target.starts_with("crate::")
                || import_target.starts_with("super::")
                || import_target.starts_with("self::")
            {
                edges.push(Edge {
                    source_id: file_id.clone(),
                    target_id: import_target.to_string(),
                    kind: EdgeKind::Imports,
                    provenance: "Static".to_string(),
                    confidence: 1.0,
                });
            }
            continue;
        }

        // Struct definitions
        if trimmed.starts_with("pub struct ") || trimmed.starts_with("struct ") {
            let name = trimmed
                .split_whitespace()
                .nth(if trimmed.starts_with("pub ") { 2 } else { 1 })
                .unwrap_or_default()
                .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
            if !name.is_empty() {
                let node_id = format!("{}:{}", rel_path, name);
                nodes.push(Node {
                    id: node_id.clone(),
                    kind: NodeKind::Struct,
                    name: name.to_string(),
                    path: rel_path.to_string(),
                    start_line: Some(line_num),
                    end_line: None,
                    metadata: None,
                });
                edges.push(Edge {
                    source_id: file_id.clone(),
                    target_id: node_id,
                    kind: EdgeKind::Contains,
                    provenance: "Static".to_string(),
                    confidence: 1.0,
                });
            }
            continue;
        }

        // Enum definitions
        if trimmed.starts_with("pub enum ") || trimmed.starts_with("enum ") {
            let name = trimmed
                .split_whitespace()
                .nth(if trimmed.starts_with("pub ") { 2 } else { 1 })
                .unwrap_or_default()
                .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '_');
            if !name.is_empty() {
                let node_id = format!("{}:{}", rel_path, name);
                nodes.push(Node {
                    id: node_id.clone(),
                    kind: NodeKind::Type,
                    name: name.to_string(),
                    path: rel_path.to_string(),
                    start_line: Some(line_num),
                    end_line: None,
                    metadata: None,
                });
                edges.push(Edge {
                    source_id: file_id.clone(),
                    target_id: node_id,
                    kind: EdgeKind::Contains,
                    provenance: "Static".to_string(),
                    confidence: 1.0,
                });
            }
            continue;
        }

        // Functions (fn <name>)
        if (trimmed.contains("fn ") || trimmed.contains("pub fn ") || trimmed.contains("async fn "))
            && trimmed.contains('(')
            && !trimmed.starts_with("//")
        {
            let parts: Vec<&str> = trimmed.split('(').collect();
            if let Some(pre_paren) = parts.first() {
                let tokens: Vec<&str> = pre_paren.split_whitespace().collect();
                if let Some(fn_pos) = tokens.iter().position(|&t| t == "fn") {
                    if let Some(fn_name) = tokens.get(fn_pos + 1) {
                        let clean_name =
                            fn_name.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
                        if !clean_name.is_empty() {
                            let node_id = format!("{}:{}", rel_path, clean_name);
                            nodes.push(Node {
                                id: node_id.clone(),
                                kind: if trimmed.contains("test") {
                                    NodeKind::Test
                                } else {
                                    NodeKind::Function
                                },
                                name: clean_name.to_string(),
                                path: rel_path.to_string(),
                                start_line: Some(line_num),
                                end_line: None,
                                metadata: None,
                            });
                            edges.push(Edge {
                                source_id: file_id.clone(),
                                target_id: node_id.clone(),
                                kind: EdgeKind::Contains,
                                provenance: "Static".to_string(),
                                confidence: 1.0,
                            });
                            current_fn = Some((node_id, line_num));
                            let open_braces = line.chars().filter(|&c| c == '{').count() as i32;
                            let close_braces = line.chars().filter(|&c| c == '}').count() as i32;
                            current_fn_brace_depth = open_braces - close_braces;
                            continue;
                        }
                    }
                }
            }
        }

        // Function call detection inside function bodies with brace-aware scoping
        if let Some((ref fn_id, fn_start_line)) = current_fn.clone() {
            if line_num > fn_start_line {
                let open_braces = line.chars().filter(|&c| c == '{').count() as i32;
                let close_braces = line.chars().filter(|&c| c == '}').count() as i32;
                current_fn_brace_depth += open_braces - close_braces;

                if current_fn_brace_depth <= 0 {
                    current_fn = None;
                    current_fn_brace_depth = 0;
                } else if trimmed.contains('(') && !trimmed.starts_with("//") {
                    for token in
                        trimmed.split(|c: char| !c.is_alphanumeric() && c != '_' && c != ':')
                    {
                        if is_valid_function_call(token) && trimmed.contains(&format!("{}(", token))
                        {
                            edges.push(Edge {
                                source_id: fn_id.clone(),
                                target_id: token.to_string(),
                                kind: EdgeKind::Calls,
                                provenance: "Inferred".to_string(),
                                confidence: 0.8,
                            });
                        }
                    }
                }
            }
        }
    }
}
