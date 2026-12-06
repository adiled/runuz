use std::path::Path;

use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator};

use crate::layout::{alone_before, LineIndex};

pub(crate) mod calls;
pub(crate) mod outline;
pub(crate) mod query;
pub(crate) mod subwalk;
pub(crate) mod symbol;

pub(crate) use symbol::{Symbol, SymbolKind};

const NAMES_SHOWN: usize = 24;

pub fn is_code_file(path: &Path) -> bool {
    detect_language(path).is_some()
}

pub(crate) fn detect_language(path: &Path) -> Option<LangSpec> {
    let base = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if matches!(base, "Rakefile" | "Gemfile" | "Guardfile" | "Podfile" | "Vagrantfile" | "Fastfile") {
        return Some(LangSpec::Ruby);
    }
    let Some(ext) = path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase) else {
        return from_shebang(path);
    };
    match ext.as_str() {
        "rs" => Some(LangSpec::Rust),
        "py" | "pyi" => Some(LangSpec::Python),
        "go" => Some(LangSpec::Go),
        "js" | "jsx" | "mjs" | "cjs" => Some(LangSpec::JavaScript),
        "ts" => Some(LangSpec::TypeScript),
        "tsx" => Some(LangSpec::Tsx),
        "xml" | "svg" | "xsl" => Some(LangSpec::Xml),
        "html" | "htm" | "xhtml" => Some(LangSpec::Html),
        "c" => Some(LangSpec::C),
        "h" | "cc" | "cpp" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "h++" | "ipp" | "inl" | "tpp" => Some(LangSpec::Cpp),
        "java" => Some(LangSpec::Java),
        "rb" | "rake" | "gemspec" | "ru" => Some(LangSpec::Ruby),
        "zig" => Some(LangSpec::Zig),
        "sh" | "bash" => Some(LangSpec::Bash),
        _ => None,
    }
}

fn from_shebang(path: &Path) -> Option<LangSpec> {
    use std::io::Read;
    let mut head = [0u8; 128];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let first = std::str::from_utf8(&head[..n]).ok()?.lines().next()?;
    let interp = first.strip_prefix("#!")?;
    let words: Vec<&str> = interp.split_whitespace().collect();
    let prog = match words.as_slice() {
        [env, name, ..] if env.ends_with("/env") => name.trim_start_matches("-S"),
        [bin, ..] => bin.rsplit('/').next().unwrap_or(bin),
        [] => return None,
    };
    match prog {
        "sh" | "bash" | "dash" | "ksh" => Some(LangSpec::Bash),
        p if p.starts_with("python") => Some(LangSpec::Python),
        p if p.starts_with("ruby") => Some(LangSpec::Ruby),
        "node" | "nodejs" => Some(LangSpec::JavaScript),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LangSpec {
    Rust,
    Python,
    Go,
    JavaScript,
    TypeScript,
    Tsx,
    Xml,
    Html,
    C,
    Cpp,
    Java,
    Ruby,
    Zig,
    Bash,
}

impl LangSpec {
    pub(crate) fn tree_sitter_language(self) -> Language {
        match self {
            LangSpec::Rust       => tree_sitter_rust::LANGUAGE.into(),
            LangSpec::Python     => tree_sitter_python::LANGUAGE.into(),
            LangSpec::Go         => tree_sitter_go::LANGUAGE.into(),
            LangSpec::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            LangSpec::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            LangSpec::Tsx        => tree_sitter_typescript::LANGUAGE_TSX.into(),
            LangSpec::Xml        => tree_sitter_xml::LANGUAGE_XML.into(),
            LangSpec::Html       => tree_sitter_html::LANGUAGE.into(),
            LangSpec::C          => tree_sitter_c::LANGUAGE.into(),
            LangSpec::Cpp        => tree_sitter_cpp::LANGUAGE.into(),
            LangSpec::Java       => tree_sitter_java::LANGUAGE.into(),
            LangSpec::Ruby       => tree_sitter_ruby::LANGUAGE.into(),
            LangSpec::Zig        => tree_sitter_zig::LANGUAGE.into(),
            LangSpec::Bash       => tree_sitter_bash::LANGUAGE.into(),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            LangSpec::Rust       => "rust",
            LangSpec::Python     => "python",
            LangSpec::Go         => "go",
            LangSpec::JavaScript => "javascript",
            LangSpec::TypeScript => "typescript",
            LangSpec::Tsx        => "tsx",
            LangSpec::Xml        => "xml",
            LangSpec::Html       => "html",
            LangSpec::C          => "c",
            LangSpec::Cpp        => "cpp",
            LangSpec::Java       => "java",
            LangSpec::Ruby       => "ruby",
            LangSpec::Zig        => "zig",
            LangSpec::Bash       => "bash",
        }
    }

    pub(crate) fn indent_is_syntax(self) -> bool {
        self == LangSpec::Python
    }

    pub(crate) fn is_js_family(self) -> bool {
        matches!(self, LangSpec::JavaScript | LangSpec::TypeScript | LangSpec::Tsx)
    }

    pub(crate) fn is_c_family(self) -> bool {
        matches!(self, LangSpec::C | LangSpec::Cpp)
    }

    #[cfg(test)]
    pub(crate) fn all() -> &'static [LangSpec] {
        &[
            LangSpec::Rust, LangSpec::Python, LangSpec::Go, LangSpec::JavaScript, LangSpec::TypeScript,
            LangSpec::Tsx, LangSpec::Xml, LangSpec::Html, LangSpec::C, LangSpec::Cpp, LangSpec::Java,
            LangSpec::Ruby, LangSpec::Zig, LangSpec::Bash,
        ]
    }
}

pub(crate) fn parse(source: &str, lang: LangSpec) -> Option<tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser.set_language(&lang.tree_sitter_language()).ok()?;
    parser.parse(source, None)
}

