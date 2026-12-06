use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use base64::Engine;
use crate::ToolResult;
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::ast;
use crate::layout::{numbered, LineIndex};
use crate::tools::{pattern, slots};
use crate::tools::text as text_scope;

const SUGGEST_DEPTH: usize = 8;
const STUDY_PREAMBLE_LINES: usize = 30;

fn skip_dirs() -> HashSet<&'static str> {
    [
        "node_modules", ".git", ".svn", ".hg", "dist", "build",
        ".next", ".nuxt", ".turbo", "target", "__pycache__",
        ".venv", "venv", ".mypy_cache", ".pytest_cache", ".cache",
        "coverage", ".idea", ".vscode",
    ].into_iter().collect()
}

#[derive(Debug, Deserialize)]
struct Args {
    file_path: String,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default, rename = "match")]
    matcher: Option<String>,
    #[serde(default, rename = "where")]
    wheres: Option<String>,
}

pub async fn run(args: Value) -> ToolResult {
    let args: Args = match serde_json::from_value(args) {
        Ok(a) => a,
        Err(e) => return ToolResult::error(format!("invalid args: {e}")),
    };

    if args.file_path.is_empty() {
        return ToolResult::error("file_path is required");
    }

    if let Some(raw) = args.matcher.as_deref() {
        let targets = resolve_targets(&args.file_path);
        if targets.is_empty() {
            return ToolResult::error(missing_path(&args.file_path));
        }
        return read_by_match(&targets, raw, args.symbol.as_deref(), args.wheres.as_slice());
    }

    if let Some(symbol) = args.symbol.as_deref() {
        let single = {
            let p = PathBuf::from(&args.file_path);
            p.exists() && p.is_file()
        };
        match text_scope::classify(symbol) {
            text_scope::Address::Shape(scope, text) => {
                if !single {
                    return ToolResult::error(missing_path(&args.file_path));
                }
                let p = PathBuf::from(&args.file_path);
                let original = match fs::read_to_string(&p) {
                    Ok(s) => s,
                    Err(e) => return ToolResult::error(format!("read failed: {e}")),
                };
                let (start, end) = match text_scope::resolve(&original, &p, scope, text) {
                    Ok(unit) => whole(&unit),
                    Err(e) => return ToolResult::error(e),
                };
                return read_range(&p, scope.tag(), text, &original, start, end);
            }
            text_scope::Address::Name(name) if single && ast::detect_language(&PathBuf::from(&args.file_path)).is_none() => {
                let p = PathBuf::from(&args.file_path);
                let original = match fs::read_to_string(&p) {
                    Ok(s) => s,
                    Err(e) => return ToolResult::error(format!("read failed: {e}")),
                };
                let (start, end) = match text_scope::resolve_name(&original, &p, name) {
                    Ok(unit) => whole(&unit),
                    Err(e) => return ToolResult::error(e),
                };
                return read_range(&p, "symbol", name, &original, start, end);
            }
            _ => {}
        }
    }

    let targets = resolve_targets(&args.file_path);
    if targets.is_empty() {
        return ToolResult::error(missing_path(&args.file_path));
    }

    if let Some(sym) = args.symbol.as_deref() {
        return read_by_symbol(&targets, sym);
    }
    if let Some(q) = args.query.as_deref() {
        return read_by_query(&targets, q);
    }
    if let Some(pat) = args.pattern.as_deref() {
        return read_by_pattern(&targets, pat);
    }

    if targets.len() == 1 {
        return study_single(&targets[0]);
    }
    inventory(&targets)
}

const SUGGEST_LIMIT: usize = 8;
const SUGGEST_BUDGET: usize = 20_000;

