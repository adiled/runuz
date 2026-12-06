const EXCERPT_CONTEXT: usize = 1;
const EXCERPT_HEAD: usize = 12;
const EXCERPT_TAIL: usize = 4;
const EXCERPT_BUDGET: usize = 80;

pub(crate) struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    pub(crate) fn new(source: &str) -> Self {
        let mut starts = vec![0];
        for (i, b) in source.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        Self { starts }
    }

    pub(crate) fn row(&self, byte: usize) -> usize {
        match self.starts.binary_search(&byte) {
            Ok(i) => i + 1,
            Err(i) => i,
        }
    }

    pub(crate) fn col(&self, byte: usize) -> usize {
        byte - self.starts[self.row(byte) - 1] + 1
    }

    pub(crate) fn last_row(&self, start: usize, end: usize) -> usize {
        if end > start { self.row(end - 1) } else { self.row(start) }
    }
}

pub(crate) fn numbered(source: &str, start: usize, end: usize, ctx: usize) -> String {
    let idx = LineIndex::new(source);
    let total = idx.row(source.len().saturating_sub(1)).max(1);
    let a = idx.row(start.min(source.len()));
    let b = idx.last_row(start, end.min(source.len()));
    let lo = a.saturating_sub(ctx).max(1);
    let hi = (b + ctx).min(total);
    let width = hi.to_string().len();
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out = String::new();
    for row in lo..=hi {
        let text = lines.get(row - 1).copied().unwrap_or("");
        out.push_str(format!("{row:>width$} | {text}").trim_end());
        out.push('\n');
    }
    out
}

pub(crate) fn line_start(s: &str, i: usize) -> usize {
    s.as_bytes()[..i].iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1)
}

pub(crate) fn line_end(s: &str, i: usize) -> usize {
    s.as_bytes()[i..].iter().position(|&b| b == b'\n').map_or(s.len(), |p| i + p)
}

pub(crate) fn next_line(s: &str, i: usize) -> usize {
    let e = line_end(s, i);
    if e < s.len() { e + 1 } else { e }
}

fn is_space(b: u8) -> bool {
    b == b' ' || b == b'\t' || b == b'\r'
}

pub(crate) fn alone_before(s: &str, i: usize) -> bool {
    s.as_bytes()[line_start(s, i)..i].iter().all(|&b| is_space(b))
}

pub(crate) fn blank_after(s: &str, i: usize) -> bool {
    s.as_bytes()[i..line_end(s, i)].iter().all(|&b| is_space(b))
}

pub(crate) fn indent_at(s: &str, i: usize) -> &str {
    let start = line_start(s, i);
    let b = s.as_bytes();
    let mut j = start;
    while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
        j += 1;
    }
    &s[start..j]
}

pub(crate) fn line_is_blank(s: &str, start: usize) -> bool {
    start < s.len() && blank_after(s, start)
}

pub(crate) fn prev_line_is_blank(s: &str, start: usize) -> bool {
    start > 0 && blank_after(s, line_start(s, start - 1))
}

fn leading_ws(line: &str) -> &str {
    let n = line.len() - line.trim_start_matches([' ', '\t']).len();
    &line[..n]
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn common_prefix<'a>(a: &'a str, b: &str) -> &'a str {
    let n = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    &a[..n]
}

pub(crate) fn trim_blank_edges(text: &str) -> &str {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if line.ends_with('\n') && is_blank(line) {
            start += line.len();
        } else {
            break;
        }
    }
    let body = &text[start..];
    let mut end = body.len();
    loop {
        let trimmed = body[..end].trim_end_matches(['\n', '\r']);
        match trimmed.rfind('\n') {
            Some(p) if is_blank(&trimmed[p + 1..]) => end = p,
            _ => {
                end = trimmed.len();
                break;
            }
        }
    }
    let out = &body[..end];
    if is_blank(out) { "" } else { out }
}

pub(crate) fn shape(text: &str, indent: &str, significant: bool) -> String {
    let body = trim_blank_edges(text);
    let lines: Vec<&str> = body.split('\n').collect();
    let rest: Vec<&str> = lines.iter().skip(1).copied().filter(|l| !is_blank(l)).collect();
    let legacy = !significant
        && !indent.is_empty()
        && !rest.is_empty()
        && leading_ws(lines[0]).is_empty()
        && rest.iter().all(|l| l.starts_with(indent))
        && rest.last().is_some_and(|l| leading_ws(l) == indent);
    let owned: Vec<&str> = lines.iter().enumerate().map(|(i, l)| {
        if legacy && i > 0 && !is_blank(l) { &l[indent.len()..] } else { *l }
    }).collect();
    let mut common: Option<&str> = None;
    for l in owned.iter().filter(|l| !is_blank(l)) {
        let lead = leading_ws(l);
        common = Some(match common {
            None => lead,
            Some(c) => common_prefix(c, lead),
        });
    }
    let cut = common.map_or(0, str::len);
    owned.iter().map(|l| {
        if is_blank(l) { String::new() } else { format!("{indent}{}", &l[cut..]) }
    }).collect::<Vec<_>>().join("\n")
}

