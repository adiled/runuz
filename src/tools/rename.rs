use tree_sitter::Node;

use crate::ast::{self, split_pin, LangSpec, Symbol, SymbolKind};
use crate::tools::edit::Change;
use crate::tools::text;

const IDENT_KINDS: &[&str] = &[
    "identifier",
    "type_identifier",
    "field_identifier",
    "property_identifier",
    "shorthand_property_identifier",
    "shorthand_property_identifier_pattern",
    "shorthand_field_identifier",
];

#[derive(Debug, Clone, PartialEq)]
enum Mode {
    Free,
    Member { owners: Vec<String>, defs: Vec<(usize, usize)> },
    Local { scope: (usize, usize) },
}

#[derive(Debug, Clone, PartialEq)]
enum Position {
    Plain,
    Member,
    MemberDef,
    Qualified(String),
    Foreign,
    Shorthand,
    ShorthandPattern,
}

pub(crate) fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' || c == '$' => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

fn owner_of(sym: &Symbol, symbols: &[Symbol], source: &str, lang: LangSpec) -> Option<String> {
    if lang == LangSpec::Go && sym.kind == SymbolKind::Method {
        let tree = ast::parse(source, lang)?;
        let node = tree.root_node().descendant_for_byte_range(sym.node_start, sym.node_end)?;
        let receiver = node.child_by_field_name("receiver")?;
        let text = &source[receiver.byte_range()];
        let ty = text.trim_matches(|c| c == '(' || c == ')').split_whitespace().last()?;
        return Some(ty.trim_start_matches('*').split('[').next()?.to_string());
    }
    symbols.iter()
        .filter(|p| p.kind.is_container() && p.node_start <= sym.node_start && sym.node_end <= p.node_end
            && (p.node_start, p.node_end) != (sym.node_start, sym.node_end))
        .min_by_key(|p| p.node_end - p.node_start)
        .map(|p| p.name.clone())
}

fn is_member(sym: &Symbol, symbols: &[Symbol], source: &str, lang: LangSpec) -> bool {
    !sym.kind.is_container() && owner_of(sym, symbols, source, lang).is_some()
}

fn field_of(node: Node) -> Option<&'static str> {
    let parent = node.parent()?;
    let mut cur = parent.walk();
    for (i, child) in parent.children(&mut cur).enumerate() {
        if child.id() == node.id() {
            return parent.field_name_for_child(i as u32);
        }
    }
    None
}

fn path_tail(source: &str, node: Node) -> String {
    let mut text = &source[node.byte_range()];
    if let Some(i) = text.find("::<") {
        text = &text[..i];
    }
    if let Some(i) = text.find('<') {
        text = &text[..i];
    }
    text.rsplit("::").next().unwrap_or(text).trim().to_string()
}

fn position(node: Node, source: &str, lang: LangSpec) -> Position {
    match node.kind() {
        "shorthand_property_identifier" => return Position::Shorthand,
        "shorthand_property_identifier_pattern" | "shorthand_field_identifier" => return Position::ShorthandPattern,
        _ => {}
    }
    let Some(parent) = node.parent() else { return Position::Plain };
    let field = field_of(node);
    match (lang, parent.kind(), field) {
        (LangSpec::Rust, "field_expression", Some("field")) => Position::Member,
        (LangSpec::Rust, "field_initializer", Some("field")) => Position::Member,
        (LangSpec::Rust, "field_pattern", Some("name")) => Position::Member,
        (LangSpec::Rust, "field_declaration", Some("name")) => Position::MemberDef,
        (LangSpec::Rust, "shorthand_field_initializer", _) => Position::Shorthand,
        (LangSpec::Rust, "scoped_identifier" | "scoped_type_identifier", Some("name")) => match parent.child_by_field_name("path") {
            Some(path) => Position::Qualified(path_tail(source, path)),
            None => Position::Plain,
        },
        (LangSpec::Rust, "token_tree", _) => {
            if node.prev_sibling().is_some_and(|p| p.kind() == ".") { Position::Member } else { Position::Plain }
        }
        (LangSpec::Python, "attribute", Some("attribute")) => Position::Member,
        (LangSpec::Python, "keyword_argument", Some("name")) => Position::Member,
        (LangSpec::Go, "selector_expression", Some("field")) => Position::Member,
        (LangSpec::Go, "field_declaration", Some("name")) => Position::MemberDef,
        (LangSpec::Go, "method_declaration", Some("name")) => Position::MemberDef,
        (LangSpec::Go, "method_elem" | "method_spec", Some("name")) => Position::MemberDef,
        (LangSpec::Go, "qualified_type", _) => Position::Foreign,
        (LangSpec::Go, "literal_element", _) => {
            let keyed = parent.parent().filter(|g| g.kind() == "keyed_element");
            match keyed.and_then(|g| g.named_child(0)) {
                Some(first) if first.id() == parent.id() => Position::Member,
                _ => Position::Plain,
            }
        }
        (_, "member_expression", Some("property")) => Position::Member,
        (_, "pair", Some("key")) => Position::Member,
        (_, "method_definition" | "public_field_definition" | "field_definition" | "property_signature" | "method_signature", Some("name" | "property")) => Position::MemberDef,
        _ => Position::Plain,
    }
}

