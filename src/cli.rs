use anyhow::{bail, Result};

#[derive(Debug)]
pub struct Args {
    pub cmd: Command,
    pub json: bool,
}

#[derive(Debug)]
pub enum Command {
    Read(ReadArgs),
    Create(CreateArgs),
    Replace(ReplaceArgs),
    Insert(InsertArgs),
    Delete(DeleteArgs),
    Rename(RenameArgs),
    Rewrite(RewriteArgs),
    Tools,
}

#[derive(Debug)]
pub struct ReadArgs {
    pub file_path: String,
    pub symbol: Option<String>,
    pub query: Option<String>,
    pub pattern: Option<String>,
    pub matcher: Option<String>,
    pub wheres: Vec<String>,
}

#[derive(Debug)]
pub struct RewriteArgs {
    pub file_path: String,
    pub matcher: String,
    pub new_source: Option<String>,
    pub symbol: Option<String>,
    pub wheres: Vec<String>,
}

#[derive(Debug)]
pub struct CreateArgs {
    pub file_path: String,
    pub new_source: Option<String>,
}

#[derive(Debug)]
pub struct ReplaceArgs {
    pub file_path: String,
    pub symbol: Option<String>,
    pub symbols: Option<String>,
    pub new_source: Option<String>,
}

#[derive(Debug)]
pub struct InsertArgs {
    pub file_path: String,
    pub anchor: String,
    pub symbol: Option<String>,
    pub new_source: Option<String>,
}

#[derive(Debug)]
pub struct DeleteArgs {
    pub file_path: String,
    pub symbol: Option<String>,
    pub symbols: Option<String>,
}

#[derive(Debug)]
pub struct RenameArgs {
    pub file_path: String,
    pub symbol: Option<String>,
    pub new_name: Option<String>,
}

impl Args {
    pub fn parse() -> Result<Args> {
        let mut it = std::env::args().skip(1).peekable();
        let mut json = false;
        let mut sub: Option<String> = None;

        for a in it.by_ref() {
            match a.as_str() {
                "--json" => json = true,
                "--version" | "-V" => { version(); std::process::exit(0); }
                "-h" | "--help" => { help(); std::process::exit(0); }
                s if s.starts_with('-') => bail!("unknown flag {s:?}"),
                s => {
                    sub = Some(s.to_string());
                    break;
                }
            }
        }
        let sub = sub.ok_or_else(|| anyhow::anyhow!("missing subcommand"))?;

        let mut pairs: Vec<(String, String)> = Vec::new();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--json" => json = true,
                "--version" | "-V" => { version(); std::process::exit(0); }
                "-h" | "--help" => { help(); std::process::exit(0); }
                _ => {
                    if let Some(key) = a.strip_prefix("--") {
                        let val = it.next()
                            .ok_or_else(|| anyhow::anyhow!("flag {a} needs a value"))?;
                        pairs.push((key.to_string(), val));
                    } else {
                        bail!("unexpected positional argument {a:?} - runuz takes flags only");
                    }
                }
            }
        }

        for (key, val) in pairs.iter_mut() {
            if key == "new-source" && val == "-" {
                let mut buf = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)
                    .map_err(|e| anyhow::anyhow!("--new-source -: reading stdin failed: {e}"))?;
                *val = buf;
            }
        }

        let cmd = match sub.as_str() {
            "read" | "search" => Command::Read(read_args(&pairs)?),
            "create" => Command::Create(create_args(&pairs)?),
            "replace" => Command::Replace(replace_args(&pairs)?),
            "insert_before" => Command::Insert(insert_args(&pairs, "before")?),
            "insert_after"  => Command::Insert(insert_args(&pairs, "after")?),
            "delete" => Command::Delete(delete_args(&pairs)?),
            "rename" => Command::Rename(rename_args(&pairs)?),
            "rewrite" => Command::Rewrite(rewrite_args(&pairs)?),
            "tools" => Command::Tools,
            other => bail!("unknown subcommand {other:?} - use read (or search), create, replace, insert_before, insert_after, delete, rename, rewrite, or tools"),
        };
        Ok(Args { cmd, json })
    }
}

fn req<'a>(pairs: &'a [(String, String)], key: &str) -> Result<&'a str> {
    pairs.iter().find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing required --{key}"))
}

