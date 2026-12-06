use std::process::Command;

fn runuz(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_runuz"))
        .args(args)
        .output()
        .expect("failed to run runuz binary");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn tmp_file(content: &str, ext: &str) -> tempfile::NamedTempFile {
    use std::io::Write;
    let mut f = tempfile::Builder::new()
        .suffix(&format!(".{ext}"))
        .tempfile()
        .expect("tempfile");
    f.write_all(content.as_bytes()).expect("write");
    f.flush().ok();
    f
}


#[test]
fn read_rust_file_shows_outline() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read should succeed");
    assert!(stdout.contains("alpha"), "should find alpha: {stdout}");
    assert!(stdout.contains("beta"), "should find beta: {stdout}");
}

#[test]
fn read_symbol_scoped() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha"]);
    assert!(ok, "read symbol should succeed");
    assert!(stdout.contains("alpha"), "should contain alpha: {stdout}");
    assert!(!stdout.contains("beta"), "should not contain beta: {stdout}");
}

#[test]
fn read_pattern_search() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--pattern", "beta"]);
    assert!(ok, "read pattern should succeed");
    assert!(stdout.contains("beta"), "should find beta: {stdout}");
}

#[test]
fn read_query_fuzzy() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--query", "alph"]);
    assert!(ok, "read query should succeed");
    assert!(stdout.contains("alpha"), "should find alpha: {stdout}");
}

#[test]
fn read_missing_file_errors() {
    let (ok, _, stderr) = runuz(&["read", "--file-path", "/nonexistent/file.rs"]);
    assert!(!ok, "read missing file should fail");
    assert!(stderr.contains("No file or directory at '/nonexistent/file.rs'"), "should mention missing: {stderr}");
    assert!(stderr.contains("Nothing along that path exists"), "{stderr}");
}

#[test]
fn read_missing_file_points_at_the_real_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("ids/src")).unwrap();
    std::fs::write(dir.path().join("ids/src/lib.rs"), "fn a() {}\n").unwrap();
    let wrong = dir.path().join("hives/rust/ids/src/lib.rs");
    let (ok, _, stderr) = runuz(&["read", "--file-path", wrong.to_str().unwrap()]);
    assert!(!ok);
    assert!(stderr.contains("holds: ids/"), "{stderr}");
    assert!(stderr.contains("ids/src/lib.rs"), "{stderr}");
}

#[test]
fn read_symbol_is_numbered_with_its_container() {
    let f = tmp_file("struct S;\nimpl S {\n    fn a(&self) {\n        b();\n    }\n}\n", "rs");
    let (ok, stdout, stderr) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--symbol", "S.a"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("within: impl S L2-L6"), "{stdout}");
    assert!(stdout.contains("3 |     fn a(&self) {\n4 |         b();\n5 |     }\n"), "{stdout}");
}

#[test]
fn read_config_has_an_outline_and_query() {
    let f = tmp_file("[package]\nname = \"x\"\n\n[dependencies]\nserde = { version = \"1\" }\n", "toml");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok);
    assert!(stdout.contains("table [package] L1-L3\n  key name L2\ntable [dependencies] L4-L5\n  key serde L5\n    key version L5\n"), "{stdout}");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--query", "version"]);
    assert!(ok && stdout.contains("key dependencies.serde.version L5"), "{stdout}");
}

#[test]
fn read_json_output() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--json"]);
    assert!(ok, "read json should succeed");
    assert!(stdout.contains("\"is_error\""), "should be JSON: {stdout}");
    assert!(stdout.contains("\"output\""), "should have output field: {stdout}");
}

#[test]
fn read_outline_shows_callees() {
    let f = tmp_file("fn helper() {}\nfn caller() { helper(); helper(); }\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read should succeed");
    assert!(stdout.contains("fn caller"), "caller missing: {stdout}");
    let caller_line = stdout.lines().find(|l| l.contains("fn caller")).unwrap();
    assert!(caller_line.contains("→ helper"), "callee suffix missing: {caller_line}");
    let helper_line = stdout.lines().find(|l| l.contains("fn helper")).unwrap();
    assert!(!helper_line.contains('→'), "helper should be silent: {helper_line}");
}

#[test]
fn read_symbol_shows_calls_line() {
    let f = tmp_file("fn helper() {}\nfn caller() { helper(); }\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--symbol", "caller"]);
    assert!(ok, "read symbol should succeed");
    assert!(stdout.contains("calls: helper"), "calls line missing: {stdout}");
    assert!(stdout.contains("fn caller()"), "code missing: {stdout}");
}

