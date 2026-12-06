use std::collections::HashSet;

use tree_sitter::Node;

use crate::ast::LangSpec;

#[derive(Debug, Clone)]
pub(crate) struct AliasSegment {
    pub alias: String,
    pub occurrence: usize,
}

pub(crate) fn parse_segment(raw: &str) -> Option<AliasSegment> {
    let (alias, occurrence) = match raw.split_once('#') {
        Some((a, n)) => (a.to_string(), n.parse().ok()?),
        None => (raw.to_string(), 1usize),
    };
    if occurrence == 0 { return None; }
    if !matches!(alias.as_str(), "body" | "when" | "otherwise" | "loop" | "try" | "return" | "call") {
        return None;
    }
    Some(AliasSegment { alias, occurrence })
}

pub(crate) fn resolve_subpath<'tree>(
    mut node: Node<'tree>,
    segs: &[AliasSegment],
    lang: LangSpec,
) -> Result<Node<'tree>, String> {
    let mut walked: Vec<String> = Vec::new();
    for seg in segs {
        let label = if seg.occurrence == 1 { seg.alias.clone() } else { format!("{}#{}", seg.alias, seg.occurrence) };
        node = resolve_segment(node, seg, lang).ok_or_else(|| {
            let at = if walked.is_empty() { "the symbol".to_string() } else { walked.join(".") };
            match seg.alias.as_str() {
                "body" if seg.occurrence > 1 => "body has no #N; reach alternate branches with otherwise#N".to_string(),
                "try" if matches!(lang, LangSpec::Rust | LangSpec::Zig | LangSpec::C | LangSpec::Bash) => format!("try is not addressable in {}; it has no block construct", lang.name()),
                _ => format!("no {label} under {at} ({})", node.kind()),
            }
        })?;
        walked.push(label);
    }
    Ok(node)
}

fn resolve_segment<'tree>(node: Node<'tree>, seg: &AliasSegment, lang: LangSpec) -> Option<Node<'tree>> {
    match seg.alias.as_str() {
        "body" => if seg.occurrence == 1 { resolve_body(node, lang) } else { None },
        "otherwise" => alternatives(node).into_iter().nth(seg.occurrence - 1),
        other => {
            let types = alias_types(other, lang)?;
            find_nth_descendant(node, &types, seg.occurrence)
        }
    }
}

fn resolve_body<'tree>(node: Node<'tree>, lang: LangSpec) -> Option<Node<'tree>> {
    for field in &["body", "consequence"] {
        if let Some(n) = node.child_by_field_name(field) {
            return Some(n);
        }
    }
    let types = block_types(lang);
    let mut cur = node.walk();
    
    node.children(&mut cur).find(|c| types.contains(c.kind()))
}

const IF_KINDS: &[&str] = &["if_expression", "if_statement", "if", "elsif", "unless"];

fn alternatives<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cur = node.walk();
    let alts: Vec<Node<'tree>> = node.children_by_field_name("alternative", &mut cur).collect();
    if alts.len() > 1 {
        return alts;
    }
    if let Some(&alt) = alts.first() {
        let mut out = vec![alt];
        let nested = if IF_KINDS.contains(&alt.kind()) {
            Some(alt)
        } else {
            let mut c = alt.walk();
            
            alt.named_children(&mut c).find(|n| IF_KINDS.contains(&n.kind()))
        };
        if let Some(inner) = nested {
            out.extend(alternatives(inner));
        }
        return out;
    }
    let catch_types: HashSet<&'static str> = [
        "catch_clause", "except_clause", "except_group_clause", "elif_clause", "else_clause",
        "finally_clause", "rescue", "ensure", "catch_block", "catch", "handler",
    ].into_iter().collect();
    let mut c = node.walk();
    let found: Vec<Node<'tree>> = node.children(&mut c).filter(|n| catch_types.contains(n.kind())).collect();
    found
}

fn find_nth_descendant<'tree>(
    root: Node<'tree>, types: &HashSet<&'static str>, occurrence: usize,
) -> Option<Node<'tree>> {
    let mut count = 0;
    walk(root, types, occurrence, &mut count)
}

