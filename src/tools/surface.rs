use serde_json::{json, Value};

use crate::ToolDef;

pub struct SurfaceTool {
    pub command: &'static str,
    pub description: &'static str,
    pub props: &'static [&'static str],
    pub required: &'static [&'static str],
}

pub const SURFACE: &[SurfaceTool] = &[
    SurfaceTool {
        command: "read",
        description: "Filesystem analysis: discover, study, and search. Works on any file. Code returns a STRUCTURE-ONLY symbol outline (kinds, names, line ranges, no source dumps) with per-symbol callees as a `→ name, name` suffix; configs and docs return an anchor outline; extensionless files return content. Path auto-detection: file | directory | glob. Pick at most one modifier: symbol (any address, the same one the writers take: NAME or rung 'token|slot|statement|block <text>'; outputs that unit numbered by line, with its attached docs/decorators and within:/calls: lines for code names), query (symbol names and config slot paths, structure listing only), pattern (regex over CONTENT), match (a code pattern with $A / $$$ARGS placeholders, listed with captures; symbol may narrow it, where filters captures).",
        props: &["file_path", "symbol", "query", "pattern", "match", "where"],
        required: &["file_path"],
    },
    SurfaceTool {
        command: "create",
        description: "Create a new file and its missing parent directories; fails if it exists. Code is parsed and JSON/TOML/YAML validated first; a broken new_source creates nothing.",
        props: &["file_path", "new_source"],
        required: &["file_path"],
    },
    SurfaceTool {
        command: "replace",
        description: "Replace an addressed unit, or the whole file when symbol is omitted. symbol is ANY address: a NAME (code: fn, Type.method, Foo#2 for the second Foo, imports, sub-walks alpha.body / alpha.when.otherwise#2) or a rung 'token <t>' | 'slot <path>' | 'statement <t>' | 'block <t>'. A NAME covers its decorators, doc comments and export. On prose (md, txt) a NAME is a heading path with units paragraph, sentence, item, code, table, heading and #N pins: 'Setup.sentence#2', 'Setup.heading'. slot is a key path in JSON/TOML/YAML/env (package.version, items.0.name) or a markdown heading; replace swaps the value (or the whole entry when new_source restates the key) and a section's body. An address matching several places fails and lists them; pin with #N. new_source is re-indented to where it lands; empty new_source deletes. symbols A,B = one atomic edit: new_source replaces the first, the rest are deleted. Every write is re-parsed (code, JSON, TOML, YAML) and a broken result writes nothing. Success prints the edited lines with numbers.",
        props: &["file_path", "symbol", "symbols", "new_source"],
        required: &["file_path"],
    },
    SurfaceTool {
        command: "insert_before",
        description: "Insert new_source on its own lines above the anchor (symbol: a NAME or a rung 'token|slot|statement|block <t>'), re-indented to the anchor. Rust fields get their comma; JSON members get theirs. Re-parsed and validated like replace.",
        props: &["file_path", "symbol", "new_source"],
        required: &["file_path", "symbol"],
    },
    SurfaceTool {
        command: "insert_after",
        description: "Insert new_source on its own lines below the anchor's line (after its terminator or trailing comment), re-indented to the anchor. An anchor inside a statement (main.call#2) inserts after that statement. Rust fields and JSON members get their comma. Re-parsed and validated like replace.",
        props: &["file_path", "symbol", "new_source"],
        required: &["file_path", "symbol"],
    },
    SurfaceTool {
        command: "delete",
        description: "Delete an addressed unit with what is attached to it (decorators, doc comments, export, a trailing comma or semicolon, its blank lines): symbol NAME, a rung 'token|slot|statement|block <t>' (a slot removes the whole entry or section), or symbols A,B for several code names at once.",
        props: &["file_path", "symbol", "symbols"],
        required: &["file_path"],
    },
    SurfaceTool {
        command: "rename",
        description: "Rename within one code file, scope aware: a free item is renamed at its definition and uses but not at Other::name or x.name; a member (Type.method, Type.field) at its definition and member access (x.m, self.m, this.m, Self::m); a local by its scope (fn_name.local). Strings and comments are untouched. file_path may be a directory or glob: references are followed through imports, aliases and packages, and every file is checked before any is written. On prose (md, txt) every word form is renamed (grove, groves, grove's, Grove), keeping case and a/an, skipping code and links; 'Setup.grove' limits it to one section. Other text files rename the plain word.",
        props: &["file_path", "symbol", "new_name"],
        required: &["file_path", "symbol", "new_name"],
    },
    SurfaceTool {
        command: "rewrite",
        description: "Structural search and replace across a file, directory or glob. match is code in the file's language with placeholders: $A one node, $$$ARGS any run of siblings, $_ one node unbound; a name used twice must match the same text. new_source is the template, using the same names ('' deletes each match). where holds NAME~regex or NAME!~regex lines that captures must satisfy. symbol keeps only matches inside that unit (e.g. Server.start). Every changed file is re-parsed and all are validated before any is written. Preview with read match=... first.",
        props: &["file_path", "match", "new_source", "symbol", "where"],
        required: &["file_path", "match", "new_source"],
    },
];

pub fn advertised_defs() -> Vec<ToolDef> {
    SURFACE.iter().map(|t| {
        let mut props = serde_json::Map::new();
        for p in t.props {
            props.insert(p.to_string(), json!({"type": "string"}));
        }
        ToolDef {
            name: format!("runuz_{}", t.command),
            description: t.description.to_string(),
            input_schema: json!({
                "type": "object",
                "properties": props,
                "required": t.required,
            }),
        }
    }).collect()
}

pub fn surface_json() -> Value {
    json!(advertised_defs().iter().map(|d| json!({
        "name": d.name,
        "description": d.description,
        "inputSchema": d.input_schema,
    })).collect::<Vec<_>>())
}