pub(crate) fn shape_inline(text: &str, indent: &str, significant: bool) -> String {
    let shaped = shape(text, indent, significant);
    shaped.strip_prefix(indent).map(str::to_string).unwrap_or(shaped)
}

pub(crate) fn excerpt(result: &str, ranges: &[(usize, usize)]) -> String {
    if ranges.is_empty() {
        return String::new();
    }
    let idx = LineIndex::new(result);
    let total = idx.row(result.len().saturating_sub(1)).max(1);
    let bytes = result.as_bytes();
    let mut spans: Vec<(usize, usize, bool)> = ranges.iter().map(|&(s, e)| {
        let mut s = s;
        while s < e && bytes[s] == b'\n' {
            s += 1;
        }
        let a = idx.row(s.min(result.len()));
        let b = if e > s { idx.last_row(s, e) } else { a };
        (a, b, e > s)
    }).collect();
    spans.sort();
    let mut windows: Vec<(usize, usize)> = Vec::new();
    for &(a, b, _) in &spans {
        let lo = a.saturating_sub(EXCERPT_CONTEXT).max(1);
        let hi = (b + EXCERPT_CONTEXT).min(total);
        match windows.last_mut() {
            Some(w) if lo <= w.1 + 1 => w.1 = w.1.max(hi),
            _ => windows.push((lo, hi)),
        }
    }
    let lines: Vec<&str> = result.split('\n').collect();
    let width = total.to_string().len();
    let changed = |row: usize| spans.iter().any(|&(a, b, nonempty)| nonempty && row >= a && row <= b);
    let mut out = String::new();
    let mut budget = EXCERPT_BUDGET;
    for (wi, &(lo, hi)) in windows.iter().enumerate() {
        if budget == 0 {
            out.push_str(&format!("{:>width$}   ({} more region(s))\n", "…", windows.len() - wi));
            break;
        }
        if wi > 0 {
            out.push_str(&format!("{:>width$}\n", "…"));
        }
        let rows: Vec<usize> = (lo..=hi).collect();
        let keep: Vec<usize> = if rows.len() > EXCERPT_HEAD + EXCERPT_TAIL + 1 {
            let mut k: Vec<usize> = rows[..EXCERPT_HEAD].to_vec();
            k.push(0);
            k.extend_from_slice(&rows[rows.len() - EXCERPT_TAIL..]);
            k
        } else {
            rows
        };
        for row in keep {
            if row == 0 {
                out.push_str(&format!("{:>width$}   ({} lines elided)\n", "…", hi - lo + 1 - EXCERPT_HEAD - EXCERPT_TAIL));
                continue;
            }
            let text = lines.get(row - 1).copied().unwrap_or("");
            let mark = if changed(row) { '+' } else { '|' };
            out.push_str(format!("{row:>width$} {mark} {text}").trim_end());
            out.push('\n');
            budget = budget.saturating_sub(1);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_cols() {
        let s = "ab\ncd\n\nef";
        let idx = LineIndex::new(s);
        assert_eq!(idx.row(0), 1);
        assert_eq!(idx.row(3), 2);
        assert_eq!(idx.row(6), 3);
        assert_eq!(idx.row(7), 4);
        assert_eq!(idx.col(4), 2);
    }

    #[test]
    fn shape_dedents_and_reindents() {
        assert_eq!(shape("    def f(self):\n        return 1", "    ", true), "    def f(self):\n        return 1");
        assert_eq!(shape("def f(self):\n    return 1\n", "    ", true), "    def f(self):\n        return 1");
        assert_eq!(shape("\n\nfn a() {\n\n    x();\n}\n\n", "\t", false), "\tfn a() {\n\n\t    x();\n\t}");
    }

    #[test]
    fn shape_accepts_legacy_first_line_bare() {
        let legacy = "pub fn f(&self) {\n        self.x();\n    }";
        assert_eq!(shape(legacy, "    ", false), "    pub fn f(&self) {\n        self.x();\n    }");
    }

    #[test]
    fn shape_inline_drops_first_indent() {
        assert_eq!(shape_inline("fn a() {\n    b();\n}", "    ", false), "fn a() {\n        b();\n    }");
    }

    #[test]
    fn numbered_shows_whole_lines() {
        let s = "a\n  bb\nc\n";
        assert_eq!(numbered(s, 4, 6, 0), "2 |   bb\n");
        assert_eq!(numbered(s, 4, 6, 1), "1 | a\n2 |   bb\n3 | c\n");
    }

    #[test]
    fn excerpt_marks_changed_rows() {
        let s = "a\nb\nc\nd\n";
        let out = excerpt(s, &[(2, 4)]);
        assert_eq!(out, "1 | a\n2 + b\n3 | c\n");
    }

    #[test]
    fn excerpt_for_a_deletion_point_shows_context() {
        let s = "a\nb\nc\n";
        let out = excerpt(s, &[(2, 2)]);
        assert_eq!(out, "1 | a\n2 | b\n3 | c\n");
    }
}