pub(crate) fn missing_path(raw: &str) -> String {
    let path = PathBuf::from(raw);
    let glob = is_glob(raw);
    let mut anchor = path.parent().map(Path::to_path_buf);
    while let Some(a) = anchor.clone() {
        if a.as_os_str().is_empty() || a.is_dir() {
            break;
        }
        anchor = a.parent().map(Path::to_path_buf);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let anchor = anchor.filter(|a| !a.as_os_str().is_empty()).unwrap_or_else(|| cwd.clone());
    let mut msg = if glob {
        format!("No files matched '{raw}'.")
    } else {
        format!("No file or directory at '{raw}'.")
    };
    if anchor == Path::new("/") {
        msg.push_str(" Nothing along that path exists.");
    } else if let Ok(entries) = fs::read_dir(&anchor) {
        let mut names: Vec<String> = entries.flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                if e.path().is_dir() { format!("{n}/") } else { n }
            })
            .collect();
        names.sort();
        let more = names.len().saturating_sub(24);
        let mut list = names.into_iter().take(24).collect::<Vec<_>>().join(", ");
        if more > 0 {
            list.push_str(&format!(", … {more} more"));
        }
        msg.push_str(&format!(" {} exists and holds: {}.", anchor.display(), if list.is_empty() { "nothing".into() } else { list }));
    }
    let wanted = path.file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| !is_glob(n));
    if let Some(name) = wanted {
        let root = if anchor == Path::new("/") || std::env::var_os("HOME").is_some_and(|h| anchor == Path::new(&h)) {
            if cwd.starts_with(&anchor) { cwd } else { anchor.clone() }
        } else {
            anchor.clone()
        };
        let found = find_named(&root, &name);
        if !found.is_empty() {
            let list: Vec<String> = found.iter().map(|p| p.display().to_string()).collect();
            msg.push_str(&format!(" Files named '{name}' under {}: {}.", root.display(), list.join(", ")));
        }
    }
    msg
}

fn find_named(root: &Path, name: &str) -> Vec<PathBuf> {
    let skip = skip_dirs();
    let mut out = Vec::new();
    let mut seen = 0usize;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SUGGEST_BUDGET || out.len() >= SUGGEST_LIMIT {
                return out;
            }
            let file_name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if depth < SUGGEST_DEPTH && !skip.contains(file_name.as_str()) && !file_name.starts_with('.') {
                    stack.push((path.clone(), depth + 1));
                }
                if file_name == name {
                    out.push(path);
                }
            } else if file_name == name {
                out.push(path);
            }
        }
    }
    out
}

pub(crate) fn is_glob(path: &str) -> bool {
    let glob_chars = Regex::new(r"[*?\[\]]").unwrap();
    glob_chars.is_match(path)
}

pub(crate) fn resolve_targets(raw_path: &str) -> Vec<PathBuf> {
    if is_glob(raw_path) {
        return expand_glob(raw_path);
    }
    let p = PathBuf::from(raw_path);
    let meta = match fs::metadata(&p) {
        Ok(m) => m,
        Err(_) => return vec![],
    };
    if meta.is_file() {
        return vec![p];
    }
    if meta.is_dir() {
        return walk_dir(&p);
    }
    vec![]
}

fn walk_dir(dir: &Path) -> Vec<PathBuf> {
    let skip = skip_dirs();
    let mut results = Vec::new();
    let mut stack: Vec<PathBuf> = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = match fs::read_dir(&d) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let ft = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if ft.is_dir() {
                if skip.contains(name.as_str()) || name.starts_with('.') { continue; }
                stack.push(path);
            } else if ft.is_file() {
                results.push(path);
            }
        }
    }
    results
}

fn seg_to_regex(seg: &str) -> Regex {
    let mut esc = String::new();
    for ch in seg.chars() {
        match ch {
            '.' | '+' | '^' | '$' | '(' | ')' | '|' | '[' | ']' | '\\' => {
                esc.push('\\');
                esc.push(ch);
            }
            '*' => esc.push_str("[^/]*"),
            '?' => esc.push_str("[^/]"),
            _ => esc.push(ch),
        }
    }
    Regex::new(&format!("^{esc}$")).expect("glob seg regex")
}

