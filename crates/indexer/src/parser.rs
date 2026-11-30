//! First pass of indexing: use tree-sitter to find functions, types and calls.
//!
//! Tree-sitter turns source code into a tree. We visit every node in the tree
//! and ask three questions: is it a type, a function, or a call?
//! To support another language, add its grammar in `Language` and its node
//! names in `definition_kind` and `callee`.

use graph::{Edge, EdgeKind, Node, NodeKind};
use std::collections::HashSet;
use tree_sitter::{Node as SyntaxNode, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Go,
    Java,
    C,
    Cpp,
    CSharp,
    Ruby,
    Php,
    Swift,
    Kotlin,
    Scala,
}

impl Language {
    pub fn from_path(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit_once('.')?;
        Some(match extension {
            "rs" => Self::Rust,
            "py" => Self::Python,
            "js" | "jsx" => Self::JavaScript,
            "ts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "go" => Self::Go,
            "java" => Self::Java,
            "c" => Self::C,
            // A `.h` file may be C or C++. The C++ grammar reads both.
            "cpp" | "cc" | "cxx" | "h" | "hpp" => Self::Cpp,
            "cs" => Self::CSharp,
            "rb" => Self::Ruby,
            "php" => Self::Php,
            "swift" => Self::Swift,
            "kt" => Self::Kotlin,
            "scala" => Self::Scala,
            _ => return None,
        })
    }

    /// Languages in the same family can call each other.
    pub fn family(self) -> Self {
        match self {
            Self::TypeScript | Self::Tsx => Self::JavaScript,
            Self::C => Self::Cpp,
            Self::Kotlin | Self::Scala => Self::Java,
            other => other,
        }
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Java => tree_sitter_java::LANGUAGE.into(),
            Self::C => tree_sitter_c::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Self::Ruby => tree_sitter_ruby::LANGUAGE.into(),
            Self::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Self::Swift => tree_sitter_swift::LANGUAGE.into(),
            Self::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
            Self::Scala => tree_sitter_scala::LANGUAGE.into(),
        }
    }
}

/// Rust standard methods that would only add noise to the graph.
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

/// Marks a `value.name()` call, where the type of `value` is unknown.
pub const ON_VALUE: &str = "OnValue";

/// What a tree node defines.
enum Definition {
    Function,
    /// A struct, class, interface and so on.
    Type(NodeKind),
    /// A block that adds methods to a type, such as Rust's `impl`.
    TypeBlock,
}

/// Where we are in the tree while walking it.
#[derive(Clone, Default)]
struct Scope {
    /// The type we are inside, e.g. `ReadFileTool`.
    owner: Option<String>,
    /// The ID of the function we are inside.
    function: Option<String>,
}

