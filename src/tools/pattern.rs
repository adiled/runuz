use std::collections::HashMap;

use regex::Regex;
use tree_sitter::{Node, Tree};

use crate::ast::{self, LangSpec};
use crate::layout::indent_at;
use crate::tools::edit::Change;

const ONE: &str = "__RZ1_";
const MANY: &str = "__RZ3_";

pub(crate) struct Pattern {
    source: String,
    tree: Tree,
    span: (usize, usize),
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hit {
    pub start: usize,
    pub end: usize,
    pub binds: Vec<(String, String)>,
}

pub(crate) struct Where {
    name: String,
    re: Regex,
    negate: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Meta<'p> {
    One(&'p str),
    Many(&'p str),
}

type Binds = HashMap<String, (usize, usize)>;

fn placeholders(raw: &str) -> (String, Vec<String>) {
    let many = Regex::new(r"\$\$\$([A-Z_][A-Z0-9_]*)?").unwrap();
    let one = Regex::new(r"\$([A-Z_][A-Z0-9_]*)").unwrap();
    let mut names = Vec::new();
    let pass = many.replace_all(raw, |c: &regex::Captures| {
        let name = c.get(1).map_or("_", |m| m.as_str()).to_string();
        names.push(name.clone());
        format!("{MANY}{name}")
    }).into_owned();
    let pass = one.replace_all(&pass, |c: &regex::Captures| {
        let name = c[1].to_string();
        names.push(name.clone());
        format!("{ONE}{name}")
    }).into_owned();
    names.retain(|n| n != "_");
    names.dedup();
    (pass, names)
}

fn wrappers(lang: LangSpec) -> &'static [(&'static str, &'static str)] {
    match lang {
        LangSpec::Rust => &[("", ""), ("fn __rz() {\n", ";\n}"), ("fn __rz() {\n", "\n}"), ("impl __Rz {\n", "\n}")],
        LangSpec::Go => &[("package __rz\n", ""), ("package __rz\nfunc __rz() {\n", "\n}")],
        LangSpec::Java => &[("", ""), ("class __Rz {\nvoid __rz() {\n", ";\n}\n}"), ("class __Rz {\n", "\n}")],
        LangSpec::C | LangSpec::Cpp => &[("", ""), ("void __rz() {\n", ";\n}"), ("void __rz() {\n", "\n}")],
        LangSpec::Zig => &[("", ""), ("fn __rz() void {\n", ";\n}"), ("fn __rz() void {\n", "\n}"), ("const __rz = ", ";")],
        LangSpec::Ruby => &[("", ""), ("def __rz\n", "\nend")],
        LangSpec::Python => &[("", ""), ("def __rz():\n", "")],
        _ => &[("", ""), ("(", ")"), ("class __Rz {\n", "\n}")],
    }
}

fn error_count(tree: &Tree) -> usize {
    let mut count = 0;
    let mut cursor = tree.walk();
    loop {
        let n = cursor.node();
        if n.is_error() || n.is_missing() {
            count += 1;
        }
        if n.has_error() && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return count;
            }
        }
    }
}

pub(crate) fn compile(raw: &str, lang: LangSpec) -> Result<Pattern, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--match needs a pattern".into());
    }
    let (body, names) = placeholders(trimmed);
    let lone = Regex::new(r"(__RZ[13]_[A-Z0-9_]*)(\s*)\}").unwrap();
    let statementized = lone.replace_all(&body, "$1;$2}").into_owned();
    let mut bodies = vec![body.clone()];
    if statementized != body {
        bodies.push(statementized);
    }
    let mut best: Option<(usize, Pattern)> = None;
    'search: for text in &bodies {
        for (prefix, suffix) in wrappers(lang) {
            let indented = lang == LangSpec::Python && !prefix.is_empty();
            let inner = if indented {
                text.lines().map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n")
            } else {
                text.clone()
            };
            let lead = if indented { 4 } else { 0 };
            let source = format!("{prefix}{inner}{suffix}");
            let Some(tree) = ast::parse(&source, lang) else { continue };
            let errors = error_count(&tree);
            let span = (prefix.len() + lead, prefix.len() + inner.len());
            if best.as_ref().is_none_or(|(e, _)| errors < *e) {
                best = Some((errors, Pattern { source, tree, span, names: names.clone() }));
            }
            if errors == 0 {
                break 'search;
            }
        }
    }
    let (errors, pattern) = best.ok_or_else(|| format!("{} parser unavailable", lang.name()))?;
    if errors > 0 {
        return Err(format!("the pattern does not parse as {}: {trimmed}", lang.name()));
    }
    pattern.root().ok_or_else(|| "the pattern has no node of its own".to_string())?;
    Ok(pattern)
}

