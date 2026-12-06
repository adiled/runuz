use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::ast::{self, LangSpec, Symbol, SymbolKind};
use crate::io;
use crate::layout::{alone_before, excerpt, indent_at, line_end, line_is_blank, line_start, next_line, prev_line_is_blank, shape, shape_inline, LineIndex};
use crate::tools::edit::{apply, delete_span, line_tail_is_trivia, triples, Change, Op};
use crate::tools::slots::{self, Format};
use crate::tools::text::{self, Address};
use crate::tools::{pattern, read, rename};
use crate::ToolResult;

#[derive(Deserialize)]
struct Args {
    file_path: String,
    #[serde(default = "default_op")]
    operation: String,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    symbols: Option<String>,
    #[serde(default)]
    new_source: Option<String>,
    #[serde(default)]
    new_name: Option<String>,
    #[serde(default, rename = "match")]
    matcher: Option<String>,
    #[serde(default, rename = "where")]
    wheres: Option<String>,
}

fn default_op() -> String {
    "replace".into()
}

struct Plan {
    updated: String,
    label: String,
    ranges: Vec<(usize, usize)>,
    whole: bool,
}

pub async fn run(args: Value) -> ToolResult {
    let args: Args = match serde_json::from_value(args) {
        Ok(a) => a,
        Err(e) => return ToolResult::error(format!("invalid args: {e}")),
    };
    let path = PathBuf::from(&args.file_path);
    if args.operation == "create" {
        return create(&path, args.new_source.as_deref());
    }
    if args.operation == "rewrite" {
        return rewrite(&args);
    }
    let op = match Op::parse(&args.operation) {
        Ok(op) => op,
        Err(e) => return ToolResult::error(e),
    };
    let many = path.is_dir() || (!path.exists() && read::is_glob(&args.file_path));
    if many && op == Op::Rename {
        return rename_many(&args);
    }
    if many {
        return ToolResult::error(format!(
            "{} takes one file path; '{}' is a {}. Directories and globs are for read, rename and rewrite",
            op.name(), args.file_path, if path.is_dir() { "directory" } else { "glob" }
        ));
    }
    let lang = ast::detect_language(&path);
    let outcome = io::rewrite(&path, |original| {
        let plan = plan(original, &path, lang, op, &args)?;
        Ok((plan.updated.clone(), plan))
    });
    match outcome {
        Ok(plan) => report(&path, op, plan),
        Err(e) => ToolResult::error(e),
    }
}

pub(crate) struct Planned {
    pub path: PathBuf,
    pub original: String,
    pub updated: String,
    pub ranges: Vec<(usize, usize)>,
    pub count: usize,
}

pub(crate) fn code_files(raw: &str) -> Result<Vec<(PathBuf, String, LangSpec)>, String> {
    let targets = read::resolve_targets(raw);
    if targets.is_empty() {
        return Err(read::missing_path(raw));
    }
    let files: Vec<(PathBuf, String, LangSpec)> = targets.into_iter()
        .filter_map(|p| {
            let lang = ast::detect_language(&p)?;
            let src = std::fs::read_to_string(&p).ok()?;
            Some((p, src, lang))
        })
        .collect();
    if files.is_empty() {
        return Err(format!("no code files under '{raw}'"));
    }
    Ok(files)
}

pub(crate) fn plan_files(
    files: &[(PathBuf, String, LangSpec)], planned: Vec<(usize, Vec<Change>)>,
) -> Result<Vec<Planned>, String> {
    let mut out = Vec::new();
    for (i, mut changes) in planned {
        let (path, original, lang) = &files[i];
        let count = changes.len();
        let (updated, ranges) = apply(original, &mut changes)?;
        ast::validate_edited(original, &updated, *lang, &triples(&changes))
            .map_err(|m| format!("{}: rejected - {m}; nothing written", path.display()))?;
        out.push(Planned { path: path.clone(), original: original.clone(), updated, ranges, count });
    }
    Ok(out)
}

pub(crate) fn write_files(planned: &[Planned]) -> Result<(), String> {
    for (n, p) in planned.iter().enumerate() {
        io::rewrite(&p.path, |current| {
            if current == p.original {
                Ok((p.updated.clone(), ()))
            } else {
                Err(format!(
                    "{} changed while the edit was planned; {n} file(s) before it were written",
                    p.path.display()
                ))
            }
        })?;
    }
    Ok(())
}