pub fn parse_file(
    language: Language,
    rel_path: &str,
    source: &str,
    nodes: &mut Vec<Node>,
    edges: &mut Vec<Edge>,
) -> Result<(), String> {
    let mut parser = Parser::new();
    parser
        .set_language(&language.grammar())
        .map_err(|e| e.to_string())?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| "tree-sitter returned no tree".to_string())?;

    let mut used_ids = HashSet::new();
    // A stack of tree nodes still to visit, each with the scope around it.
    let mut stack = vec![(tree.root_node(), Scope::default())];

    while let Some((syntax, outer)) = stack.pop() {
        let mut scope = outer.clone();

        if let Some(definition) = definition_kind(language, syntax) {
            if let Some((name, written_owner)) = definition_name(language, syntax, source) {
                match definition {
                    Definition::TypeBlock => scope.owner = Some(name),
                    Definition::Type(kind) => {
                        let id = unique_id(&mut used_ids, rel_path, &name, syntax);
                        nodes.push(graph_node(id.clone(), kind, &name, rel_path, syntax));
                        edges.push(contains(rel_path, id));
                        scope.owner = Some(name);
                    }
                    Definition::Function => {
                        // Go and C++ write the type next to the function name.
                        let owner = written_owner.or_else(|| outer.owner.clone());
                        let full_name = match &owner {
                            Some(owner) => format!("{owner}::{name}"),
                            None => name.clone(),
                        };
                        let kind = if is_test(language, syntax, &name, source) {
                            NodeKind::Test
                        } else if owner.is_some() {
                            NodeKind::Method
                        } else {
                            NodeKind::Function
                        };
                        let id = unique_id(&mut used_ids, rel_path, &full_name, syntax);
                        nodes.push(graph_node(id.clone(), kind, &name, rel_path, syntax));
                        edges.push(contains(rel_path, id.clone()));
                        scope = Scope {
                            owner,
                            function: Some(id),
                        };
                    }
                }
            }
        }

        if let Some(function_id) = &scope.function {
            if let Some((target, on_value)) = callee(language, syntax, source) {
                edges.push(Edge {
                    source_id: function_id.clone(),
                    target_id: target,
                    kind: EdgeKind::Calls,
                    provenance: if on_value { ON_VALUE } else { "Inferred" }.to_string(),
                    confidence: 0.8,
                });
            }
        }

        if language == Language::Rust && syntax.kind() == "use_declaration" {
            if let Some(import) = internal_import(syntax, source) {
                edges.push(Edge {
                    source_id: rel_path.to_string(),
                    target_id: import,
                    kind: EdgeKind::Imports,
                    provenance: "Static".to_string(),
                    confidence: 1.0,
                });
            }
        }

        // Push children in reverse so they are visited top to bottom.
        let mut cursor = syntax.walk();
        let children: Vec<_> = syntax.named_children(&mut cursor).collect();
        for child in children.into_iter().rev() {
            stack.push((child, scope.clone()));
        }
    }

    Ok(())
}

fn definition_kind(language: Language, node: SyntaxNode) -> Option<Definition> {
    use Definition::{Function, Type, TypeBlock};
    use Language as L;

    // C and C++ mention `struct Name` without defining it. A definition has a body.
    let has_body = node.child_by_field_name("body").is_some();

    Some(match (language, node.kind()) {
        (L::Rust, "function_item") => Function,
        (L::Rust, "struct_item") => Type(NodeKind::Struct),
        (L::Rust, "enum_item") => Type(NodeKind::Type),
        (L::Rust, "trait_item") => Type(NodeKind::Interface),
        (L::Rust, "impl_item") => TypeBlock,

        (L::Python, "function_definition") => Function,
        (L::Python, "class_definition") => Type(NodeKind::Class),

        (
            L::JavaScript | L::TypeScript | L::Tsx,
            "function_declaration" | "generator_function_declaration" | "method_definition",
        ) => Function,
        // `const add = (a, b) => a + b;`
        (L::JavaScript | L::TypeScript | L::Tsx, "variable_declarator")
            if node
                .child_by_field_name("value")
                .is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression")) =>
        {
            Function
        }
        (
            L::JavaScript | L::TypeScript | L::Tsx,
            "class_declaration" | "abstract_class_declaration",
        ) => Type(NodeKind::Class),
        (L::TypeScript | L::Tsx, "interface_declaration") => Type(NodeKind::Interface),

        (L::Go, "function_declaration" | "method_declaration") => Function,
        (L::Go, "type_spec") => Type(NodeKind::Struct),

        (L::Java | L::CSharp, "method_declaration" | "constructor_declaration") => Function,
        (L::CSharp, "local_function_statement") => Function,
        (L::Java | L::CSharp, "class_declaration" | "record_declaration") => Type(NodeKind::Class),
        (L::Java | L::CSharp, "interface_declaration") => Type(NodeKind::Interface),
        (L::CSharp, "struct_declaration") => Type(NodeKind::Struct),

        (L::C | L::Cpp, "function_definition") => Function,
        (L::C | L::Cpp, "struct_specifier") if has_body => Type(NodeKind::Struct),
        (L::Cpp, "class_specifier") if has_body => Type(NodeKind::Class),

        (L::Ruby, "method" | "singleton_method") => Function,
        (L::Ruby, "class" | "module") => Type(NodeKind::Class),

        (L::Php, "function_definition" | "method_declaration") => Function,
        (L::Php, "class_declaration" | "trait_declaration") => Type(NodeKind::Class),
        (L::Php, "interface_declaration") => Type(NodeKind::Interface),

        (L::Swift, "function_declaration") => Function,
        (L::Swift, "class_declaration") => Type(NodeKind::Class),
        (L::Swift, "protocol_declaration") => Type(NodeKind::Interface),

        (L::Kotlin, "function_declaration") => Function,
        (L::Kotlin, "class_declaration" | "object_declaration") => Type(NodeKind::Class),

        (L::Scala, "function_definition") => Function,
        (L::Scala, "class_definition" | "object_definition") => Type(NodeKind::Class),
        (L::Scala, "trait_definition") => Type(NodeKind::Interface),

        _ => return None,
    })
}

