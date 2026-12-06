use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::ast::split_pin;
use crate::layout::{line_end, next_line, LineIndex};

pub(crate) const ALIASES: &[&str] = &["paragraph", "sentence", "item", "code", "table", "heading"];

const TITLES: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "no", "fig", "figs", "eq", "vol", "pp",
    "ch", "sec", "ref", "dept", "est", "gen", "gov", "lt", "col", "sgt", "capt", "rev", "jan", "feb",
    "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "e.g", "i.e", "cf", "a.m",
    "p.m", "u.s", "u.k", "ph.d", "approx",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockKind {
    Paragraph,
    Item,
    Code,
    Table,
    Heading,
}

#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub kind: BlockKind,
    pub start: usize,
    pub end: usize,
    pub text_start: usize,
    pub marker: String,
    pub sentences: Vec<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub(crate) struct Section {
    pub title: String,
    pub level: usize,
    pub start: usize,
    pub heading_end: usize,
    pub end: usize,
}

pub(crate) struct Doc {
    pub sections: Vec<Section>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Found {
    Lines(usize, usize),
    Item { span: (usize, usize), marker: String },
    Sentence { span: (usize, usize), block: (usize, usize), text_start: usize },
}

impl Found {
    pub(crate) fn span(&self) -> (usize, usize) {
        match self {
            Found::Lines(s, e) => (*s, *e),
            Found::Item { span, .. } | Found::Sentence { span, .. } => *span,
        }
    }
}

pub(crate) fn is_prose(path: &Path) -> Option<bool> {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" | "mdx" => Some(true),
        "txt" | "text" | "rst" | "adoc" => Some(false),
        _ => None,
    }
}

fn heading(line: &str) -> Option<(usize, String)> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
        return None;
    }
    Some((level, rest.trim().trim_end_matches('#').trim().to_string()))
}

fn cached(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

fn list_marker(line: &str) -> Option<(String, usize)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let c = cached(&RE, r"^(\s*)([-*+]|\d{1,9}[.)])(\s+)\S").captures(line)?;
    let prefix = c[1].len() + c[2].len() + c[3].len();
    Some((format!("{}{}{}", &c[1], &c[2], &c[3]), prefix))
}

pub(crate) fn parse(src: &str, markdown: bool) -> Doc {
    let mut blocks: Vec<Block> = Vec::new();
    let mut heads: Vec<(usize, usize, String, usize)> = Vec::new();
    let mut cur: Option<Block> = None;
    let mut fence: Option<(usize, String)> = None;
    let mut i = 0;
    let flush = |cur: &mut Option<Block>, blocks: &mut Vec<Block>| {
        if let Some(b) = cur.take() {
            blocks.push(b);
        }
    };
    while i < src.len() {
        let le = line_end(src, i);
        let next = next_line(src, i).max(le);
        let line = &src[i..le];
        let t = line.trim_start();
        if let Some((fs, mark)) = &fence {
            if t.starts_with(mark.as_str()) {
                blocks.push(Block { kind: BlockKind::Code, start: *fs, end: next, text_start: *fs, marker: String::new(), sentences: vec![] });
                fence = None;
            }
            i = next;
            continue;
        }
        if markdown && (t.starts_with("```") || t.starts_with("~~~")) {
            flush(&mut cur, &mut blocks);
            fence = Some((i, t[..3].to_string()));
            i = next;
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut cur, &mut blocks);
            i = next;
            continue;
        }
        if markdown {
            if let Some((level, title)) = heading(line) {
                flush(&mut cur, &mut blocks);
                blocks.push(Block { kind: BlockKind::Heading, start: i, end: next, text_start: i, marker: String::new(), sentences: vec![] });
                heads.push((i, next, title, level));
                i = next;
                continue;
            }
            if t.starts_with('|') {
                match &mut cur {
                    Some(b) if b.kind == BlockKind::Table => b.end = next,
                    _ => {
                        flush(&mut cur, &mut blocks);
                        cur = Some(Block { kind: BlockKind::Table, start: i, end: next, text_start: i, marker: String::new(), sentences: vec![] });
                    }
                }
                i = next;
                continue;
            }
        }
        if let Some((marker, prefix)) = list_marker(line) {
            flush(&mut cur, &mut blocks);
            cur = Some(Block { kind: BlockKind::Item, start: i, end: next, text_start: i + prefix, marker, sentences: vec![] });
        } else {
            match &mut cur {
                Some(b) if b.kind != BlockKind::Table => b.end = next,
                _ => {
                    flush(&mut cur, &mut blocks);
                    let lead = line.len() - t.len();
                    cur = Some(Block { kind: BlockKind::Paragraph, start: i, end: next, text_start: i + lead, marker: String::new(), sentences: vec![] });
                }
            }
        }
        i = next;
    }
    flush(&mut cur, &mut blocks);
    if let Some((fs, _)) = fence {
        blocks.push(Block { kind: BlockKind::Code, start: fs, end: src.len(), text_start: fs, marker: String::new(), sentences: vec![] });
    }
    for b in blocks.iter_mut().filter(|b| matches!(b.kind, BlockKind::Paragraph | BlockKind::Item)) {
        let content_end = src[..b.end].trim_end().len().max(b.text_start);
        b.sentences = sentences(src, b.text_start, content_end);
    }
    let mut sections = Vec::new();
    for (k, (start, heading_end, title, level)) in heads.iter().enumerate() {
        let end = heads[k + 1..].iter().find(|h| h.3 <= *level).map(|h| h.0).unwrap_or(src.len());
        sections.push(Section { title: title.clone(), level: *level, start: *start, heading_end: *heading_end, end });
    }
    Doc { sections, blocks }
}