pub(crate) fn report_files(head: String, planned: &[Planned]) -> ToolResult {
    let mut out = head;
    let mut files = Vec::new();
    for p in planned {
        out.push_str(&format!("\n\n{} ({} change(s))\n", p.path.display(), p.count));
        out.push_str(excerpt(&p.updated, &p.ranges).trim_end());
        let lines = LineIndex::new(&p.updated);
        files.push(json!({
            "path": p.path.display().to_string(),
            "edits": p.ranges.iter().map(|&(s, e)| json!({"start_line": lines.row(s), "end_line": lines.last_row(s, e)})).collect::<Vec<_>>(),
        }));
    }
    ToolResult {
        output: out,
        title: None,
        metadata: Some(json!({ "files": files })),
        is_error: false,
    }
}

fn prose_files(raw: &str) -> Vec<(PathBuf, String, bool)> {
    read::resolve_targets(raw).into_iter()
        .filter(|p| ast::detect_language(p).is_none())
        .filter_map(|p| {
            let markdown = crate::prose::is_prose(&p)?;
            let src = std::fs::read_to_string(&p).ok()?;
            Some((p, src, markdown))
        })
        .collect()
}

fn rename_prose_many(raw: &str, symbol: &str, new_name: &str, code_err: String) -> Result<ToolResult, String> {
    let files = prose_files(raw);
    if files.is_empty() {
        return Err(code_err);
    }
    let mut planned = Vec::new();
    let mut total = 0;
    for (path, src, markdown) in &files {
        let Ok((mut changes, _)) = rename::plan_prose(src, *markdown, symbol, new_name) else { continue };
        let count = changes.len();
        total += count;
        let (updated, ranges) = apply(src, &mut changes)?;
        planned.push(Planned { path: path.clone(), original: src.clone(), updated, ranges, count });
    }
    if planned.is_empty() {
        return Err(format!("{code_err}; and '{symbol}' does not occur in any of {} prose file(s)", files.len()));
    }
    write_files(&planned)?;
    Ok(report_files(
        format!("Renamed '{symbol}' to '{new_name}' in prose ({total} change(s) across {} files)", planned.len()),
        &planned,
    ))
}

fn rename_many(args: &Args) -> ToolResult {
    let (Some(symbol), Some(new_name)) = (args.symbol.as_deref(), args.new_name.as_deref()) else {
        return ToolResult::error("rename needs --symbol and --new-name");
    };
    let code = code_files(&args.file_path).and_then(|files| {
        let planned = rename::plan_project(&files, symbol, new_name)?;
        let label = rename::project_label(symbol, new_name, &planned);
        Ok((plan_files(&files, planned)?, label))
    });
    let result = match code {
        Ok((planned, label)) => write_files(&planned).map(|_| report_files(format!("Renamed {label}"), &planned)),
        Err(e) if e.contains("is not defined") || e.contains("no code files") || e.starts_with("No file") => {
            rename_prose_many(&args.file_path, symbol, new_name, e)
        }
        Err(e) => Err(e),
    };
    result.unwrap_or_else(ToolResult::error)
}

fn rewrite(args: &Args) -> ToolResult {
    let Some(raw) = args.matcher.as_deref() else {
        return ToolResult::error("rewrite needs --match (the pattern)");
    };
    let Some(template) = args.new_source.as_deref() else {
        return ToolResult::error("rewrite needs --new-source (the template; '' deletes each match)");
    };
    let result = code_files(&args.file_path).and_then(|files| {
        let wheres = pattern::parse_wheres(args.wheres.as_slice())?;
        let mut compiled: Vec<(LangSpec, Result<pattern::Pattern, String>)> = Vec::new();
        let mut planned = Vec::new();
        let mut matches = 0;
        for (i, (path, src, lang)) in files.iter().enumerate() {
            if !compiled.iter().any(|(l, _)| l == lang) {
                compiled.push((*lang, pattern::compile(raw, *lang)));
            }
            let Some((_, Ok(pat))) = compiled.iter().find(|(l, _)| l == lang) else { continue };
            pattern::check_template(template, pat)?;
            let scope = match args.symbol.as_deref() {
                Some(addr) => match ast::resolve_path(src, *lang, addr) {
                    Ok(sym) => Some((sym.start_byte, sym.end_byte)),
                    Err(e) if files.len() == 1 => return Err(format!("{}: {e}", path.display())),
                    Err(_) => continue,
                },
                None => None,
            };
            let Some(tree) = ast::parse(src, *lang) else { continue };
            let hits = pattern::find(pat, src, &tree, scope, &wheres);
            matches += hits.len();
            if !hits.is_empty() {
                planned.push((i, pattern::changes(template, &hits, src)));
            }
        }
        if compiled.iter().all(|(_, c)| c.is_err()) {
            let (_, err) = compiled.into_iter().next().ok_or("no code files")?;
            return Err(err.err().unwrap_or_default());
        }
        if planned.is_empty() {
            return Err(format!("the pattern matched nothing in {} file(s); nothing written", files.len()));
        }
        let done = plan_files(&files, planned)?;
        write_files(&done)?;
        Ok(report_files(format!("Rewrote {matches} match(es) across {} file(s)", done.len()), &done))
    });
    result.unwrap_or_else(ToolResult::error)
}