/// Returns the name of a definition, plus its type when written beside it.
fn definition_name(
    language: Language,
    node: SyntaxNode,
    source: &str,
) -> Option<(String, Option<String>)> {
    if language == Language::Rust && node.kind() == "impl_item" {
        let type_text = text(node.child_by_field_name("type")?, source);
        let (name, _) = split_path(&without_generics(type_text))?;
        return Some((name, None));
    }

    // C and C++ wrap the name in layers: pointer -> function -> name.
    if matches!(language, Language::C | Language::Cpp) && node.kind() == "function_definition" {
        let mut current = node.child_by_field_name("declarator")?;
        while current.kind() != "function_declarator" {
            current = current
                .child_by_field_name("declarator")
                .or_else(|| current.named_child(0))?;
        }
        let name = current.child_by_field_name("declarator")?;
        let (name, owner) = split_path(&without_generics(text(name, source)))?;
        return Some((name, owner.map(|(owner, _)| owner)));
    }

    let name = text(node.child_by_field_name("name")?, source).to_string();

    // Go: `func (s *Server) Start()` belongs to `Server`.
    let owner = node
        .child_by_field_name("receiver")
        .filter(|_| language == Language::Go)
        .and_then(|receiver| find_kind(receiver, "type_identifier"))
        .map(|owner| text(owner, source).to_string());

    Some((name, owner))
}

/// If this node is a call, returns what is being called.
/// The result is `name`, `Owner::name` or `Self::name`, plus whether it is a
/// method called on a value of unknown type.
fn callee(language: Language, node: SyntaxNode, source: &str) -> Option<(String, bool)> {
    use Language as L;

    let field = |name: &str| node.child_by_field_name(name);
    let written = match (language, node.kind()) {
        (L::Rust | L::JavaScript | L::TypeScript | L::Tsx, "call_expression")
        | (L::Go | L::C | L::Cpp | L::Scala, "call_expression")
        | (L::Python, "call")
        | (L::CSharp, "invocation_expression")
        | (L::Php, "function_call_expression") => text(field("function")?, source).to_string(),
        (L::Swift | L::Kotlin, "call_expression") => text(node.named_child(0)?, source).to_string(),
        (L::Java, "method_invocation") => join(field("object"), field("name")?, source),
        (L::Ruby, "call") => join(field("receiver"), field("method")?, source),
        (L::Php, "member_call_expression") => join(field("object"), field("name")?, source),
        (L::Php, "scoped_call_expression") => join(field("scope"), field("name")?, source),
        _ => return None,
    };

    let written = without_generics(&written);
    let (name, qualifier) = split_path(&written)?;
    let before_name = written.trim_end_matches(['?', '!']).strip_suffix(&name)?;
    let before_name = before_name.trim_end();
    let is_member = before_name.ends_with('.') || before_name.ends_with("->");
    let target = match qualifier {
        Some((q, _)) if matches!(q.as_str(), "self" | "Self" | "this") => {
            format!("Self::{name}")
        }
        // Keep the qualifier when it names a module (`a::b`) or a type (`A.b`).
        // A lowercase `variable.method` tells us nothing about the type.
        Some((q, is_path)) if is_path || q.starts_with(char::is_uppercase) => {
            format!("{q}::{name}")
        }
        _ => name,
    };

    if language == L::Rust && JUNK_CALL_TARGETS.contains(&target.as_str()) {
        return None;
    }
    let on_value = is_member && !target.contains("::");
    Some((target, on_value))
}