fn expand_glob(pattern: &str) -> Vec<PathBuf> {
    let (base_dir, pat) = if let Some(stripped) = pattern.strip_prefix('/') {
        let parts: Vec<&str> = stripped.split('/').collect();
        let first_wild = parts.iter().position(|seg| is_glob(seg));
        match first_wild {
            None => {
                let p = PathBuf::from(pattern);
                return if p.exists() { vec![p] } else { vec![] };
            }
            Some(idx) => {
                let base = if idx == 0 { "/".to_string() } else { format!("/{}", parts[..idx].join("/")) };
                let pat = parts[idx..].join("/");
                (PathBuf::from(base), pat)
            }
        }
    } else {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        (cwd, pattern.to_string())
    };

    let segs: Vec<String> = pat.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
    let mut results: Vec<(PathBuf, SystemTime)> = Vec::new();
    let skip = skip_dirs();

    fn matches(segs: &[String], path_segs: &[String]) -> bool {
        fn go(segs: &[String], path_segs: &[String], i: usize, j: usize) -> bool {
            if j == segs.len() { return i == path_segs.len(); }
            if segs[j] == "**" {
                for k in i..=path_segs.len() {
                    if go(segs, path_segs, k, j + 1) { return true; }
                }
                return false;
            }
            if i == path_segs.len() { return false; }
            if !seg_to_regex(&segs[j]).is_match(&path_segs[i]) { return false; }
            go(segs, path_segs, i + 1, j + 1)
        }
        go(segs, path_segs, 0, 0)
    }

    fn walk(
        dir: &Path,
        base_dir: &Path,
        segs: &[String],
        skip: &HashSet<&'static str>,
        results: &mut Vec<(PathBuf, SystemTime)>,
    ) {
        let entries = match fs::read_dir(dir) { Ok(e) => e, Err(_) => return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let ft = match entry.file_type() { Ok(t) => t, Err(_) => continue };
            if ft.is_dir() {
                if skip.contains(name.as_str()) || name.starts_with('.') { continue; }
                walk(&path, base_dir, segs, skip, results);
            } else if ft.is_file() {
                let rel = path.strip_prefix(base_dir).unwrap_or(&path);
                let rel_segs: Vec<String> = rel
                    .components()
                    .filter_map(|c| c.as_os_str().to_str().map(String::from))
                    .collect();
                if matches(segs, &rel_segs) {
                    let mtime = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .unwrap_or(SystemTime::UNIX_EPOCH);
                    results.push((path, mtime));
                }
            }
        }
    }

    walk(&base_dir, &base_dir, &segs, &skip, &mut results);
    results.sort_by_key(|r| std::cmp::Reverse(r.1));
    results.into_iter().map(|(p, _)| p).collect()
}

fn study_single(path: &Path) -> ToolResult {
    if is_image(path) { return study_image(path); }

    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => return ToolResult::error(format!("read failed: {e}")),
    };
    let slice = &bytes[..];
    let content = String::from_utf8_lossy(slice);
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let preamble_n = STUDY_PREAMBLE_LINES.min(total);
    let size = bytes.len();

    let mut out = String::new();
    out.push_str(&format!("=== {} ===\n", path.display()));
    out.push_str(&format!("[{size} bytes, {total} lines]\n"));

    let outline = ast::detect_language(path).map(|lang| {
        let syms = ast::file_symbols(&content, lang);
        (lang, syms)
    });
    if let Some((lang, syms)) = &outline {
        out.push_str(&format!("[{} - {} symbol(s)]\n\n", lang.name(), syms.len()));
        let callees = ast::calls::callees_per_symbol(syms, &content, *lang);
        out.push_str("outline:\n");
        out.push_str(&ast::outline::format_symbols_with_callees(syms, Some(&callees)));
        out.push('\n');
    } else if let Some(markdown) = crate::prose::is_prose(path) {
        out.push_str(&crate::prose::outline(&content, markdown));
        out.push('\n');
    } else if let Some(format) = slots::format_of(path)
        && let Ok(entries) = slots::entries(&content, format) {
            out.push_str(&format!("[{} - {} slot(s)]\n\n", format.name(), entries.len()));
            out.push_str("outline:\n");
            out.push_str(&slot_outline(&content, format, &entries));
            out.push('\n');
        }

    out.push_str("preamble:\n");
    for line in lines.iter().take(preamble_n) {
        out.push_str(line);
        out.push('\n');
    }
    if total > preamble_n {
        out.push_str(&format!(
            "...\n[{} more lines - pass symbol='Name' for a specific symbol, pattern='regex' for content search, or query='sub' for a fuzzy name match]\n",
            total - preamble_n
        ));
    }
    ToolResult {
        output: out,
        title: Some(path.display().to_string()),
        metadata: Some(json!({ "path": path.display().to_string() })),
        is_error: false,
    }
}

const OUTLINE_LIMIT: usize = 200;

fn slot_kind(format: slots::Format, e: &slots::Entry) -> &'static str {
    match (format, &e.style) {
        (slots::Format::Markdown, _) => "heading",
        (_, slots::Style::Section) => "table",
        _ if e.key.parse::<usize>().is_ok() => "item",
        _ => "key",
    }
}