fn create(path: &Path, new_source: Option<&str>) -> ToolResult {
    let Some(src) = new_source else {
        return ToolResult::error("create needs --new-source (pass '' for an empty file)");
    };
    if path.exists() {
        return ToolResult::error(format!(
            "{} already exists. Use replace to modify it, or insert_before / insert_after to add next to an existing unit.",
            path.display()
        ));
    }
    let checked = match ast::detect_language(path) {
        Some(lang) => ast::validate_syntax(src, lang),
        None => text::validate_structure(path, None, src),
    };
    if let Err(msg) = checked {
        return ToolResult::error(format!("rejected - new_source has {msg}"));
    }
    if let Err(e) = io::create_new(path, src) {
        return ToolResult::error(e);
    }
    io::ok(format!("Created {} ({} lines)", path.display(), line_count(src)), path, None)
}

fn line_count(s: &str) -> usize {
    s.lines().count()
}

fn significant(path: &Path, lang: Option<LangSpec>) -> bool {
    lang.is_some_and(LangSpec::indent_is_syntax) || slots::format_of(path) == Some(Format::Yaml)
}

fn plan(original: &str, path: &Path, lang: Option<LangSpec>, op: Op, args: &Args) -> Result<Plan, String> {
    let new = args.new_source.as_deref();
    let (mut changes, label, whole) = match op {
        Op::Rename => {
            let sym = args.symbol.as_deref().ok_or("rename needs --symbol (the name to rename)")?;
            let new_name = args.new_name.as_deref().ok_or("rename needs --new-name")?;
            let (changes, label) = match (lang, crate::prose::is_prose(path)) {
                (Some(l), _) => rename::plan_code(original, l, sym, new_name)?,
                (None, Some(markdown)) => rename::plan_prose(original, markdown, sym, new_name)?,
                (None, None) => rename::plan_text(original, sym, new_name)?,
            };
            (changes, label, false)
        }
        _ => match (args.symbol.as_deref(), args.symbols.as_deref()) {
            (Some(_), Some(_)) => return Err("give exactly one of --symbol, --symbols".into()),
            (None, Some(list)) => {
                let l = lang.ok_or("--symbols needs a code file; use a single --symbol on text")?;
                (multi(original, l, op, list, new)?, format!("symbols '{list}'"), false)
            }
            (Some(addr), None) => (single(original, path, lang, op, addr, new)?, label_for(addr), false),
            (None, None) if op == Op::Replace => {
                let text = new.ok_or("replace needs --new-source")?;
                (vec![Change::new(0, original.len(), text)], "whole file".into(), true)
            }
            (None, None) => return Err(format!(
                "{} needs an address: --symbol NAME or --symbol 'rung <text>'",
                args.operation
            )),
        },
    };
    let (updated, ranges) = apply(original, &mut changes)?;
    match lang {
        Some(l) => ast::validate_edited(original, &updated, l, &triples(&changes))
            .map_err(|m| format!("rejected - {m}; original left untouched"))?,
        None => text::validate_structure(path, Some(original), &updated).map_err(|m| format!(
            "edit would corrupt {} - {m}. File NOT modified; fix your replacement and try again.",
            path.display()
        ))?,
    }
    Ok(Plan { updated, label, ranges, whole })
}

fn label_for(addr: &str) -> String {
    match text::classify(addr) {
        Address::Shape(scope, t) => format!("{} '{t}'", scope.tag()),
        Address::Name(n) => format!("symbol '{n}'"),
    }
}

fn single(
    src: &str, path: &Path, lang: Option<LangSpec>, op: Op, addr: &str, new: Option<&str>,
) -> Result<Vec<Change>, String> {
    let sig = significant(path, lang);
    match (text::classify(addr), lang) {
        (Address::Shape(scope, t), _) => {
            let unit = text::resolve(src, path, scope, t)?;
            text::plan(src, op, &unit, new, sig)
        }
        (Address::Name(name), Some(l)) => named(src, l, op, name, new),
        (Address::Name(name), None) => {
            let unit = text::resolve_name(src, path, name)?;
            text::plan(src, op, &unit, new, sig)
        }
    }
}

fn needs<'a>(new: Option<&'a str>, op: &str) -> Result<&'a str, String> {
    new.ok_or_else(|| format!("{op} needs --new-source"))
}