fn word_before(src: &str, dot: usize) -> &str {
    let head = &src[..dot];
    let start = head
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '.'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    &head[start..]
}

fn is_title(word: &str) -> bool {
    let w = word.to_lowercase();
    if TITLES.contains(&w.as_str()) {
        return true;
    }
    let mut chars = word.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return c.is_uppercase();
    }
    w.contains('.') && w.split('.').all(|p| !p.is_empty() && p.len() <= 2 && p.chars().all(char::is_alphabetic))
}

pub(crate) fn sentences(src: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = src[start..end].char_indices().map(|(i, c)| (start + i, c)).collect();
    let mut out = Vec::new();
    let mut s: Option<usize> = None;
    let mut in_code = false;
    let mut k = 0;
    while k < chars.len() {
        let (pos, c) = chars[k];
        if s.is_none() {
            if c.is_whitespace() {
                k += 1;
                continue;
            }
            s = Some(pos);
        }
        if c == '`' {
            in_code = !in_code;
            k += 1;
            continue;
        }
        if in_code || !matches!(c, '.' | '!' | '?' | '…') {
            k += 1;
            continue;
        }
        let mut j = k + 1;
        while j < chars.len() && matches!(chars[j].1, '.' | '!' | '?' | '…' | '"' | '\'' | '”' | '’' | ')' | ']' | '*' | '_') {
            j += 1;
        }
        let cut = if j < chars.len() { chars[j].0 } else { end };
        if j < chars.len() && !chars[j].1.is_whitespace() {
            k = j;
            continue;
        }
        let mut n = j;
        while n < chars.len() && chars[n].1.is_whitespace() {
            n += 1;
        }
        let boundary = match chars.get(n) {
            None => true,
            Some(&(_, next)) => !next.is_lowercase() && !(c == '.' && j == k + 1 && is_title(word_before(src, pos))),
        };
        if boundary {
            out.push((s.unwrap_or(pos), cut));
            s = None;
            k = n;
            continue;
        }
        k = j;
    }
    if let Some(st) = s {
        let tail = src[st..end].trim_end().len();
        if tail > 0 {
            out.push((st, st + tail));
        }
    }
    out
}

fn alias(seg: &str) -> Option<(&str, Option<usize>)> {
    let (name, pin) = split_pin(seg);
    ALIASES.contains(&name).then_some((name, pin))
}

fn inside(span: (usize, usize), scope: (usize, usize)) -> bool {
    span.0 >= scope.0 && span.1 <= scope.1
}

fn kind_of(alias: &str) -> Option<BlockKind> {
    match alias {
        "paragraph" => Some(BlockKind::Paragraph),
        "item" => Some(BlockKind::Item),
        "code" => Some(BlockKind::Code),
        "table" => Some(BlockKind::Table),
        _ => None,
    }
}