pub(crate) fn file_symbols(source: &str, lang: LangSpec) -> Vec<Symbol> {
    let tree = match parse(source, lang) {
        Some(t) => t,
        None => return vec![],
    };
    let language = lang.tree_sitter_language();
    let q = match Query::new(&language, query::symbol_query(lang)) {
        Ok(q) => q,
        Err(_) => return vec![],
    };
    let capture_names: Vec<&str> = q.capture_names().to_vec();
    let lines = LineIndex::new(source);
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&q, tree.root_node(), source.as_bytes());
    let mut out: Vec<Symbol> = Vec::new();
    while let Some(m) = matches.next() {
        let mut name: Option<String> = None;
        let mut def: Option<Node> = None;
        let mut kind = SymbolKind::Other;
        for cap in m.captures {
            let cap_name = capture_names[cap.index as usize];
            if let Some(tag) = cap_name.strip_suffix(".def") {
                def = Some(cap.node);
                kind = SymbolKind::from_tag(tag);
            } else if cap_name.ends_with(".name")
                && let Ok(s) = cap.node.utf8_text(source.as_bytes()) {
                    name = Some(s.to_string());
                }
        }
        let (Some(name), Some(node)) = (name, def) else { continue };
        if kind == SymbolKind::Other || name.is_empty() {
            continue;
        }
        if let Some(seen) = out.iter_mut().find(|s| s.name == name && s.node_start == node.start_byte() && s.node_end == node.end_byte()) {
            if kind.rank() > seen.kind.rank() {
                seen.kind = kind;
            }
            continue;
        }
        let outer = widen(node, lang);
        let start_byte = leading_start(outer, source, lang);
        let end_byte = outer.end_byte();
        out.push(Symbol {
            name,
            kind,
            start_byte,
            end_byte,
            start_row: lines.row(start_byte),
            end_row: lines.last_row(start_byte, end_byte),
            node_start: node.start_byte(),
            node_end: node.end_byte(),
            owner: owner_hint(node, source, lang),
        });
    }
    out.sort_by(|a, b| a.start_byte.cmp(&b.start_byte).then(b.end_byte.cmp(&a.end_byte)));
    out
}

fn owner_hint(node: Node, source: &str, lang: LangSpec) -> Option<String> {
    match lang {
        LangSpec::Go if node.kind() == "method_declaration" => {
            let receiver = node.child_by_field_name("receiver")?;
            let text = &source[receiver.byte_range()];
            let ty = text.trim_matches(|c| c == '(' || c == ')').split_whitespace().last()?;
            Some(ty.trim_start_matches('*').split('[').next()?.to_string())
        }
        LangSpec::Cpp if node.kind() == "function_definition" => {
            let mut d = node.child_by_field_name("declarator")?;
            loop {
                if d.kind() == "qualified_identifier" {
                    let scope = d.child_by_field_name("scope")?;
                    let text = &source[scope.byte_range()];
                    return Some(text.rsplit("::").next()?.split('<').next()?.trim().to_string());
                }
                d = d.child_by_field_name("declarator")?;
            }
        }
        _ => None,
    }
}

fn count_kind(node: Node, kinds: &[&str]) -> usize {
    let mut cur = node.walk();
    node.children(&mut cur).filter(|c| kinds.contains(&c.kind())).count()
}

fn widen<'t>(node: Node<'t>, lang: LangSpec) -> Node<'t> {
    let mut node = node;
    match lang {
        LangSpec::Go => {
            const SPECS: &[&str] = &["const_spec", "var_spec", "type_spec", "type_alias"];
            if SPECS.contains(&node.kind()) {
                let mut parent = node.parent();
                if let Some(p) = parent.filter(|p| p.kind() == "var_spec_list") {
                    parent = if count_kind(p, SPECS) == 1 { p.parent() } else { None };
                }
                if let Some(p) = parent {
                    let grouping = matches!(p.kind(), "const_declaration" | "var_declaration" | "type_declaration");
                    if grouping && count_kind(p, SPECS) <= 1 {
                        node = p;
                    }
                }
            }
        }
        l if l.is_js_family() => {
            if node.kind() == "variable_declarator" {
                match node.parent() {
                    Some(p) if count_kind(p, &["variable_declarator"]) == 1 => node = p,
                    _ => return node,
                }
            }
            if let Some(p) = node.parent().filter(|p| p.kind() == "export_statement") {
                node = p;
            }
        }
        LangSpec::Python => {
            if let Some(p) = node.parent().filter(|p| p.kind() == "decorated_definition") {
                node = p;
            }
        }
        LangSpec::C | LangSpec::Cpp => {
            if node.kind() == "init_declarator" {
                match node.parent() {
                    Some(p) if count_kind(p, &["init_declarator", "identifier", "pointer_declarator"]) == 1 => node = p,
                    _ => return node,
                }
            }
            if let Some(p) = node.parent().filter(|p| p.kind() == "template_declaration") {
                node = p;
            }
        }
        LangSpec::Java
            if node.kind() == "variable_declarator" => {
                match node.parent() {
                    Some(p) if count_kind(p, &["variable_declarator"]) == 1 => node = p,
                    _ => return node,
                }
            }
        _ => {}
    }
    node
}