fn named(src: &str, lang: LangSpec, op: Op, addr: &str, new: Option<&str>) -> Result<Vec<Change>, String> {
    let sym = ast::resolve_path(src, lang, addr)?;
    let sig = lang.indent_is_syntax();
    match op {
        Op::Replace => {
            let text = needs(new, "replace")?;
            if text.trim().is_empty() {
                return Ok(vec![Change::cut(delete_span(src, sym.start_byte, sym.end_byte))]);
            }
            let indent = indent_at(src, sym.start_byte);
            Ok(vec![Change::new(sym.start_byte, sym.end_byte, shape_inline(text, indent, sig))])
        }
        Op::Delete => Ok(vec![Change::cut(delete_span(src, sym.start_byte, sym.end_byte))]),
        Op::InsertBefore => insert_before(src, lang, &sym, needs(new, "insert_before")?),
        Op::InsertAfter => insert_after(src, lang, &sym, needs(new, "insert_after")?),
        Op::Rename => Err("rename is handled separately".into()),
    }
}

fn comma_listed(lang: LangSpec, sym: &Symbol) -> bool {
    lang == LangSpec::Rust && sym.kind == SymbolKind::Field
}

fn spans_lines(sym: &Symbol) -> bool {
    sym.end_row > sym.start_row && sym.kind.is_definition()
}

fn insert_before(src: &str, lang: LangSpec, sym: &Symbol, new: &str) -> Result<Vec<Change>, String> {
    let indent = indent_at(src, sym.start_byte).to_string();
    let mut body = shape(new, &indent, lang.indent_is_syntax());
    if body.trim().is_empty() {
        return Err("insert_before needs a non-empty --new-source".into());
    }
    if comma_listed(lang, sym) && !body.trim_end().ends_with(',') {
        body.push(',');
    }
    if !alone_before(src, sym.start_byte) {
        let inline = body.strip_prefix(indent.as_str()).unwrap_or(&body).to_string();
        return Ok(vec![Change::new(sym.start_byte, sym.start_byte, format!("{inline} "))]);
    }
    let at = line_start(src, sym.start_byte);
    let gap = prev_line_is_blank(src, at) || spans_lines(sym);
    Ok(vec![Change::new(at, at, format!("{body}\n{}", if gap { "\n" } else { "" }))])
}

fn insert_after(src: &str, lang: LangSpec, sym: &Symbol, new: &str) -> Result<Vec<Change>, String> {
    let indent = indent_at(src, sym.start_byte).to_string();
    let mut body = shape(new, &indent, lang.indent_is_syntax());
    if body.trim().is_empty() {
        return Err("insert_after needs a non-empty --new-source".into());
    }
    let b = src.as_bytes();
    let end = sym.end_byte;
    let mut probe = end;
    while probe < b.len() && (b[probe] == b' ' || b[probe] == b'\t') {
        probe += 1;
    }
    let terminated = probe < b.len() && (b[probe] == b',' || b[probe] == b';');
    let after = if terminated { probe + 1 } else { end };
    let mut changes = Vec::new();
    if comma_listed(lang, sym) && !terminated {
        changes.push(Change::new(end, end, ","));
    }
    if !line_tail_is_trivia(src, after) {
        let inline = body.strip_prefix(indent.as_str()).unwrap_or(&body).to_string();
        changes.push(Change::new(after, after, format!(" {inline}")));
        return Ok(changes);
    }
    if comma_listed(lang, sym) && b.get(probe) == Some(&b',') && !body.trim_end().ends_with(',') {
        body.push(',');
    }
    let at = line_end(src, after);
    let gap = line_is_blank(src, next_line(src, end)) || spans_lines(sym);
    changes.push(Change::new(at, at, format!("\n{}{body}", if gap { "\n" } else { "" })));
    Ok(changes)
}

fn multi(src: &str, lang: LangSpec, op: Op, list: &str, new: Option<&str>) -> Result<Vec<Change>, String> {
    let mut syms = Vec::new();
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        syms.push(ast::resolve_path(src, lang, name).map_err(|e| format!("{e}. No partial edit applied"))?);
    }
    if syms.is_empty() {
        return Err("symbols list is empty; nothing to edit".into());
    }
    syms.sort_by_key(|s| s.start_byte);
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for s in &syms {
        match spans.last_mut() {
            Some(last) if s.start_byte < last.1 => last.1 = last.1.max(s.end_byte),
            _ => spans.push((s.start_byte, s.end_byte)),
        }
    }
    let replacement = match op {
        Op::Delete => None,
        Op::Replace => Some(needs(new, "replace")?).filter(|t| !t.trim().is_empty()),
        _ => return Err(format!("operation '{}' does not take --symbols (only replace and delete do)", op.name())),
    };
    let mut changes: Vec<Change> = Vec::new();
    for (i, &(s, e)) in spans.iter().enumerate() {
        match (i, replacement) {
            (0, Some(text)) => changes.push(Change::new(s, e, shape_inline(text, indent_at(src, s), lang.indent_is_syntax()))),
            _ => changes.push(Change::cut(delete_span(src, s, e))),
        }
    }
    changes.sort_by_key(|c| c.start);
    let mut merged: Vec<Change> = Vec::new();
    for c in changes {
        match merged.last_mut() {
            Some(last) if c.start < last.end && last.text.is_empty() && c.text.is_empty() => last.end = last.end.max(c.end),
            Some(last) if c.start < last.end => {
                if c.end > last.end {
                    let start = last.end;
                    merged.push(Change::new(start, c.end, c.text));
                }
            }
            _ => merged.push(c),
        }
    }
    Ok(merged)
}

