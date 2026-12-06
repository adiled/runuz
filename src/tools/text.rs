use std::path::Path;

use regex::Regex;

use crate::ast::split_pin;
use crate::prose;
use crate::layout::{alone_before, indent_at, line_end, line_is_blank, line_start, next_line, prev_line_is_blank, shape, shape_inline, LineIndex};
use crate::tools::edit::{Change, Op};
use crate::tools::slots::{self, Entry, Format, Style};

const PATHS_SHOWN: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TextScope {
    Token,
    Slot,
    Statement,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Address<'a> {
    Name(&'a str),
    Shape(TextScope, &'a str),
}

pub(crate) fn classify(symbol: &str) -> Address<'_> {
    match TextScope::parse(symbol) {
        Some((scope, text)) => Address::Shape(scope, text),
        None => Address::Name(symbol),
    }
}

impl TextScope {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            TextScope::Token => "token",
            TextScope::Slot => "slot",
            TextScope::Statement => "statement",
            TextScope::Block => "block",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<(TextScope, &str)> {
        let (rung, rest) = s.split_once(' ')?;
        let scope = match rung {
            "token" => TextScope::Token,
            "slot" => TextScope::Slot,
            "statement" => TextScope::Statement,
            "block" => TextScope::Block,
            _ => return None,
        };
        Some((scope, rest))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Unit {
    Inline(usize, usize),
    Lines(usize, usize),
    Block(usize, usize),
    Entry(Format, Entry),
    Item { span: (usize, usize), marker: String },
    Sentence { span: (usize, usize), block: (usize, usize), text_start: usize },
}

impl Unit {
    pub(crate) fn span(&self) -> (usize, usize) {
        match self {
            Unit::Inline(s, e) | Unit::Lines(s, e) | Unit::Block(s, e) => (*s, *e),
            Unit::Entry(_, e) => e.value,
            Unit::Item { span, .. } | Unit::Sentence { span, .. } => *span,
        }
    }

    fn anchor(&self) -> usize {
        match self {
            Unit::Inline(s, _) | Unit::Lines(s, _) | Unit::Block(s, _) => *s,
            Unit::Entry(_, e) => e.entry.0,
            Unit::Item { span, .. } | Unit::Sentence { span, .. } => span.0,
        }
    }
}

impl From<prose::Found> for Unit {
    fn from(f: prose::Found) -> Self {
        match f {
            prose::Found::Lines(s, e) => Unit::Block(s, e),
            prose::Found::Item { span, marker } => Unit::Item { span, marker },
            prose::Found::Sentence { span, block, text_start } => Unit::Sentence { span, block, text_start },
        }
    }
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn token_regex(token: &str) -> Option<Regex> {
    let lead = if token.starts_with(word) { r"\b" } else { "" };
    let tail = if token.ends_with(word) { r"\b" } else { "" };
    Regex::new(&format!("{lead}{}{tail}", regex::escape(token))).ok()
}

pub(crate) fn token_spans(source: &str, token: &str) -> Vec<(usize, usize)> {
    if token.is_empty() {
        return vec![];
    }
    token_regex(token)
        .map(|re| re.find_iter(source).map(|m| (m.start(), m.end())).collect())
        .unwrap_or_default()
}

fn token_units(source: &str, token: &str) -> Vec<Unit> {
    token_spans(source, token).into_iter().map(|(s, e)| Unit::Inline(s, e)).collect()
}

fn substring_units(source: &str, text: &str) -> Vec<Unit> {
    if text.is_empty() {
        return vec![];
    }
    source.match_indices(text).map(|(i, _)| Unit::Inline(i, i + text.len())).collect()
}

fn statement_units(source: &str, text: &str) -> Vec<Unit> {
    let mut out: Vec<Unit> = Vec::new();
    if text.is_empty() {
        return out;
    }
    for (i, _) in source.match_indices(text) {
        let unit = Unit::Lines(line_start(source, i), next_line(source, i + text.len().saturating_sub(1)));
        if !out.contains(&unit) {
            out.push(unit);
        }
    }
    out
}

fn block_units(source: &str, text: &str) -> Vec<Unit> {
    let mut out: Vec<Unit> = Vec::new();
    if text.is_empty() {
        return out;
    }
    for (i, _) in source.match_indices(text) {
        let mut start = line_start(source, i);
        while start > 0 && !prev_line_is_blank(source, start) {
            start = line_start(source, start - 1);
        }
        let mut end = next_line(source, i + text.len().saturating_sub(1));
        while end < source.len() && !line_is_blank(source, end) {
            end = next_line(source, end);
        }
        let unit = Unit::Lines(start, end);
        if !out.contains(&unit) {
            out.push(unit);
        }
    }
    out
}

fn slot_units(source: &str, path: &Path, text: &str) -> Result<Vec<Unit>, String> {
    let Some(format) = slots::format_of(path) else {
        return Ok(substring_units(source, text));
    };
    let entries = match slots::entries(source, format) {
        Ok(e) => e,
        Err(_) => return Ok(substring_units(source, text)),
    };
    let found: Vec<Unit> = slots::find(&entries, text, format)
        .into_iter()
        .map(|e| Unit::Entry(format, e.clone()))
        .collect();
    if found.is_empty() && !text.contains('#') {
        let mut paths: Vec<&str> = Vec::new();
        for e in &entries {
            let p = if format == Format::Markdown { e.label.as_str() } else { e.path.as_str() };
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
        let more = paths.len().saturating_sub(PATHS_SHOWN);
        let mut list = paths.into_iter().take(PATHS_SHOWN).collect::<Vec<_>>().join(", ");
        if more > 0 {
            list.push_str(&format!(", … {more} more"));
        }
        return Err(format!(
            "slot '{text}' not found in {}. Addressable paths: {}",
            path.display(),
            if list.is_empty() { "(none)".into() } else { list }
        ));
    }
    Ok(found)
}

fn units(source: &str, path: &Path, scope: TextScope, text: &str) -> Result<Vec<Unit>, String> {
    Ok(match scope {
        TextScope::Token => token_units(source, text),
        TextScope::Statement => statement_units(source, text),
        TextScope::Block => block_units(source, text),
        TextScope::Slot => return slot_units(source, path, text),
    })
}

fn pick(source: &str, found: Vec<Unit>, pin: Option<usize>, scope: TextScope, text: &str, path: &Path) -> Result<Unit, String> {
    let lines = LineIndex::new(source);
    let listing = |found: &[Unit]| -> String {
        found.iter().enumerate().map(|(i, u)| {
            let at = u.anchor();
            match u {
                Unit::Entry(_, e) => format!("#{} L{} {}", i + 1, lines.row(at), e.label),
                Unit::Inline(..) | Unit::Sentence { .. } => format!("#{} L{}:{}", i + 1, lines.row(at), lines.col(at)),
                Unit::Lines(..) | Unit::Block(..) | Unit::Item { .. } => format!("#{} L{}", i + 1, lines.row(at)),
            }
        }).collect::<Vec<_>>().join(", ")
    };
    let addr = format!("{} '{text}'", scope.tag());
    match (found.len(), pin) {
        (0, _) => Err(format!("{addr} not found in {}. Read the file first to see its content.", path.display())),
        (n, Some(k)) if k > n => Err(format!("{addr} #{k} is out of range; {n} match(es): {}", listing(&found))),
        (_, Some(k)) => Ok(found.into_iter().nth(k - 1).unwrap()),
        (1, None) => Ok(found.into_iter().next().unwrap()),
        (n, None) => Err(format!(
            "{addr} matches {n} places: {}. Pin one with '{} {text}#N'",
            listing(&found), scope.tag()
        )),
    }
}

pub(crate) fn resolve(source: &str, path: &Path, scope: TextScope, text: &str) -> Result<Unit, String> {
    let literal = units(source, path, scope, text);
    let (base, pin) = split_pin(text);
    match (literal, pin) {
        (Ok(found), _) if !found.is_empty() => pick(source, found, None, scope, text, path),
        (_, Some(n)) => {
            let found = units(source, path, scope, base)?;
            pick(source, found, Some(n), scope, base, path)
        }
        (Ok(found), None) => pick(source, found, None, scope, text, path),
        (Err(e), None) => Err(e),
    }
}

pub(crate) fn resolve_name(source: &str, path: &Path, name: &str) -> Result<Unit, String> {
    if let Some(markdown) = prose::is_prose(path)
        && let Some(found) = prose::resolve(source, markdown, name)? {
            return Ok(found.into());
        }
    resolve(source, path, TextScope::Token, name)
}

pub(crate) fn plan(source: &str, op: Op, unit: &Unit, new: Option<&str>, significant: bool) -> Result<Vec<Change>, String> {
    let need = |what: &str| new.ok_or_else(|| format!("{what} needs --new-source"));
    match unit {
        Unit::Inline(s, e) => Ok(vec![match op {
            Op::Replace => Change::new(*s, *e, need("replace")?),
            Op::Delete => Change::cut((*s, *e)),
            Op::InsertBefore => Change::new(*s, *s, need("insert_before")?),
            Op::InsertAfter => Change::new(*e, *e, need("insert_after")?),
            Op::Rename => return Err("rename takes a name, not a shape rung".into()),
        }]),
        Unit::Lines(s, e) => lines_plan(source, op, (*s, *e), new, significant, false),
        Unit::Block(s, e) => lines_plan(source, op, (*s, *e), new, significant, true),
        Unit::Entry(format, entry) => entry_plan(source, op, *format, entry, new, significant),
        Unit::Item { span, marker } => item_plan(source, op, *span, marker, new),
        Unit::Sentence { span, block, text_start } => sentence_plan(source, op, *span, *block, *text_start, new),
    }
}

fn sentence_plan(
    source: &str, op: Op, (s, e): (usize, usize), block: (usize, usize), text_start: usize, new: Option<&str>,
) -> Result<Vec<Change>, String> {
    let text = |what: &str| -> Result<String, String> {
        Ok(new.ok_or_else(|| format!("{what} needs --new-source"))?.trim().to_string())
    };
    match op {
        Op::Replace if new.is_some_and(|n| !n.trim().is_empty()) => Ok(vec![Change::new(s, e, text("replace")?)]),
        Op::Replace | Op::Delete => {
            let content_end = source[..block.1].trim_end().len().max(e);
            let rest = &source[e..content_end];
            if !rest.trim().is_empty() {
                let gap = rest.len() - rest.trim_start().len();
                return Ok(vec![Change::cut((s, e + gap))]);
            }
            let before = &source[text_start.min(s)..s];
            if before.trim().is_empty() {
                return lines_plan(source, Op::Delete, block, None, false, false);
            }
            let gap = before.len() - before.trim_end().len();
            Ok(vec![Change::cut((s - gap, e))])
        }
        Op::InsertBefore => Ok(vec![Change::new(s, s, format!("{} ", text("insert_before")?))]),
        Op::InsertAfter => Ok(vec![Change::new(e, e, format!(" {}", text("insert_after")?))]),
        Op::Rename => Err("rename takes a word, not a sentence".into()),
    }
}

fn next_marker(marker: &str) -> String {
    let lead = &marker[..marker.len() - marker.trim_start().len()];
    let body = marker.trim();
    let tail = &marker[lead.len() + body.len()..];
    match body.trim_end_matches(['.', ')']).parse::<u64>() {
        Ok(n) => format!("{lead}{}{}{tail}", n + 1, &body[body.len() - 1..]),
        Err(_) => marker.to_string(),
    }
}

fn as_item(text: &str, marker: &str) -> String {
    let body = shape(text, "", false);
    let pad = " ".repeat(marker.len());
    let has_marker = body.trim_start().starts_with(['-', '*', '+'])
        || body.trim_start().split_once(['.', ')']).is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if has_marker {
        return body;
    }
    body.lines().enumerate()
        .map(|(i, l)| if i == 0 { format!("{marker}{l}") } else if l.is_empty() { String::new() } else { format!("{pad}{l}") })
        .collect::<Vec<_>>()
        .join("\n")
}

fn item_plan(source: &str, op: Op, (s, e): (usize, usize), marker: &str, new: Option<&str>) -> Result<Vec<Change>, String> {
    let need = |what: &str| new.ok_or_else(|| format!("{what} needs --new-source"));
    let ends_nl = e > s && source.as_bytes()[e - 1] == b'\n';
    match op {
        Op::Replace if new.is_some_and(|n| !n.trim().is_empty()) => {
            Ok(vec![Change::new(s, e, with_newline(as_item(need("replace")?, marker), ends_nl))])
        }
        Op::Replace | Op::Delete => lines_plan(source, Op::Delete, (s, e), None, false, false),
        Op::InsertBefore => Ok(vec![Change::new(s, s, format!("{}\n", as_item(need("insert_before")?, marker)))]),
        Op::InsertAfter => {
            let lead = if ends_nl || e < source.len() { "" } else { "\n" };
            Ok(vec![Change::new(e, e, format!("{lead}{}\n", as_item(need("insert_after")?, &next_marker(marker))))])
        }
        Op::Rename => Err("rename takes a word, not a list item".into()),
    }
}

fn with_newline(text: String, wanted: bool) -> String {
    if wanted && !text.is_empty() { format!("{text}\n") } else { text }
}

fn lines_plan(
    source: &str, op: Op, (s, e): (usize, usize), new: Option<&str>, significant: bool, section: bool,
) -> Result<Vec<Change>, String> {
    let indent = indent_at(source, s).to_string();
    let ends_nl = e > s && source.as_bytes()[e - 1] == b'\n';
    let gap = if section { "\n" } else { "" };
    match op {
        Op::Replace => {
            let text = new.ok_or("replace needs --new-source")?;
            if text.trim().is_empty() {
                return lines_plan(source, Op::Delete, (s, e), None, significant, section);
            }
            Ok(vec![Change::new(s, e, with_newline(shape(text, &indent, significant), ends_nl || e < source.len()))])
        }
        Op::Delete => {
            let (mut start, mut end) = (s, e);
            if line_is_blank(source, end) && (start == 0 || prev_line_is_blank(source, start)) {
                end = next_line(source, end);
            }
            if end >= source.len() {
                while prev_line_is_blank(source, start) {
                    start = line_start(source, start - 1);
                }
            }
            Ok(vec![Change::cut((start, end))])
        }
        Op::InsertBefore => {
            let text = new.ok_or("insert_before needs --new-source")?;
            Ok(vec![Change::new(s, s, format!("{}\n{gap}", shape(text, &indent, significant)))])
        }
        Op::InsertAfter => {
            let text = new.ok_or("insert_after needs --new-source")?;
            let lead = if e == source.len() && !source.is_empty() && !source.ends_with('\n') { "\n" } else { "" };
            let body = shape(text, &indent, significant);
            Ok(vec![Change::new(e, e, if section { format!("{lead}{gap}{body}\n") } else { format!("{lead}{body}\n") })])
        }
        Op::Rename => Err("rename takes a name, not a shape rung".into()),
    }
}

fn entry_plan(
    source: &str, op: Op, format: Format, entry: &Entry, new: Option<&str>, significant: bool,
) -> Result<Vec<Change>, String> {
    let restated = op == Op::Replace && new.is_some_and(|n| !n.trim().is_empty() && entry.restates_key(format, n));
    let empty_replace = op == Op::Replace && new.is_some_and(|n| n.is_empty());
    let op = if empty_replace { Op::Delete } else { op };
    let yaml = format == Format::Yaml || significant;
    match (&entry.style, op) {
        (Style::Member { prev_comma, next_comma }, _) => member_plan(source, op, entry, *prev_comma, *next_comma, new, restated),
        (Style::Section, Op::Replace) if !restated => section_body(source, format, entry, new.unwrap_or_default()),
        (Style::Section, _) => lines_plan(source, op, entry.entry, new, yaml, true),
        (_, Op::Replace) if restated => lines_plan(source, op, entry.entry, new, yaml, false),
        (Style::Yaml { colon_end, block, child_indent }, Op::Replace) => {
            let text = new.unwrap_or_default();
            let multi = text.trim_end_matches('\n').contains('\n');
            let block_tail = block.map(|b| b.1);
            if !multi && block.is_none() && entry.value.0 != *colon_end {
                return Ok(vec![Change::new(entry.value.0, entry.value.1, text.trim())]);
            }
            let tail = block_tail.unwrap_or_else(|| line_end(source, *colon_end));
            let ends_nl = block_tail.is_some() && tail > 0 && source.as_bytes()[tail - 1] == b'\n';
            let body = if multi {
                format!("\n{}", shape(text, child_indent, true))
            } else {
                format!(" {}", text.trim())
            };
            Ok(vec![Change::new(*colon_end, tail, with_newline(body, ends_nl))])
        }
        (_, Op::Replace) => Ok(vec![Change::new(
            entry.value.0,
            entry.value.1,
            shape_inline(new.unwrap_or_default(), indent_at(source, entry.value.0), yaml),
        )]),
        (_, Op::Rename) => Err("rename takes a name, not a shape rung".into()),
        (_, op) => lines_plan(source, op, entry.entry, new, yaml, false),
    }
}

fn section_body(source: &str, format: Format, entry: &Entry, new: &str) -> Result<Vec<Change>, String> {
    let (v0, v1) = entry.value;
    let body = shape(new, "", false);
    if v0 < v1 {
        let ends_nl = source.as_bytes()[v1 - 1] == b'\n';
        return Ok(vec![Change::new(v0, v1, with_newline(body, ends_nl || v1 < source.len()))]);
    }
    let lead = if v0 == source.len() && !source.is_empty() && !source.ends_with('\n') { "\n" } else { "" };
    let more = v0 < source.len() && !line_is_blank(source, v0);
    let text = match format {
        Format::Markdown => format!("{lead}\n{body}\n{}", if more { "\n" } else { "" }),
        _ => format!("{lead}{body}\n{}", if more { "\n" } else { "" }),
    };
    Ok(vec![Change::new(v0, v0, text)])
}

fn member_plan(
    source: &str, op: Op, entry: &Entry, prev_comma: Option<usize>, next_comma: Option<usize>,
    new: Option<&str>, restated: bool,
) -> Result<Vec<Change>, String> {
    let (k0, v1) = entry.entry;
    let alone = alone_before(source, k0);
    let indent = indent_at(source, k0).to_string();
    let sep = if alone { format!("\n{indent}") } else { " ".to_string() };
    let payload = |what: &str| -> Result<String, String> {
        let text = new.ok_or_else(|| format!("{what} needs --new-source"))?;
        Ok(shape_inline(text, &indent, false))
    };
    match op {
        Op::Replace if restated => Ok(vec![Change::new(k0, v1, payload("replace")?)]),
        Op::Replace => Ok(vec![Change::new(entry.value.0, entry.value.1, shape_inline(new.unwrap_or_default(), &indent, false))]),
        Op::InsertAfter => Ok(vec![Change::new(v1, v1, format!(",{sep}{}", payload("insert_after")?))]),
        Op::InsertBefore => Ok(vec![Change::new(k0, k0, format!("{},{sep}", payload("insert_before")?))]),
        Op::Delete => {
            let b = source.as_bytes();
            if let Some(comma) = next_comma {
                let tail_blank = source[comma + 1..line_end(source, comma + 1)].trim().is_empty();
                if alone && tail_blank {
                    return Ok(vec![Change::cut((line_start(source, k0), next_line(source, comma + 1)))]);
                }
                let mut end = comma + 1;
                while end < b.len() && (b[end] == b' ' || b[end] == b'\t') {
                    end += 1;
                }
                return Ok(vec![Change::cut((k0, end))]);
            }
            if let Some(comma) = prev_comma {
                return Ok(vec![Change::cut((comma, v1))]);
            }
            if alone && source[v1..line_end(source, v1)].trim().is_empty() {
                return Ok(vec![Change::cut((line_start(source, k0), next_line(source, v1)))]);
            }
            Ok(vec![Change::cut((k0, v1))])
        }
        Op::Rename => Err("rename takes a name, not a shape rung".into()),
    }
}

pub(crate) fn validate_structure(path: &Path, before: Option<&str>, after: &str) -> Result<(), String> {
    let Some(format) = slots::format_of(path) else { return Ok(()) };
    if after.trim().is_empty() {
        return Ok(());
    }
    if let Some(b) = before
        && slots::validate(format, b).is_err() {
            return Ok(());
        }
    slots::validate(format, after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::edit::apply;
    use std::path::PathBuf;

    fn run(src: &str, ext: &str, op: Op, addr: &str, new: Option<&str>) -> Result<String, String> {
        let path = PathBuf::from(format!("/virtual/file.{ext}"));
        let unit = match classify(addr) {
            Address::Shape(scope, text) => resolve(src, &path, scope, text)?,
            Address::Name(name) => resolve_name(src, &path, name)?,
        };
        let mut changes = plan(src, op, &unit, new, ext == "yaml")?;
        let (out, _) = apply(src, &mut changes)?;
        validate_structure(&path, Some(src), &out)?;
        Ok(out)
    }

    #[test]
    fn token_is_word_bounded_and_ambiguity_is_loud() {
        let s = "import things\nport = 1\n";
        assert_eq!(run(s, "txt", Op::Replace, "port", Some("PORT")).unwrap(), "import things\nPORT = 1\n");
        let err = run("a x a\n", "txt", Op::Replace, "token a", Some("b")).unwrap_err();
        assert!(err.contains("matches 2 places") && err.contains("token a#N"), "{err}");
        assert_eq!(run("a x a\n", "txt", Op::Replace, "token a#2", Some("b")).unwrap(), "a x b\n");
    }

    #[test]
    fn literal_hash_text_wins_over_pins() {
        let s = "color: #333;\n";
        assert_eq!(run(s, "txt", Op::Replace, "statement color: #333", Some("color: red;")).unwrap(), "color: red;\n");
    }

    #[test]
    fn statement_replace_keeps_indentation() {
        let s = "a\n    b = 1\nc\n";
        assert_eq!(run(s, "txt", Op::Replace, "statement b = 1", Some("b = 2")).unwrap(), "a\n    b = 2\nc\n");
        assert_eq!(run(s, "txt", Op::InsertAfter, "statement b = 1", Some("x = 0")).unwrap(), "a\n    b = 1\n    x = 0\nc\n");
    }

    #[test]
    fn block_is_blank_line_paragraph() {
        let s = "first para\nmore\n\ntarget block\ncontent\n\nthird block\n";
        assert_eq!(run(s, "txt", Op::Delete, "block target block", None).unwrap(), "first para\nmore\n\nthird block\n");
    }

    #[test]
    fn env_slot_resolves_value() {
        let s = "DATABASE_URL=postgres://old/db\nAPI_KEY=secret\n";
        assert_eq!(run(s, "env", Op::Replace, "slot DATABASE_URL", Some("postgres://new/db")).unwrap(), "DATABASE_URL=postgres://new/db\nAPI_KEY=secret\n");
        assert_eq!(run(s, "env", Op::Delete, "slot DATABASE_URL", None).unwrap(), "API_KEY=secret\n");
    }

    #[test]
    fn markdown_slot_is_the_section() {
        let s = "# T\n\n## Setup\n\nrun make\n\n## Usage\n\nuse it\n";
        assert_eq!(run(s, "md", Op::Replace, "slot ## Setup", Some("cargo build")).unwrap(), "# T\n\n## Setup\n\ncargo build\n\n## Usage\n\nuse it\n");
        assert_eq!(run(s, "md", Op::Delete, "slot Setup", None).unwrap(), "# T\n\n## Usage\n\nuse it\n");
        assert_eq!(run(s, "md", Op::Replace, "statement ## Setup", Some("## Install")).unwrap(), "# T\n\n## Install\n\nrun make\n\n## Usage\n\nuse it\n");
    }

    #[test]
    fn json_slots_edit_values_and_whole_members() {
        let s = "{\n  \"kind\": \"port\",\n  \"port\": 3000,\n  \"name\": \"x\"\n}\n";
        assert_eq!(run(s, "json", Op::Replace, "slot port", Some("8080")).unwrap(), "{\n  \"kind\": \"port\",\n  \"port\": 8080,\n  \"name\": \"x\"\n}\n");
        assert_eq!(run(s, "json", Op::Delete, "slot port", None).unwrap(), "{\n  \"kind\": \"port\",\n  \"name\": \"x\"\n}\n");
        assert_eq!(run(s, "json", Op::Delete, "slot name", None).unwrap(), "{\n  \"kind\": \"port\",\n  \"port\": 3000\n}\n");
        assert_eq!(run(s, "json", Op::InsertAfter, "slot name", Some("\"v\": 2")).unwrap(), "{\n  \"kind\": \"port\",\n  \"port\": 3000,\n  \"name\": \"x\",\n  \"v\": 2\n}\n");
        assert_eq!(run(s, "json", Op::InsertBefore, "slot kind", Some("\"v\": 2")).unwrap(), "{\n  \"v\": 2,\n  \"kind\": \"port\",\n  \"port\": 3000,\n  \"name\": \"x\"\n}\n");
        assert_eq!(run(r#"{"a": 1, "b": 2}"#, "json", Op::Delete, "slot a", None).unwrap(), r#"{"b": 2}"#);
        assert_eq!(run(r#"{"a": 1, "b": 2}"#, "json", Op::Delete, "slot b", None).unwrap(), r#"{"a": 1}"#);
    }

    #[test]
    fn json_key_path_stays_inside_its_object() {
        let s = r#"{"auth": {"token": "t"}, "billing": {"api_url": "x"}}"#;
        let err = run(s, "json", Op::Replace, "slot auth.api_url", Some("\"y\"")).unwrap_err();
        assert!(err.contains("not found") && err.contains("billing.api_url"), "{err}");
    }

    #[test]
    fn json_rejects_corrupting_replacement() {
        assert!(run(r#"{"port": 3000}"#, "json", Op::Replace, "slot port", Some("not_a_value")).is_err());
    }

    #[test]
    fn toml_slots_follow_tables() {
        let s = "[package]\nname = \"x\"\nversion = \"0.3.0\"\n\n[dependencies]\nserde = { version = \"1\" }\n";
        assert_eq!(
            run(s, "toml", Op::Replace, "slot package.version", Some("\"0.4.0\"")).unwrap(),
            "[package]\nname = \"x\"\nversion = \"0.4.0\"\n\n[dependencies]\nserde = { version = \"1\" }\n"
        );
        assert_eq!(
            run(s, "toml", Op::Replace, "slot package.version", Some("version = \"0.4.0\"")).unwrap(),
            "[package]\nname = \"x\"\nversion = \"0.4.0\"\n\n[dependencies]\nserde = { version = \"1\" }\n"
        );
        assert!(run(s, "toml", Op::Replace, "slot version", Some("\"2\"")).unwrap_err().contains("matches 2 places"));
        assert_eq!(
            run(s, "toml", Op::Delete, "slot package.name", None).unwrap(),
            "[package]\nversion = \"0.3.0\"\n\n[dependencies]\nserde = { version = \"1\" }\n"
        );
        assert_eq!(
            run(s, "toml", Op::Delete, "slot [dependencies]", None).unwrap(),
            "[package]\nname = \"x\"\nversion = \"0.3.0\"\n"
        );
    }

    #[test]
    fn toml_corruption_is_rejected() {
        assert!(run("port = 1\n", "toml", Op::Replace, "slot port", Some("")).is_ok());
        assert!(run("port = 1\n", "toml", Op::Replace, "slot port", Some("= =")).is_err());
    }

    #[test]
    fn yaml_slots_by_path() {
        let s = "db:\n  port: 5432\nserver:\n  port: 80\n";
        assert_eq!(run(s, "yaml", Op::Replace, "slot server.port", Some("8080")).unwrap(), "db:\n  port: 5432\nserver:\n  port: 8080\n");
        assert!(run(s, "yaml", Op::Replace, "slot port", Some("1")).unwrap_err().contains("db.port"));
        assert_eq!(run(s, "yaml", Op::Delete, "slot db", None).unwrap(), "server:\n  port: 80\n");
        assert_eq!(run(s, "yaml", Op::InsertAfter, "slot server.port", Some("host: x")).unwrap(), "db:\n  port: 5432\nserver:\n  port: 80\n  host: x\n");
        assert_eq!(
            run(s, "yaml", Op::Replace, "slot server", Some("port: 1\nhost: y")).unwrap(),
            "db:\n  port: 5432\nserver:\n  port: 1\n  host: y\n"
        );
    }

    #[test]
    fn prose_sentences_edit_with_their_spacing() {
        let s = "# T\n\n## Setup\n\nRun make. Then test it. Ship.\n\n- one\n- two\n";
        assert_eq!(run(s, "md", Op::Replace, "Setup.sentence#2", Some("Then lint it.")).unwrap(), "# T\n\n## Setup\n\nRun make. Then lint it. Ship.\n\n- one\n- two\n");
        assert_eq!(run(s, "md", Op::Delete, "Setup.sentence#2", None).unwrap(), "# T\n\n## Setup\n\nRun make. Ship.\n\n- one\n- two\n");
        assert_eq!(run(s, "md", Op::Delete, "Setup.sentence#3", None).unwrap(), "# T\n\n## Setup\n\nRun make. Then test it.\n\n- one\n- two\n");
        assert_eq!(run(s, "md", Op::InsertAfter, "Setup.sentence", Some("It is fast.")).unwrap(), "# T\n\n## Setup\n\nRun make. It is fast. Then test it. Ship.\n\n- one\n- two\n");
        assert_eq!(run(s, "md", Op::Delete, "Setup.paragraph", None).unwrap(), "# T\n\n## Setup\n\n- one\n- two\n");
    }

    #[test]
    fn prose_items_and_headings() {
        let s = "## Steps\n\n1. Fetch.\n2. Build.\n";
        assert_eq!(run(s, "md", Op::InsertAfter, "Steps.item#1", Some("Verify.")).unwrap(), "## Steps\n\n1. Fetch.\n2. Verify.\n2. Build.\n");
        assert_eq!(run(s, "md", Op::Replace, "Steps.item#2", Some("Compile.")).unwrap(), "## Steps\n\n1. Fetch.\n2. Compile.\n");
        assert_eq!(run(s, "md", Op::Delete, "Steps.item#1", None).unwrap(), "## Steps\n\n2. Build.\n");
        assert_eq!(run(s, "md", Op::Replace, "Steps.heading", Some("## How")).unwrap(), "## How\n\n1. Fetch.\n2. Build.\n");
        assert_eq!(run("Plain text. More.\n\nNext para.\n", "txt", Op::InsertAfter, "paragraph#1", Some("Middle.")).unwrap(), "Plain text. More.\n\nMiddle.\n\nNext para.\n");
    }

    #[test]
    fn unknown_format_slot_is_substring() {
        assert_eq!(run("a-b c\n", "txt", Op::Replace, "slot a-b", Some("z")).unwrap(), "z c\n");
    }
}