fn walk_idents<'t>(root: Node<'t>, source: &str, leaf: &str, out: &mut Vec<Node<'t>>) {
    let mut cursor = root.walk();
    loop {
        let n = cursor.node();
        if IDENT_KINDS.contains(&n.kind()) && &source[n.byte_range()] == leaf {
            out.push(n);
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn is_def_name(node: Node, defs: &[(usize, usize)]) -> bool {
    let mut cur = node.parent();
    for _ in 0..3 {
        let Some(p) = cur else { return false };
        if defs.contains(&(p.start_byte(), p.end_byte())) {
            return p.child_by_field_name("name").is_some_and(|n| n.id() == node.id());
        }
        cur = p.parent();
    }
    false
}

fn mode_for(source: &str, lang: LangSpec, address: &str, symbols: &[Symbol]) -> Result<(String, Mode), String> {
    let segs: Vec<&str> = address.split('.').collect();
    let leaf = split_pin(segs[segs.len() - 1]).0.to_string();
    if segs.len() == 1 {
        let defs: Vec<&Symbol> = symbols.iter().filter(|s| s.name == leaf).collect();
        if defs.is_empty() {
            return Err(format!(
                "'{leaf}' is not defined in this file. To rename a local, address it by its scope (--symbol fn_name.{leaf}); for plain text use a token rung"
            ));
        }
        let members: Vec<&&Symbol> = defs.iter().filter(|s| is_member(s, symbols, source, lang)).collect();
        if members.is_empty() {
            return Ok((leaf, Mode::Free));
        }
        if members.len() < defs.len() {
            let owners: Vec<String> = members.iter().filter_map(|s| owner_of(s, symbols, source, lang)).collect();
            return Err(format!(
                "'{leaf}' names both a free item and a member of {}; rename the member as Owner.{leaf}",
                owners.join(", ")
            ));
        }
        let owners: Vec<String> = members.iter().filter_map(|s| owner_of(s, symbols, source, lang)).collect();
        let defs = members.iter().map(|s| (s.node_start, s.node_end)).collect();
        return Ok((leaf, Mode::Member { owners, defs }));
    }
    match ast::resolve_named(symbols, &segs) {
        Ok(sym) if is_member(sym, symbols, source, lang) => {
            let owner = owner_of(sym, symbols, source, lang).unwrap_or_default();
            let others: Vec<String> = symbols.iter()
                .filter(|s| s.name == leaf && is_member(s, symbols, source, lang))
                .filter_map(|s| owner_of(s, symbols, source, lang))
                .filter(|o| *o != owner)
                .collect();
            if !others.is_empty() {
                return Err(format!(
                    "'{leaf}' is also a member of {}; call sites like x.{leaf} can't be told apart within one file. Rename them together with --symbol {leaf}",
                    others.join(", ")
                ));
            }
            Ok((leaf, Mode::Member { owners: vec![owner], defs: vec![(sym.node_start, sym.node_end)] }))
        }
        Ok(_) => Ok((leaf, Mode::Free)),
        Err(full_err) => match ast::resolve_named(symbols, &segs[..segs.len() - 1]) {
            Ok(scope) => Ok((leaf, Mode::Local { scope: (scope.node_start, scope.node_end) })),
            Err(_) => Err(full_err),
        },
    }
}

pub(crate) fn plan_code(source: &str, lang: LangSpec, address: &str, new_name: &str) -> Result<(Vec<Change>, String), String> {
    if !valid_identifier(new_name) {
        return Err(format!("'{new_name}' is not a valid identifier"));
    }
    let symbols = ast::file_symbols(source, lang);
    let (leaf, mode) = mode_for(source, lang, address, &symbols)?;
    let tree = ast::parse(source, lang).ok_or_else(|| "parser unavailable".to_string())?;
    let mut nodes = Vec::new();
    walk_idents(tree.root_node(), source, &leaf, &mut nodes);
    let mut changes = Vec::new();
    for node in nodes {
        let pos = position(node, source, lang);
        let replacement = match (&mode, &pos) {
            (Mode::Free, Position::Plain) => Some(new_name.to_string()),
            (Mode::Free, Position::Qualified(q)) => {
                let module = q.starts_with(|c: char| c.is_lowercase()) || matches!(q.as_str(), "crate" | "self" | "super");
                module.then(|| new_name.to_string())
            }
            (Mode::Free | Mode::Local { .. }, Position::Shorthand | Position::ShorthandPattern) => Some(format!("{leaf}: {new_name}")),
            (Mode::Member { owners, defs }, p) => match p {
                Position::Member | Position::MemberDef => Some(new_name.to_string()),
                Position::Qualified(q) if q == "Self" || owners.contains(q) => Some(new_name.to_string()),
                Position::Shorthand | Position::ShorthandPattern => Some(format!("{new_name}: {leaf}")),
                Position::Plain if is_def_name(node, defs) => Some(new_name.to_string()),
                _ => None,
            },
            (Mode::Local { scope }, Position::Plain) => {
                let inside = node.start_byte() >= scope.0 && node.end_byte() <= scope.1;
                (inside && node.kind() == "identifier").then(|| new_name.to_string())
            }
            _ => None,
        };
        if let Some(text) = replacement {
            changes.push(Change::new(node.start_byte(), node.end_byte(), text));
        }
    }
    if changes.is_empty() {
        return Err(format!("nothing named '{leaf}' to rename under '{address}'"));
    }
    let label = format!("'{leaf}' to '{new_name}' ({} occurrence(s))", changes.len());
    Ok((changes, label))
}

pub(crate) fn plan_text(source: &str, name: &str, new_name: &str) -> Result<(Vec<Change>, String), String> {
    if name.is_empty() || new_name.is_empty() {
        return Err("rename needs --symbol and --new-name".into());
    }
    let changes: Vec<Change> = text::token_spans(source, name)
        .into_iter()
        .map(|(s, e)| Change::new(s, e, new_name))
        .collect();
    if changes.is_empty() {
        return Err(format!("'{name}' not found"));
    }
    let label = format!("'{name}' to '{new_name}' ({} occurrence(s), text)", changes.len());
    Ok((changes, label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::edit::apply;

    fn rename(src: &str, lang: LangSpec, addr: &str, new: &str) -> Result<String, String> {
        let (mut changes, _) = plan_code(src, lang, addr, new)?;
        Ok(apply(src, &mut changes)?.0)
    }

    #[test]
    fn free_rename_skips_other_types_items() {
        let src = "fn new() {}\nfn c() { let v = Vec::<u8>::new(); new(); self::new(); }\n";
        assert_eq!(
            rename(src, LangSpec::Rust, "new", "create").unwrap(),
            "fn create() {}\nfn c() { let v = Vec::<u8>::new(); create(); self::create(); }\n"
        );
    }

    #[test]
    fn locals_rename_inside_their_scope_only() {
        let src = "fn a() { let x = 1; x }\nfn b() { let x = 2; x }\n";
        assert_eq!(rename(src, LangSpec::Rust, "a.x", "y").unwrap(), "fn a() { let y = 1; y }\nfn b() { let x = 2; x }\n");
        assert!(rename(src, LangSpec::Rust, "x", "y").unwrap_err().contains("by its scope"));
    }

    #[test]
    fn member_rename_follows_access_and_self_paths() {
        let src = "struct P { name: String }\nimpl P {\n    fn new(name: String) -> Self { Self { name } }\n    fn get(&self) -> &str { &self.name }\n}\n";
        assert_eq!(
            rename(src, LangSpec::Rust, "P.name", "label").unwrap(),
            "struct P { label: String }\nimpl P {\n    fn new(name: String) -> Self { Self { label: name } }\n    fn get(&self) -> &str { &self.label }\n}\n"
        );
    }

    #[test]
    fn method_rename_in_typescript() {
        let src = "class A {\n  greet() { return 1; }\n  run() { return this.greet(); }\n}\n";
        assert_eq!(
            rename(src, LangSpec::TypeScript, "greet", "hello").unwrap(),
            "class A {\n  hello() { return 1; }\n  run() { return this.hello(); }\n}\n"
        );
    }

    #[test]
    fn python_method_rename() {
        let src = "class A:\n    def greet(self):\n        return 1\n\n    def run(self):\n        return self.greet()\n\ndef greet_all():\n    pass\n";
        assert_eq!(
            rename(src, LangSpec::Python, "A.greet", "hello").unwrap(),
            "class A:\n    def hello(self):\n        return 1\n\n    def run(self):\n        return self.hello()\n\ndef greet_all():\n    pass\n"
        );
    }

    #[test]
    fn go_method_rename_uses_receiver() {
        let src = "package m\n\ntype T struct{}\n\nfunc (t *T) Run() {}\n\nfunc main() {\n\tvar t T\n\tt.Run()\n}\n";
        assert_eq!(
            rename(src, LangSpec::Go, "Run", "Start").unwrap(),
            "package m\n\ntype T struct{}\n\nfunc (t *T) Start() {}\n\nfunc main() {\n\tvar t T\n\tt.Start()\n}\n"
        );
    }

    #[test]
    fn colliding_member_names_refuse_qualified_rename() {
        let src = "struct A;\nstruct B;\nimpl A { fn go(&self) {} }\nimpl B { fn go(&self) {} }\n";
        assert!(rename(src, LangSpec::Rust, "A.go", "run").unwrap_err().contains("also a member of B"));
        assert_eq!(
            rename(src, LangSpec::Rust, "go", "run").unwrap(),
            "struct A;\nstruct B;\nimpl A { fn run(&self) {} }\nimpl B { fn run(&self) {} }\n"
        );
    }

    #[test]
    fn rejects_bad_identifiers() {
        assert!(rename("fn a() {}\n", LangSpec::Rust, "a", "b c").is_err());
    }
}
