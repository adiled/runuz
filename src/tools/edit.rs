use crate::layout::{alone_before, blank_after, line_end, line_is_blank, line_start, next_line, prev_line_is_blank};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Replace,
    InsertBefore,
    InsertAfter,
    Delete,
    Rename,
}

impl Op {
    pub(crate) fn parse(raw: &str) -> Result<Op, String> {
        match raw {
            "replace" => Ok(Op::Replace),
            "insert_before" => Ok(Op::InsertBefore),
            "insert_after" => Ok(Op::InsertAfter),
            "delete" => Ok(Op::Delete),
            "rename" => Ok(Op::Rename),
            other => Err(format!(
                "unknown operation '{other}' - pick one of: create, replace, insert_before, insert_after, delete, rename"
            )),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Op::Replace => "replace",
            Op::InsertBefore => "insert_before",
            Op::InsertAfter => "insert_after",
            Op::Delete => "delete",
            Op::Rename => "rename",
        }
    }

    pub(crate) fn verb(self) -> &'static str {
        match self {
            Op::Replace => "Replaced",
            Op::InsertBefore | Op::InsertAfter => "Inserted",
            Op::Delete => "Deleted",
            Op::Rename => "Renamed",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Change {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Change {
    pub(crate) fn new(start: usize, end: usize, text: impl Into<String>) -> Self {
        Self { start, end, text: text.into() }
    }

    pub(crate) fn cut(span: (usize, usize)) -> Self {
        Self::new(span.0, span.1, "")
    }
}

pub(crate) fn apply(source: &str, changes: &mut [Change]) -> Result<(String, Vec<(usize, usize)>), String> {
    changes.sort_by_key(|c| (c.start, c.end));
    for pair in changes.windows(2) {
        if pair[1].start < pair[0].end {
            return Err("internal: overlapping edits; nothing written".into());
        }
    }
    let mut out = String::with_capacity(source.len());
    let mut ranges = Vec::with_capacity(changes.len());
    let mut cursor = 0;
    for c in changes.iter() {
        out.push_str(&source[cursor..c.start]);
        let at = out.len();
        out.push_str(&c.text);
        ranges.push((at, out.len()));
        cursor = c.end;
    }
    out.push_str(&source[cursor..]);
    Ok((out, ranges))
}

pub(crate) fn triples(changes: &[Change]) -> Vec<(usize, usize, usize)> {
    changes.iter().map(|c| (c.start, c.end, c.text.len())).collect()
}

pub(crate) fn line_tail_is_trivia(s: &str, i: usize) -> bool {
    let rest = s[i..line_end(s, i)].trim_start_matches([' ', '\t', '\r']);
    rest.is_empty() || rest.starts_with("//") || rest.starts_with('#')
}

fn is_closer_line(s: &str, i: usize) -> bool {
    i >= s.len() || s[i..line_end(s, i)].trim_start().starts_with(['}', ')', ']'])
}

pub(crate) fn delete_span(s: &str, start: usize, end: usize) -> (usize, usize) {
    let b = s.as_bytes();
    let mut end = end;
    let mut probe = end;
    while probe < b.len() && (b[probe] == b' ' || b[probe] == b'\t') {
        probe += 1;
    }
    if probe < b.len() && (b[probe] == b',' || b[probe] == b';') && line_tail_is_trivia(s, probe + 1) {
        end = probe + 1;
    }
    if !alone_before(s, start) {
        if blank_after(s, end) {
            let mut st = start;
            while st > 0 && (b[st - 1] == b' ' || b[st - 1] == b'\t') {
                st -= 1;
            }
            return (st, end);
        }
        let mut en = end;
        while en < b.len() && (b[en] == b' ' || b[en] == b'\t') {
            en += 1;
        }
        return (start, en);
    }
    if !line_tail_is_trivia(s, end) {
        let mut en = end;
        while en < b.len() && (b[en] == b' ' || b[en] == b'\t') {
            en += 1;
        }
        return (start, en);
    }
    let mut st = line_start(s, start);
    let mut en = next_line(s, end);
    while line_is_blank(s, en) {
        en = next_line(s, en);
    }
    if is_closer_line(s, en) {
        while prev_line_is_blank(s, st) {
            st = line_start(s, st - 1);
        }
    }
    (st, en)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(s: &str, unit: &str) -> String {
        let a = s.find(unit).unwrap();
        let (x, y) = delete_span(s, a, a + unit.len());
        format!("{}{}", &s[..x], &s[y..])
    }

    #[test]
    fn deletes_whole_lines_and_one_side_of_blank_space() {
        assert_eq!(cut("fn x() {}\n\nfn a() {}\n\nfn b() {}\n", "fn a() {}"), "fn x() {}\n\nfn b() {}\n");
        assert_eq!(cut("impl X {\n    fn a() {}\n\n    fn b() {}\n}\n", "fn b() {}"), "impl X {\n    fn a() {}\n}\n");
    }

    #[test]
    fn deletes_field_with_terminator_and_trailing_comment() {
        assert_eq!(cut("struct R {\n    a: u8, // first\n    b: u8,\n}\n", "a: u8"), "struct R {\n    b: u8,\n}\n");
    }

    #[test]
    fn keeps_line_shared_with_a_sibling() {
        assert_eq!(cut("fn alpha() {} fn beta() {}\nfn gamma() {}\n", "fn beta() {}"), "fn alpha() {}\nfn gamma() {}\n");
        assert_eq!(cut("fn alpha() {} fn beta() {}\nfn gamma() {}\n", "fn alpha() {}"), "fn beta() {}\nfn gamma() {}\n");
    }

    #[test]
    fn apply_reports_result_ranges() {
        let mut cs = vec![Change::new(4, 5, "XYZ"), Change::new(0, 1, "")];
        let (out, ranges) = apply("abcdefg", &mut cs).unwrap();
        assert_eq!(out, "bcdXYZfg");
        assert_eq!(ranges, vec![(0, 0), (3, 6)]);
    }
}