fn pick_alias(doc: &Doc, scope: (usize, usize), section: Option<&Section>, name: &str, pin: Option<usize>, at: &str) -> Result<Found, String> {
    let n = pin.unwrap_or(1);
    if name == "heading" {
        let sec = section.ok_or_else(|| "heading needs a section before it, as in Setup.heading".to_string())?;
        return Ok(Found::Lines(sec.start, sec.heading_end));
    }
    if name == "sentence" {
        let all: Vec<(&Block, (usize, usize))> = doc.blocks.iter()
            .filter(|b| inside((b.start, b.end), scope) || (b.start <= scope.0 && scope.1 <= b.end))
            .flat_map(|b| b.sentences.iter().filter(|s| inside(**s, scope)).map(move |s| (b, *s)))
            .collect();
        let (b, span) = all.get(n - 1).copied().ok_or_else(|| format!("sentence#{n} is out of range; {at} has {} sentence(s)", all.len()))?;
        return Ok(Found::Sentence { span, block: (b.start, b.end), text_start: b.text_start });
    }
    let kind = kind_of(name).ok_or_else(|| format!("'{name}' is not a prose unit"))?;
    let all: Vec<&Block> = doc.blocks.iter().filter(|b| b.kind == kind && inside((b.start, b.end), scope)).collect();
    let b = all.get(n - 1).ok_or_else(|| format!("{name}#{n} is out of range; {at} has {} {name}(s)", all.len()))?;
    Ok(match kind {
        BlockKind::Item => Found::Item { span: (b.start, b.end), marker: b.marker.clone() },
        _ => Found::Lines(b.start, b.end),
    })
}

pub(crate) fn resolve(src: &str, markdown: bool, addr: &str) -> Result<Option<Found>, String> {
    let doc = parse(src, markdown);
    let segs: Vec<&str> = addr.split('.').collect();
    let mut scope = (0, src.len());
    let mut section: Option<&Section> = None;
    let mut found: Option<Found> = None;
    let mut walked: Vec<String> = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let at = if walked.is_empty() { "the file".to_string() } else { walked.join(".") };
        if let Some((name, pin)) = alias(segs[i]) {
            let f = pick_alias(&doc, scope, section, name, pin, &at)?;
            scope = f.span();
            found = Some(f);
            walked.push(segs[i].to_string());
            section = None;
            i += 1;
            continue;
        }
        let mut hit: Option<(usize, Vec<&Section>, Option<usize>, String)> = None;
        for j in (i + 1..=segs.len()).rev() {
            let joined = segs[i..j].join(".");
            let (base, pin) = split_pin(&joined);
            let within = |s: &&Section| inside((s.start, s.end), scope) && section.is_none_or(|p| p.start != s.start);
            let mut cands: Vec<&Section> = doc.sections.iter().filter(within).filter(|s| s.title == base).collect();
            if cands.is_empty() {
                cands = doc.sections.iter().filter(within).filter(|s| s.title.eq_ignore_ascii_case(base)).collect();
            }
            if !cands.is_empty() {
                hit = Some((j, cands, pin, base.to_string()));
                break;
            }
        }
        let Some((j, cands, pin, base)) = hit else {
            if i == 0 {
                return Ok(None);
            }
            let titles: Vec<String> = doc.sections.iter()
                .filter(|s| inside((s.start, s.end), scope) && section.is_none_or(|p| p.start != s.start))
                .map(|s| s.title.clone())
                .collect();
            return Err(format!(
                "'{}' is neither a heading nor a prose unit inside {at}. Headings there: {}. Units: {}",
                segs[i], if titles.is_empty() { "(none)".into() } else { titles.join(", ") }, ALIASES.join(", ")
            ));
        };
        let lines = LineIndex::new(src);
        let listing = |c: &[&Section]| c.iter().enumerate()
            .map(|(k, s)| format!("{base}#{} = {} L{}", k + 1, "#".repeat(s.level), lines.row(s.start)))
            .collect::<Vec<_>>().join(", ");
        let sec = match pin {
            Some(n) => *cands.get(n - 1).ok_or_else(|| format!("'{base}' has {} heading(s); #{n} is out of range: {}", cands.len(), listing(&cands)))?,
            None if cands.len() == 1 => cands[0],
            None => return Err(format!("heading '{base}' is ambiguous: {}. Pin one with #N", listing(&cands))),
        };
        scope = (sec.start, sec.end);
        section = Some(sec);
        found = Some(Found::Lines(sec.start, sec.end));
        walked.push(segs[i..j].join("."));
        i = j;
    }
    Ok(found)
}