#[test]
fn read_outline_hides_macros_from_callees() {
    let f = tmp_file("fn caller() { println!(\"x\"); helper(); }\nfn helper() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read should succeed");
    let caller_line = stdout.lines().find(|l| l.contains("fn caller")).unwrap();
    assert!(caller_line.contains("→ helper"), "helper missing: {caller_line}");
    assert!(!caller_line.contains("println"), "macro leaked: {caller_line}");
}


#[test]
fn create_writes_file() {
    let f = tempfile::Builder::new().suffix(".rs").tempfile().unwrap();
    let path = f.path().to_path_buf();
    std::fs::remove_file(&path).ok();
    let (ok, stdout, _) = runuz(&["create", "--file-path", path.to_str().unwrap(), "--new-source", "fn main() {}\n"]);
    assert!(ok, "create should succeed: {stdout}");
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "fn main() {}\n");
}

#[test]
fn create_refuses_existing_file() {
    let f = tmp_file("fn existing() {}\n", "rs");
    let (ok, _, stderr) = runuz(&["create", "--file-path", f.path().to_str().unwrap(), "--new-source", "fn new() {}\n"]);
    assert!(!ok, "create should refuse existing file");
    assert!(stderr.contains("already exists") || stderr.contains("already exists"), "should mention existing: {stderr}");
}

#[test]
fn create_rejects_bad_syntax() {
    let f = tempfile::Builder::new().suffix(".rs").tempfile().unwrap();
    let path = f.path().to_path_buf();
    std::fs::remove_file(&path).ok();
    let (ok, _, stderr) = runuz(&["create", "--file-path", path.to_str().unwrap(), "--new-source", "fn x( { ;;"]);
    assert!(!ok, "create should reject bad syntax");
    assert!(stderr.contains("syntax error") || stderr.contains("rejected"), "should mention syntax: {stderr}");
}


#[test]
fn replace_symbol_scoped() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\n", "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha", "--new-source", "fn alpha() -> u32 { 99 }"]);
    assert!(ok, "replace should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("99"), "should replace alpha: {content}");
    assert!(content.contains("fn beta"), "should keep beta: {content}");
}

#[test]
fn replace_whole_file_when_no_symbol() {
    let f = tmp_file("fn old() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--new-source", "fn brand_new() -> u32 { 42 }\n"]);
    assert!(ok, "replace whole file should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("brand_new"), "should have new content: {content}");
    assert!(!content.contains("old"), "should not have old content: {content}");
}

