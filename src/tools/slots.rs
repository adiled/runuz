use std::path::Path;

use regex::Regex;
use toml_edit::{Document, Item, Table, Value};

use crate::layout::{alone_before, blank_after, indent_at, line_end, line_is_blank, line_start, next_line};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Json,
    Jsonc,
    Toml,
    Yaml,
    Env,
    Markdown,
}

impl Format {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::Jsonc => "jsonc",
            Format::Toml => "toml",
            Format::Yaml => "yaml",
            Format::Env => "env",
            Format::Markdown => "markdown",
        }
    }
}

pub(crate) fn format_of(path: &Path) -> Option<Format> {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let base = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    match ext.as_str() {
        "json" => Some(Format::Json),
        "jsonc" | "json5" => Some(Format::Jsonc),
        "toml" => Some(Format::Toml),
        "yaml" | "yml" => Some(Format::Yaml),
        "env" => Some(Format::Env),
        "md" | "markdown" => Some(Format::Markdown),
        _ if base.starts_with(".env") => Some(Format::Env),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Style {
    Line,
    Member { prev_comma: Option<usize>, next_comma: Option<usize> },
    Yaml { colon_end: usize, block: Option<(usize, usize)>, child_indent: String },
    Section,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub path: String,
    pub label: String,
    pub key: String,
    pub value: (usize, usize),
    pub entry: (usize, usize),
    pub style: Style,
}

impl Entry {
    pub(crate) fn restates_key(&self, format: Format, new: &str) -> bool {
        let t = new.trim_start();
        let key = regex::escape(&self.key);
        let pattern = match format {
            Format::Json | Format::Jsonc => format!(r#"^"{key}"\s*:"#),
            Format::Toml => format!(r#"^(?:{key}|"{key}"|'{key}')\s*="#),
            Format::Env => format!(r"^(?:export\s+)?{key}\s*="),
            Format::Yaml => format!(r#"^(?:-\s+)?(?:{key}|"{key}"|'{key}')\s*:(?:\s|$)"#),
            Format::Markdown => return t.starts_with('#') && t.trim_start_matches('#').trim_start().starts_with(&self.key),
        };
        Regex::new(&pattern).map(|re| re.is_match(t)).unwrap_or(false)
    }
}

pub(crate) fn entries(source: &str, format: Format) -> Result<Vec<Entry>, String> {
    match format {
        Format::Json => json_entries(source, false),
        Format::Jsonc => json_entries(source, true),
        Format::Toml => toml_entries(source),
        Format::Yaml => Ok(yaml_entries(source)),
        Format::Env => Ok(env_entries(source)),
        Format::Markdown => Ok(markdown_entries(source)),
    }
}

pub(crate) fn validate(format: Format, source: &str) -> Result<(), String> {
    match format {
        Format::Json => serde_json::from_str::<serde_json::Value>(source).map(|_| ()).map_err(|e| format!("invalid JSON: {e}")),
        Format::Jsonc => json_entries(source, true).map(|_| ()),
        Format::Toml => Document::parse(source).map(|_| ()).map_err(|e| format!("invalid TOML: {}", e.to_string().trim())),
        Format::Yaml => yaml_rust2::YamlLoader::load_from_str(source).map(|_| ()).map_err(|e| format!("invalid YAML: {e}")),
        Format::Env | Format::Markdown => Ok(()),
    }
}

pub(crate) fn find<'a>(entries: &'a [Entry], needle: &str, format: Format) -> Vec<&'a Entry> {
    let needle = needle.trim();
    if format == Format::Markdown {
        if needle.starts_with('#') {
            return entries.iter().filter(|e| e.label == needle).collect();
        }
        return entries.iter().filter(|e| e.path == needle).collect();
    }
    let needle = if format == Format::Toml {
        needle.trim_start_matches('[').trim_end_matches(']').trim()
    } else {
        needle
    };
    let exact: Vec<&Entry> = entries.iter().filter(|e| e.path == needle).collect();
    if !exact.is_empty() {
        return exact;
    }
    let suffix = format!(".{needle}");
    entries.iter().filter(|e| e.path.ends_with(&suffix)).collect()
}

struct JsonScan<'a> {
    b: &'a [u8],
    i: usize,
    lenient: bool,
    out: Vec<Entry>,
}

impl<'a> JsonScan<'a> {
    fn fail<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("invalid JSON at byte {}: {what}", self.i))
    }

    fn ws(&mut self) -> Result<(), String> {
        loop {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.lenient && self.b[self.i..].starts_with(b"//") {
                while self.i < self.b.len() && self.b[self.i] != b'\n' {
                    self.i += 1;
                }
            } else if self.lenient && self.b[self.i..].starts_with(b"/*") {
                match self.b[self.i + 2..].windows(2).position(|w| w == b"*/") {
                    Some(p) => self.i += p + 4,
                    None => return self.fail("unterminated comment"),
                }
            } else {
                return Ok(());
            }
        }
    }

    fn string(&mut self) -> Result<(usize, usize), String> {
        let start = self.i;
        self.i += 1;
        while self.i < self.b.len() {
            match self.b[self.i] {
                b'\\' => self.i += 2,
                b'"' => {
                    self.i += 1;
                    return Ok((start, self.i));
                }
                _ => self.i += 1,
            }
        }
        self.fail("unterminated string")
    }

    fn value(&mut self, path: &str) -> Result<(usize, usize), String> {
        self.ws()?;
        match self.b.get(self.i) {
            Some(b'{') => self.container(path, b'}'),
            Some(b'[') => self.container(path, b']'),
            Some(b'"') => self.string(),
            Some(_) => {
                let start = self.i;
                while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b'}' | b']' | b'/') && !self.b[self.i].is_ascii_whitespace() {
                    self.i += 1;
                }
                if self.i == start { self.fail("expected a value") } else { Ok((start, self.i)) }
            }
            None => self.fail("unexpected end"),
        }
    }

    fn container(&mut self, path: &str, close: u8) -> Result<(usize, usize), String> {
        let start = self.i;
        self.i += 1;
        let mut prev_comma: Option<usize> = None;
        let mut index = 0usize;
        loop {
            self.ws()?;
            if self.b.get(self.i) == Some(&close) {
                if prev_comma.is_some() && !self.lenient {
                    return self.fail("trailing comma");
                }
                self.i += 1;
                return Ok((start, self.i));
            }
            let item_start = self.i;
            let (key, child) = if close == b'}' {
                if self.b.get(self.i) != Some(&b'"') {
                    return self.fail("expected a key");
                }
                let (ks, ke) = self.string()?;
                let raw = std::str::from_utf8(&self.b[ks..ke]).unwrap_or("\"\"");
                let key: String = serde_json::from_str(raw).unwrap_or_else(|_| raw.trim_matches('"').to_string());
                self.ws()?;
                if self.b.get(self.i) != Some(&b':') {
                    return self.fail("expected ':'");
                }
                self.i += 1;
                let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                (key, child)
            } else {
                let key = index.to_string();
                let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                (key, child)
            };
            index += 1;
            let slot = self.out.len();
            let value = self.value(&child)?;
            self.ws()?;
            let next_comma = if self.b.get(self.i) == Some(&b',') {
                let at = self.i;
                self.i += 1;
                Some(at)
            } else if self.b.get(self.i) == Some(&close) {
                None
            } else {
                return self.fail("expected ',' or a closing bracket");
            };
            self.out.insert(slot, Entry {
                path: child.clone(),
                label: child,
                key,
                value,
                entry: (item_start, value.1),
                style: Style::Member { prev_comma, next_comma },
            });
            prev_comma = next_comma;
        }
    }
}