pub(crate) fn outline(src: &str, markdown: bool) -> String {
    let doc = parse(src, markdown);
    let lines = LineIndex::new(src);
    let count = |scope: (usize, usize), kind: BlockKind| doc.blocks.iter().filter(|b| b.kind == kind && inside((b.start, b.end), scope)).count();
    let sentences = |scope: (usize, usize)| doc.blocks.iter().filter(|b| inside((b.start, b.end), scope)).map(|b| b.sentences.len()).sum::<usize>();
    let tally = |scope: (usize, usize)| {
        let mut parts = Vec::new();
        for (kind, word) in [(BlockKind::Paragraph, "paragraph"), (BlockKind::Item, "item"), (BlockKind::Code, "code block"), (BlockKind::Table, "table")] {
            let n = count(scope, kind);
            if n > 0 {
                parts.push(format!("{n} {word}{}", if n == 1 { "" } else { "s" }));
            }
        }
        let n = sentences(scope);
        if n > 0 {
            parts.push(format!("{n} sentence{}", if n == 1 { "" } else { "s" }));
        }
        parts.join(", ")
    };
    let mut out = format!("[prose - {}]\n\noutline:\n", tally((0, src.len())));
    if doc.sections.is_empty() {
        for (k, b) in doc.blocks.iter().filter(|b| b.kind == BlockKind::Paragraph).enumerate().take(50) {
            let first: String = src[b.text_start..b.end].split_whitespace().take(8).collect::<Vec<_>>().join(" ");
            out.push_str(&format!(
                "paragraph#{} L{}-L{} ({} sentence(s)) {first}…\n",
                k + 1, lines.row(b.start), lines.last_row(b.start, b.end), b.sentences.len()
            ));
        }
        return out;
    }
    for s in &doc.sections {
        let rows = format!("L{}-L{}", lines.row(s.start), lines.last_row(s.start, s.end));
        let body = tally((s.heading_end, s.end));
        out.push_str(&format!(
            "{}section {} {rows}{}\n",
            "  ".repeat(s.level.saturating_sub(1)), s.title, if body.is_empty() { String::new() } else { format!("  {body}") }
        ));
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Base,
    Plural,
    Possessive,
    PluralPossessive,
    Past,
    Participle,
    Gerund,
}

const IRREGULAR_PLURALS: &[(&str, &str)] = &[
    ("child", "children"), ("person", "people"), ("man", "men"), ("woman", "women"), ("mouse", "mice"),
    ("foot", "feet"), ("tooth", "teeth"), ("goose", "geese"), ("datum", "data"), ("criterion", "criteria"),
    ("analysis", "analyses"), ("leaf", "leaves"), ("life", "lives"), ("knife", "knives"), ("wife", "wives"),
    ("half", "halves"), ("shelf", "shelves"), ("wolf", "wolves"), ("thief", "thieves"),
];

const IRREGULAR_VERBS: &[(&str, &str, &str)] = &[
    ("run", "ran", "run"), ("go", "went", "gone"), ("make", "made", "made"), ("take", "took", "taken"),
    ("write", "wrote", "written"), ("build", "built", "built"), ("send", "sent", "sent"), ("find", "found", "found"),
    ("keep", "kept", "kept"), ("hold", "held", "held"), ("bring", "brought", "brought"), ("buy", "bought", "bought"),
    ("think", "thought", "thought"), ("teach", "taught", "taught"), ("catch", "caught", "caught"), ("get", "got", "gotten"),
    ("give", "gave", "given"), ("come", "came", "come"), ("see", "saw", "seen"), ("know", "knew", "known"),
    ("grow", "grew", "grown"), ("throw", "threw", "thrown"), ("begin", "began", "begun"), ("speak", "spoke", "spoken"),
    ("break", "broke", "broken"), ("choose", "chose", "chosen"), ("drive", "drove", "driven"), ("ride", "rode", "ridden"),
    ("rise", "rose", "risen"), ("sell", "sold", "sold"), ("tell", "told", "told"), ("feel", "felt", "felt"),
    ("leave", "left", "left"), ("meet", "met", "met"), ("pay", "paid", "paid"), ("say", "said", "said"),
    ("lay", "laid", "laid"), ("lead", "led", "led"), ("read", "read", "read"), ("put", "put", "put"),
    ("set", "set", "set"), ("cut", "cut", "cut"), ("let", "let", "let"), ("shut", "shut", "shut"),
    ("spend", "spent", "spent"), ("sit", "sat", "sat"), ("win", "won", "won"), ("lose", "lost", "lost"),
    ("fly", "flew", "flown"), ("draw", "drew", "drawn"), ("eat", "ate", "eaten"), ("fall", "fell", "fallen"),
    ("forget", "forgot", "forgotten"), ("hide", "hid", "hidden"), ("shoot", "shot", "shot"), ("sing", "sang", "sung"),
    ("stand", "stood", "stood"), ("steal", "stole", "stolen"), ("swim", "swam", "swum"), ("wake", "woke", "woken"),
    ("wear", "wore", "worn"), ("do", "did", "done"), ("bind", "bound", "bound"), ("feed", "fed", "fed"),
    ("hang", "hung", "hung"), ("seek", "sought", "sought"), ("spin", "spun", "spun"), ("split", "split", "split"),
    ("spread", "spread", "spread"), ("strike", "struck", "struck"), ("swing", "swung", "swung"), ("weave", "wove", "woven"),
];

const DOUBLING: &[&str] = &[
    "commit", "submit", "admit", "omit", "permit", "emit", "transmit", "refer", "prefer", "occur", "control",
    "patrol", "compel", "rebel", "regret", "equip", "upset", "forbid", "expel", "propel", "acquit",
];

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')
}