fn walk<'tree>(
    node: Node<'tree>, types: &HashSet<&'static str>, occurrence: usize, count: &mut usize,
) -> Option<Node<'tree>> {
    let mut cur = node.walk();
    for c in node.children(&mut cur) {
        if types.contains(c.kind()) {
            *count += 1;
            if *count == occurrence { return Some(c); }
            continue;
        }
        if let Some(found) = walk(c, types, occurrence, count) {
            return Some(found);
        }
    }
    None
}

fn block_types(lang: LangSpec) -> HashSet<&'static str> {
    match lang {
        LangSpec::Rust   => ["block"].into_iter().collect(),
        LangSpec::Python => ["block"].into_iter().collect(),
        LangSpec::Go     => ["block"].into_iter().collect(),
        LangSpec::JavaScript | LangSpec::TypeScript | LangSpec::Tsx =>
            ["statement_block", "class_body"].into_iter().collect(),
        LangSpec::Xml | LangSpec::Html => HashSet::new(),
        LangSpec::C | LangSpec::Cpp => ["compound_statement", "field_declaration_list", "declaration_list"].into_iter().collect(),
        LangSpec::Java => ["block", "class_body", "constructor_body", "interface_body", "enum_body"].into_iter().collect(),
        LangSpec::Ruby => ["body_statement", "then", "do", "block_body"].into_iter().collect(),
        LangSpec::Zig => ["block", "block_expression", "struct_declaration"].into_iter().collect(),
        LangSpec::Bash => ["compound_statement", "do_group"].into_iter().collect(),
    }
}