fn json_entries(source: &str, lenient: bool) -> Result<Vec<Entry>, String> {
    let mut scan = JsonScan { b: source.as_bytes(), i: 0, lenient, out: Vec::new() };
    scan.value("")?;
    scan.ws()?;
    if scan.i < scan.b.len() {
        return scan.fail("trailing content");
    }
    Ok(scan.out)
}

fn toml_entries(source: &str) -> Result<Vec<Entry>, String> {
    let doc = Document::parse(source).map_err(|e| format!("invalid TOML: {}", e.to_string().trim()))?;
    let mut headers: Vec<usize> = Vec::new();
    collect_headers(doc.as_table(), &mut headers);
    headers.sort_unstable();
    let mut out = Vec::new();
    toml_table(source, doc.as_table(), "", &headers, &mut out);
    out.sort_by_key(|e| e.entry.0);
    Ok(out)
}

fn collect_headers(t: &Table, out: &mut Vec<usize>) {
    for (_, item) in t.iter() {
        match item {
            Item::Table(sub) => {
                if !sub.is_dotted() && !sub.is_implicit()
                    && let Some(span) = sub.span() {
                        out.push(span.start);
                    }
                collect_headers(sub, out);
            }
            Item::ArrayOfTables(arr) => {
                for sub in arr.iter() {
                    if let Some(span) = sub.span() {
                        out.push(span.start);
                    }
                    collect_headers(sub, out);
                }
            }
            _ => {}
        }
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}

fn toml_section(source: &str, header: std::ops::Range<usize>, headers: &[usize]) -> ((usize, usize), (usize, usize)) {
    let body_start = next_line(source, header.end);
    let body_end = headers.iter().copied().find(|&h| h > header.start).map(|h| line_start(source, h)).unwrap_or(source.len());
    let body_end = body_end.max(body_start);
    let mut value_end = body_end;
    while value_end > body_start && blank_after(source, line_start(source, value_end - 1)) {
        value_end = line_start(source, value_end - 1);
    }
    ((body_start, value_end), (line_start(source, header.start), body_end))
}

fn toml_table(source: &str, t: &Table, path: &str, headers: &[usize], out: &mut Vec<Entry>) {
    for (key, item) in t.iter() {
        let child = join(path, key);
        let key_span = t.key(key).and_then(|k| k.span());
        match item {
            Item::Value(v) => {
                let (Some(ks), Some(vs)) = (key_span, v.span()) else { continue };
                let lead = &source[line_start(source, ks.start)..ks.start];
                let start = if lead.contains(['=', '{', ',', '[']) { ks.start } else { line_start(source, ks.start) };
                out.push(Entry {
                    path: child.clone(),
                    label: child.clone(),
                    key: key.to_string(),
                    value: (vs.start, vs.end),
                    entry: (start, next_line(source, vs.end)),
                    style: Style::Line,
                });
                if let Value::InlineTable(inline) = v {
                    toml_inline(source, inline, &child, out);
                }
            }
            Item::Table(sub) => {
                if !sub.is_dotted() && !sub.is_implicit()
                    && let Some(span) = sub.span() {
                        let (value, entry) = toml_section(source, span, headers);
                        out.push(Entry {
                            path: child.clone(),
                            label: format!("[{child}]"),
                            key: key.to_string(),
                            value,
                            entry,
                            style: Style::Section,
                        });
                    }
                toml_table(source, sub, &child, headers, out);
            }
            Item::ArrayOfTables(arr) => {
                for (i, sub) in arr.iter().enumerate() {
                    let indexed = format!("{child}.{i}");
                    if let Some(span) = sub.span() {
                        let (value, entry) = toml_section(source, span, headers);
                        out.push(Entry {
                            path: indexed.clone(),
                            label: format!("[[{child}]] #{}", i + 1),
                            key: key.to_string(),
                            value,
                            entry,
                            style: Style::Section,
                        });
                    }
                    toml_table(source, sub, &indexed, headers, out);
                }
            }
            Item::None => {}
        }
    }
}

fn comma_after(source: &str, mut i: usize) -> Option<usize> {
    let b = source.as_bytes();
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    (b.get(i) == Some(&b',')).then_some(i)
}

fn comma_before(source: &str, mut i: usize) -> Option<usize> {
    let b = source.as_bytes();
    while i > 0 && b[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    (i > 0 && b[i - 1] == b',').then(|| i - 1)
}

fn toml_inline(source: &str, t: &toml_edit::InlineTable, path: &str, out: &mut Vec<Entry>) {
    for (key, v) in t.iter() {
        let Some((k, _)) = t.get_key_value(key) else { continue };
        let (Some(ks), Some(vs)) = (k.span(), v.span()) else { continue };
        let child = join(path, key);
        out.push(Entry {
            path: child.clone(),
            label: child.clone(),
            key: key.to_string(),
            value: (vs.start, vs.end),
            entry: (ks.start, vs.end),
            style: Style::Member { prev_comma: comma_before(source, ks.start), next_comma: comma_after(source, vs.end) },
        });
        if let Value::InlineTable(inner) = v {
            toml_inline(source, inner, &child, out);
        }
    }
}

struct YamlLine {
    start: usize,
    indent: usize,
    text_start: usize,
    end: usize,
}

fn yaml_lines(source: &str) -> Vec<YamlLine> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < source.len() {
        let end = line_end(source, start);
        let line = &source[start..end];
        let indent = line.len() - line.trim_start_matches(' ').len();
        out.push(YamlLine { start, indent, text_start: start + indent, end });
        start = end + 1;
    }
    out
}

fn yaml_strip_comment(rest: &str) -> &str {
    let t = rest.trim_end();
    if t.starts_with('#') {
        return "";
    }
    if t.starts_with('"') || t.starts_with('\'') {
        let q = t.as_bytes()[0] as char;
        return match t[1..].find(q) {
            Some(close) => &t[..close + 2],
            None => t,
        };
    }
    match t.find(" #") {
        Some(p) => t[..p].trim_end(),
        None => t,
    }
}

struct Frame {
    indent: usize,
    seg: String,
    item: bool,
    block: bool,
}

fn frames_path(stack: &[Frame]) -> String {
    stack.iter().map(|f| f.seg.as_str()).collect::<Vec<_>>().join(".")
}

fn yaml_entries(source: &str) -> Vec<Entry> {
    let key_re = Regex::new(r#"^(?:"([^"]*)"|'([^']*)'|([^\s#'"{\[\-][^:#]*?|-[^\s:#][^:#]*?))[ \t]*:(?:[ \t]|$)"#).unwrap();
    let lines = yaml_lines(source);
    let mut out: Vec<Entry> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut counters: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut skip_deeper: Option<usize> = None;
    for (i, l) in lines.iter().enumerate() {
        let trimmed = source[l.text_start..l.end].trim_end();
        if let Some(limit) = skip_deeper {
            if trimmed.is_empty() || l.indent > limit {
                continue;
            }
            skip_deeper = None;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "---" || trimmed == "..." {
            stack.clear();
            counters.clear();
            continue;
        }
        let mut col = l.indent;
        let mut text = trimmed;
        while text == "-" || text.starts_with("- ") {
            while stack.last().is_some_and(|f| f.indent > col) {
                stack.pop();
            }
            if stack.last().is_some_and(|f| f.indent == col && f.item) {
                stack.pop();
            }
            let owned = stack.last().is_some_and(|f| f.indent == col && !f.item && f.block);
            if !owned {
                while stack.last().is_some_and(|f| f.indent >= col) {
                    stack.pop();
                }
            }
            let parent = frames_path(&stack);
            let n = counters.entry(parent.clone()).or_insert(0);
            let index = *n;
            *n += 1;
            let item_path = join(&parent, &index.to_string());
            let after_dash = &text[1..];
            let rest_off = 1 + (after_dash.len() - after_dash.trim_start().len());
            let item_col = col + rest_off;
            let block_end = yaml_block_end(source, &lines, i, col, false);
            let value_start = (l.start + item_col).min(l.end);
            out.push(Entry {
                path: item_path.clone(),
                label: item_path,
                key: index.to_string(),
                value: (value_start, trim_trailing_newline(source, value_start, block_end)),
                entry: (if col == l.indent { l.start } else { l.start + col }, block_end),
                style: Style::Line,
            });
            stack.push(Frame { indent: col, seg: index.to_string(), item: true, block: true });
            text = &text[rest_off.min(text.len())..];
            col = item_col;
            if text.is_empty() {
                break;
            }
        }
        let Some(c) = key_re.captures(text) else { continue };
        let key = c.get(1).or(c.get(2)).or(c.get(3)).map(|m| m.as_str().trim().to_string()).unwrap_or_default();
        while stack.last().is_some_and(|f| f.indent >= col) {
            stack.pop();
        }
        let path = join(&frames_path(&stack), &key);
        let key_pos = l.start + col;
        let colon_end = key_pos + c.get(0).unwrap().as_str().trim_end().len();
        let rest = source[colon_end..l.end].trim_start();
        let inline = yaml_strip_comment(rest);
        let inline_start = l.end - rest.len();
        let scalar_block = inline.starts_with('|') || inline.starts_with('>');
        let opens_block = inline.is_empty() || scalar_block;
        let after = next_line(source, l.end);
        let block_end = yaml_block_end(source, &lines, i, col, inline.is_empty());
        let block = (opens_block && block_end > after).then_some((after, block_end));
        let child_indent = block
            .map(|(s, _)| indent_at(source, s).to_string())
            .unwrap_or_else(|| " ".repeat(col + 2));
        let value = match (opens_block, block) {
            (true, Some(b)) => b,
            (true, None) => (colon_end, colon_end),
            (false, _) => (inline_start, inline_start + inline.len()),
        };
        let entry_start = if alone_before(source, key_pos) { l.start } else { key_pos };
        out.push(Entry {
            path: path.clone(),
            label: path,
            key: key.clone(),
            value,
            entry: (entry_start, block.map(|b| b.1).unwrap_or(after)),
            style: Style::Yaml { colon_end, block, child_indent },
        });
        if scalar_block {
            skip_deeper = Some(col);
        }
        stack.push(Frame { indent: col, seg: key, item: false, block: opens_block });
    }
    out.sort_by_key(|e| e.entry.0);
    out
}

fn trim_trailing_newline(source: &str, start: usize, end: usize) -> usize {
    let mut e = end;
    while e > start && matches!(source.as_bytes()[e - 1], b'\n' | b'\r') {
        e -= 1;
    }
    e
}

fn yaml_block_end(source: &str, lines: &[YamlLine], at: usize, col: usize, compact_seq: bool) -> usize {
    let mut last = next_line(source, lines[at].end.min(source.len()));
    for l in &lines[at + 1..] {
        let text = &source[l.text_start..l.end];
        if text.trim().is_empty() {
            continue;
        }
        let deeper = l.indent > col;
        let seq_here = compact_seq && l.indent == col && (text.starts_with("- ") || text.trim_end() == "-");
        if !(deeper || seq_here) {
            break;
        }
        last = next_line(source, l.end);
    }
    last
}

fn env_entries(source: &str) -> Vec<Entry> {
    let re = Regex::new(r"(?m)^([ \t]*(?:export[ \t]+)?)([A-Za-z_][A-Za-z0-9_.\-]*)[ \t]*=[ \t]*([^\r\n]*)").unwrap();
    re.captures_iter(source).map(|c| {
        let whole = c.get(0).unwrap();
        let key = c.get(2).unwrap().as_str().to_string();
        let v = c.get(3).unwrap();
        Entry {
            path: key.clone(),
            label: key.clone(),
            key,
            value: (v.start(), v.end()),
            entry: (whole.start(), next_line(source, whole.start())),
            style: Style::Line,
        }
    }).collect()
}

fn markdown_entries(source: &str) -> Vec<Entry> {
    let mut heads: Vec<(usize, usize, String, String)> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut start = 0;
    while start < source.len() {
        let end = line_end(source, start);
        let line = &source[start..end];
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            let mark = &t[..3];
            fence = match fence {
                Some(open) if open == mark => None,
                None => Some(if mark == "```" { "```" } else { "~~~" }),
                other => other,
            };
        } else if fence.is_none() && line.starts_with('#') {
            let level = line.bytes().take_while(|&b| b == b'#').count();
            let rest = &line[level..];
            if level <= 6 && (rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
                let title = rest.trim().trim_end_matches('#').trim().to_string();
                let label = format!("{} {}", "#".repeat(level), title);
                heads.push((start, level, title, label));
            }
        }
        start = end + 1;
    }
    let mut out = Vec::new();
    for (i, (at, level, title, label)) in heads.iter().enumerate() {
        let body_start = next_line(source, *at);
        let body_end = heads[i + 1..].iter().find(|h| h.1 <= *level).map(|h| h.0).unwrap_or(source.len());
        let mut v0 = body_start;
        while v0 < body_end && line_is_blank(source, v0) {
            v0 = next_line(source, v0);
        }
        let mut v1 = body_end;
        while v1 > v0 && blank_after(source, line_start(source, v1 - 1)) {
            v1 = line_start(source, v1 - 1);
        }
        let value = if v0 >= v1 { (body_start, body_start) } else { (v0, v1) };
        out.push(Entry {
            path: title.clone(),
            label: label.clone(),
            key: title.clone(),
            value,
            entry: (*at, body_end),
            style: Style::Section,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(src: &'a str, f: Format, path: &str) -> (&'a str, &'a str) {
        let es = entries(src, f).unwrap();
        let e = es.iter().find(|e| e.path == path).unwrap_or_else(|| panic!("{path} missing in {:?}", es.iter().map(|e| &e.path).collect::<Vec<_>>()));
        (&src[e.value.0..e.value.1], &src[e.entry.0..e.entry.1])
    }

    #[test]
    fn json_paths_are_structural() {
        let src = r#"{"kind": "port", "port": 3000, "auth": {"token": "t"}, "billing": {"api_url": "x"}, "list": [1, {"a": 2}]}"#;
        assert_eq!(get(src, Format::Json, "port").0, "3000");
        assert_eq!(get(src, Format::Json, "auth.token").0, "\"t\"");
        assert_eq!(get(src, Format::Json, "list.1.a").0, "2");
        let es = entries(src, Format::Json).unwrap();
        assert!(find(&es, "auth.api_url", Format::Json).is_empty());
    }

    #[test]
    fn jsonc_allows_comments_and_trailing_commas() {
        let src = "{\n  // c\n  \"a\": 1, /* d */\n  \"b\": [1, 2,],\n}\n";
        assert_eq!(get(src, Format::Jsonc, "b.1").0, "2");
        assert!(entries(src, Format::Json).is_err());
    }

    #[test]
    fn toml_paths_cover_tables_dotted_inline_and_arrays() {
        let src = "title = \"x\"\na.b = 1\n\n[package]\nname = \"x\"\nversion = \"0.3.0\"\n\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n\n[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\n";
        assert_eq!(get(src, Format::Toml, "package.version"), ("\"0.3.0\"", "version = \"0.3.0\"\n"));
        assert_eq!(get(src, Format::Toml, "a.b").1, "a.b = 1\n");
        assert_eq!(get(src, Format::Toml, "dependencies.serde.version").0, "\"1\"");
        assert_eq!(get(src, Format::Toml, "bin.1.name").0, "\"b\"");
        assert_eq!(get(src, Format::Toml, "package"), ("name = \"x\"\nversion = \"0.3.0\"\n", "[package]\nname = \"x\"\nversion = \"0.3.0\"\n\n"));
        let es = entries(src, Format::Toml).unwrap();
        assert_eq!(find(&es, "version", Format::Toml).len(), 2);
        assert_eq!(find(&es, "[package]", Format::Toml).len(), 1);
    }

    #[test]
    fn yaml_paths_follow_indentation() {
        let src = "db:\n  port: 5432 # main\nserver:\n  port: 80\n  hosts:\n  - a\n  - b\nitems:\n  - name: x\n    size: 1\n  - name: y\nscript: |\n  a: not a key\nend: 1\n";
        assert_eq!(get(src, Format::Yaml, "db.port").0, "5432");
        assert_eq!(get(src, Format::Yaml, "server.port").0, "80");
        assert_eq!(get(src, Format::Yaml, "server.hosts.1").0, "b");
        assert_eq!(get(src, Format::Yaml, "items.1.name").0, "y");
        assert_eq!(get(src, Format::Yaml, "items.0.size").0, "1");
        assert_eq!(get(src, Format::Yaml, "server").1, "server:\n  port: 80\n  hosts:\n  - a\n  - b\n");
        let es = entries(src, Format::Yaml).unwrap();
        assert!(es.iter().all(|e| !e.path.contains("script.")), "{:?}", es.iter().map(|e| &e.path).collect::<Vec<_>>());
        assert_eq!(get(src, Format::Yaml, "end").0, "1");
        assert_eq!(find(&es, "port", Format::Yaml).len(), 2);
    }

    #[test]
    fn markdown_sections_nest_by_level() {
        let src = "# T\n\nintro\n\n## Setup\n\nrun make\n\n### Deep\n\nx\n\n## Usage\n\n```\n# not a heading\n```\n";
        assert_eq!(get(src, Format::Markdown, "Setup"), ("run make\n\n### Deep\n\nx\n", "## Setup\n\nrun make\n\n### Deep\n\nx\n\n"));
        let es = entries(src, Format::Markdown).unwrap();
        assert_eq!(es.len(), 4);
        assert_eq!(find(&es, "## Usage", Format::Markdown).len(), 1);
    }

    #[test]
    fn env_lines() {
        let src = "export A=1\nB = two words\n";
        assert_eq!(get(src, Format::Env, "B"), ("two words", "B = two words\n"));
    }
}