impl Pattern {
    fn root(&self) -> Option<Node<'_>> {
        self.tree.root_node().descendant_for_byte_range(self.span.0, self.span.1)
    }

    fn text<'p>(&'p self, n: Node) -> &'p str {
        &self.source[n.byte_range()]
    }

    fn meta(&self, n: Node) -> Option<Meta<'_>> {
        let text = self.text(n).trim().trim_end_matches(';').trim();
        if let Some(name) = text.strip_prefix(MANY) {
            return is_name(name).then_some(Meta::Many(name_of(&self.source, n, MANY)?));
        }
        if let Some(name) = text.strip_prefix(ONE) {
            return is_name(name).then_some(Meta::One(name_of(&self.source, n, ONE)?));
        }
        None
    }
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn name_of<'p>(source: &'p str, n: Node, prefix: &str) -> Option<&'p str> {
    let text = source[n.byte_range()].trim().trim_end_matches(';').trim();
    text.strip_prefix(prefix)
}

fn kids(n: Node) -> Vec<Node> {
    let mut cur = n.walk();
    n.children(&mut cur).filter(|c| !c.is_extra()).collect()
}

struct Matcher<'a> {
    pat: &'a Pattern,
    src: &'a str,
}

impl<'a> Matcher<'a> {
    fn bind(&self, name: &str, span: (usize, usize), binds: &mut Binds) -> bool {
        if name == "_" {
            return true;
        }
        match binds.get(name) {
            Some(&(s, e)) => self.src[s..e] == self.src[span.0..span.1],
            None => {
                binds.insert(name.to_string(), span);
                true
            }
        }
    }

    fn node(&self, p: Node, t: Node, binds: &mut Binds) -> bool {
        match self.pat.meta(p) {
            Some(Meta::One(name)) => return t.is_named() && self.bind(name, (t.start_byte(), t.end_byte()), binds),
            Some(Meta::Many(name)) => return self.bind(name, (t.start_byte(), t.end_byte()), binds),
            None => {}
        }
        if p.kind_id() != t.kind_id() {
            return false;
        }
        let pk = kids(p);
        let tk = kids(t);
        if pk.is_empty() {
            return tk.is_empty() && self.pat.text(p) == &self.src[t.byte_range()];
        }
        self.seq(&pk, &tk, binds)
    }

    fn seq(&self, ps: &[Node], ts: &[Node], binds: &mut Binds) -> bool {
        let Some((&p, rest)) = ps.split_first() else { return ts.is_empty() };
        if let Some(Meta::Many(name)) = self.pat.meta(p) {
            for k in 0..=ts.len() {
                let saved = binds.clone();
                let span = match (ts.first(), ts.get(k.wrapping_sub(1))) {
                    (Some(first), Some(last)) if k > 0 => (first.start_byte(), last.end_byte()),
                    (Some(first), _) => (first.start_byte(), first.start_byte()),
                    _ => (0, 0),
                };
                if self.bind(name, span, binds) && self.seq(rest, &ts[k..], binds) {
                    return true;
                }
                *binds = saved;
            }
            return false;
        }
        if let Some((&t, trest)) = ts.split_first() {
            let saved = binds.clone();
            if self.node(p, t, binds) && self.seq(rest, trest, binds) {
                return true;
            }
            *binds = saved;
        }
        let skippable = !p.is_named()
            && matches!(self.pat.text(p), "," | ";")
            && rest.first().is_some_and(|&next| matches!(self.pat.meta(next), Some(Meta::Many(_))));
        if skippable {
            let saved = binds.clone();
            if self.seq(rest, ts, binds) {
                return true;
            }
            *binds = saved;
        }
        false
    }
}