fn leading_start(node: Node, source: &str, lang: LangSpec) -> usize {
    let mut start = node.start_byte();
    let mut top_row = node.start_position().row;
    let mut anchor = node;
    while anchor.prev_sibling().is_none() {
        match anchor.parent() {
            Some(p) if p.start_byte() == anchor.start_byte() && p.parent().is_some() => anchor = p,
            _ => break,
        }
    }
    let mut sibling = anchor.prev_sibling();
    while let Some(sib) = sibling {
        let text = &source[sib.byte_range()];
        let adjacent = sib.end_position().row + 1 >= top_row && alone_before(source, sib.start_byte());
        let attached = match lang {
            LangSpec::Rust => match sib.kind() {
                "attribute_item" => true,
                "line_comment" => text.starts_with("///") && !text.starts_with("////"),
                "block_comment" => text.starts_with("/**") && !text.starts_with("/***") && text != "/**/",
                _ => false,
            },
            LangSpec::Go | LangSpec::C | LangSpec::Cpp | LangSpec::Ruby | LangSpec::Bash => {
                sib.kind() == "comment" && adjacent && !text.starts_with("#!")
            }
            LangSpec::Java => matches!(sib.kind(), "block_comment") && text.starts_with("/**") && adjacent,
            LangSpec::Zig => sib.kind() == "comment" && text.starts_with("///") && adjacent,
            l if l.is_js_family() => match sib.kind() {
                "decorator" => true,
                "comment" => text.starts_with("/**") && adjacent,
                _ => false,
            },
            _ => false,
        };
        if !attached {
            break;
        }
        start = sib.start_byte();
        top_row = sib.start_position().row;
        sibling = sib.prev_sibling();
    }
    start
}

pub(crate) fn resolve_path(source: &str, lang: LangSpec, path: &str) -> Result<Symbol, String> {
    if path == "imports" {
        return imports_symbol(source, lang).ok_or_else(|| "no import block found in source".to_string());
    }
    let segs: Vec<&str> = path.split('.').collect();
    let first_alias = segs.iter().position(|s| subwalk::parse_segment(s).is_some());
    let (name_segs, alias_raw) = match first_alias {
        Some(i) => (&segs[..i], &segs[i..]),
        None => (&segs[..], &segs[segs.len()..]),
    };
    if name_segs.is_empty() || name_segs.iter().any(|s| s.is_empty()) {
        return Err(format!("empty segment in symbol path '{path}'"));
    }
    let symbols = file_symbols(source, lang);
    let named = resolve_named(&symbols, name_segs)?;
    if alias_raw.is_empty() {
        return Ok(Symbol { name: path.to_string(), ..named.clone() });
    }
    let mut aliases = Vec::new();
    for raw in alias_raw {
        aliases.push(subwalk::parse_segment(raw)
            .ok_or_else(|| format!("'{raw}' in '{path}' is not a sub-walk word (body, when, otherwise, loop, try, return, call)"))?);
    }
    let tree = parse(source, lang).ok_or_else(|| "parser unavailable".to_string())?;
    let target = tree.root_node()
        .descendant_for_byte_range(named.node_start, named.node_end)
        .ok_or_else(|| format!("cannot locate node for '{path}'"))?;
    let found = subwalk::resolve_subpath(target, &aliases, lang)?;
    let lines = LineIndex::new(source);
    Ok(Symbol {
        name: path.to_string(),
        kind: SymbolKind::Other,
        start_byte: found.start_byte(),
        end_byte: found.end_byte(),
        start_row: lines.row(found.start_byte()),
        end_row: lines.last_row(found.start_byte(), found.end_byte()),
        node_start: found.start_byte(),
        node_end: found.end_byte(),
        owner: None,
    })
}

pub(crate) fn split_pin(seg: &str) -> (&str, Option<usize>) {
    if let Some((name, n)) = seg.rsplit_once('#')
        && let Ok(n) = n.parse::<usize>()
            && n > 0 && !name.is_empty() {
                return (name, Some(n));
            }
    (seg, None)
}

fn describe(list: &[&Symbol], bare: &str) -> String {
    list.iter().enumerate().map(|(i, s)| {
        format!("{bare}#{} = {} {} L{}-L{}", i + 1, s.kind.tag(), s.name, s.start_row, s.end_row)
    }).collect::<Vec<_>>().join(", ")
}

fn names_of(list: &[&Symbol]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for s in list {
        if !names.contains(&s.name.as_str()) {
            names.push(&s.name);
        }
    }
    let more = names.len().saturating_sub(NAMES_SHOWN);
    let mut shown = names.into_iter().take(NAMES_SHOWN).collect::<Vec<_>>().join(", ");
    if more > 0 {
        shown.push_str(&format!(", … {more} more"));
    }
    if shown.is_empty() { "(none)".into() } else { shown }
}

fn inside(child: &Symbol, parent: &Symbol) -> bool {
    child.node_start >= parent.node_start
        && child.node_end <= parent.node_end
        && (child.node_start, child.node_end) != (parent.node_start, parent.node_end)
}

fn enclosing_all<'a>(candidates: &[&'a Symbol]) -> Option<&'a Symbol> {
    if candidates.len() < 2 {
        return None;
    }
    candidates.iter().copied().find(|outer| candidates.iter().all(|c| std::ptr::eq(*c, *outer) || inside(c, outer)))
}