fn opt(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn allow(pairs: &[(String, String)], sub: &str, allowed: &[&str]) -> Result<()> {
    for (k, _) in pairs {
        if !allowed.contains(&k.as_str()) {
            let list: Vec<String> = allowed.iter().map(|a| format!("--{a}")).collect();
            bail!("unknown flag --{k} for {sub}. Allowed: {}", list.join(", "));
        }
    }
    Ok(())
}

fn addr_flags(pairs: &[(String, String)]) -> Result<(Option<String>, Option<String>)> {
    let symbol = opt(pairs, "symbol");
    let symbols = opt(pairs, "symbols");
    if symbol.is_some() && symbols.is_some() {
        bail!("give exactly one of --symbol, --symbols");
    }
    Ok((symbol, symbols))
}

fn every(pairs: &[(String, String)], key: &str) -> Vec<String> {
    pairs.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect()
}

fn read_args(pairs: &[(String, String)]) -> Result<ReadArgs> {
    allow(pairs, "read", &["file-path", "symbol", "query", "pattern", "match", "where"])?;
    let matcher = opt(pairs, "match");
    let scoped = if matcher.is_some() { ["query", "pattern", "match"].as_slice() } else { ["symbol", "query", "pattern"].as_slice() };
    if scoped.iter().filter(|m| opt(pairs, m).is_some()).count() > 1 {
        bail!("read takes at most one of --symbol, --query, --pattern, --match (--symbol may narrow --match)");
    }
    if matcher.is_none() && opt(pairs, "where").is_some() {
        bail!("--where filters --match captures; give --match too");
    }
    Ok(ReadArgs {
        file_path: req(pairs, "file-path")?.to_string(),
        symbol: opt(pairs, "symbol"),
        query: opt(pairs, "query"),
        pattern: opt(pairs, "pattern"),
        matcher,
        wheres: every(pairs, "where"),
    })
}

fn rewrite_args(pairs: &[(String, String)]) -> Result<RewriteArgs> {
    allow(pairs, "rewrite", &["file-path", "match", "new-source", "symbol", "where"])?;
    Ok(RewriteArgs {
        file_path: req(pairs, "file-path")?.to_string(),
        matcher: req(pairs, "match")?.to_string(),
        new_source: opt(pairs, "new-source"),
        symbol: opt(pairs, "symbol"),
        wheres: every(pairs, "where"),
    })
}

fn create_args(pairs: &[(String, String)]) -> Result<CreateArgs> {
    allow(pairs, "create", &["file-path", "new-source"])?;
    Ok(CreateArgs {
        file_path: req(pairs, "file-path")?.to_string(),
        new_source: opt(pairs, "new-source"),
    })
}

fn replace_args(pairs: &[(String, String)]) -> Result<ReplaceArgs> {
    allow(pairs, "replace", &["file-path", "symbol", "symbols", "new-source"])?;
    let (symbol, symbols) = addr_flags(pairs)?;
    Ok(ReplaceArgs {
        file_path: req(pairs, "file-path")?.to_string(),
        symbol,
        symbols,
        new_source: opt(pairs, "new-source"),
    })
}

fn insert_args(pairs: &[(String, String)], anchor: &str) -> Result<InsertArgs> {
    allow(pairs, &format!("insert_{anchor}"), &["file-path", "symbol", "new-source"])?;
    let symbol = opt(pairs, "symbol");
    if symbol.is_none() {
        bail!("insert_{anchor} needs an anchor: --symbol NAME or --symbol 'rung <text>'");
    }
    Ok(InsertArgs {
        file_path: req(pairs, "file-path")?.to_string(),
        anchor: anchor.to_string(),
        symbol,
        new_source: opt(pairs, "new-source"),
    })
}

fn delete_args(pairs: &[(String, String)]) -> Result<DeleteArgs> {
    allow(pairs, "delete", &["file-path", "symbol", "symbols"])?;
    let (symbol, symbols) = addr_flags(pairs)?;
    if symbol.is_none() && symbols.is_none() {
        bail!("delete needs a target: --symbol S or --symbols A,B");
    }
    Ok(DeleteArgs {
        file_path: req(pairs, "file-path")?.to_string(),
        symbol,
        symbols,
    })
}

fn rename_args(pairs: &[(String, String)]) -> Result<RenameArgs> {
    allow(pairs, "rename", &["file-path", "symbol", "new-name"])?;
    Ok(RenameArgs {
        file_path: req(pairs, "file-path")?.to_string(),
        symbol: opt(pairs, "symbol"),
        new_name: opt(pairs, "new-name"),
    })
}

fn help() {
    println!(r#"runuz - read, search and edit files by their structure

SEARCH AND READ (never writes; `search` is the same command as `read`):
  runuz read --file-path <path>               outline a file, inventory a dir
  runuz read --file-path <path> --symbol ADDR one unit, numbered by line
  runuz read --file-path <path> --query Q     symbols and config keys by name
  runuz read --file-path <path> --pattern RE  grep content, tagged with its symbol
  runuz read --file-path <path> --match PAT   find code by structure
             [--symbol ADDR] [--where 'A~RE']

EDIT ONE FILE:
  runuz create  --file-path <path> --new-source T
  runuz replace --file-path <path> [--symbol ADDR | --symbols A,B] --new-source T
  runuz insert_before --file-path <path> --symbol ADDR --new-source T
  runuz insert_after  --file-path <path> --symbol ADDR --new-source T
  runuz delete --file-path <path> (--symbol ADDR | --symbols A,B)

REFACTOR A FILE, DIRECTORY OR GLOB:
  runuz rename  --file-path <path> --symbol NAME --new-name Y
  runuz rewrite --file-path <path> --match PAT --new-source TPL
                [--symbol ADDR] [--where 'A~RE']...

  runuz tools [--json]                        (advertised tool surface)

<path> is a file, a directory or a glob ('src/**/*.rs') for read, rename
and rewrite; a single file for the other edits.

--symbol addresses ANY unit of ANY file, one grammar:

  NAME              the named unit (code): fn, Type.method, imports,
                    Foo#2 (second Foo), sub-walks 'alpha.body',
                    'alpha.when.otherwise#2'
  'token <t>'       a word-bounded occurrence of <t>
  'slot <s>'        a format-aware path: JSON/YAML/TOML key path
                    (package.version), env key, markdown heading;
                    plain substring on other files
  'statement <s>'   the line containing <s>
  'block <s>'       the blank-line paragraph containing <s>

Prose (md, txt) is a language too: headings are its names and
paragraph, sentence, item, code, table and heading its units, so
'Setup.sentence#2', 'Install.Linux.item#3' and 'Setup.heading' work
like code paths. rename on prose follows word forms (grove, groves,
grove's, Grove), keeps case and articles, and skips code and links;
'Setup.grove' renames inside one section.

--match is a code pattern in the file's language: $A matches one node,
$$$ARGS any run of siblings, $_ one node unbound; a name used twice
must match the same text. --new-source on rewrite is a template using
the same names. --where 'A~regex' (or 'A!~regex') keeps matches whose
capture fits; repeat it to add more. --symbol keeps only matches inside
that unit. rename and rewrite change every file at once, or none.

An address that matches several places fails and lists them; pin one
with #N ('token foo#2'). Named units carry their attached decorators,
doc comments and export keyword. new-source is re-indented to where it
lands. Code writes are re-parsed and text writes re-validated (JSON,
TOML, YAML); a broken result writes nothing. --new-source - reads
stdin. No address on replace = whole file. --symbols A,B: replace puts
new-source in place of A and deletes the rest. --json anywhere for
machine-readable output.
"#);
    if install_man_page() {
        println!("\nnow you can also read man runuz");
    }
}

fn version() {
    println!("runuz {}", env!("CARGO_PKG_VERSION"));
}

static MAN_PAGE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/man/runuz.1"));

fn install_man_page() -> bool {
    if std::env::consts::OS == "windows" {
        return false;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return false;
    }
    let cargo_home = std::env::var("CARGO_HOME").unwrap_or_else(|_| format!("{home}/.cargo"));
    let mut ok = false;
    for dir in [format!("{cargo_home}/share/man/man1"), format!("{home}/.local/share/man/man1")] {
        ok |= write_man_page(&dir);
    }
    ok
}

fn write_man_page(dir: &str) -> bool {
    let path = std::path::Path::new(dir).join("runuz.1");
    if std::fs::read(&path).is_ok_and(|existing| existing == MAN_PAGE.as_bytes()) {
        return true;
    }
    std::fs::create_dir_all(dir)
        .and_then(|_| std::fs::write(&path, MAN_PAGE))
        .is_ok()
}