fn doubles(w: &str) -> bool {
    if DOUBLING.contains(&w) {
        return true;
    }
    let c: Vec<char> = w.chars().collect();
    let groups = c.iter().enumerate().filter(|(i, ch)| is_vowel(**ch) && (*i == 0 || !is_vowel(c[i - 1]))).count();
    let n = c.len();
    groups == 1 && n >= 3 && !is_vowel(c[n - 1]) && is_vowel(c[n - 2]) && !is_vowel(c[n - 3]) && !matches!(c[n - 1], 'w' | 'x' | 'y')
}

fn plural(w: &str) -> String {
    if let Some((_, p)) = IRREGULAR_PLURALS.iter().find(|(s, _)| *s == w) {
        return p.to_string();
    }
    let c: Vec<char> = w.chars().collect();
    let n = c.len();
    if w.ends_with('s') || w.ends_with('x') || w.ends_with('z') || w.ends_with("ch") || w.ends_with("sh") {
        format!("{w}es")
    } else if n >= 2 && c[n - 1] == 'y' && !is_vowel(c[n - 2]) {
        format!("{}ies", &w[..w.len() - 1])
    } else {
        format!("{w}s")
    }
}

fn past(w: &str) -> String {
    if let Some((_, p, _)) = IRREGULAR_VERBS.iter().find(|(b, _, _)| *b == w) {
        return p.to_string();
    }
    let c: Vec<char> = w.chars().collect();
    let n = c.len();
    if w.ends_with('e') {
        format!("{w}d")
    } else if n >= 2 && c[n - 1] == 'y' && !is_vowel(c[n - 2]) {
        format!("{}ied", &w[..w.len() - 1])
    } else if w.ends_with('c') {
        format!("{w}ked")
    } else if doubles(w) {
        format!("{w}{}ed", c[n - 1])
    } else {
        format!("{w}ed")
    }
}

fn participle(w: &str) -> String {
    match IRREGULAR_VERBS.iter().find(|(b, _, _)| *b == w) {
        Some((_, _, p)) => p.to_string(),
        None => past(w),
    }
}