pub(crate) fn parse_wheres(raw: &[String]) -> Result<Vec<Where>, String> {
    let mut out = Vec::new();
    for line in raw.iter().flat_map(|r| r.lines()).map(str::trim).filter(|l| !l.is_empty()) {
        let (name, negate, re) = if let Some((n, r)) = line.split_once("!~") {
            (n, true, r)
        } else if let Some((n, r)) = line.split_once('~') {
            (n, false, r)
        } else {
            return Err(format!("--where '{line}' needs NAME~regex or NAME!~regex"));
        };
        let name = name.trim().trim_start_matches('$').to_string();
        let re = Regex::new(re.trim()).map_err(|e| format!("--where '{line}': {e}"))?;
        out.push(Where { name, re, negate });
    }
    Ok(out)
}

pub(crate) fn find(pat: &Pattern, src: &str, tree: &Tree, scope: Option<(usize, usize)>, wheres: &[Where]) -> Vec<Hit> {
    let Some(root) = pat.root() else { return vec![] };
    let root_meta = pat.meta(root).is_some();
    let matcher = Matcher { pat, src };
    let mut hits = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let n = cursor.node();
        let in_scope = scope.is_none_or(|(s, e)| n.start_byte() >= s && n.end_byte() <= e);
        let overlaps = scope.is_none_or(|(s, e)| n.start_byte() < e && n.end_byte() > s);
        let mut matched = false;
        if in_scope && !n.is_extra() && (root_meta || n.kind_id() == root.kind_id()) && n.parent().is_some() {
            let mut binds = Binds::new();
            if matcher.node(root, n, &mut binds) {
                let ok = wheres.iter().all(|w| {
                    let text = binds.get(&w.name).map_or("", |&(s, e)| &src[s..e]);
                    w.re.is_match(text) != w.negate
                });
                if ok {
                    let mut named: Vec<(String, String)> = binds.into_iter()
                        .map(|(k, (s, e))| (k, src[s..e].to_string()))
                        .collect();
                    named.sort();
                    hits.push(Hit { start: n.start_byte(), end: n.end_byte(), binds: named });
                    matched = true;
                }
            }
        }
        if !matched && overlaps && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return hits;
            }
        }
    }
}

pub(crate) fn check_template(template: &str, pat: &Pattern) -> Result<(), String> {
    let (_, used) = placeholders(template);
    let missing: Vec<&String> = used.iter().filter(|u| !pat.names.contains(u)).collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the template uses {} which the pattern does not bind",
            missing.iter().map(|m| format!("${m}")).collect::<Vec<_>>().join(", ")
        ))
    }
}

pub(crate) fn render(template: &str, hit: &Hit, src: &str) -> String {
    let indent = indent_at(src, hit.start).to_string();
    let lines: Vec<String> = template.trim_end_matches('\n').split('\n').enumerate()
        .map(|(i, l)| if i == 0 || l.trim().is_empty() { l.to_string() } else { format!("{indent}{l}") })
        .collect();
    let mut out = lines.join("\n");
    let mut binds = hit.binds.clone();
    binds.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
    for (name, text) in &binds {
        out = out.replace(&format!("$$${name}"), text);
    }
    for (name, text) in &binds {
        let re = Regex::new(&format!(r"\${}\b", regex::escape(name))).unwrap();
        out = re.replace_all(&out, regex::NoExpand(text)).into_owned();
    }
    out
}