#[test]
fn replace_rejects_broken_result() {
    let f = tmp_file("fn alpha() {}\n", "rs");
    let (ok, _, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha", "--new-source", "fn alpha( { ;;"]);
    assert!(!ok, "replace should reject broken result");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("fn alpha() {}"), "original should be untouched: {content}");
}

#[test]
fn replace_multi_symbols() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\nfn gamma() -> u32 { 3 }\n", "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbols", "alpha,beta", "--new-source", "fn combined() -> u32 { 99 }"]);
    assert!(ok, "multi replace should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert_eq!(content, "fn combined() -> u32 { 99 }\nfn gamma() -> u32 { 3 }\n");
}

#[test]
fn replace_multi_rejects_missing_symbol() {
    let f = tmp_file("fn alpha() {}\nfn beta() {}\n", "rs");
    let (ok, _, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbols", "alpha,nonexistent", "--new-source", "fn x() {}\n"]);
    assert!(!ok, "should reject missing symbol");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert_eq!(content, "fn alpha() {}\nfn beta() {}\n", "file untouched on partial failure");
}

#[test]
fn replace_allows_preexisting_errors() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta( { ;; }\n", "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha", "--new-source", "fn alpha() -> u32 { 99 }"]);
    assert!(ok, "replace should succeed despite pre-existing error: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("99"), "alpha replaced: {content}");
}

#[test]
fn replace_includes_attributes_in_range() {
    let f = tmp_file("#[derive(Debug)]\nfn alpha() -> u32 { 1 }\n", "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha", "--new-source", "#[derive(Debug)]\nfn alpha() -> u32 { 99 }\n"]);
    assert!(ok, "replace with attributes should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("99"), "should replace: {content}");
    assert!(content.contains("derive"), "should keep derive: {content}");
}


#[test]
fn insert_after_anchor() {
    let f = tmp_file("fn alpha() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["insert_after", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha", "--new-source", "fn beta() {}\n"]);
    assert!(ok, "insert_after should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("fn alpha"), "alpha kept: {content}");
    assert!(content.contains("fn beta"), "beta added: {content}");
}

#[test]
fn insert_before_anchor() {
    let f = tmp_file("fn beta() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["insert_before", "--file-path", f.path().to_str().unwrap(), "--symbol", "beta", "--new-source", "fn alpha() {}\n"]);
    assert!(ok, "insert_before should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("fn alpha"), "alpha added: {content}");
    assert!(content.contains("fn beta"), "beta kept: {content}");
}


#[test]
fn delete_symbol() {
    let f = tmp_file("fn alpha() {}\nfn beta() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["delete", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha"]);
    assert!(ok, "delete should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(!content.contains("fn alpha"), "alpha gone: {content}");
    assert!(content.contains("fn beta"), "beta kept: {content}");
}

#[test]
fn delete_multi_symbols() {
    let f = tmp_file("fn alpha() {}\nfn beta() {}\nfn gamma() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["delete", "--file-path", f.path().to_str().unwrap(), "--symbols", "alpha,beta"]);
    assert!(ok, "multi delete should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(!content.contains("fn alpha"), "alpha gone: {content}");
    assert!(!content.contains("fn beta"), "beta gone: {content}");
    assert!(content.contains("fn gamma"), "gamma kept: {content}");
}

#[test]
fn delete_ignores_unrelated_preexisting_error() {
    let f = tmp_file("pub const PRODUCT_NAME: &str = \"x\";\n\nunsafe extern \"C\" {\n    #[link_name = \"getuid\"]\n    safe fn getuid() -> u32;\n}\n", "rs");
    let (ok, stdout, _) = runuz(&["delete", "--file-path", f.path().to_str().unwrap(), "--symbol", "PRODUCT_NAME"]);
    assert!(ok, "delete should succeed despite pre-existing error: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(!content.contains("PRODUCT_NAME"), "PRODUCT_NAME gone: {content}");
}


#[test]
fn token_scope_swap() {
    let f = tmp_file("hello world\n", "txt");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "token world", "--new-source", "universe"]);
    assert!(ok, "token swap should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("universe"), "should swap token: {content}");
}

#[test]
fn markdown_slot_swap() {
    let f = tmp_file("# Old Title\n\nSome content.\n", "md");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "slot # Old Title", "--new-source", "# New Title"]);
    assert!(ok, "slot swap should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("# New Title"), "should swap heading: {content}");
}

#[test]
fn statement_scope_swap() {
    let f = tmp_file("First line.\nSecond line.\n", "txt");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "statement Second line.", "--new-source", "Replaced line."]);
    assert!(ok, "statement swap should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("Replaced line."), "should swap statement: {content}");
}

#[test]
fn block_scope_delete() {
    let f = tmp_file("First paragraph.\n\nSecond paragraph.\n", "txt");
    let (ok, stdout, _) = runuz(&["delete", "--file-path", f.path().to_str().unwrap(), "--symbol", "block First paragraph."]);
    assert!(ok, "block delete should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(!content.contains("First paragraph"), "first gone: {content}");
    assert!(content.contains("Second paragraph"), "second kept: {content}");
}

#[test]
fn scope_read_returns_range() {
    let f = tmp_file("DB_HOST=localhost\nDB_PORT=5432\n", "env");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--symbol", "slot DB_HOST"]);
    assert!(ok, "scope read should succeed: {stdout}");
    assert!(stdout.contains("localhost"), "should show the range: {stdout}");
    assert!(stdout.contains("DB_HOST"), "should show title: {stdout}");
}


#[test]
fn tools_lists_surface() {
    let (ok, stdout, _) = runuz(&["tools"]);
    assert!(ok, "tools should succeed");
    assert!(stdout.contains("runuz_read"), "should list read: {stdout}");
    assert!(stdout.contains("runuz_create"), "should list create: {stdout}");
    assert!(stdout.contains("runuz_replace"), "should list replace: {stdout}");
    assert!(!stdout.contains("runuz_write"), "should NOT list write: {stdout}");
    assert!(!stdout.contains("runuz_word"), "should NOT list word: {stdout}");
    assert!(!stdout.contains("runuz_phrase"), "should NOT list phrase: {stdout}");
    assert!(!stdout.contains("runuz_sentence"), "should NOT list sentence: {stdout}");
    assert!(!stdout.contains("runuz_paragraph"), "should NOT list paragraph: {stdout}");
}

#[test]
fn tools_json_output() {
    let (ok, stdout, _) = runuz(&["tools", "--json"]);
    assert!(ok, "tools json should succeed");
    assert!(stdout.contains("\"name\""), "should be JSON: {stdout}");
}


#[test]
fn unknown_subcommand_errors() {
    let (ok, _, stderr) = runuz(&["frobnicate"]);
    assert!(!ok, "unknown subcommand should fail");
    assert!(stderr.contains("unknown") || stderr.contains("missing"), "should mention error: {stderr}");
}

#[test]
fn missing_file_path_errors() {
    let (ok, _, stderr) = runuz(&["read"]);
    assert!(!ok, "missing file-path should fail");
    assert!(stderr.contains("file-path") || stderr.contains("required"), "should mention missing: {stderr}");
}

#[test]
fn shape_on_code_renames_and_reparses() {
    let f = tmp_file("fn alpha() {}\nfn beta() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "token alpha", "--new-source", "gamma"]);
    assert!(ok, "shape on code should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("fn gamma"), "token renamed: {content}");
    assert!(content.contains("fn beta"), "beta kept: {content}");

    let (ok, _, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "statement fn gamma", "--new-source", "not rust (("]);
    assert!(!ok, "broken shape edit on code must fail");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("fn gamma"), "file untouched after rejected edit: {content}");
}


#[test]
fn json_output_on_success() {
    let f = tmp_file("fn alpha() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--json"]);
    assert!(ok, "json read should succeed");
    assert!(stdout.contains("\"is_error\": false"), "should be JSON success: {stdout}");
}

#[test]
fn json_output_on_error() {
    let (ok, _, stderr) = runuz(&["read", "--file-path", "/nonexistent.rs", "--json"]);
    assert!(!ok, "json read missing should fail");
    assert!(stderr.contains("\"is_error\": true"), "should be JSON error: {stderr}");
}


fn real_rust_file() -> String {
    r#"use std::collections::HashMap;
use std::io::{self, Write};

/// A user record with metadata.
#[derive(Debug, Clone)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
    pub roles: Vec<String>,
}

impl User {
    pub fn new(id: u64, name: &str, email: &str) -> Self {
        Self {
            id,
            name: name.to_string(),
            email: email.to_string(),
            roles: Vec::new(),
        }
    }

    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }

    pub fn add_role(&mut self, role: &str) {
        if !self.has_role(role) {
            self.roles.push(role.to_string());
        }
    }
}

pub fn process_users(users: &[User]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for user in users {
        for role in &user.roles {
            *counts.entry(role.clone()).or_insert(0) += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_creation() {
        let user = User::new(1, "Alice", "alice@example.com");
        assert_eq!(user.id, 1);
        assert_eq!(user.name, "Alice");
    }
}
"#.to_string()
}

#[test]
fn read_real_rust_file() {
    let f = tmp_file(&real_rust_file(), "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read real rust file should succeed");
    assert!(stdout.contains("User"), "should find User struct: {stdout}");
    assert!(stdout.contains("process_users"), "should find process_users: {stdout}");
    assert!(stdout.contains("has_role"), "should find has_role method: {stdout}");
}

#[test]
fn read_nested_symbol_in_real_file() {
    let f = tmp_file(&real_rust_file(), "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap(), "--symbol", "User.new"]);
    assert!(ok, "read User.new should succeed: {stdout}");
    assert!(stdout.contains("new"), "should find new method: {stdout}");
}

#[test]
fn replace_method_in_real_file() {
    let f = tmp_file(&real_rust_file(), "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "has_role", "--new-source", "pub fn has_role(&self, role: &str) -> bool {\n        self.roles.contains(&role.to_string())\n    }"]);
    assert!(ok, "replace has_role should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("contains"), "should use contains: {content}");
    assert!(content.contains("add_role"), "should keep add_role: {content}");
}

#[test]
fn delete_method_in_real_file() {
    let f = tmp_file(&real_rust_file(), "rs");
    let (ok, stdout, _) = runuz(&["delete", "--file-path", f.path().to_str().unwrap(), "--symbol", "add_role"]);
    assert!(ok, "delete add_role should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(!content.contains("add_role"), "add_role gone: {content}");
    assert!(content.contains("has_role"), "has_role kept: {content}");
}

#[test]
fn insert_after_method_in_real_file() {
    let f = tmp_file(&real_rust_file(), "rs");
    let (ok, stdout, _) = runuz(&["insert_after", "--file-path", f.path().to_str().unwrap(), "--symbol", "has_role", "--new-source", "pub fn remove_role(&mut self, role: &str) {\n        self.roles.retain(|r| r != role);\n    }"]);
    assert!(ok, "insert_after should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("remove_role"), "remove_role added: {content}");
    assert!(content.contains("has_role"), "has_role kept: {content}");
}

#[test]
fn replace_imports_in_real_file() {
    let f = tmp_file(&real_rust_file(), "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "imports", "--new-source", "use std::collections::HashMap;\nuse std::path::PathBuf;"]);
    assert!(ok, "replace imports should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("PathBuf"), "should have PathBuf: {content}");
    assert!(!content.contains("std::io"), "old std::io import gone: {content}");
}


#[test]
fn empty_file_read() {
    let f = tmp_file("", "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read empty file should succeed");
    assert!(stdout.contains("0 bytes") || stdout.contains("0 lines"), "should show empty: {stdout}");
}

#[test]
fn whitespace_only_file() {
    let f = tmp_file("   \n\n   \n", "txt");
    let (ok, _stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read whitespace file should succeed");
}

#[test]
fn file_with_bom() {
    let f = tmp_file("\u{feff}fn alpha() {}\n", "rs");
    let (ok, _stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read BOM file should succeed");
}

#[test]
fn large_file_read() {
    let mut content = String::new();
    for i in 0..1000 {
        content.push_str(&format!("fn func_{}() -> u32 {{ {} }}\n", i, i));
    }
    let f = tmp_file(&content, "rs");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read large file should succeed");
    assert!(stdout.contains("func_0"), "should find func_0: {stdout}");
    assert!(stdout.contains("func_999"), "should find func_999: {stdout}");
}

#[test]
fn large_file_replace() {
    let mut content = String::new();
    for i in 0..100 {
        content.push_str(&format!("fn func_{}() -> u32 {{ {} }}\n", i, i));
    }
    let f = tmp_file(&content, "rs");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "func_50", "--new-source", "fn func_50() -> u32 { 999 }"]);
    assert!(ok, "replace in large file should succeed: {stdout}");
    let updated = std::fs::read_to_string(f.path()).unwrap();
    assert!(updated.contains("999"), "should replace func_50: {updated}");
    assert!(updated.contains("func_0"), "should keep func_0: {updated}");
    assert!(updated.contains("func_99"), "should keep func_99: {updated}");
}


#[test]
fn python_file_operations() {
    let f = tmp_file("def hello():\n    print('hello')\n\nclass Greeter:\n    def greet(self):\n        return 'hi'\n", "py");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read python should succeed");
    assert!(stdout.contains("hello"), "should find hello: {stdout}");
    assert!(stdout.contains("Greeter"), "should find Greeter: {stdout}");
}

#[test]
fn typescript_file_operations() {
    let f = tmp_file("function hello(): string {\n  return 'hello';\n}\n\nclass Greeter {\n  greet(): string {\n    return 'hi';\n  }\n}\n", "ts");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read typescript should succeed");
    assert!(stdout.contains("hello"), "should find hello: {stdout}");
    assert!(stdout.contains("Greeter"), "should find Greeter: {stdout}");
}

#[test]
fn go_file_operations() {
    let f = tmp_file("package main\n\nimport \"fmt\"\n\nfunc main() {\n    fmt.Println(\"hello\")\n}\n", "go");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read go should succeed");
    assert!(stdout.contains("main"), "should find main: {stdout}");
}

#[test]
fn javascript_file_operations() {
    let f = tmp_file("function hello() {\n  return 'hello';\n}\n\nclass Greeter {\n  greet() {\n    return 'hi';\n  }\n}\n", "js");
    let (ok, stdout, _) = runuz(&["read", "--file-path", f.path().to_str().unwrap()]);
    assert!(ok, "read javascript should succeed");
    assert!(stdout.contains("hello"), "should find hello: {stdout}");
    assert!(stdout.contains("Greeter"), "should find Greeter: {stdout}");
}


#[test]
fn json_slot_swap() {
    let f = tmp_file("{\"name\": \"old_name\", \"version\": \"1.0.0\"}\n", "json");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "slot name", "--new-source", "\"new_name\""]);
    assert!(ok, "json slot swap should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("new_name"), "should swap name: {content}");
    assert!(content.contains("1.0.0"), "should keep version: {content}");
}

#[test]
fn toml_slot_swap() {
    let f = tmp_file("[package]\nname = \"old_name\"\nversion = \"1.0.0\"\n", "toml");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "slot name", "--new-source", "\"new_name\""]);
    assert!(ok, "toml slot swap should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("new_name"), "should swap name: {content}");
    assert!(content.contains("version"), "should keep version: {content}");
}

#[test]
fn env_slot_swap() {
    let f = tmp_file("DB_HOST=localhost\nDB_PORT=5432\n", "env");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "slot DB_HOST", "--new-source", "production-db"]);
    assert!(ok, "env slot swap should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("production-db"), "should swap host: {content}");
    assert!(content.contains("DB_PORT"), "should keep port: {content}");
}

#[test]
fn markdown_section_slot_swap() {
    let f = tmp_file("# Old Title\n\n## Section 1\n\nContent here.\n", "md");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "slot ## Section 1", "--new-source", "## Renamed Section"]);
    assert!(ok, "markdown slot swap should succeed: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert!(content.contains("Renamed Section"), "should swap section: {content}");
    assert!(content.contains("Old Title"), "should keep title: {content}");
}

#[test]
fn whole_file_replace_on_non_code() {
    let f = tmp_file("old body\n", "txt");
    let (ok, stdout, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--new-source", "new body\n"]);
    assert!(ok, "whole-file replace should succeed on text: {stdout}");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert_eq!(content, "new body\n", "whole file replaced: {content}");
}


#[test]
fn replace_preserves_file_on_syntax_error() {
    let f = tmp_file("fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }\n", "rs");
    let original = std::fs::read_to_string(f.path()).unwrap();
    let (ok, _, _) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha", "--new-source", "fn alpha( { ;;"]);
    assert!(!ok, "replace should fail");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert_eq!(content, original, "file should be untouched after failed replace");
}

#[test]
fn delete_preserves_file_on_missing_symbol() {
    let f = tmp_file("fn alpha() {}\n", "rs");
    let original = std::fs::read_to_string(f.path()).unwrap();
    let (ok, _, _) = runuz(&["delete", "--file-path", f.path().to_str().unwrap(), "--symbol", "nonexistent"]);
    assert!(!ok, "delete should fail");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert_eq!(content, original, "file should be untouched after failed delete");
}

#[test]
fn multi_delete_atomic_rollback() {
    let f = tmp_file("fn alpha() {}\nfn beta() {}\nfn gamma() {}\n", "rs");
    let original = std::fs::read_to_string(f.path()).unwrap();
    let (ok, _, _) = runuz(&["delete", "--file-path", f.path().to_str().unwrap(), "--symbols", "alpha,nonexistent"]);
    assert!(!ok, "multi delete should fail");
    let content = std::fs::read_to_string(f.path()).unwrap();
    assert_eq!(content, original, "file should be untouched after partial failure");
}


#[test]
fn read_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn alpha() {}\n").unwrap();
    std::fs::write(dir.path().join("b.rs"), "fn beta() {}\n").unwrap();
    let (ok, stdout, _) = runuz(&["read", "--file-path", dir.path().to_str().unwrap()]);
    assert!(ok, "read directory should succeed");
    assert!(stdout.contains("a.rs") || stdout.contains("alpha"), "should find a.rs: {stdout}");
}

#[test]
fn read_glob() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn alpha() {}\n").unwrap();
    std::fs::write(dir.path().join("b.rs"), "fn beta() {}\n").unwrap();
    let pattern = format!("{}/**/*.rs", dir.path().display());
    let (ok, stdout, _) = runuz(&["read", "--file-path", &pattern]);
    assert!(ok, "read glob should succeed");
    assert!(stdout.contains("a.rs") || stdout.contains("b.rs"), "should list files: {stdout}");
}

#[test]
fn read_pattern_across_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn alpha() -> u32 { 1 }\n").unwrap();
    std::fs::write(dir.path().join("b.rs"), "fn beta() -> u32 { 2 }\n").unwrap();
    let pattern = format!("{}/**/*.rs", dir.path().display());
    let (ok, stdout, _) = runuz(&["read", "--file-path", &pattern, "--pattern", "fn.*"]);
    assert!(ok, "read pattern should succeed");
    assert!(stdout.contains("alpha") || stdout.contains("beta"), "should find matches: {stdout}");
}

#[test]
fn help_installs_man_page() {
    let dir = tempfile::tempdir().unwrap();
    let cargo_home = dir.path().join("cargo_home");
    let home = dir.path().join("home");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_runuz"))
        .arg("--help")
        .env("CARGO_HOME", &cargo_home)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success(), "help should succeed");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(stdout.contains("now you can also read man runuz"), "man line missing: {stdout}");
    let page = cargo_home.join("share/man/man1/runuz.1");
    let content = std::fs::read_to_string(&page).unwrap();
    assert!(content.contains(".TH RUNUZ 1"), "not a roff man page: {content}");
}

#[test]
fn help_refreshes_a_stale_man_page() {
    let dir = tempfile::tempdir().unwrap();
    let cargo_home = dir.path().join("cargo_home");
    let page = cargo_home.join("share/man/man1/runuz.1");
    std::fs::create_dir_all(page.parent().unwrap()).unwrap();
    std::fs::write(&page, "stale").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_runuz"))
        .arg("--help")
        .env("CARGO_HOME", &cargo_home)
        .env("HOME", dir.path().join("home"))
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(std::fs::read_to_string(&page).unwrap().contains(".TH RUNUZ 1"));
}

fn runuz_stdin(args: &[&str], input: &str) -> (bool, String, String) {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_runuz"))
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

#[test]
fn new_source_dash_reads_stdin() {
    let f = tmp_file("fn alpha() {}\n", "rs");
    let body = "fn alpha() -> &'static str {\n    \"$HOME `quoted` \\\"x\\\"\"\n}";
    let (ok, stdout, stderr) = runuz_stdin(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "alpha", "--new-source", "-"], body);
    assert!(ok, "{stdout}{stderr}");
    assert_eq!(std::fs::read_to_string(f.path()).unwrap(), format!("{body}\n"));
}

#[test]
fn every_subcommand_rejects_unknown_flags() {
    let f = tmp_file("fn alpha() {}\n", "rs");
    let p = f.path().to_str().unwrap();
    for args in [
        vec!["create", "--file-path", "/tmp/x.rs", "--new-sorce", "x"],
        vec!["rename", "--file-path", p, "--symbol", "alpha", "--newname", "b"],
        vec!["read", "--file-path", p, "--symbl", "alpha"],
    ] {
        let (ok, _, stderr) = runuz(&args);
        assert!(!ok && stderr.contains("unknown flag"), "{args:?}: {stderr}");
    }
    let (ok, _, stderr) = runuz(&["read", "--file-path", p, "--symbol", "alpha", "--query", "a"]);
    assert!(!ok && stderr.contains("at most one"), "{stderr}");
}

#[test]
fn writes_keep_mode_symlinks_and_neighbours() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let env = dir.path().join(".env");
    std::fs::write(&env, "API_KEY=old\n").unwrap();
    std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (ok, _, stderr) = runuz(&["replace", "--file-path", env.to_str().unwrap(), "--symbol", "slot API_KEY", "--new-source", "new"]);
    assert!(ok, "{stderr}");
    assert_eq!(std::fs::read_to_string(&env).unwrap(), "API_KEY=new\n");
    assert_eq!(std::fs::metadata(&env).unwrap().permissions().mode() & 0o777, 0o600);

    let real = dir.path().join("real.toml");
    let link = dir.path().join("link.toml");
    std::fs::write(&real, "a = 1\n").unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let (ok, _, stderr) = runuz(&["replace", "--file-path", link.to_str().unwrap(), "--symbol", "slot a", "--new-source", "2"]);
    assert!(ok, "{stderr}");
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "a = 2\n");

    std::fs::write(dir.path().join("foo.tmp"), "notes").unwrap();
    let code = dir.path().join("foo.rs");
    std::fs::write(&code, "fn a() {}\n").unwrap();
    let (ok, _, stderr) = runuz(&["replace", "--file-path", code.to_str().unwrap(), "--symbol", "a", "--new-source", "fn a() { 1; }"]);
    assert!(ok, "{stderr}");
    assert_eq!(std::fs::read_to_string(dir.path().join("foo.tmp")).unwrap(), "notes");
}

#[test]
fn man_page_cargo_example_works() {
    let f = tmp_file("[package]\nname = \"x\"\nversion = \"0.3.0\"\n\n[dependencies]\nserde = \"1\"\n", "toml");
    let (ok, _, stderr) = runuz(&["replace", "--file-path", f.path().to_str().unwrap(), "--symbol", "slot package.version", "--new-source", "\"0.4.0\""]);
    assert!(ok, "{stderr}");
    assert_eq!(
        std::fs::read_to_string(f.path()).unwrap(),
        "[package]\nname = \"x\"\nversion = \"0.4.0\"\n\n[dependencies]\nserde = \"1\"\n"
    );
}

#[test]
fn read_match_lists_hits_with_captures() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.ts"), "function f() {\n  console.log(a, b);\n  console.warn(c);\n}\n").unwrap();
    let (ok, stdout, stderr) = runuz(&["read", "--file-path", dir.path().to_str().unwrap(), "--match", "console.log($$$A)"]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("[1 match(es) across 1 file(s)]"), "{stdout}");
    assert!(stdout.contains("a.ts:2:3 [fn f]\tconsole.log(a, b)  {A=a, b}"), "{stdout}");
}

#[test]
fn rewrite_changes_every_file_or_none() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.py"), "print(1)\nlog(2)\n").unwrap();
    std::fs::write(dir.path().join("b.py"), "def f():\n    print(x, y)\n").unwrap();
    let (ok, stdout, stderr) = runuz(&["rewrite", "--file-path", dir.path().to_str().unwrap(), "--match", "print($$$A)", "--new-source", "logger.info($$$A)"]);
    assert!(ok, "{stderr}");
    assert!(stdout.starts_with("Rewrote 2 match(es) across 2 file(s)"), "{stdout}");
    assert_eq!(std::fs::read_to_string(dir.path().join("a.py")).unwrap(), "logger.info(1)\nlog(2)\n");
    assert_eq!(std::fs::read_to_string(dir.path().join("b.py")).unwrap(), "def f():\n    logger.info(x, y)\n");
    let (ok, _, stderr) = runuz(&["rewrite", "--file-path", dir.path().to_str().unwrap(), "--match", "logger.info($A)", "--new-source", "logger.info($A"]);
    assert!(!ok && stderr.contains("rejected"), "{stderr}");
    assert_eq!(std::fs::read_to_string(dir.path().join("a.py")).unwrap(), "logger.info(1)\nlog(2)\n");
}

#[test]
fn rewrite_respects_symbol_scope_and_where() {
    let f = tmp_file("fn a() { f(1); f(2); }\nfn b() { f(3); }\n", "rs");
    let p = f.path().to_str().unwrap();
    let (ok, _, stderr) = runuz(&["rewrite", "--file-path", p, "--symbol", "a", "--match", "f($N)", "--new-source", "g($N)", "--where", "N~^2$"]);
    assert!(ok, "{stderr}");
    assert_eq!(std::fs::read_to_string(f.path()).unwrap(), "fn a() { f(1); g(2); }\nfn b() { f(3); }\n");
}

#[test]
fn rename_across_a_zig_tree() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src/contract")).unwrap();
    std::fs::write(dir.path().join("build.zig"), "pub fn build(b: *std.Build) void {\n    _ = b.addModule(\"contract\", .{ .root_source_file = b.path(\"src/contract/root.zig\") });\n}\n").unwrap();
    std::fs::write(dir.path().join("src/contract/root.zig"), "pub const PortMapping = struct { host: u16 };\n").unwrap();
    std::fs::write(dir.path().join("src/net.zig"), "const contract = @import(\"contract\");\npub fn ports(p: []const contract.PortMapping) void { _ = p; }\n").unwrap();
    let (ok, stdout, stderr) = runuz(&["rename", "--file-path", dir.path().join("src").to_str().unwrap(), "--symbol", "PortMapping", "--new-name", "PortMap"]);
    assert!(ok, "{stderr}");
    assert!(stdout.starts_with("Renamed 'PortMapping' to 'PortMap' (2 occurrence(s) across 2 files)"), "{stdout}");
    assert_eq!(std::fs::read_to_string(dir.path().join("src/net.zig")).unwrap(), "const contract = @import(\"contract\");\npub fn ports(p: []const contract.PortMap) void { _ = p; }\n");
}

#[test]
fn closed_pipe_is_not_a_crash() {
    use std::io::Read;
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_runuz"))
        .arg("--help")
        .env("HOME", home.path())
        .env("CARGO_HOME", home.path().join("cargo"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0u8; 8];
    child.stdout.take().unwrap().read_exact(&mut first).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_ne!(out.status.code(), Some(101), "panicked: {}", String::from_utf8_lossy(&out.stderr));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
}

#[test]
fn search_is_read() {
    let f = tmp_file("fn alpha() {}\n", "rs");
    let (ok, stdout, _) = runuz(&["search", "--file-path", f.path().to_str().unwrap(), "--query", "alph"]);
    assert!(ok && stdout.contains("fn alpha L1-L1"), "{stdout}");
}
