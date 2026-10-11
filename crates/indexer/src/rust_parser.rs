use graph::{Edge, EdgeKind, Node, NodeKind};

pub fn parse_rust_file(
    rel_path: &str,
    content: &str,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) {
    let file_id = rel_path.to_string();
    let lines: Vec<&str> = content.lines().collect();

    let mut current_fn: Option<(String, u32)> = None;

    for (idx, line) in lines.iter().enumerate() {
        let line_num = (idx + 1) as u32;
        let trimmed = line.trim();

        // Imports (use ...)
        if trimmed.starts_with("use ") && trimmed.ends_with(';') {
            let import_target = trimmed
                .trim_start_matches("use ")
                .trim_end_matches(';')
                .trim();
            edges.push(Edge {
                source_id: file_id.clone(),
                target_id: import_target.to_string(),
                kind: EdgeKind::Imports,
                provenance: "Static".to_string(),
                confidence: 1.0,
            });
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
                        let clean_name = fn_name.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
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
                        }
                    }
                }
            }
        }

        // Function call detection inside function bodies
        if let Some((ref fn_id, fn_start_line)) = current_fn {
            if line_num > fn_start_line && trimmed.contains('(') && !trimmed.starts_with("//") {
                for token in trimmed.split(|c: char| !c.is_alphanumeric() && c != '_' && c != ':') {
                    if token.len() > 2 && !token.starts_with("if") && !token.starts_with("while") && !token.starts_with("let") {
                        if trimmed.contains(&format!("{}(", token)) {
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