pub(crate) fn changes(template: &str, hits: &[Hit], src: &str) -> Vec<Change> {
    hits.iter().map(|h| Change::new(h.start, h.end, render(template, h, src))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::edit::apply;

    fn hits(lang: LangSpec, pattern: &str, src: &str) -> Vec<(String, Vec<(String, String)>)> {
        let pat = compile(pattern, lang).unwrap();
        let tree = ast::parse(src, lang).unwrap();
        find(&pat, src, &tree, None, &[]).into_iter().map(|h| (src[h.start..h.end].to_string(), h.binds)).collect()
    }

    fn rewrite(lang: LangSpec, pattern: &str, template: &str, src: &str) -> String {
        let pat = compile(pattern, lang).unwrap();
        check_template(template, &pat).unwrap();
        let tree = ast::parse(src, lang).unwrap();
        let found = find(&pat, src, &tree, None, &[]);
        let mut cs = changes(template, &found, src);
        apply(src, &mut cs).unwrap().0
    }

    fn b(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn single_metavariables_bind_nodes() {
        let src = "console.log(msg);\nconsole.log(a + b);\nconsole.warn(x);\n";
        assert_eq!(hits(LangSpec::JavaScript, "console.log($A)", src), vec![
            ("console.log(msg)".into(), b(&[("A", "msg")])),
            ("console.log(a + b)".into(), b(&[("A", "a + b")])),
        ]);
    }

    #[test]
    fn many_metavariables_span_siblings_and_separators() {
        let src = "fn main() { f(); f(1); f(1, 2, 3); }\n";
        let got = hits(LangSpec::Rust, "f($$$ARGS)", src);
        assert_eq!(got.iter().map(|(_, b)| b[0].1.clone()).collect::<Vec<_>>(), vec!["", "1", "1, 2, 3"]);
        let got = hits(LangSpec::Rust, "f($A, $$$REST)", src);
        assert_eq!(got, vec![
            ("f(1)".into(), b(&[("A", "1"), ("REST", "")])),
            ("f(1, 2, 3)".into(), b(&[("A", "1"), ("REST", "2, 3")])),
        ]);
    }

    #[test]
    fn repeated_names_must_agree() {
        let src = "x = a == a\ny = a == b\n";
        assert_eq!(hits(LangSpec::Python, "$X == $X", src).len(), 1);
    }

    #[test]
    fn statement_patterns_parse_inside_wrappers() {
        let src = "fn main() {\n    let x = compute(1);\n    let y = 2;\n}\n";
        assert_eq!(hits(LangSpec::Rust, "let $N = compute($$$A);", src), vec![
            ("let x = compute(1);".into(), b(&[("A", "1"), ("N", "x")])),
        ]);
        let src = "class A { void r() { if (x) { y(); } } }\n";
        assert_eq!(hits(LangSpec::Java, "if ($C) { $$$B }", src).len(), 1);
    }

    #[test]
    fn rewrites_with_templates() {
        assert_eq!(
            rewrite(LangSpec::TypeScript, "console.log($$$A)", "logger.debug($$$A)", "console.log(a, b);\nfoo();\n"),
            "logger.debug(a, b);\nfoo();\n"
        );
        assert_eq!(
            rewrite(LangSpec::Go, "if $E != nil { return $E }", "if $E != nil {\n\treturn fmt.Errorf(\"wrap: %w\", $E)\n}",
                "package m\n\nfunc f() error {\n\tif err != nil { return err }\n\treturn nil\n}\n"),
            "package m\n\nfunc f() error {\n\tif err != nil {\n\t\treturn fmt.Errorf(\"wrap: %w\", err)\n\t}\n\treturn nil\n}\n"
        );
    }

    #[test]
    fn zig_try_patterns() {
        let src = "fn f() !void {\n    try w.write(a);\n    try w.objectField(\"x\");\n}\n";
        assert_eq!(hits(LangSpec::Zig, "try w.write($V)", src), vec![("try w.write(a)".into(), b(&[("V", "a")]))]);
    }

    #[test]
    fn where_filters_matches() {
        let pat = compile("$F($$$A)", LangSpec::Python).unwrap();
        let src = "print(1)\nlog(2)\nprint_all(3)\n";
        let tree = ast::parse(src, LangSpec::Python).unwrap();
        let w = parse_wheres(&["F~^print$".to_string()]).unwrap();
        let found = find(&pat, src, &tree, None, &w);
        assert_eq!(found.len(), 1);
        assert_eq!(&src[found[0].start..found[0].end], "print(1)");
    }

    #[test]
    fn templates_must_use_bound_names() {
        let pat = compile("f($A)", LangSpec::Rust).unwrap();
        assert!(check_template("g($B)", &pat).unwrap_err().contains("$B"));
    }

    #[test]
    fn unparseable_patterns_are_refused() {
        assert!(compile("fn ( {", LangSpec::Rust).is_err());
    }
}