pub(crate) fn resolve_all<'a>(symbols: &'a [Symbol], segs: &[&str]) -> Result<Vec<&'a Symbol>, String> {
    let (first, pin) = split_pin(segs[0]);
    let mut candidates: Vec<&Symbol> = symbols.iter().filter(|s| s.name == first).collect();
    if candidates.is_empty() {
        let top: Vec<&Symbol> = symbols.iter().filter(|s| !symbols.iter().any(|p| inside(s, p))).collect();
        return Err(format!("symbol '{first}' not found. Top-level symbols: {}", names_of(&top)));
    }
    if let Some(n) = pin {
        let picked = *candidates.get(n - 1).ok_or_else(|| format!(
            "'{}' has {} match(es); {} is out of range: {}",
            first, candidates.len(), segs[0], describe(&candidates, first)
        ))?;
        candidates = vec![picked];
    }
    for (depth, raw) in segs.iter().enumerate().skip(1) {
        let (seg, pin) = split_pin(raw);
        let mut children: Vec<&Symbol> = Vec::new();
        for parent in &candidates {
            let owned = |s: &Symbol| s.owner.as_deref() == Some(parent.name.as_str()) && parent.kind.is_container();
            for s in symbols.iter().filter(|s| s.name == seg && (inside(s, parent) || owned(s))) {
                if !children.iter().any(|c| std::ptr::eq(*c, s)) {
                    children.push(s);
                }
            }
        }
        if children.is_empty() {
            let within: Vec<&Symbol> = symbols.iter()
                .filter(|s| candidates.iter().any(|p| inside(s, p) || s.owner.as_deref() == Some(p.name.as_str())))
                .collect();
            return Err(format!(
                "symbol '{seg}' not found inside '{}'. Inside it: {}",
                segs[..depth].join("."), names_of(&within)
            ));
        }
        if let Some(n) = pin {
            let picked = *children.get(n - 1).ok_or_else(|| format!(
                "'{seg}' has {} match(es) inside '{}'; {raw} is out of range: {}",
                children.len(), segs[..depth].join("."), describe(&children, seg)
            ))?;
            children = vec![picked];
        }
        candidates = children;
    }
    Ok(candidates)
}

pub(crate) fn resolve_named<'a>(symbols: &'a [Symbol], segs: &[&str]) -> Result<&'a Symbol, String> {
    let candidates = resolve_all(symbols, segs)?;
    if candidates.len() == 1 {
        return Ok(candidates[0]);
    }
    if let Some(outer) = enclosing_all(&candidates) {
        return Ok(outer);
    }
    let last = split_pin(segs[segs.len() - 1]).0;
    if segs.len() == 1 {
        return Err(format!(
            "symbol '{last}' is ambiguous: {}. Pin one with #N or qualify it with its container",
            describe(&candidates, last)
        ));
    }
    Err(format!(
        "symbol path '{}' is ambiguous: {}. Pin one with #N",
        segs.join("."), describe(&candidates, last)
    ))
}

pub(crate) fn imports_symbol(source: &str, lang: LangSpec) -> Option<Symbol> {
    const IMPORTS: &[&str] = &[
        "use_declaration", "extern_crate_declaration", "import_statement",
        "import_from_statement", "future_import_statement", "import_declaration",
        "require_statement", "preproc_include",
    ];
    const BETWEEN: &[&str] = &["line_comment", "block_comment", "comment"];
    let tree = parse(source, lang)?;
    let root = tree.root_node();
    let mut cur = root.walk();
    let mut span: Option<(usize, usize)> = None;
    for child in root.children(&mut cur) {
        let kind = child.kind();
        if IMPORTS.contains(&kind) || is_import_like(child, source, lang) {
            span = Some(match span {
                None => (child.start_byte(), child.end_byte()),
                Some((s, _)) => (s, child.end_byte()),
            });
        } else if span.is_some() && !BETWEEN.contains(&kind) {
            break;
        }
    }
    let (start_byte, end_byte) = span?;
    let lines = LineIndex::new(source);
    Some(Symbol {
        name: "imports".into(),
        kind: SymbolKind::Imports,
        start_byte,
        end_byte,
        start_row: lines.row(start_byte),
        end_row: lines.last_row(start_byte, end_byte),
        node_start: start_byte,
        node_end: end_byte,
        owner: None,
    })
}

fn is_import_like(node: Node, source: &str, lang: LangSpec) -> bool {
    match (lang, node.kind()) {
        (LangSpec::Ruby, "call") => {
            node.child_by_field_name("receiver").is_none()
                && node.child_by_field_name("method")
                    .is_some_and(|m| matches!(&source[m.byte_range()], "require" | "require_relative" | "load"))
        }
        (LangSpec::Bash, "command") => node.child_by_field_name("name")
            .is_some_and(|n| matches!(&source[n.byte_range()], "source" | ".")),
        (LangSpec::Zig, "variable_declaration") => {
            let text = &source[node.byte_range()];
            let Some((_, value)) = text.split_once('=') else { return false };
            let value = value.trim().trim_end_matches(';').trim();
            let ident = |seg: &str| seg.starts_with(|c: char| c.is_alphabetic() || c == '_')
                && seg.chars().all(|c| c.is_alphanumeric() || c == '_');
            let path: Vec<&str> = value.split('.').collect();
            value.starts_with("@import(") || (path.len() > 1 && path.iter().all(|seg| ident(seg)))
        }
        _ => false,
    }
}

pub(crate) fn enclosing_symbol(symbols: &[Symbol], byte: usize) -> Option<&Symbol> {
    let mut best: Option<&Symbol> = None;
    for s in symbols {
        if s.start_byte <= byte && byte < s.end_byte {
            best = match best {
                Some(b) if (b.end_byte - b.start_byte) <= (s.end_byte - s.start_byte) => Some(b),
                _ => Some(s),
            };
        }
    }
    best
}

pub(crate) fn validate_syntax(source: &str, lang: LangSpec) -> Result<(), String> {
    let tree = parse(source, lang).ok_or_else(|| "parser unavailable".to_string())?;
    let errors = syntax_errors(&tree, source, lang);
    match errors.first() {
        None => Ok(()),
        Some(e) => Err(e.describe(&LineIndex::new(source))),
    }
}