fn gerund(w: &str) -> String {
    let c: Vec<char> = w.chars().collect();
    let n = c.len();
    if let Some(stem) = w.strip_suffix("ie") {
        format!("{stem}ying")
    } else if w.ends_with('e') && !w.ends_with("ee") && !w.ends_with("ye") && !w.ends_with("oe") && n > 2 {
        format!("{}ing", &w[..w.len() - 1])
    } else if w.ends_with('c') {
        format!("{w}king")
    } else if doubles(w) {
        format!("{w}{}ing", c[n - 1])
    } else {
        format!("{w}ing")
    }
}

fn inflect(base: &str, form: Form, apostrophe: char) -> String {
    match form {
        Form::Base => base.to_string(),
        Form::Plural => plural(base),
        Form::Possessive => format!("{base}{apostrophe}s"),
        Form::PluralPossessive => {
            let p = plural(base);
            if p.ends_with('s') { format!("{p}{apostrophe}") } else { format!("{p}{apostrophe}s") }
        }
        Form::Past => past(base),
        Form::Participle => participle(base),
        Form::Gerund => gerund(base),
    }
}

fn form_of(token: &str, base: &str) -> Option<(Form, char)> {
    let lower = token.to_lowercase();
    let apostrophe = if lower.contains('’') { '’' } else { '\'' };
    let forms = [Form::Base, Form::Plural, Form::Possessive, Form::PluralPossessive, Form::Past, Form::Participle, Form::Gerund];
    forms.into_iter().find(|f| inflect(base, *f, apostrophe) == lower).map(|f| (f, apostrophe))
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Lower,
    Title,
    Upper,
}

fn case_of(token: &str) -> Case {
    let letters: Vec<char> = token.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        Case::Upper
    } else if letters.first().is_some_and(|c| c.is_uppercase()) {
        Case::Title
    } else {
        Case::Lower
    }
}

fn apply_case(text: &str, case: Case, as_given: bool) -> String {
    match case {
        Case::Upper => text.to_uppercase(),
        _ if as_given => text.to_string(),
        Case::Title => {
            let mut chars = text.chars();
            chars.next().map(|f| f.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
        }
        Case::Lower => text.to_string(),
    }
}

fn shielded(src: &str, markdown: bool) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    static TICKS: OnceLock<Regex> = OnceLock::new();
    static LINKS: OnceLock<Regex> = OnceLock::new();
    static URLS: OnceLock<Regex> = OnceLock::new();
    if markdown {
        out.extend(parse(src, true).blocks.iter().filter(|b| b.kind == BlockKind::Code).map(|b| (b.start, b.end)));
        out.extend(cached(&TICKS, r"`[^`\n]*`").find_iter(src).map(|m| (m.start(), m.end())));
        out.extend(cached(&LINKS, r"\]\([^)\s]*\)").find_iter(src).map(|m| (m.start(), m.end())));
    }
    out.extend(cached(&URLS, r"[a-z][a-z0-9+.-]*://\S+").find_iter(src).map(|m| (m.start(), m.end())));
    out
}

fn words(src: &str, scope: (usize, usize)) -> Vec<(usize, usize)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let text = &src[scope.0..scope.1];
    cached(&RE, r"[\p{L}\p{N}]+(?:['’][\p{L}]+)*").find_iter(text).map(|m| {
        let (s, mut e) = (scope.0 + m.start(), scope.0 + m.end());
        let tail = &src[e..scope.1];
        let mut it = tail.chars();
        if let Some(a @ ('\'' | '’')) = it.next() {
            let after_letter = it.next().is_some_and(char::is_alphabetic);
            if !after_letter && src[s..e].to_lowercase().ends_with('s') {
                e += a.len_utf8();
            }
        }
        (s, e)
    }).collect()
}

fn article_for(word: &str) -> &'static str {
    let w = word.to_lowercase();
    if ["hour", "honest", "honor", "honour", "heir"].iter().any(|p| w.starts_with(p)) {
        return "an";
    }
    if ["uni", "use", "usu", "uti", "one", "once", "eu", "ubi", "uro"].iter().any(|p| w.starts_with(p)) {
        return "a";
    }
    if w.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" }
}

pub(crate) struct Renamed {
    pub spans: Vec<(usize, usize, String)>,
    pub tally: Vec<(String, usize)>,
}

