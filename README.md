# runuz

runuz reads, searches and edits files by their structure. Code goes
through tree-sitter (the languages below), configs through their own
parsers (JSON, TOML, YAML, env), markdown by its sections, and any other
text by line, paragraph or word. It renames across a tree by following
imports, and rewrites by code pattern (`console.log($$$A)` →
`logger.debug($$$A)`), scoped to a symbol when you want. Every write is
re-parsed before it lands. It ships as a single binary.

## Install

```sh
cargo install runuz
```

## Usage

The command line is the documentation. `runuz --help` prints the whole
surface:

```sh
runuz --help
```

To learn more, see `man runuz`.

## Search

`read` never writes, and `search` is the same command:

```sh
runuz search --file-path src --pattern 'TODO'           # grep, each hit tagged with its function
runuz search --file-path src --match 'console.log($$$A)' # code by structure, with captures
runuz search --file-path src --query handler            # symbols and config keys by name
runuz read   --file-path src/main.rs --symbol Server.start  # one unit, numbered by line
```

## Supported files

- [x] Rust (`rs`)
- [x] Python (`py`, `pyi`)
- [x] Go (`go`)
- [x] JavaScript (`js`, `jsx`, `mjs`, `cjs`)
- [x] TypeScript (`ts`)
- [x] TSX (`tsx`)
- [x] HTML (`html`, `htm`, `xhtml`)
- [x] XML (`xml`, `svg`, `xsl`)
- [x] C (`c`)
- [x] C++ (`cc`, `cpp`, `cxx`, `h`, `hpp`, `hh` and kin)
- [x] Java (`java`)
- [x] Ruby (`rb`, `rake`, `gemspec`, `Rakefile`, `Gemfile`)
- [x] Zig (`zig`)
- [x] Bash (`sh`, `bash`)
- [x] Extensionless scripts, by their `#!` line (sh/bash, python, ruby, node)
- [x] Structured files (`json`, `yaml`, `toml`, `env`)
- [x] Any other text file, by token, line or paragraph

## License

MIT. See `LICENSE`.