#[derive(Debug, Clone, PartialEq)]
struct SyntaxError {
    start: usize,
    end: usize,
    text: String,
    missing: Option<String>,
}

impl SyntaxError {
    fn describe(&self, lines: &LineIndex) -> String {
        let at = format!("line {}, column {}", lines.row(self.start), lines.col(self.start));
        match &self.missing {
            Some(kind) => format!("syntax error at {at}: missing `{kind}`"),
            None => {
                let snippet: String = self.text.trim().chars().take(40).collect();
                format!("syntax error at {at} near `{snippet}`")
            }
        }
    }
}

fn syntax_errors(tree: &tree_sitter::Tree, source: &str, lang: LangSpec) -> Vec<SyntaxError> {
    let mut errors = error_nodes(tree.root_node(), source.as_bytes());
    if lang == LangSpec::Python {
        python_indent_errors(tree.root_node(), &mut errors);
        errors.sort_by_key(|e| e.start);
    }
    errors
}

fn python_indent_errors(root: Node, out: &mut Vec<SyntaxError>) {
    let mut cursor = root.walk();
    loop {
        let n = cursor.node();
        if n.kind() == "block"
            && let Some(owner) = n.parent() {
                let opener = owner.start_position();
                let body = n.start_position();
                let hollow = n.named_child_count() == 0;
                if hollow || (body.row > opener.row && body.column <= opener.column) {
                    out.push(SyntaxError {
                        start: n.start_byte(),
                        end: n.start_byte(),
                        text: String::new(),
                        missing: Some("indented block".into()),
                    });
                }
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

fn error_nodes(node: Node, src: &[u8]) -> Vec<SyntaxError> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    loop {
        let n = cursor.node();
        let descend = if n.is_error() || n.is_missing() {
            out.push(SyntaxError {
                start: n.start_byte(),
                end: n.end_byte(),
                text: String::from_utf8_lossy(&src[n.start_byte()..n.end_byte()]).into_owned(),
                missing: n.is_missing().then(|| n.kind().to_string()),
            });
            false
        } else {
            n.has_error()
        };
        if descend && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

pub(crate) fn validate_edited(
    original: &str,
    result: &str,
    lang: LangSpec,
    changes: &[(usize, usize, usize)],
) -> Result<(), String> {
    let res_tree = parse(result, lang).ok_or_else(|| "parser unavailable".to_string())?;
    let res_errors = syntax_errors(&res_tree, result, lang);
    if res_errors.is_empty() {
        return Ok(());
    }
    let orig_tree = parse(original, lang).ok_or_else(|| "parser unavailable".to_string())?;
    let orig_errors = syntax_errors(&orig_tree, original, lang);

    let mut sorted = changes.to_vec();
    sorted.sort_by_key(|c| c.0);
    let mut delta: isize = 0;
    let edited: Vec<(usize, usize)> = sorted.iter().map(|&(s, e, n)| {
        let at = (s as isize + delta) as usize;
        delta += n as isize - (e - s) as isize;
        (at, at + n)
    }).collect();
    let shift = |pos: usize, is_end: bool| -> usize {
        let mut d: isize = 0;
        for &(s, e, n) in &sorted {
            let before = if s == e { if is_end { s < pos } else { s <= pos } } else { e <= pos };
            if before {
                d += n as isize - (e - s) as isize;
            }
        }
        (pos as isize + d) as usize
    };
    let carried: Vec<SyntaxError> = orig_errors.iter()
        .filter(|err| sorted.iter().all(|&(s, e, _)| err.end <= s || err.start >= e))
        .map(|err| SyntaxError { start: shift(err.start, false), end: shift(err.end, true), ..err.clone() })
        .collect();
    let fresh: Vec<&SyntaxError> = res_errors.iter()
        .filter(|err| !carried.iter().any(|c| c.start == err.start && c.end == err.end && c.text == err.text))
        .collect();
    if fresh.is_empty() {
        return Ok(());
    }
    let touches = |err: &SyntaxError| edited.iter().any(|&(s, e)| err.start <= e && err.end >= s);
    let blame = fresh.iter().find(|e| touches(e)).copied();
    let culprit = match (orig_errors.is_empty(), blame) {
        (_, Some(err)) => err,
        (true, None) => fresh[0],
        (false, None) => return Ok(()),
    };
    let lines = LineIndex::new(result);
    let mut msg = format!("edit introduced {}", culprit.describe(&lines));
    if !orig_errors.is_empty() {
        msg.push_str(&format!(". The file already had {} syntax error(s) before this edit", orig_errors.len()));
    }
    Err(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(src: &str, lang: LangSpec) -> Vec<String> {
        file_symbols(src, lang).into_iter().map(|s| s.name).collect()
    }

    fn text_of<'a>(src: &'a str, lang: LangSpec, path: &str) -> &'a str {
        let s = resolve_path(src, lang, path).unwrap();
        &src[s.start_byte..s.end_byte]
    }

    #[test]
    fn detect_basic_extensions() {
        assert_eq!(detect_language(Path::new("/x.rs")), Some(LangSpec::Rust));
        assert_eq!(detect_language(Path::new("/x.py")), Some(LangSpec::Python));
        assert_eq!(detect_language(Path::new("/x.tsx")), Some(LangSpec::Tsx));
        assert_eq!(detect_language(Path::new("/x.md")), None);
    }

    #[test]
    fn rust_parses_and_finds_functions() {
        let src = "fn alpha() -> i32 { 1 }\nfn beta(x: i32) -> i32 { x + 1 }\nstruct Carrier { field: u32 }\nimpl Carrier { fn method(&self) -> u32 { self.field } }\n";
        let n = names(src, LangSpec::Rust);
        for want in ["alpha", "beta", "Carrier", "method", "field"] {
            assert!(n.contains(&want.to_string()), "{want} missing: {n:?}");
        }
    }

    #[test]
    fn rust_syntax_error_detected() {
        assert!(validate_syntax("fn x( { not valid }", LangSpec::Rust).is_err());
        assert!(validate_syntax("fn x() -> u32 { 42 }", LangSpec::Rust).is_ok());
    }

    #[test]
    fn python_finds_functions_and_classes() {
        let src = "def alpha():\n    return 1\n\nclass Beta:\n    def method(self):\n        return 2\n";
        assert_eq!(names(src, LangSpec::Python), vec!["alpha", "Beta", "method"]);
    }

    #[test]
    fn bare_name_ambiguous_fails_loudly() {
        let src = "pub fn empty() -> Baseline { Baseline::new() }\nstruct Baseline { }\nimpl Baseline { fn empty() -> Self { Self {} } }\n";
        let msg = resolve_path(src, LangSpec::Rust, "empty").unwrap_err();
        assert!(msg.contains("ambiguous") && msg.contains("empty#2"), "msg: {msg}");
        assert!(resolve_path(src, LangSpec::Rust, "Baseline.empty").is_ok());
    }

    #[test]
    fn pins_pick_struct_and_impl_apart() {
        let src = "struct Foo;\nimpl Foo { fn x(&self) {} }\n";
        assert_eq!(text_of(src, LangSpec::Rust, "Foo#1"), "struct Foo;");
        assert_eq!(text_of(src, LangSpec::Rust, "Foo#2"), "impl Foo { fn x(&self) {} }");
        assert_eq!(text_of(src, LangSpec::Rust, "Foo.x"), "fn x(&self) {}");
        assert!(resolve_path(src, LangSpec::Rust, "Foo#3").unwrap_err().contains("out of range"));
    }

    #[test]
    fn generic_and_trait_impls_are_named_by_type() {
        let src = "struct W<T>(T);\nimpl<T> W<T> { fn a(&self) {} }\nimpl std::fmt::Display for W<u8> { fn fmt(&self) {} }\n";
        assert_eq!(text_of(src, LangSpec::Rust, "W#2.a"), "fn a(&self) {}");
        assert_eq!(text_of(src, LangSpec::Rust, "W.fmt"), "fn fmt(&self) {}");
    }

    #[test]
    fn missing_symbol_lists_what_exists() {
        let src = "fn alpha() {}\nstruct Beta { x: u8 }\n";
        let msg = resolve_path(src, LangSpec::Rust, "gamma").unwrap_err();
        assert!(msg.contains("alpha") && msg.contains("Beta") && !msg.contains(" x"), "msg: {msg}");
        let msg = resolve_path(src, LangSpec::Rust, "Beta.y").unwrap_err();
        assert!(msg.contains("Inside it: x"), "msg: {msg}");
    }

    #[test]
    fn struct_field_resolves_as_nested_symbol() {
        let src = "struct Record {\n    ts: u64,\n    reference: Option<String>,\n}\n";
        let s = resolve_path(src, LangSpec::Rust, "Record.reference").unwrap();
        assert_eq!((s.start_row, s.end_row), (3, 3));
    }

    #[test]
    fn rust_nested_items_found() {
        let src = "fn outer() -> i32 {\n    fn inner() -> i32 { 1 }\n    inner()\n}\nmod m {\n    fn deep() {}\n}\n";
        assert_eq!(names(src, LangSpec::Rust), vec!["outer", "inner", "m", "deep"]);
    }

    #[test]
    fn rust_range_carries_attributes_and_docs() {
        let src = "//! crate doc\n\n/// Adds one.\n#[inline]\n/// More.\nfn alpha() -> u32 { 42 }\n";
        assert_eq!(text_of(src, LangSpec::Rust, "alpha"), "/// Adds one.\n#[inline]\n/// More.\nfn alpha() -> u32 { 42 }");
    }

    #[test]
    fn rust_sub_walk_works_under_attributes() {
        let src = "#[test]\nfn alpha() { if x { a(); } }\n";
        assert_eq!(text_of(src, LangSpec::Rust, "alpha.when"), "if x { a(); }");
    }

    #[test]
    fn python_range_carries_decorators() {
        let src = "@app.route(\"/admin\")\ndef admin():\n    return 1\n";
        assert_eq!(text_of(src, LangSpec::Python, "admin"), src.trim_end());
        assert_eq!(text_of(src, LangSpec::Python, "admin.return"), "return 1");
    }

    #[test]
    fn js_range_carries_export_and_jsdoc() {
        let src = "/** Says hi. */\nexport function a() {}\n// loose\n\nfunction b() {}\n";
        assert_eq!(text_of(src, LangSpec::JavaScript, "a"), "/** Says hi. */\nexport function a() {}");
        assert_eq!(text_of(src, LangSpec::JavaScript, "b"), "function b() {}");
    }

    #[test]
    fn ts_method_carries_decorators() {
        let src = "class A {\n  @Input()\n  name() {}\n}\n";
        assert_eq!(text_of(src, LangSpec::TypeScript, "A.name"), "@Input()\n  name() {}");
    }

    #[test]
    fn js_multi_declarator_splits() {
        let src = "const a = 1, b = 2;\nexport const c = 3;\n";
        assert_eq!(text_of(src, LangSpec::JavaScript, "a"), "a = 1");
        assert_eq!(text_of(src, LangSpec::JavaScript, "c"), "export const c = 3;");
    }

    #[test]
    fn go_group_members_split_and_docs_attach() {
        let src = "package main\n\nconst (\n\tRed = iota\n\tGreen\n)\n\n// Solo is alone.\nconst Solo = 1\n\ntype (\n\tA int\n\tB string\n)\n";
        assert_eq!(text_of(src, LangSpec::Go, "Red"), "Red = iota");
        assert_eq!(text_of(src, LangSpec::Go, "Solo"), "// Solo is alone.\nconst Solo = 1");
        assert_eq!(text_of(src, LangSpec::Go, "B"), "B string");
    }

    #[test]
    fn otherwise_walks_the_else_if_chain() {
        let src = "fn alpha(x: u32) {\n    if x == 1 { a(); } else if x == 2 { b(); } else { c(); }\n}\n";
        assert_eq!(text_of(src, LangSpec::Rust, "alpha.when.otherwise#2"), "else { c(); }");
    }

    #[test]
    fn imports_span_comment_separated_groups() {
        let src = "use std::fs;\n// io next\nuse std::io;\n\nfn alpha() {}\n";
        assert_eq!(text_of(src, LangSpec::Rust, "imports"), "use std::fs;\n// io next\nuse std::io;");
    }

    #[test]
    fn typescript_finds_functions_classes_consts() {
        let src = "function alpha(): number { return 1; }\nclass Beta { method(): number { return 2; } }\nconst GAMMA = 42;\ntype Delta = string;\nabstract class Eps {}\n";
        assert_eq!(names(src, LangSpec::TypeScript), vec!["alpha", "Beta", "method", "GAMMA", "Delta", "Eps"]);
    }

    #[test]
    fn c_symbols_docs_and_walks() {
        let src = "#include <stdio.h>\n#include \"x.h\"\n\n/* Adds. */\nstatic int add(int a, int *b) {\n    for (;;) { break; }\n    return a;\n}\nint *alloc(void);\nstruct Point { int x; int *y; };\ntypedef struct { int z; } Z;\nenum Color { RED, GREEN };\nint g = 1, h = 2;\n#define MAX 10\n";
        assert_eq!(names(src, LangSpec::C), vec!["add", "alloc", "Point", "x", "y", "Z", "z", "Color", "RED", "GREEN", "g", "h", "MAX"]);
        assert_eq!(text_of(src, LangSpec::C, "add"), "/* Adds. */\nstatic int add(int a, int *b) {\n    for (;;) { break; }\n    return a;\n}");
        assert_eq!(text_of(src, LangSpec::C, "add.loop"), "for (;;) { break; }");
        assert_eq!(text_of(src, LangSpec::C, "add.return"), "return a;");
        assert_eq!(text_of(src, LangSpec::C, "Point.y"), "int *y;");
        assert_eq!(text_of(src, LangSpec::C, "g"), "g = 1");
        assert_eq!(text_of(src, LangSpec::C, "imports"), "#include <stdio.h>\n#include \"x.h\"\n");
    }

    #[test]
    fn cpp_classes_namespaces_templates_and_owners() {
        let src = "namespace ns {\n/// A foo.\nclass Foo {\npublic:\n  int x;\n  void run() const { helper(x); }\n  void later();\n};\nvoid Foo::later() { try { a(); } catch (...) { b(); } }\ntemplate <typename T> T id(T v) { return v; }\n}\n";
        assert_eq!(names(src, LangSpec::Cpp), vec!["ns", "Foo", "x", "run", "later", "later", "id"]);
        assert_eq!(text_of(src, LangSpec::Cpp, "Foo#1"), "/// A foo.\nclass Foo {\npublic:\n  int x;\n  void run() const { helper(x); }\n  void later();\n}");
        assert_eq!(text_of(src, LangSpec::Cpp, "Foo.run"), "void run() const { helper(x); }");
        assert!(resolve_path(src, LangSpec::Cpp, "Foo.later").unwrap_err().contains("later#2"));
        assert_eq!(text_of(src, LangSpec::Cpp, "Foo.later#2.try.otherwise"), "catch (...) { b(); }");
        assert_eq!(text_of(src, LangSpec::Cpp, "id"), "template <typename T> T id(T v) { return v; }");
    }

    #[test]
    fn java_classes_members_and_constructors() {
        let src = "import java.util.List;\nimport java.util.Map;\n\n/** A foo. */\n@Annot\npublic class Foo {\n  private int x = 1, y;\n  /** Runs. */\n  @Override\n  public void run(int a) { if (a > 0) { b(); } else if (a < 0) { c(); } else { d(); } }\n  Foo() {}\n  enum E { A, B }\n}\n";
        assert_eq!(names(src, LangSpec::Java), vec!["Foo", "x", "y", "run", "Foo", "E", "A", "B"]);
        assert!(text_of(src, LangSpec::Java, "Foo").starts_with("/** A foo. */\n@Annot\npublic class Foo {"));
        assert_eq!(text_of(src, LangSpec::Java, "Foo.x"), "x = 1");
        assert_eq!(text_of(src, LangSpec::Java, "Foo.run.when.otherwise#2"), "{ d(); }");
        assert!(text_of(src, LangSpec::Java, "Foo.run").starts_with("/** Runs. */\n  @Override\n  public void run"));
        assert_eq!(text_of(src, LangSpec::Java, "imports"), "import java.util.List;\nimport java.util.Map;");
    }

    #[test]
    fn ruby_modules_classes_methods_constants() {
        let src = "require 'json'\nrequire_relative 'x'\n\nmodule M\n  # A foo.\n  class Foo < Bar\n    LIMIT = 3\n    # Runs.\n    def run(a)\n      if a then b elsif c then d else e end\n    end\n    def self.build; end\n  end\nend\n";
        assert_eq!(names(src, LangSpec::Ruby), vec!["M", "Foo", "LIMIT", "run", "build"]);
        assert!(text_of(src, LangSpec::Ruby, "M.Foo").starts_with("# A foo.\n  class Foo < Bar"));
        assert_eq!(text_of(src, LangSpec::Ruby, "Foo.run.when.otherwise#2"), "else e");
        assert_eq!(text_of(src, LangSpec::Ruby, "imports"), "require 'json'\nrequire_relative 'x'");
    }

    #[test]
    fn zig_containers_tests_and_imports() {
        let src = "const std = @import(\"std\");\nconst Io = std.Io;\n\npub const base: u32 = 1;\n\n/// A point.\npub const Point = struct {\n    x: i32,\n    pub fn len(self: Point) i32 { if (self.x > 0) { return 1; } else { return 2; } }\n};\nconst Empty = struct {};\ntest \"len works\" { try std.testing.expect(true); }\n";
        assert_eq!(names(src, LangSpec::Zig), vec!["std", "Io", "base", "Point", "x", "len", "Empty", "len works"]);
        assert_eq!(text_of(src, LangSpec::Zig, "imports"), "const std = @import(\"std\");\nconst Io = std.Io;");
        assert!(text_of(src, LangSpec::Zig, "Point").starts_with("/// A point.\npub const Point = struct {"));
        assert_eq!(text_of(src, LangSpec::Zig, "Point.len.when.otherwise"), "else { return 2; }");
        assert_eq!(text_of(src, LangSpec::Zig, "len works"), "test \"len works\" { try std.testing.expect(true); }");
        assert_eq!(resolve_path(src, LangSpec::Zig, "Point").unwrap().kind, SymbolKind::Class);
    }

    #[test]
    fn bash_functions_variables_and_walks() {
        let src = "#!/usr/bin/env bash\nset -e\nsource ./lib.sh\n. ./more.sh\n\nNAME=\"runuz\"\nexport OUT=/tmp\n\n# Builds it.\nbuild() {\n  if [ -z \"$1\" ]; then echo none; elif [ \"$1\" = x ]; then echo x; else echo \"$NAME\"; fi\n  for f in *.rs; do echo \"$f\"; done\n}\n\nfunction deploy {\n  build \"$NAME\"\n}\n";
        assert_eq!(names(src, LangSpec::Bash), vec!["NAME", "OUT", "build", "deploy"]);
        assert!(text_of(src, LangSpec::Bash, "build").starts_with("# Builds it.\nbuild() {"));
        assert_eq!(text_of(src, LangSpec::Bash, "build.when.otherwise#2"), "else echo \"$NAME\";");
        assert_eq!(text_of(src, LangSpec::Bash, "build.loop"), "for f in *.rs; do echo \"$f\"; done");
        assert_eq!(text_of(src, LangSpec::Bash, "imports"), "source ./lib.sh\n. ./more.sh");
    }

    #[test]
    fn shebangs_name_extensionless_scripts() {
        let dir = tempfile::tempdir().unwrap();
        for (name, head, lang) in [
            ("install", "#!/usr/bin/env bash\n", LangSpec::Bash),
            ("run", "#!/bin/sh\n", LangSpec::Bash),
            ("tool", "#!/usr/bin/env python3\n", LangSpec::Python),
            ("task", "#!/usr/bin/env ruby\n", LangSpec::Ruby),
        ] {
            let p = dir.path().join(name);
            std::fs::write(&p, head).unwrap();
            assert_eq!(detect_language(&p), Some(lang), "{name}");
        }
        std::fs::write(dir.path().join("notes"), "plain text\n").unwrap();
        assert_eq!(detect_language(&dir.path().join("notes")), None);
    }

    #[test]
    fn languages_detect_by_extension_and_name() {
        for (path, lang) in [("a.c", LangSpec::C), ("a.h", LangSpec::Cpp), ("a.hpp", LangSpec::Cpp), ("A.java", LangSpec::Java), ("a.rb", LangSpec::Ruby), ("Rakefile", LangSpec::Ruby), ("a.zig", LangSpec::Zig)] {
            assert_eq!(detect_language(Path::new(path)), Some(lang), "{path}");
        }
    }

    #[test]
    fn validate_edited_allows_preexisting_errors() {
        let original = "fn alpha() -> u32 { 1 }\nfn beta( { ;; }\n";
        let updated = "fn alpha() -> u32 { 99 }\nfn beta( { ;; }\n";
        assert!(validate_edited(original, updated, LangSpec::Rust, &[(0, 23, 24)]).is_ok());
    }

    #[test]
    fn validate_edited_rejects_introduced_errors() {
        let original = "fn alpha() -> u32 { 1 }\n";
        let updated = "fn alpha( { ;; }\n";
        assert!(validate_edited(original, updated, LangSpec::Rust, &[(0, 23, 16)]).is_err());
    }

    #[test]
    fn validate_edited_checks_inserted_text() {
        let original = "fn alpha() {}\n";
        let updated = "fn alpha() {}\n\nfn broken( {\n";
        let err = validate_edited(original, updated, LangSpec::Rust, &[(13, 13, 14)]).unwrap_err();
        assert!(err.contains("line 3"), "{err}");
    }

    #[test]
    fn validate_edited_checks_past_the_old_end() {
        let original = "fn a() {}\n";
        let updated = "fn a() {}\nfn b() {}\nfn d() { let x = ; }\n";
        assert!(validate_edited(original, updated, LangSpec::Rust, &[(0, 10, updated.len())]).is_err());
    }
}
