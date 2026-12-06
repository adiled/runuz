use std::collections::HashSet;
use std::path::{Path, PathBuf};

use regex::Regex;
use tree_sitter::Node;

use crate::ast::{self, split_pin, LangSpec, Symbol};
use crate::tools::edit::Change;
use crate::prose;
use crate::tools::text;

const IDENT_KINDS: &[&str] = &[
    "identifier",
    "type_identifier",
    "field_identifier",
    "property_identifier",
    "shorthand_property_identifier",
    "shorthand_property_identifier_pattern",
    "shorthand_field_identifier",
    "constant",
    "namespace_identifier",
    "variable_name",
    "word",
];

const FUNCTION_LIKE: &[&str] = &[
    "function_item", "function_definition", "function_declaration", "method_declaration",
    "constructor_declaration", "lambda_expression", "method", "singleton_method", "block",
    "do_block", "arrow_function", "function_expression", "method_definition", "closure_expression",
    "func_literal", "lambda",
];

const DECLARING: &[&str] = &[
    "formal_parameter", "variable_declarator", "catch_formal_parameter", "enhanced_for_statement",
    "parameter_declaration", "init_declarator", "for_range_loop", "reference_declarator",
    "pointer_declarator", "method_parameters", "block_parameters", "lambda_parameters",
    "optional_parameter", "keyword_parameter", "splat_parameter", "inferred_parameters",
    "declaration", "let_declaration", "parameter", "parameters",
];

#[derive(Debug, Clone, PartialEq)]
enum Mode {
    Free,
    Member { owners: Vec<String> },
    Local { file: usize, scope: (usize, usize) },
}

#[derive(Debug, Clone, PartialEq)]
enum Position {
    Plain,
    Member(Option<String>),
    MemberDef,
    Qualified(String),
    Foreign,
    Shorthand,
    ShorthandPattern,
}

struct FileCtx<'a> {
    path: &'a Path,
    source: &'a str,
    lang: LangSpec,
    symbols: Vec<Symbol>,
    imports: Option<(usize, usize)>,
}

#[derive(Default)]
struct Link {
    plain: bool,
    namespaces: HashSet<String>,
}

impl Link {
    fn any(&self) -> bool {
        self.plain || !self.namespaces.is_empty()
    }
}

pub(crate) fn valid_identifier(name: &str, lang: LangSpec) -> bool {
    if lang == LangSpec::Bash {
        return !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit() || c == '-')
            && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'));
    }
    let body = if lang == LangSpec::Ruby { name.trim_end_matches(['?', '!', '=']) } else { name };
    let mut chars = body.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' || c == '$' => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

fn owner_of(sym: &Symbol, symbols: &[Symbol]) -> Option<String> {
    if let Some(owner) = &sym.owner {
        return Some(owner.clone());
    }
    symbols.iter()
        .filter(|p| p.kind.is_container() && p.node_start <= sym.node_start && sym.node_end <= p.node_end
            && (p.node_start, p.node_end) != (sym.node_start, sym.node_end))
        .min_by_key(|p| p.node_end - p.node_start)
        .map(|p| p.name.clone())
}