fn slot_outline(content: &str, format: slots::Format, entries: &[slots::Entry]) -> String {
    if entries.is_empty() {
        return "(no slots detected)\n".into();
    }
    let idx = LineIndex::new(content);
    let mut out = String::new();
    for e in entries.iter().take(OUTLINE_LIMIT) {
        let depth = match format {
            slots::Format::Markdown => e.label.bytes().take_while(|&b| b == b'#').count().saturating_sub(1),
            _ => e.path.matches('.').count(),
        };
        let name = match (format, &e.style) {
            (slots::Format::Markdown, _) | (_, slots::Style::Section) => e.label.as_str(),
            _ => e.key.as_str(),
        };
        let (a, b) = (idx.row(e.entry.0), idx.last_row(e.entry.0, e.entry.1));
        let rows = if a == b { format!("L{a}") } else { format!("L{a}-L{b}") };
        out.push_str(&format!("{}{} {name} {rows}\n", "  ".repeat(depth), slot_kind(format, e)));
    }
    if entries.len() > OUTLINE_LIMIT {
        out.push_str(&format!(
            "… {} more - narrow with query='name', or read one with symbol='slot path'\n",
            entries.len() - OUTLINE_LIMIT
        ));
    }
    out
}

fn inventory(targets: &[PathBuf]) -> ToolResult {
    let mut out = String::new();
    out.push_str(&format!("=== {} files ===\n", targets.len()));
    for t in targets {
        let size = fs::metadata(t).map(|m| m.len()).unwrap_or(0);
        let lines = safe_line_count(t);
        out.push_str(&format!("{:>10}b  {:>6}L  {}\n", size, lines, t.display()));
    }
    out.push_str("\n[Inventory view - pass pattern='regex' to grep content, or pick a single file for a study view.]\n");
    ToolResult {
        output: out,
        title: None,
        metadata: Some(json!({ "path": "" })),
        is_error: false,
    }
}

fn read_by_pattern(targets: &[PathBuf], pattern: &str) -> ToolResult {
    let re = match Regex::new(pattern) {
        Ok(r) => r,
        Err(e) => return ToolResult::error(format!("invalid regex: {e}")),
    };
    let mut out = String::new();
    let mut hits = 0usize;
    let mut files_with_hits = 0usize;
    for path in targets {
        let content = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let lang_syms = ast::detect_language(path)
            .map(|lang| ast::file_symbols(&content, lang));
        let mut file_hits = 0usize;
        let mut byte_cursor = 0usize;
        for (lineno, line) in content.lines().enumerate() {
            if re.is_match(line) {
                hits += 1;
                file_hits += 1;
                let enclosing = lang_syms.as_ref()
                    .and_then(|syms| ast::enclosing_symbol(syms, byte_cursor));
                if let Some(sym) = enclosing {
                    out.push_str(&format!(
                        "{}:{} [{} {}]\t{}\n",
                        path.display(), lineno + 1, sym.kind.tag(), sym.name, line
                    ));
                } else {
                    out.push_str(&format!("{}:{}\t{}\n", path.display(), lineno + 1, line));
                }
            }
            byte_cursor += line.len() + 1;
        }
        if file_hits > 0 { files_with_hits += 1; }
    }
    if hits == 0 {
        return ToolResult {
            output: format!("[no matches for /{pattern}/ across {} target(s)]", targets.len()),
            title: Some(format!("pattern: {pattern}")),
            metadata: Some(json!({ "hits": 0, "targets": targets.len() })),
            is_error: false,
        };
    }
    let mut header = format!("[{hits} match(es) across {files_with_hits} file(s)]\n\n");
    header.push_str(&out);
    ToolResult {
        output: header,
        title: Some(format!("pattern:{pattern}")),
        metadata: Some(json!({ "path": format!("pattern:{pattern}") })),
        is_error: false,
    }
}

fn whole(unit: &text_scope::Unit) -> (usize, usize) {
    match unit {
        text_scope::Unit::Entry(_, e) => e.entry,
        other => other.span(),
    }
}

fn read_range(path: &Path, tag: &str, label: &str, original: &str, start: usize, end: usize) -> ToolResult {
    let snippet = numbered(original, start, end, 1);
    let bare = &original[start..end];
    ToolResult {
        output: format!("=== {} - '{} {}' ===\n\n{}", path.display(), tag, label, snippet),
        title: Some(format!("{} '{} {}'", path.display(), tag, label)),
        metadata: Some(json!({ "scope": tag, "bytes": bare.len() })),
        is_error: false,
    }
}