pub(crate) fn rename(src: &str, markdown: bool, scope: Option<(usize, usize)>, term: &str, new: &str) -> Result<Renamed, String> {
    let term_words: Vec<String> = term.split_whitespace().map(str::to_lowercase).collect();
    let new_words: Vec<&str> = new.split_whitespace().collect();
    if term_words.is_empty() || new_words.is_empty() {
        return Err("rename needs a word to rename and a new word".into());
    }
    let last_new = new_words[new_words.len() - 1].to_lowercase();
    let lead_new = new_words[..new_words.len() - 1].join(" ");
    let as_given = new.chars().skip(1).any(char::is_uppercase);
    let span = scope.unwrap_or((0, src.len()));
    let shields = shielded(src, markdown);
    let toks: Vec<(usize, usize)> = words(src, span).into_iter()
        .filter(|(s, e)| !shields.iter().any(|(a, b)| *s < *b && *e > *a))
        .collect();
    let k = term_words.len();
    let last_term = &term_words[k - 1];
    let mut spans = Vec::new();
    let mut tally: Vec<(String, usize)> = Vec::new();
    let mut i = 0;
    while i + k <= toks.len() {
        let window = &toks[i..i + k];
        let gaps_ok = window.windows(2).all(|w| src[w[0].1..w[1].0].chars().all(char::is_whitespace));
        let heads_ok = window[..k - 1].iter().zip(&term_words).all(|(t, w)| src[t.0..t.1].to_lowercase() == *w);
        let last_tok = &src[window[k - 1].0..window[k - 1].1];
        match (gaps_ok && heads_ok, form_of(last_tok, last_term)) {
            (true, Some((form, apostrophe))) => {
                let tail = inflect(&last_new, form, apostrophe);
                let tail = if as_given && form == Form::Base { new_words[new_words.len() - 1].to_string() } else { tail };
                let phrase = if lead_new.is_empty() { tail } else { format!("{lead_new} {tail}") };
                let first = &src[window[0].0..window[0].1];
                let text = apply_case(&phrase, case_of(first), as_given);
                if i > 0 {
                    let prev = toks[i - 1];
                    let prev_text = &src[prev.0..prev.1];
                    let gap_ok = src[prev.1..window[0].0].chars().all(char::is_whitespace);
                    if gap_ok && matches!(prev_text.to_lowercase().as_str(), "a" | "an") {
                        let want = article_for(&text);
                        if prev_text.to_lowercase() != want {
                            spans.push((prev.0, prev.1, apply_case(want, case_of(prev_text), false)));
                        }
                    }
                }
                let seen = src[window[0].0..window[k - 1].1].to_string();
                match tally.iter_mut().find(|(w, _)| *w == seen) {
                    Some(t) => t.1 += 1,
                    None => tally.push((seen, 1)),
                }
                spans.push((window[0].0, window[k - 1].1, text));
                i += k;
            }
            _ => i += 1,
        }
    }
    if spans.is_empty() {
        return Err(format!("'{term}' does not occur in any form outside code and links"));
    }
    Ok(Renamed { spans, tally })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sents(text: &str) -> Vec<&str> {
        sentences(text, 0, text.len()).into_iter().map(|(s, e)| &text[s..e]).collect()
    }

    #[test]
    fn sentences_respect_abbreviations_initials_and_decimals() {
        assert_eq!(sents("Dr. Smith met J. R. R. Tolkien. It cost 3.14 dollars, e.g. a lot. Done!"), vec![
            "Dr. Smith met J. R. R. Tolkien.", "It cost 3.14 dollars, e.g. a lot.", "Done!",
        ]);
    }

    #[test]
    fn sentences_keep_quotes_code_links_and_ellipses() {
        assert_eq!(sents("He said \"stop.\" Then he left... and came back. Call `a.b()` now. See [x](http://a.b/c). Ok"), vec![
            "He said \"stop.\"", "Then he left... and came back.", "Call `a.b()` now.", "See [x](http://a.b/c).", "Ok",
        ]);
    }

    #[test]
    fn sentences_cross_soft_line_breaks() {
        assert_eq!(sents("One line\nwraps here. Two\nlines."), vec!["One line\nwraps here.", "Two\nlines."]);
    }

    const DOC: &str = "# Title\n\nIntro one. Intro two.\n\n## Setup\n\nRun make. Then test it.\n\n- first item. With more.\n- second item\n\n```sh\nmake. Not prose.\n```\n\n### Linux\n\nUse apt.\n\n## Usage\n\nUse it.\n";

    fn get(addr: &str) -> String {
        match resolve(DOC, true, addr).unwrap().unwrap() {
            Found::Lines(s, e) => DOC[s..e].to_string(),
            Found::Item { span, .. } | Found::Sentence { span, .. } => DOC[span.0..span.1].to_string(),
        }
    }

    #[test]
    fn prose_paths_mirror_code_paths() {
        assert_eq!(get("Setup.sentence#2"), "Then test it.");
        assert_eq!(get("Setup.item#1.sentence#2"), "With more.");
        assert_eq!(get("Setup.item#2"), "- second item\n");
        assert_eq!(get("Setup.code"), "```sh\nmake. Not prose.\n```\n");
        assert_eq!(get("Setup.Linux.paragraph"), "Use apt.\n");
        assert_eq!(get("Setup.heading"), "## Setup\n");
        assert_eq!(get("sentence#2"), "Intro two.");
        assert_eq!(get("setup.sentence"), "Run make.");
        assert!(get("Setup").starts_with("## Setup\n") && get("Setup").ends_with("Use apt.\n\n"));
    }

    #[test]
    fn prose_misses_are_loud_and_names_fall_through() {
        assert!(resolve(DOC, true, "Setup.sentence#9").unwrap_err().contains("has 6 sentence(s)"));
        assert!(resolve(DOC, true, "Setup.Windows").unwrap_err().contains("Headings there: Linux"));
        assert_eq!(resolve(DOC, true, "make").unwrap(), None);
    }

    #[test]
    fn outline_counts_units_by_section() {
        let out = outline(DOC, true);
        assert!(out.starts_with("[prose - 4 paragraphs, 2 items, 1 code block, 9 sentences]"), "{out}");
        assert!(out.contains("  section Setup L5-L19  2 paragraphs, 2 items, 1 code block, 6 sentences\n"), "{out}");
        assert!(out.contains("    section Linux L16-L19  1 paragraph, 1 sentence\n"), "{out}");
    }

    #[test]
    fn inflections() {
        assert_eq!((plural("grove"), plural("class"), plural("policy"), plural("child")), ("groves".into(), "classes".into(), "policies".into(), "children".into()));
        assert_eq!((past("ship"), past("deploy"), past("commit"), past("make"), past("panic")), ("shipped".into(), "deployed".into(), "committed".into(), "made".into(), "panicked".into()));
        assert_eq!((gerund("ship"), gerund("make"), gerund("die"), gerund("see")), ("shipping".into(), "making".into(), "dying".into(), "seeing".into()));
        assert_eq!(participle("write"), "written");
    }

    fn renamed(src: &str, term: &str, new: &str) -> String {
        let r = rename(src, true, None, term, new).unwrap();
        let mut out = src.to_string();
        for (s, e, t) in r.spans.iter().rev() {
            out.replace_range(*s..*e, t);
        }
        out
    }

    #[test]
    fn rename_follows_word_forms_and_case() {
        assert_eq!(
            renamed("A grove grows. Groves are old; each grove's stamp, the groves' keeper. GROVE!", "grove", "orchard"),
            "An orchard grows. Orchards are old; each orchard's stamp, the orchards' keeper. ORCHARD!"
        );
        assert_eq!(
            renamed("We deploy daily. It deployed fine while deploying, and deploys again.", "deploy", "ship"),
            "We ship daily. It shipped fine while shipping, and ships again."
        );
    }

    #[test]
    fn rename_skips_code_links_and_urls_and_handles_phrases() {
        assert_eq!(
            renamed("The hum hive runs. `hive` stays. See [hive](./hive.md) or https://x.io/hive. Hum hives too.\n\n```\nhive\n```\n", "hum hive", "agent hive"),
            "The agent hive runs. `hive` stays. See [hive](./hive.md) or https://x.io/hive. Agent hives too.\n\n```\nhive\n```\n"
        );
        assert_eq!(renamed("Use iphone daily.", "iphone", "iPhone"), "Use iPhone daily.");
        assert!(rename("nothing here", true, None, "grove", "orchard").is_err());
    }
}