fn is_member(sym: &Symbol, symbols: &[Symbol]) -> bool {
    !sym.kind.is_container() && owner_of(sym, symbols).is_some()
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

fn object_text(parent: Node, field: &str, source: &str) -> Option<String> {
    let mut obj = parent.child_by_field_name(field)?;
    while obj.kind().ends_with("_type") && obj.kind() != "builtin_type" {
        let count = obj.named_child_count();
        obj = obj.named_child(count.checked_sub(1)? as u32)?;
    }
    match obj.kind() {
        "identifier" | "constant" | "self" | "this" => Some(source[obj.byte_range()].to_string()),
        "builtin_function" => {
            let text = &source[obj.byte_range()];
            let inner = text.strip_prefix("@import(")?.trim_end_matches(')').trim().trim_matches('"');
            Some(format!("@import:{inner}"))
        }
        _ => None,
    }
}

fn position(node: Node, source: &str, lang: LangSpec) -> Position {
    match node.kind() {
        "shorthand_property_identifier" => return Position::Shorthand,
        "shorthand_property_identifier_pattern" | "shorthand_field_identifier" => return Position::ShorthandPattern,
        _ => {}
    }
    let Some(parent) = node.parent() else { return Position::Plain };
    if node.kind() == "word" {
        let names_something = parent.kind() == "command_name"
            || (parent.kind() == "function_definition" && field_of(node) == Some("name"));
        return if lang == LangSpec::Bash && names_something { Position::Plain } else { Position::Foreign };
    }
    let field = field_of(node);
    let member = |obj_field: &str| Position::Member(object_text(parent, obj_field, source));
    match (lang, parent.kind(), field) {
        (LangSpec::Rust, "field_expression", Some("field")) => member("value"),
        (LangSpec::Rust, "field_initializer", Some("field")) => Position::Member(None),
        (LangSpec::Rust, "field_pattern", Some("name")) => Position::Member(None),
        (LangSpec::Rust, "field_declaration", Some("name")) => Position::MemberDef,
        (LangSpec::Rust, "shorthand_field_initializer", _) => Position::Shorthand,
        (LangSpec::Rust, "scoped_identifier" | "scoped_type_identifier", Some("name")) => match parent.child_by_field_name("path") {
            Some(path) => Position::Qualified(path_tail(source, path)),
            None => Position::Plain,
        },
        (LangSpec::Rust, "token_tree", _) => {
            if node.prev_sibling().is_some_and(|p| p.kind() == ".") { Position::Member(None) } else { Position::Plain }
        }
        (LangSpec::Python, "attribute", Some("attribute")) => member("object"),
        (LangSpec::Python, "keyword_argument", Some("name")) => Position::Member(None),
        (LangSpec::Go, "selector_expression", Some("field")) => member("operand"),
        (LangSpec::Go, "field_declaration", Some("name")) => Position::MemberDef,
        (LangSpec::Go, "method_declaration", Some("name")) => Position::MemberDef,
        (LangSpec::Go, "method_elem" | "method_spec", Some("name")) => Position::MemberDef,
        (LangSpec::Go, "qualified_type", _) => match parent.child_by_field_name("package") {
            Some(pkg) => Position::Member(Some(source[pkg.byte_range()].to_string())),
            None => Position::Foreign,
        },
        (LangSpec::Go, "literal_element", _) => {
            let keyed = parent.parent().filter(|g| g.kind() == "keyed_element");
            match keyed.and_then(|g| g.named_child(0)) {
                Some(first) if first.id() == parent.id() => Position::Member(None),
                _ => Position::Plain,
            }
        }
        (LangSpec::C | LangSpec::Cpp, "field_expression", Some("field")) => member("argument"),
        (LangSpec::C | LangSpec::Cpp, "field_declaration", Some("declarator")) => Position::MemberDef,
        (LangSpec::C | LangSpec::Cpp, "field_designator", _) => Position::Member(None),
        (LangSpec::Cpp, "function_declarator", Some("declarator")) if node.kind() == "field_identifier" => Position::MemberDef,
        (LangSpec::Cpp, "field_initializer", _) => Position::Member(None),
        (LangSpec::Cpp, "qualified_identifier", Some("name")) => match parent.child_by_field_name("scope") {
            Some(scope) => Position::Qualified(path_tail(source, scope)),
            None => Position::Plain,
        },
        (LangSpec::Java, "field_access", Some("field")) => member("object"),
        (LangSpec::Java, "method_invocation", Some("name")) => {
            if parent.child_by_field_name("object").is_some() { member("object") } else { Position::Plain }
        }
        (LangSpec::Java, "method_declaration" | "constructor_declaration", Some("name")) => Position::Plain,
        (LangSpec::Ruby, "call", Some("method")) => {
            if parent.child_by_field_name("receiver").is_some() { member("receiver") } else { Position::Plain }
        }
        (LangSpec::Ruby, "scope_resolution", Some("name")) => match parent.child_by_field_name("scope") {
            Some(scope) => Position::Qualified(source[scope.byte_range()].rsplit("::").next().unwrap_or("").to_string()),
            None => Position::Plain,
        },
        (LangSpec::Zig, "field_expression", Some("member")) => member("object"),
        (LangSpec::Zig, "container_field", Some("name")) => Position::MemberDef,
        (LangSpec::Zig, "field_initializer", _) => Position::Member(None),
        (_, "member_expression", Some("property")) => member("object"),
        (_, "pair", Some("key")) => Position::Member(None),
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

fn def_name_node(def: Node) -> Option<Node> {
    if let Some(name) = def.child_by_field_name("name") {
        return Some(name);
    }
    let mut d = def.child_by_field_name("declarator")?;
    loop {
        if d.kind() == "qualified_identifier" {
            return d.child_by_field_name("name");
        }
        match d.child_by_field_name("declarator") {
            Some(next) => d = next,
            None => return Some(d),
        }
    }
}

fn is_def_name(node: Node, defs: &[(usize, usize)]) -> bool {
    let mut cur = node.parent();
    for _ in 0..6 {
        let Some(p) = cur else { return false };
        if defs.contains(&(p.start_byte(), p.end_byte())) {
            return def_name_node(p).is_some_and(|n| n.id() == node.id());
        }
        cur = p.parent();
    }
    false
}

fn declared_locally(node: Node, leaf: &str, source: &str) -> bool {
    let mut scope = node.parent();
    while let Some(s) = scope {
        if FUNCTION_LIKE.contains(&s.kind()) {
            break;
        }
        scope = s.parent();
    }
    let Some(scope) = scope else { return false };
    let mut found = Vec::new();
    walk_idents(scope, source, leaf, &mut found);
    found.iter().any(|n| {
        let Some(p) = n.parent() else { return false };
        let field = field_of(*n);
        DECLARING.contains(&p.kind()) && !matches!(field, Some("type"))
            || (p.kind() == "assignment" && field == Some("left"))
    })
}

fn implicit_this(lang: LangSpec) -> bool {
    matches!(lang, LangSpec::Java | LangSpec::Cpp | LangSpec::Ruby)
}

fn member_defs(file: &FileCtx, leaf: &str, owners: &[String]) -> Vec<(usize, usize)> {
    file.symbols.iter()
        .filter(|s| s.name == leaf && is_member(s, &file.symbols))
        .filter(|s| owner_of(s, &file.symbols).is_some_and(|o| owners.contains(&o)))
        .map(|s| (s.node_start, s.node_end))
        .collect()
}

fn owner_scopes(file: &FileCtx, owners: &[String]) -> Vec<(usize, usize)> {
    file.symbols.iter()
        .filter(|s| owners.contains(&s.name) && s.kind.is_container()
            || s.owner.as_ref().is_some_and(|o| owners.contains(o)))
        .map(|s| (s.node_start, s.node_end))
        .collect()
}

fn changes_for(file: &FileCtx, leaf: &str, new_name: &str, mode: &Mode, link: &Link, defines: bool) -> Vec<Change> {
    let Some(tree) = ast::parse(file.source, file.lang) else { return vec![] };
    let mut nodes = Vec::new();
    walk_idents(tree.root_node(), file.source, leaf, &mut nodes);
    let (defs, scopes) = match mode {
        Mode::Member { owners } => (member_defs(file, leaf, owners), owner_scopes(file, owners)),
        _ => (vec![], vec![]),
    };
    let plain_ok = defines || link.plain;
    let mut changes = Vec::new();
    for node in nodes {
        let pos = position(node, file.source, file.lang);
        let replacement = match (mode, &pos) {
            (Mode::Free, Position::Plain) if plain_ok => Some(new_name.to_string()),
            (Mode::Free, Position::Qualified(q)) => {
                let module = q.starts_with(|c: char| c.is_lowercase()) || matches!(q.as_str(), "crate" | "self" | "super")
                    || file.lang == LangSpec::Ruby;
                module.then(|| new_name.to_string())
            }
            (Mode::Free, Position::Member(Some(obj))) if link.namespaces.contains(obj) => Some(new_name.to_string()),
            (Mode::Free | Mode::Local { .. }, Position::Shorthand | Position::ShorthandPattern) if plain_ok => Some(format!("{leaf}: {new_name}")),
            (Mode::Member { owners }, p) => match p {
                Position::Member(_) | Position::MemberDef => Some(new_name.to_string()),
                Position::Qualified(q) if q == "Self" || owners.contains(q) => Some(new_name.to_string()),
                Position::Shorthand | Position::ShorthandPattern => Some(format!("{new_name}: {leaf}")),
                Position::Plain if is_def_name(node, &defs) => Some(new_name.to_string()),
                Position::Plain if implicit_this(file.lang)
                    && scopes.iter().any(|&(s, e)| node.start_byte() >= s && node.end_byte() <= e)
                    && !declared_locally(node, leaf, file.source) => Some(new_name.to_string()),
                _ => None,
            },
            (Mode::Local { scope, .. }, Position::Plain) => {
                let inside = node.start_byte() >= scope.0 && node.end_byte() <= scope.1;
                (inside && matches!(node.kind(), "identifier" | "variable_name")).then(|| new_name.to_string())
            }
            _ => None,
        };
        if let Some(text) = replacement {
            changes.push(Change::new(node.start_byte(), node.end_byte(), text));
        }
    }
    changes
}

fn project_mode(files: &[FileCtx], address: &str) -> Result<(String, Mode, Vec<usize>), String> {
    let segs: Vec<&str> = address.split('.').collect();
    let leaf = split_pin(segs[segs.len() - 1]).0.to_string();
    let all_defs: Vec<(usize, &Symbol)> = files.iter().enumerate()
        .flat_map(|(i, f)| f.symbols.iter().filter(|s| s.name == leaf).map(move |s| (i, s)))
        .collect();
    let real: Vec<(usize, &Symbol)> = all_defs.iter().copied()
        .filter(|&(i, s)| !files[i].imports.is_some_and(|(a, b)| s.start_byte >= a && s.end_byte <= b))
        .collect();
    let defs = if real.is_empty() { all_defs } else { real };
    let member_of = |i: usize, s: &Symbol| is_member(s, &files[i].symbols).then(|| owner_of(s, &files[i].symbols)).flatten();
    if segs.len() == 1 {
        if defs.is_empty() {
            return Err(format!(
                "'{leaf}' is not defined in {}. To rename a local, address it by its scope (--symbol fn_name.{leaf}); for plain text use a token rung",
                if files.len() == 1 { "this file".to_string() } else { format!("any of {} files", files.len()) }
            ));
        }
        let owners: Vec<String> = defs.iter().filter_map(|&(i, s)| member_of(i, s)).collect();
        let def_files: Vec<usize> = dedup(defs.iter().map(|&(i, _)| i));
        if owners.is_empty() {
            return free_in(files, leaf, def_files);
        }
        if owners.len() < defs.len() {
            return Err(format!(
                "'{leaf}' names both a free item and a member of {}; rename the member as Owner.{leaf}",
                dedup_names(owners).join(", ")
            ));
        }
        return Ok((leaf, Mode::Member { owners: dedup_names(owners) }, def_files));
    }
    let mut hits: Vec<(usize, Symbol)> = Vec::new();
    let mut last_err = None;
    for (i, f) in files.iter().enumerate() {
        match ast::resolve_all(&f.symbols, &segs) {
            Ok(found) => hits.extend(found.into_iter().map(|s| (i, s.clone()))),
            Err(e) => last_err = Some(e),
        }
    }
    if hits.is_empty() {
        let prefix = &segs[..segs.len() - 1];
        let scoped: Vec<(usize, (usize, usize))> = files.iter().enumerate()
            .filter_map(|(i, f)| ast::resolve_named(&f.symbols, prefix).ok().map(|s| (i, (s.node_start, s.node_end))))
            .collect();
        return match scoped.as_slice() {
            [(file, scope)] => Ok((leaf, Mode::Local { file: *file, scope: *scope }, vec![*file])),
            [] => Err(last_err.unwrap_or_else(|| format!("'{address}' not found"))),
            many => Err(format!(
                "scope '{}' exists in {} files; rename the local with --file-path set to one of them",
                prefix.join("."), many.len()
            )),
        };
    }
    let real_hits: Vec<(usize, Symbol)> = hits.iter()
        .filter(|(i, s)| !files[*i].imports.is_some_and(|(a, b)| s.start_byte >= a && s.end_byte <= b))
        .cloned()
        .collect();
    let hits = if real_hits.is_empty() { hits } else { real_hits };
    let owners: Vec<String> = dedup_names(hits.iter().filter_map(|(i, s)| member_of(*i, s)).collect());
    let def_files = dedup(hits.iter().map(|(i, _)| *i));
    if owners.is_empty() {
        return free_in(files, leaf, def_files);
    }
    if owners.len() > 1 {
        return Err(format!("'{address}' matches members of {}; pin the owner with #N", owners.join(", ")));
    }
    let others: Vec<String> = dedup_names(defs.iter()
        .filter_map(|&(i, s)| member_of(i, s))
        .filter(|o| !owners.contains(o))
        .collect());
    if !others.is_empty() {
        return Err(format!(
            "'{leaf}' is also a member of {}; call sites like x.{leaf} can't be told apart. Rename them together with --symbol {leaf}",
            others.join(", ")
        ));
    }
    Ok((leaf, Mode::Member { owners }, def_files))
}

fn free_in(files: &[FileCtx], leaf: String, def_files: Vec<usize>) -> Result<(String, Mode, Vec<usize>), String> {
    let repeats_by_design = def_files.iter().all(|&i| files[i].lang.is_c_family());
    if def_files.len() > 1 && !repeats_by_design {
        let list: Vec<String> = def_files.iter().map(|&i| files[i].path.display().to_string()).collect();
        return Err(format!(
            "'{leaf}' is defined in {} files ({}); narrow --file-path to the project that holds the one you mean",
            def_files.len(), list.join(", ")
        ));
    }
    Ok((leaf, Mode::Free, def_files))
}

fn dedup(it: impl Iterator<Item = usize>) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for i in it {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

fn dedup_names(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

fn imports_text(file: &FileCtx) -> String {
    let mut text = ast::imports_symbol(file.source, file.lang)
        .map(|s| file.source[s.start_byte..s.end_byte].to_string())
        .unwrap_or_default();
    if matches!(file.lang, LangSpec::Python | LangSpec::JavaScript | LangSpec::TypeScript | LangSpec::Tsx | LangSpec::Zig) {
        let re = Regex::new(r"(?m)^\s*(?:from\s+\S+\s+import\s+.*|import\s+.*|(?:pub\s+)?const\s+\w+\s*=\s*@import\(.*)$").unwrap();
        for m in re.find_iter(file.source) {
            text.push('\n');
            text.push_str(m.as_str());
        }
    }
    text
}

fn import_aliases(file: &FileCtx) -> Vec<(String, String)> {
    let text = imports_text(file);
    let mut out = Vec::new();
    let patterns: &[&str] = match file.lang {
        LangSpec::Zig => &[r#"const\s+(\w+)\s*=\s*@import\("([^"]+)"\)\s*;"#],
        LangSpec::Python => &[r"(?m)^\s*import\s+([\w.]+)\s+as\s+(\w+)", r"(?m)^\s*import\s+([\w.]+)\s*$", r"(?m)^\s*from\s+([\w.]+)\s+import\s+(\w+)\s*$"],
        LangSpec::JavaScript | LangSpec::TypeScript | LangSpec::Tsx => &[r#"import\s+\*\s+as\s+(\w+)\s+from\s+['"]([^'"]+)['"]"#],
        LangSpec::Go => &[r#"(?m)^\s*(?:import\s+)?(\w+)?\s*"([^"]+)"\s*$"#],
        _ => &[],
    };
    for (pi, pat) in patterns.iter().enumerate() {
        let re = Regex::new(pat).unwrap();
        for c in re.captures_iter(&text) {
            let (alias, target) = match (file.lang, pi) {
                (LangSpec::Python, 0) => (c[2].to_string(), c[1].to_string()),
                (LangSpec::Python, 1) => (c[1].split('.').next().unwrap_or("").to_string(), c[1].to_string()),
                (LangSpec::Python, _) => (c[2].to_string(), format!("{}.{}", &c[1], &c[2])),
                (LangSpec::Go, _) => {
                    let target = c[2].to_string();
                    let alias = c.get(1).map(|m| m.as_str().to_string())
                        .unwrap_or_else(|| target.rsplit('/').next().unwrap_or("").to_string());
                    (alias, target)
                }
                _ => (c[1].to_string(), c[2].to_string()),
            };
            out.push((alias, target));
        }
    }
    out
}

fn build_modules(start: &Path) -> Vec<(String, PathBuf)> {
    let re = Regex::new(r#"addModule\(\s*"([^"]+)"[\s\S]{0,400}?root_source_file\s*=\s*b\.path\(\s*"([^"]+)"\s*\)"#).unwrap();
    let mut dir = start.parent();
    while let Some(d) = dir {
        let build = d.join("build.zig");
        if let Ok(text) = std::fs::read_to_string(&build) {
            return re.captures_iter(&text).map(|c| (c[1].to_string(), d.join(&c[2]))).collect();
        }
        dir = d.parent();
    }
    vec![]
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

fn target_matches(from: &Path, lang: LangSpec, target: &str, def: &Path) -> bool {
    let dir = from.parent().unwrap_or(Path::new("."));
    let candidates: Vec<PathBuf> = match lang {
        LangSpec::Zig if target.ends_with(".zig") => vec![dir.join(target)],
        LangSpec::Zig => build_modules(from).into_iter().filter(|(n, _)| n == target).map(|(_, p)| p).collect(),
        LangSpec::JavaScript | LangSpec::TypeScript | LangSpec::Tsx if target.starts_with('.') => {
            let base = dir.join(target);
            ["", ".ts", ".tsx", ".js", ".jsx", ".mjs", "/index.ts", "/index.js"].iter()
                .map(|ext| PathBuf::from(format!("{}{ext}", base.display())))
                .collect()
        }
        LangSpec::Python => {
            let rel = target.trim_start_matches('.').replace('.', "/");
            vec![dir.join(format!("{rel}.py")), dir.join(&rel).join("__init__.py")]
        }
        _ => vec![],
    };
    if candidates.iter().any(|c| same_file(c, def)) {
        return true;
    }
    let last = target.rsplit(['/', '.']).find(|s| !s.is_empty() && *s != "zig" && *s != "py").unwrap_or(target);
    let stem = def.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let parent = def.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).unwrap_or("");
    candidates.is_empty() && (last == stem || last == parent)
}

fn link_for(file: &FileCtx, leaf: &str, owners: &[String], def_paths: &[&Path]) -> Link {
    let imports = imports_text(file);
    let word = |w: &str| Regex::new(&format!(r"\b{}\b", regex::escape(w))).is_ok_and(|re| re.is_match(&imports));
    let mentions = word(leaf) || owners.iter().any(|o| word(o));
    let same_package = match file.lang {
        LangSpec::Go | LangSpec::Java => def_paths.iter().any(|d| d.parent() == file.path.parent()),
        LangSpec::C | LangSpec::Cpp | LangSpec::Ruby | LangSpec::Bash => true,
        _ => false,
    };
    let mut namespaces = HashSet::new();
    for (alias, target) in import_aliases(file) {
        if def_paths.iter().any(|d| target_matches(file.path, file.lang, &target, d)) {
            namespaces.insert(alias);
            namespaces.insert(format!("@import:{target}"));
        }
    }
    if file.lang == LangSpec::Zig {
        let re = Regex::new(r#"@import\("([^"]+)"\)"#).unwrap();
        for c in re.captures_iter(file.source) {
            if def_paths.iter().any(|d| target_matches(file.path, file.lang, &c[1], d)) {
                namespaces.insert(format!("@import:{}", &c[1]));
            }
        }
    }
    Link { plain: mentions || same_package, namespaces }
}

fn label(leaf: &str, new_name: &str, count: usize, files: usize) -> String {
    if files > 1 {
        format!("'{leaf}' to '{new_name}' ({count} occurrence(s) across {files} files)")
    } else {
        format!("'{leaf}' to '{new_name}' ({count} occurrence(s))")
    }
}

pub(crate) fn plan_code(source: &str, lang: LangSpec, address: &str, new_name: &str) -> Result<(Vec<Change>, String), String> {
    let path = PathBuf::from("file");
    let planned = plan_project(&[(path, source.to_string(), lang)], address, new_name)?;
    let changes = planned.into_iter().next().map(|(_, c)| c).unwrap_or_default();
    let label = label(split_pin(address.rsplit('.').next().unwrap_or(address)).0, new_name, changes.len(), 1);
    Ok((changes, label))
}

pub(crate) fn plan_project(
    files: &[(PathBuf, String, LangSpec)], address: &str, new_name: &str,
) -> Result<Vec<(usize, Vec<Change>)>, String> {
    let ctxs: Vec<FileCtx> = files.iter().map(|(p, s, l)| FileCtx {
        path: p,
        source: s,
        lang: *l,
        symbols: ast::file_symbols(s, *l),
        imports: ast::imports_symbol(s, *l).map(|i| (i.start_byte, i.end_byte)),
    }).collect();
    if let Some(bad) = ctxs.iter().find(|c| !valid_identifier(new_name, c.lang)) {
        return Err(format!("'{new_name}' is not a valid {} identifier", bad.lang.name()));
    }
    let (leaf, mode, def_files) = project_mode(&ctxs, address)?;
    let def_paths: Vec<&Path> = def_files.iter().map(|&i| ctxs[i].path).collect();
    let owners = match &mode {
        Mode::Member { owners } => owners.clone(),
        _ => vec![],
    };
    let mut out = Vec::new();
    for (i, file) in ctxs.iter().enumerate() {
        let defines = def_files.contains(&i);
        if let Mode::Local { file: only, .. } = mode
            && i != only {
                continue;
            }
        let link = if defines || ctxs.len() == 1 {
            Link { plain: true, namespaces: HashSet::new() }
        } else {
            link_for(file, &leaf, &owners, &def_paths)
        };
        if !defines && matches!(mode, Mode::Member { .. }) && !link.any() {
            continue;
        }
        let changes = changes_for(file, &leaf, new_name, &mode, &link, defines || ctxs.len() == 1);
        if !changes.is_empty() {
            out.push((i, changes));
        }
    }
    if out.is_empty() {
        return Err(format!("nothing named '{leaf}' to rename under '{address}'"));
    }
    Ok(out)
}

pub(crate) fn project_label(leaf_address: &str, new_name: &str, planned: &[(usize, Vec<Change>)]) -> String {
    let count = planned.iter().map(|(_, c)| c.len()).sum();
    label(split_pin(leaf_address.rsplit('.').next().unwrap_or(leaf_address)).0, new_name, count, planned.len())
}

pub(crate) fn plan_prose(source: &str, markdown: bool, address: &str, new_name: &str) -> Result<(Vec<Change>, String), String> {
    let (scope, term) = match address.rsplit_once('.') {
        Some((prefix, term)) => match prose::resolve(source, markdown, prefix) {
            Ok(Some(found)) => (Some(found.span()), term),
            _ => (None, address),
        },
        None => (None, address),
    };
    let renamed = prose::rename(source, markdown, scope, term, new_name)?;
    let count: usize = renamed.tally.iter().map(|(_, n)| n).sum();
    let forms: Vec<String> = renamed.tally.iter().map(|(w, n)| format!("{w} ×{n}")).collect();
    let changes = renamed.spans.into_iter().map(|(s, e, t)| Change::new(s, e, t)).collect();
    Ok((changes, format!("'{term}' to '{new_name}' ({count} occurrence(s): {})", forms.join(", "))))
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

    fn rename_all(files: &[(&str, &str)], addr: &str, new: &str) -> Result<Vec<String>, String> {
        let dir = tempfile::tempdir().unwrap();
        let mut owned = Vec::new();
        for (name, src) in files {
            let p = dir.path().join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, src).unwrap();
            owned.push((p.clone(), src.to_string(), ast::detect_language(&p).unwrap()));
        }
        let planned = plan_project(&owned, addr, new)?;
        let mut out: Vec<String> = owned.iter().map(|(_, s, _)| s.clone()).collect();
        for (i, mut changes) in planned {
            out[i] = apply(&owned[i].1, &mut changes)?.0;
        }
        Ok(out)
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
            rename(src, LangSpec::Go, "T.Run", "Start").unwrap(),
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
    fn java_members_are_renamed_where_implicit() {
        let src = "class A {\n  int count;\n  void bump(int step) { count += step; this.count++; helper(); }\n  void local() { int count = 0; count++; }\n  void helper() {}\n}\n";
        assert_eq!(
            rename(src, LangSpec::Java, "A.count", "total").unwrap(),
            "class A {\n  int total;\n  void bump(int step) { total += step; this.total++; helper(); }\n  void local() { int count = 0; count++; }\n  void helper() {}\n}\n"
        );
        assert_eq!(
            rename(src, LangSpec::Java, "A.helper", "assist").unwrap(),
            "class A {\n  int count;\n  void bump(int step) { count += step; this.count++; assist(); }\n  void local() { int count = 0; count++; }\n  void assist() {}\n}\n"
        );
    }

    #[test]
    fn cpp_out_of_class_methods_follow_their_owner() {
        let src = "class Foo {\n  int x;\n  void run();\n};\nvoid Foo::run() { x = 1; this->x = 2; }\nvoid other() { Foo f; f.run(); }\n";
        assert_eq!(
            rename(src, LangSpec::Cpp, "Foo.run", "go").unwrap(),
            "class Foo {\n  int x;\n  void go();\n};\nvoid Foo::go() { x = 1; this->x = 2; }\nvoid other() { Foo f; f.go(); }\n"
        );
        assert_eq!(
            rename(src, LangSpec::Cpp, "Foo.x", "y").unwrap(),
            "class Foo {\n  int y;\n  void run();\n};\nvoid Foo::run() { y = 1; this->y = 2; }\nvoid other() { Foo f; f.run(); }\n"
        );
    }

    #[test]
    fn ruby_methods_with_and_without_receivers() {
        let src = "class A\n  def greet\n    1\n  end\n\n  def run\n    greet + self.greet\n  end\nend\n\nA.new.greet\n";
        assert_eq!(
            rename(src, LangSpec::Ruby, "A.greet", "hello").unwrap(),
            "class A\n  def hello\n    1\n  end\n\n  def run\n    hello + self.hello\n  end\nend\n\nA.new.hello\n"
        );
        assert!(rename(src, LangSpec::Ruby, "greet", "ok?").is_ok());
    }

    #[test]
    fn zig_struct_member_and_type() {
        let src = "const Point = struct {\n    x: i32,\n    pub fn len(self: Point) i32 { return self.x; }\n};\nfn use() void { const p = Point{ .x = 1 }; _ = p.len(); }\n";
        assert_eq!(
            rename(src, LangSpec::Zig, "Point.x", "dx").unwrap(),
            "const Point = struct {\n    dx: i32,\n    pub fn len(self: Point) i32 { return self.dx; }\n};\nfn use() void { const p = Point{ .dx = 1 }; _ = p.len(); }\n"
        );
        assert_eq!(
            rename(src, LangSpec::Zig, "Point", "Vec2").unwrap(),
            "const Vec2 = struct {\n    x: i32,\n    pub fn len(self: Vec2) i32 { return self.x; }\n};\nfn use() void { const p = Vec2{ .x = 1 }; _ = p.len(); }\n"
        );
    }

    #[test]
    fn bash_functions_and_locals() {
        let src = "build() {\n  local out=\"$1\"\n  echo build \"$out\"\n}\ndeploy() { build x; out=2; }\n";
        assert_eq!(
            rename(src, LangSpec::Bash, "build", "make_it").unwrap(),
            "make_it() {\n  local out=\"$1\"\n  echo build \"$out\"\n}\ndeploy() { make_it x; out=2; }\n"
        );
        assert_eq!(
            rename(src, LangSpec::Bash, "build.out", "dest").unwrap(),
            "build() {\n  local dest=\"$1\"\n  echo build \"$dest\"\n}\ndeploy() { build x; out=2; }\n"
        );
    }

    #[test]
    fn rejects_bad_identifiers() {
        assert!(rename("fn a() {}\n", LangSpec::Rust, "a", "b c").is_err());
    }

    #[test]
    fn same_name_in_two_projects_is_refused() {
        let err = rename_all(&[
            ("a/x.zig", "pub const PortMapping = struct {};\n"),
            ("b/y.zig", "pub const PortMapping = struct {};\n"),
        ], "PortMapping", "PortMap").unwrap_err();
        assert!(err.contains("defined in 2 files"), "{err}");
    }

    #[test]
    fn zig_rename_crosses_imports_when_unique() {
        let out = rename_all(&[
            ("build.zig", "pub fn build(b: *std.Build) void {\n    const contract = b.addModule(\"contract\", .{\n        .root_source_file = b.path(\"src/contract/root.zig\"),\n    });\n}\n"),
            ("src/contract/root.zig", "pub const PortMapping = struct { host: u16 };\n"),
            ("src/net.zig", "const contract = @import(\"contract\");\nfn f(p: contract.PortMapping, q: []const contract.PortMapping) void { _ = p; _ = q; }\n"),
            ("src/cfg.zig", "const PortMapping = @import(\"contract/root.zig\").PortMapping;\nfn g(p: PortMapping) void { _ = p; }\n"),
            ("src/unrelated.zig", "fn h() void { const PortMapping = 1; _ = PortMapping; }\n"),
        ], "PortMapping", "PortMap").unwrap();
        assert_eq!(out[1], "pub const PortMap = struct { host: u16 };\n");
        assert_eq!(out[2], "const contract = @import(\"contract\");\nfn f(p: contract.PortMap, q: []const contract.PortMap) void { _ = p; _ = q; }\n");
        assert_eq!(out[3], "const PortMap = @import(\"contract/root.zig\").PortMap;\nfn g(p: PortMap) void { _ = p; }\n");
        assert_eq!(out[4], "fn h() void { const PortMapping = 1; _ = PortMapping; }\n");
    }

    #[test]
    fn rust_rename_crosses_use_paths() {
        let out = rename_all(&[
            ("src/shapes.rs", "pub struct Square;\nimpl Square { pub fn area(&self) -> u32 { 1 } }\n"),
            ("src/main.rs", "use crate::shapes::Square;\nfn main() { let s = Square; s.area(); }\n"),
            ("src/other.rs", "fn area() {}\nfn x() { area(); }\n"),
        ], "Square.area", "size").unwrap();
        assert_eq!(out[0], "pub struct Square;\nimpl Square { pub fn size(&self) -> u32 { 1 } }\n");
        assert_eq!(out[1], "use crate::shapes::Square;\nfn main() { let s = Square; s.size(); }\n");
        assert_eq!(out[2], "fn area() {}\nfn x() { area(); }\n");
    }

    #[test]
    fn python_rename_crosses_module_imports() {
        let out = rename_all(&[
            ("pkg/util.py", "def helper():\n    return 1\n"),
            ("pkg/a.py", "from util import helper\n\nhelper()\n"),
            ("pkg/b.py", "import util\n\nutil.helper()\n"),
            ("pkg/c.py", "def run(helper):\n    return helper\n"),
        ], "helper", "assist").unwrap();
        assert_eq!(out[0], "def assist():\n    return 1\n");
        assert_eq!(out[1], "from util import assist\n\nassist()\n");
        assert_eq!(out[2], "import util\n\nutil.assist()\n");
        assert_eq!(out[3], "def run(helper):\n    return helper\n");
    }

    #[test]
    fn cpp_header_and_source_rename_together() {
        let out = rename_all(&[
            ("inc/math.h", "int add(int a, int b);\n"),
            ("src/math.cpp", "#include \"math.h\"\nint add(int a, int b) { return a + b; }\n"),
            ("src/main.cpp", "#include \"math.h\"\nint main() { return add(1, 2); }\n"),
        ], "add", "sum").unwrap();
        assert_eq!(out[0], "int sum(int a, int b);\n");
        assert_eq!(out[1], "#include \"math.h\"\nint sum(int a, int b) { return a + b; }\n");
        assert_eq!(out[2], "#include \"math.h\"\nint main() { return sum(1, 2); }\n");
    }
}