fn alias_types(alias: &str, lang: LangSpec) -> Option<HashSet<&'static str>> {
    let set: &[&'static str] = match (alias, lang) {
        ("when", LangSpec::Rust)   => &["if_expression"],
        ("when", LangSpec::Python) => &["if_statement"],
        ("when", LangSpec::Go)     => &["if_statement"],
        ("when", LangSpec::JavaScript) | ("when", LangSpec::TypeScript) | ("when", LangSpec::Tsx)
            => &["if_statement"],

        ("loop", LangSpec::Rust)   => &["for_expression", "while_expression", "loop_expression"],
        ("loop", LangSpec::Python) => &["for_statement", "while_statement"],
        ("loop", LangSpec::Go)     => &["for_statement"],
        ("loop", LangSpec::JavaScript) | ("loop", LangSpec::TypeScript) | ("loop", LangSpec::Tsx)
            => &["for_statement", "for_in_statement", "for_of_statement", "while_statement", "do_statement"],

        ("try", LangSpec::Python) => &["try_statement"],
        ("try", LangSpec::JavaScript) | ("try", LangSpec::TypeScript) | ("try", LangSpec::Tsx)
            => &["try_statement"],

        ("return", LangSpec::Rust)   => &["return_expression"],
        ("return", LangSpec::Python) => &["return_statement"],
        ("return", LangSpec::Go)     => &["return_statement"],
        ("return", LangSpec::JavaScript) | ("return", LangSpec::TypeScript) | ("return", LangSpec::Tsx)
            => &["return_statement"],

        ("call", LangSpec::Rust)   => &["call_expression", "macro_invocation"],
        ("call", LangSpec::Python) => &["call"],
        ("call", LangSpec::Go)     => &["call_expression"],
        ("call", LangSpec::JavaScript) | ("call", LangSpec::TypeScript) | ("call", LangSpec::Tsx)
            => &["call_expression"],

        ("when", LangSpec::C | LangSpec::Cpp | LangSpec::Java) => &["if_statement"],
        ("when", LangSpec::Ruby) => &["if", "unless", "if_modifier", "unless_modifier"],
        ("when", LangSpec::Zig) => &["if_statement", "if_expression"],
        ("loop", LangSpec::C) => &["for_statement", "while_statement", "do_statement"],
        ("loop", LangSpec::Cpp) => &["for_statement", "for_range_loop", "while_statement", "do_statement"],
        ("loop", LangSpec::Java) => &["for_statement", "enhanced_for_statement", "while_statement", "do_statement"],
        ("loop", LangSpec::Ruby) => &["while", "until", "for", "while_modifier", "until_modifier"],
        ("loop", LangSpec::Zig) => &["for_statement", "while_statement", "for_expression", "while_expression"],
        ("try", LangSpec::Cpp) => &["try_statement"],
        ("try", LangSpec::Java) => &["try_statement", "try_with_resources_statement"],
        ("try", LangSpec::Ruby) => &["begin"],
        ("return", LangSpec::C | LangSpec::Cpp | LangSpec::Java) => &["return_statement"],
        ("return", LangSpec::Ruby) => &["return"],
        ("return", LangSpec::Zig) => &["return_expression"],
        ("call", LangSpec::C | LangSpec::Cpp | LangSpec::Zig) => &["call_expression"],
        ("call", LangSpec::Java) => &["method_invocation", "object_creation_expression"],
        ("call", LangSpec::Ruby) => &["call"],
        ("when", LangSpec::Bash) => &["if_statement"],
        ("loop", LangSpec::Bash) => &["for_statement", "c_style_for_statement", "while_statement", "select_statement"],
        ("call", LangSpec::Bash) => &["command"],
        ("try", _) => return None,

        _ => return None,
    };
    Some(set.iter().copied().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast;

    fn parse_root_node(src: &str, lang: LangSpec) -> (tree_sitter::Tree, &str) {
        (ast::parse(src, lang).unwrap(), src)
    }

    #[test]
    fn parse_segment_basics() {
        let s = parse_segment("body").unwrap();
        assert_eq!(s.alias, "body");
        assert_eq!(s.occurrence, 1);
        let s = parse_segment("loop#3").unwrap();
        assert_eq!(s.alias, "loop");
        assert_eq!(s.occurrence, 3);
        assert!(parse_segment("garbage").is_none());
        assert!(parse_segment("body#0").is_none());
    }

    #[test]
    fn rust_function_body() {
        let src = "fn alpha() { let x = 1; x + 1 }";
        let (tree, _) = parse_root_node(src, LangSpec::Rust);
        let root = tree.root_node();
        let mut cur = root.walk();
        let fn_node = root.children(&mut cur)
            .find(|n| n.kind() == "function_item")
            .expect("function_item present");
        let segs = vec![parse_segment("body").unwrap()];
        let body = resolve_subpath(fn_node, &segs, LangSpec::Rust).unwrap();
        let text = body.utf8_text(src.as_bytes()).unwrap();
        assert!(text.starts_with('{') && text.ends_with('}'));
    }

    #[test]
    fn typescript_nth_call_in_function() {
        let src = "function alpha() { foo(); bar(); baz(); }";
        let (tree, _) = parse_root_node(src, LangSpec::TypeScript);
        let root = tree.root_node();
        let mut cur = root.walk();
        let fn_node = root.children(&mut cur)
            .find(|n| n.kind() == "function_declaration").unwrap();
        let segs = vec![parse_segment("call#2").unwrap()];
        let call = resolve_subpath(fn_node, &segs, LangSpec::TypeScript).unwrap();
        let text = call.utf8_text(src.as_bytes()).unwrap();
        assert!(text.starts_with("bar"), "expected bar(), got {text}");
    }

    #[test]
    fn typescript_when_otherwise() {
        let src = r#"
            function alpha() {
                if (cond()) { foo(); }
                else        { bar(); }
            }
        "#;
        let (tree, _) = parse_root_node(src, LangSpec::TypeScript);
        let root = tree.root_node();
        let mut cur = root.walk();
        let fn_node = root.children(&mut cur)
            .find(|n| n.kind() == "function_declaration").unwrap();
        let segs = vec![parse_segment("when").unwrap(), parse_segment("otherwise").unwrap()];
        let alt = resolve_subpath(fn_node, &segs, LangSpec::TypeScript).unwrap();
        let text = alt.utf8_text(src.as_bytes()).unwrap();
        assert!(text.contains("bar"), "expected bar branch, got {text}");
    }
}