fn read_by_symbol(targets: &[PathBuf], symbol: &str) -> ToolResult {
    let mut out = String::new();
    let mut matches = 0usize;
    let mut misses: Vec<String> = Vec::new();
    for path in targets {
        let lang = match ast::detect_language(path) { Some(l) => l, None => continue };
        let content = match fs::read_to_string(path) { Ok(s) => s, Err(_) => continue };
        match ast::resolve_path(&content, lang, symbol) {
            Ok(found) => {
                let (start, end) = (found.start_byte, found.end_byte);
                matches += 1;
                out.push_str(&format!("=== {} - '{symbol}' ===\n", path.display()));
                let within = ast::file_symbols(&content, lang).into_iter()
                    .filter(|s| s.node_start <= found.node_start && found.node_end <= s.node_end
                        && (s.node_start, s.node_end) != (found.node_start, found.node_end))
                    .map(|s| format!("{} {} L{}-L{}", s.kind.tag(), s.name, s.start_row, s.end_row))
                    .collect::<Vec<_>>();
                if !within.is_empty() {
                    out.push_str(&format!("within: {}\n", within.join(" > ")));
                }
                let mut names: Vec<String> = Vec::new();
                for (off, name) in ast::calls::call_sites(&content, lang) {
                    if off >= start && off < end && !names.contains(&name) {
                        names.push(name);
                    }
                }
                if !names.is_empty() {
                    out.push_str(&format!("calls: {}\n", names.join(", ")));
                }
                out.push('\n');
                out.push_str(&numbered(&content, start, end, 0));
                out.push('\n');
            }
            Err(e) => {
                misses.push(format!("{}: {e}", path.display()));
            }
        }
    }
    if matches == 0 {
        return ToolResult::error(match misses.as_slice() {
            [one] => one.clone(),
            [] => format!("no code files among {} target(s) to resolve '{symbol}' in", targets.len()),
            many => format!("no symbol path '{symbol}' across {} target(s):\n{}", targets.len(), many.join("\n")),
        });
    }
    ToolResult {
        output: out,
        title: Some(format!("symbol:{symbol}")),
        metadata: Some(json!({ "path": format!("symbol:{symbol}") })),
        is_error: false,
    }
}

const MATCH_LIMIT: usize = 400;

fn read_by_match(targets: &[PathBuf], raw: &str, scope: Option<&str>, wheres: &[String]) -> ToolResult {
    let wheres = match pattern::parse_wheres(wheres) {
        Ok(w) => w,
        Err(e) => return ToolResult::error(e),
    };
    let mut compiled: Vec<(ast::LangSpec, Result<pattern::Pattern, String>)> = Vec::new();
    let mut out = String::new();
    let mut hits = 0usize;
    let mut files_hit = 0usize;
    let mut searched = 0usize;
    for path in targets {
        let Some(lang) = ast::detect_language(path) else { continue };
        let Ok(content) = fs::read_to_string(path) else { continue };
        if !compiled.iter().any(|(l, _)| *l == lang) {
            compiled.push((lang, pattern::compile(raw, lang)));
        }
        let Some((_, Ok(pat))) = compiled.iter().find(|(l, _)| *l == lang) else { continue };
        searched += 1;
        let span = match scope {
            Some(addr) => match ast::resolve_path(&content, lang, addr) {
                Ok(sym) => Some((sym.start_byte, sym.end_byte)),
                Err(e) if targets.len() == 1 => return ToolResult::error(e),
                Err(_) => continue,
            },
            None => None,
        };
        let Some(tree) = ast::parse(&content, lang) else { continue };
        let found = pattern::find(pat, &content, &tree, span, &wheres);
        if found.is_empty() {
            continue;
        }
        files_hit += 1;
        let idx = LineIndex::new(&content);
        let symbols = ast::file_symbols(&content, lang);
        for h in found {
            hits += 1;
            if hits > MATCH_LIMIT {
                continue;
            }
            let text = &content[h.start..h.end];
            let first = text.lines().next().unwrap_or("").trim();
            let more = if text.contains('\n') { " …" } else { "" };
            let within = ast::enclosing_symbol(&symbols, h.start)
                .map(|s| format!(" [{} {}]", s.kind.tag(), s.name))
                .unwrap_or_default();
            let caps = if h.binds.is_empty() {
                String::new()
            } else {
                let shown: Vec<String> = h.binds.iter().map(|(k, v)| {
                    let v = v.replace('\n', " ");
                    let v: String = if v.chars().count() > 60 { v.chars().take(57).chain("...".chars()).collect() } else { v };
                    format!("{k}={v}")
                }).collect();
                format!("  {{{}}}", shown.join(", "))
            };
            out.push_str(&format!(
                "{}:{}:{}{within}\t{first}{more}{caps}\n",
                path.display(), idx.row(h.start), idx.col(h.start)
            ));
        }
    }
    if compiled.iter().all(|(_, c)| c.is_err()) {
        return match compiled.into_iter().next() {
            Some((_, Err(e))) => ToolResult::error(e),
            _ => ToolResult::error(format!("no code files among {} target(s) to match in", targets.len())),
        };
    }
    if hits > MATCH_LIMIT {
        out.push_str(&format!("… {} more - narrow with --symbol, --where or a smaller --file-path\n", hits - MATCH_LIMIT));
    }
    let header = if hits == 0 {
        format!("[no matches for the pattern across {searched} file(s)]")
    } else {
        format!("[{hits} match(es) across {files_hit} file(s)]\n\n{out}")
    };
    ToolResult {
        output: header,
        title: Some(format!("match:{raw}")),
        metadata: Some(json!({ "hits": hits, "files": files_hit })),
        is_error: false,
    }
}