fn join(object: Option<SyntaxNode>, name: SyntaxNode, source: &str) -> String {
    match object {
        Some(object) => format!("{}.{}", text(object, source), text(name, source)),
        None => text(name, source).to_string(),
    }
}

/// Splits `a::b.c` into the last name `c` and the part before it: `b`, plus
/// whether it was joined with `::`.
fn split_path(written: &str) -> Option<(String, Option<(String, bool)>)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let written = written.trim_end_matches(['?', '!']);

    let head = written.trim_end_matches(is_word);
    let name = &written[head.len()..];
    if !name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return None;
    }

    let is_path = head.trim_end().ends_with("::");
    let before = head.trim_end_matches(|c: char| ":.?!->& \n\r\t".contains(c));
    let qualifier = &before[before.trim_end_matches(is_word).len()..];

    let qualifier = (!qualifier.is_empty()).then(|| (qualifier.to_string(), is_path));
    Some((name.to_string(), qualifier))
}

/// `Vec::<u8>::new` -> `Vec::::new`, so generic types don't get in the way.
fn without_generics(written: &str) -> String {
    let mut depth = 0;
    let mut previous = ' ';
    let mut out = String::new();
    for c in written.chars() {
        match c {
            '<' => depth += 1,
            // The `>` in `->` is not a closing bracket.
            '>' if previous != '-' && depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
        previous = c;
    }
    out
}

/// Only imports from this project are useful in the graph.
fn internal_import(node: SyntaxNode, source: &str) -> Option<String> {
    let target = text(node.child_by_field_name("argument")?, source);
    ["crate::", "super::", "self::"]
        .iter()
        .any(|prefix| target.starts_with(prefix))
        .then(|| target.to_string())
}

fn is_test(language: Language, node: SyntaxNode, name: &str, source: &str) -> bool {
    if language != Language::Rust {
        return name.starts_with("test_") || name.starts_with("Test");
    }
    // Rust marks tests with an attribute above the function, e.g. `#[test]`.
    let mut previous = node.prev_named_sibling();
    while let Some(sibling) = previous {
        match sibling.kind() {
            "attribute_item" => {
                let attribute = text(sibling, source);
                if attribute == "#[test]" || attribute.contains("::test") {
                    return true;
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        previous = sibling.prev_named_sibling();
    }
    false
}

fn find_kind<'tree>(node: SyntaxNode<'tree>, kind: &str) -> Option<SyntaxNode<'tree>> {
    if node.kind() == kind {
        return Some(node);
    }
    let mut cursor = node.walk();
    let children: Vec<_> = node.named_children(&mut cursor).collect();
    children
        .into_iter()
        .find_map(|child| find_kind(child, kind))
}

fn text<'a>(node: SyntaxNode, source: &'a str) -> &'a str {
    &source[node.byte_range()]
}

/// IDs must be unique. A repeated name gets its line number added.
fn unique_id(used: &mut HashSet<String>, path: &str, name: &str, node: SyntaxNode) -> String {
    let mut id = format!("{path}:{name}");
    if used.contains(&id) {
        let start = node.start_position();
        id = format!("{id}#{}:{}", start.row + 1, start.column + 1);
    }
    used.insert(id.clone());
    id
}

fn graph_node(id: String, kind: NodeKind, name: &str, path: &str, syntax: SyntaxNode) -> Node {
    Node {
        id,
        kind,
        name: name.to_string(),
        path: path.to_string(),
        start_line: Some(syntax.start_position().row as u32 + 1),
        end_line: Some(syntax.end_position().row as u32 + 1),
        metadata: None,
    }
}

fn contains(file: &str, id: String) -> Edge {
    Edge {
        source_id: file.to_string(),
        target_id: id,
        kind: EdgeKind::Contains,
        provenance: "Static".to_string(),
        confidence: 1.0,
    }
}