fn report(path: &Path, op: Op, plan: Plan) -> ToolResult {
    let lines = LineIndex::new(&plan.updated);
    let edits: Vec<Value> = plan.ranges.iter().map(|&(s, e)| json!({
        "start_line": lines.row(s),
        "end_line": lines.last_row(s, e),
    })).collect();
    let meta = json!({ "edits": edits });
    if plan.whole {
        let msg = format!("{} whole file in {} ({} lines)", op.verb(), path.display(), line_count(&plan.updated));
        return io::ok(msg, path, Some(meta));
    }
    let head = match op {
        Op::InsertBefore => format!("Inserted before {} in {}", plan.label, path.display()),
        Op::InsertAfter => format!("Inserted after {} in {}", plan.label, path.display()),
        Op::Delete => format!("Deleted {} from {}", plan.label, path.display()),
        _ => format!("{} {} in {}", op.verb(), plan.label, path.display()),
    };
    let body = excerpt(&plan.updated, &plan.ranges);
    let msg = if body.is_empty() { head } else { format!("{head}\n{}", body.trim_end()) };
    io::ok(msg, path, Some(meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    async fn edit(ext: &str, src: &str, args: Value) -> (ToolResult, String) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(format!("f.{ext}"));
        fs::write(&p, src).unwrap();
        let mut args = args;
        args["file_path"] = json!(p.display().to_string());
        let res = run(args).await;
        let after = fs::read_to_string(&p).unwrap();
        (res, after)
    }

    async fn ok(ext: &str, src: &str, args: Value) -> String {
        let (res, after) = edit(ext, src, args).await;
        assert!(!res.is_error, "edit failed: {}", res.output);
        after
    }

    async fn refused(ext: &str, src: &str, args: Value) -> String {
        let (res, after) = edit(ext, src, args).await;
        assert!(res.is_error, "edit should fail, file became: {after}");
        assert_eq!(after, src, "file must stay untouched");
        res.output
    }

    #[tokio::test]
    async fn create_writes_and_validates() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("new/a.rs");
        let res = run(json!({"file_path": p.display().to_string(), "operation": "create", "new_source": "fn main() {}\n"})).await;
        assert!(!res.is_error, "{}", res.output);
        assert_eq!(fs::read_to_string(&p).unwrap(), "fn main() {}\n");
        let again = run(json!({"file_path": p.display().to_string(), "operation": "create", "new_source": "x"})).await;
        assert!(again.is_error && again.output.contains("already exists"));
        let bad = dir.path().join("b.rs");
        let res = run(json!({"file_path": bad.display().to_string(), "operation": "create", "new_source": "fn x( { ;;"})).await;
        assert!(res.is_error && !bad.exists());
        let bad_json = dir.path().join("c.json");
        let res = run(json!({"file_path": bad_json.display().to_string(), "operation": "create", "new_source": "{oops"})).await;
        assert!(res.is_error && !bad_json.exists());
    }

    #[tokio::test]
    async fn replace_symbol_scoped() {
        let out = ok("rs", "fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\n",
            json!({"symbol": "alpha", "new_source": "fn alpha() -> u32 { 99 }"})).await;
        assert_eq!(out, "fn alpha() -> u32 { 99 }\nfn beta() -> u32 { 2 }\n");
    }

    #[tokio::test]
    async fn report_echoes_the_changed_lines() {
        let (res, _) = edit("rs", "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n",
            json!({"symbol": "beta", "new_source": "fn beta() {\n    1;\n}"})).await;
        let body: Vec<&str> = res.output.lines().skip(1).collect();
        assert_eq!(body, vec!["1 | fn alpha() {}", "2 + fn beta() {", "3 +     1;", "4 + }", "5 | fn gamma() {}"]);
        assert_eq!(res.metadata.unwrap()["edits"][0]["start_line"], 2);
    }

    #[tokio::test]
    async fn insert_report_marks_only_new_lines() {
        let (res, _) = edit("rs", "fn alpha() {}\nfn beta() {}\n",
            json!({"operation": "insert_after", "symbol": "alpha", "new_source": "fn mid() {}"})).await;
        let lines: Vec<&str> = res.output.lines().collect();
        assert!(lines[0].starts_with("Inserted after symbol 'alpha' in "), "{}", res.output);
        assert_eq!(&lines[1..], &["1 | fn alpha() {}", "2 + fn mid() {}", "3 | fn beta() {}"]);
    }

    #[tokio::test]
    async fn replace_whole_file_when_no_symbol() {
        let out = ok("rs", "fn old() {}", json!({"new_source": "fn brand_new() -> u32 { 42 }"})).await;
        assert_eq!(out, "fn brand_new() -> u32 { 42 }");
    }

    #[tokio::test]
    async fn whole_file_replace_checks_text_past_the_old_end() {
        let msg = refused("rs", "fn a() {}\n", json!({"new_source": "fn a() {}\nfn b() {}\nfn d() { let x = ; }\n"})).await;
        assert!(msg.contains("line 3"), "{msg}");
    }

    #[tokio::test]
    async fn inserts_are_syntax_checked() {
        refused("rs", "fn alpha() {}\n", json!({"operation": "insert_after", "symbol": "alpha", "new_source": "fn broken( {"})).await;
        refused("rs", "fn alpha() {}\n", json!({"operation": "insert_before", "symbol": "alpha", "new_source": "fn broken( {"})).await;
    }

    #[tokio::test]
    async fn insert_after_lands_on_its_own_line() {
        let out = ok("rs", "fn alpha() {}\n", json!({"operation": "insert_after", "symbol": "alpha", "new_source": "fn beta() {}"})).await;
        assert_eq!(out, "fn alpha() {}\nfn beta() {}\n");
        let out = ok("rs", "fn alpha() {\n    a();\n}\n\nfn omega() {}\n",
            json!({"operation": "insert_after", "symbol": "alpha", "new_source": "fn beta() {\n    b();\n}"})).await;
        assert_eq!(out, "fn alpha() {\n    a();\n}\n\nfn beta() {\n    b();\n}\n\nfn omega() {}\n");
    }

    #[tokio::test]
    async fn insert_after_a_call_goes_after_its_statement() {
        let out = ok("rs", "fn main() {\n    foo();\n    bar();\n}\n",
            json!({"operation": "insert_after", "symbol": "main.call", "new_source": "drop_for(&x);"})).await;
        assert_eq!(out, "fn main() {\n    foo();\n    drop_for(&x);\n    bar();\n}\n");
    }

    #[tokio::test]
    async fn insert_field_mirrors_commas() {
        let src = "struct R {\n    a: u8,\n    b: u8\n}\n";
        assert_eq!(
            ok("rs", src, json!({"operation": "insert_after", "symbol": "R.a", "new_source": "x: u8"})).await,
            "struct R {\n    a: u8,\n    x: u8,\n    b: u8\n}\n"
        );
        assert_eq!(
            ok("rs", src, json!({"operation": "insert_after", "symbol": "R.b", "new_source": "x: u8"})).await,
            "struct R {\n    a: u8,\n    b: u8,\n    x: u8\n}\n"
        );
        assert_eq!(
            ok("rs", src, json!({"operation": "insert_before", "symbol": "R.a", "new_source": "x: u8"})).await,
            "struct R {\n    x: u8,\n    a: u8,\n    b: u8\n}\n"
        );
    }

    #[tokio::test]
    async fn python_inserts_and_replaces_are_reindented() {
        let src = "class A:\n    def foo(self):\n        return 1\n\n    def baz(self):\n        return 3\n";
        assert_eq!(
            ok("py", src, json!({"operation": "insert_after", "symbol": "A.foo", "new_source": "def bar(self):\n    return 2"})).await,
            "class A:\n    def foo(self):\n        return 1\n\n    def bar(self):\n        return 2\n\n    def baz(self):\n        return 3\n"
        );
        assert_eq!(
            ok("py", src, json!({"symbol": "A.foo", "new_source": "    def foo(self):\n        return 2"})).await,
            "class A:\n    def foo(self):\n        return 2\n\n    def baz(self):\n        return 3\n"
        );
    }

    #[tokio::test]
    async fn python_broken_indentation_is_refused() {
        refused("py", "class A:\n    def foo(self):\n        return 1\n",
            json!({"symbol": "A.foo", "new_source": "def foo(self):\nreturn 2"})).await;
    }

    #[tokio::test]
    async fn delete_symbol() {
        assert_eq!(ok("rs", "fn alpha() {}\nfn beta() {}\n", json!({"operation": "delete", "symbol": "alpha"})).await, "fn beta() {}\n");
        assert_eq!(ok("rs", "fn alpha() {}\n\nfn beta() {}\n", json!({"operation": "delete", "symbol": "alpha"})).await, "fn beta() {}\n");
    }

    #[tokio::test]
    async fn delete_takes_attached_docs_decorators_and_exports() {
        assert_eq!(ok("rs", "/// Adds one.\nfn alpha(x: u32) -> u32 { x + 1 }\n\nfn beta() {}\n", json!({"operation": "delete", "symbol": "alpha"})).await, "fn beta() {}\n");
        assert_eq!(ok("py", "@app.route(\"/admin\")\ndef admin():\n    return 1\n\ndef public():\n    return 2\n", json!({"operation": "delete", "symbol": "admin"})).await, "def public():\n    return 2\n");
        assert_eq!(ok("js", "export function a() {}\nfunction b() {}\n", json!({"operation": "delete", "symbol": "a"})).await, "function b() {}\n");
    }

    #[tokio::test]
    async fn go_delete_spares_group_siblings() {
        assert_eq!(
            ok("go", "package main\n\nconst (\n\tRed = iota\n\tGreen\n\tBlue\n)\n\nfunc main() {}\n", json!({"operation": "delete", "symbol": "Red"})).await,
            "package main\n\nconst (\n\tGreen\n\tBlue\n)\n\nfunc main() {}\n"
        );
    }

    #[tokio::test]
    async fn delete_multi() {
        assert_eq!(ok("rs", "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n", json!({"operation": "delete", "symbols": "alpha,beta"})).await, "fn gamma() {}\n");
        assert_eq!(ok("rs", "fn alpha() {}\nfn beta() {}\nfn gamma() {}\nfn delta() {}\n", json!({"operation": "delete", "symbols": "alpha,gamma"})).await, "fn beta() {}\nfn delta() {}\n");
        refused("rs", "fn alpha() {}\nfn beta() {}\n", json!({"operation": "delete", "symbols": "alpha,does_not_exist"})).await;
    }

    #[tokio::test]
    async fn replace_multi_swaps_the_first_and_drops_the_rest() {
        let (res, out) = edit("rs", "fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\nfn gamma() -> u32 { 3 }\n",
            json!({"symbols": "alpha,beta", "new_source": "fn combined() -> u32 { 99 }"})).await;
        assert_eq!(out, "fn combined() -> u32 { 99 }\nfn gamma() -> u32 { 3 }\n");
        assert!(res.output.starts_with("Replaced symbols 'alpha,beta'"), "{}", res.output);
        assert_eq!(
            ok("rs", "fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\nfn gamma() -> u32 { 3 }\n", json!({"symbols": "alpha,gamma", "new_source": "fn x() {}"})).await,
            "fn x() {}\nfn beta() -> u32 { 2 }\n"
        );
    }

    #[tokio::test]
    async fn pinned_names_reach_impls() {
        assert_eq!(ok("rs", "struct Foo;\nimpl Foo { fn x(&self) {} }\n", json!({"operation": "delete", "symbol": "Foo#2"})).await, "struct Foo;\n");
    }

    #[tokio::test]
    async fn otherwise_pins_the_final_else() {
        assert_eq!(
            ok("rs", "fn alpha(x: u32) {\n    if x == 1 { a(); } else if x == 2 { b(); } else { c(); }\n}\n", json!({"symbol": "alpha.when.otherwise#2", "new_source": "else { z(); }"})).await,
            "fn alpha(x: u32) {\n    if x == 1 { a(); } else if x == 2 { b(); } else { z(); }\n}\n"
        );
    }

    #[tokio::test]
    async fn non_ascii_on_the_line_is_safe() {
        assert_eq!(ok("js", "const s = \"café\"; function f() {}\n", json!({"operation": "delete", "symbol": "f"})).await, "const s = \"café\";\n");
    }

    #[tokio::test]
    async fn rename_symbol_skips_comments_and_strings() {
        assert_eq!(
            ok("rs", "fn alpha() {}\n// alpha in comment\nconst S: &str = \"alpha in string\";\nfn beta() { alpha() }\n", json!({"operation": "rename", "symbol": "alpha", "new_name": "renamed_fn"})).await,
            "fn renamed_fn() {}\n// alpha in comment\nconst S: &str = \"alpha in string\";\nfn beta() { renamed_fn() }\n"
        );
    }

    #[tokio::test]
    async fn plain_name_replace_on_text() {
        assert_eq!(ok("md", "# heading\n\ntext about hello world\n", json!({"symbol": "hello", "new_source": "salut"})).await, "# heading\n\ntext about salut world\n");
    }

    #[tokio::test]
    async fn shape_edit_on_code_is_reparsed() {
        assert_eq!(ok("rs", "fn alpha() {}\n", json!({"symbol": "token alpha", "new_source": "beta"})).await, "fn beta() {}\n");
        refused("rs", "fn beta() {}\n", json!({"symbol": "statement fn beta", "new_source": "this is not rust (("})).await;
    }

    #[tokio::test]
    async fn imports_symbol_replace() {
        assert_eq!(
            ok("rs", "use std::fs;\nuse std::io;\n\nfn alpha() {}\n", json!({"symbol": "imports", "new_source": "use std::path::PathBuf;\nuse std::collections::HashMap;"})).await,
            "use std::path::PathBuf;\nuse std::collections::HashMap;\n\nfn alpha() {}\n"
        );
    }

    #[tokio::test]
    async fn struct_fields() {
        let src = "struct Record {\n    ts: u64,\n    c_us: u64,\n    reference: Option<String>,\n}\n";
        assert_eq!(ok("rs", src, json!({"symbol": "Record.reference", "new_source": "reference: Option<u8>"})).await,
            "struct Record {\n    ts: u64,\n    c_us: u64,\n    reference: Option<u8>,\n}\n");
        assert_eq!(ok("rs", src, json!({"operation": "delete", "symbol": "Record.ts"})).await,
            "struct Record {\n    c_us: u64,\n    reference: Option<String>,\n}\n");
    }

    #[tokio::test]
    async fn delete_ignores_unrelated_preexisting_error() {
        let src = "pub const PRODUCT_NAME: &str = \"x\";\n\nunsafe extern \"C\" {\n    #[link_name = \"getuid\"]\n    safe fn getuid() -> u32;\n}\n";
        let out = ok("rs", src, json!({"operation": "delete", "symbol": "PRODUCT_NAME"})).await;
        assert!(!out.contains("PRODUCT_NAME"), "{out}");
    }

    #[tokio::test]
    async fn prose_rename_follows_forms_and_scope() {
        let src = "# Groves\n\nA grove keeps a stamp.\n\n## Old\n\nThe groves' keeper.\n";
        let (res, out) = edit("md", src, json!({"operation": "rename", "symbol": "grove", "new_name": "orchard"})).await;
        assert!(!res.is_error, "{}", res.output);
        assert_eq!(out, "# Orchards\n\nAn orchard keeps a stamp.\n\n## Old\n\nThe orchards' keeper.\n");
        assert!(res.output.contains("(3 occurrence(s): Groves ×1, grove ×1, groves' ×1)"), "{}", res.output);
        let scoped = ok("md", src, json!({"operation": "rename", "symbol": "Old.grove", "new_name": "orchard"})).await;
        assert_eq!(scoped, "# Groves\n\nA grove keeps a stamp.\n\n## Old\n\nThe orchards' keeper.\n");
    }

    #[tokio::test]
    async fn rename_across_docs_when_no_code_defines_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.md"), "Each grove is small.\n").unwrap();
        fs::write(dir.path().join("b.txt"), "Groves grow.\n").unwrap();
        fs::write(dir.path().join("c.rs"), "fn grove() {}\n").unwrap();
        let res = run(json!({"file_path": dir.path().join("*.md").display().to_string(), "operation": "rename", "symbol": "grove", "new_name": "orchard"})).await;
        assert!(!res.is_error, "{}", res.output);
        assert_eq!(fs::read_to_string(dir.path().join("a.md")).unwrap(), "Each orchard is small.\n");
        let res = run(json!({"file_path": dir.path().display().to_string(), "operation": "rename", "symbol": "grove", "new_name": "orchard"})).await;
        assert!(!res.is_error, "{}", res.output);
        assert_eq!(fs::read_to_string(dir.path().join("c.rs")).unwrap(), "fn orchard() {}\n");
        assert_eq!(fs::read_to_string(dir.path().join("b.txt")).unwrap(), "Groves grow.\n");
    }

    #[tokio::test]
    async fn writes_refuse_globs() {
        let res = run(json!({"file_path": "/nowhere/*.rs", "symbol": "a", "new_source": "x"})).await;
        assert!(res.is_error && res.output.contains("globs are for read, rename and rewrite"), "{}", res.output);
    }

    #[tokio::test]
    async fn rename_across_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("shapes.rs"), "pub struct Square;\n").unwrap();
        fs::write(dir.path().join("main.rs"), "use crate::shapes::Square;\nfn main() { let _s = Square; }\n").unwrap();
        let res = run(json!({"file_path": dir.path().display().to_string(), "operation": "rename", "symbol": "Square", "new_name": "Box2"})).await;
        assert!(!res.is_error, "{}", res.output);
        assert!(res.output.starts_with("Renamed 'Square' to 'Box2' (3 occurrence(s) across 2 files)"), "{}", res.output);
        assert_eq!(fs::read_to_string(dir.path().join("shapes.rs")).unwrap(), "pub struct Box2;\n");
        assert_eq!(fs::read_to_string(dir.path().join("main.rs")).unwrap(), "use crate::shapes::Box2;\nfn main() { let _s = Box2; }\n");
    }
}