fn read_by_query(targets: &[PathBuf], query: &str) -> ToolResult {
    let needle = query.to_lowercase();
    let mut out = String::new();
    let mut matches = 0usize;
    for path in targets {
        let content = match fs::read_to_string(path) { Ok(s) => s, Err(_) => continue };
        let lang = match ast::detect_language(path) {
            Some(l) => l,
            None => {
                let Some(format) = slots::format_of(path) else { continue };
                let Ok(entries) = slots::entries(&content, format) else { continue };
                let idx = LineIndex::new(&content);
                let hits: Vec<&slots::Entry> = entries.iter()
                    .filter(|e| e.path.to_lowercase().contains(&needle) || e.label.to_lowercase().contains(&needle))
                    .collect();
                if hits.is_empty() { continue; }
                out.push_str(&format!("=== {} ===\n", path.display()));
                for e in hits {
                    matches += 1;
                    let shown = if format == slots::Format::Markdown { &e.label } else { &e.path };
                    let (a, b) = (idx.row(e.entry.0), idx.last_row(e.entry.0, e.entry.1));
                    let rows = if a == b { format!("L{a}") } else { format!("L{a}-L{b}") };
                    out.push_str(&format!("{} {shown} {rows}\n", slot_kind(format, e)));
                }
                continue;
            }
        };
        let syms = ast::file_symbols(&content, lang);
        let hits: Vec<_> = syms.iter()
            .filter(|s| s.name.to_lowercase().contains(&needle))
            .collect();
        if hits.is_empty() { continue; }
        out.push_str(&format!("=== {} ===\n", path.display()));
        for sym in hits {
            matches += 1;
            out.push_str(&format!(
                "{} {} L{}-L{}\n",
                sym.kind.tag(), sym.name, sym.start_row, sym.end_row
            ));
        }
    }
    if matches == 0 {
        return ToolResult::error(format!(
            "no symbol name matches '{query}' across {} target(s)", targets.len()
        ));
    }
    let mut header = format!("[{matches} symbol(s) match '{query}']\n\n");
    header.push_str(&out);
    header.push_str("\n[Structure listing - pass symbol='Name' to read a symbol's internal code.]\n");
    ToolResult {
        output: header,
        title: Some(format!("query:{query}")),
        metadata: Some(json!({ "path": format!("query:{query}") })),
        is_error: false,
    }
}

fn is_image(path: &Path) -> bool {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "ico" | "svg")
}

fn study_image(path: &Path) -> ToolResult {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => return ToolResult::error(format!("read failed: {e}")),
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream().to_string();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    ToolResult {
        output: format!("[image:{mime}, {} bytes]\n{b64}", bytes.len()),
        title: Some(format!("image: {}", path.display())),
        metadata: Some(json!({ "mime": mime, "bytes": bytes.len() })),
        is_error: false,
    }
}

fn safe_line_count(p: &Path) -> usize {
    fs::read_to_string(p).map(|s| s.lines().count()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    
    use super::is_glob;
    use super::seg_to_regex;

    #[test]
    fn is_glob_detects_star_question() {
        assert!(is_glob("/tmp/**/*.rs"));
        assert!(is_glob("foo?.txt"));
        assert!(!is_glob("/tmp/plain.rs"));
    }

    #[test]
    fn seg_regex_handles_specials() {
        let r = seg_to_regex("*.rs");
        assert!(r.is_match("foo.rs"));
        assert!(!r.is_match("foo.txt"));
        let r2 = seg_to_regex("test_?.py");
        assert!(r2.is_match("test_1.py"));
        assert!(!r2.is_match("test_xx.py"));
    }

}
