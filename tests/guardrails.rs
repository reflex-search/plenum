//! Fails when `src/` breaks a project rule, and proves each rule with one bad and one good snippet.
//! Rules clippy can express live in `clippy.toml` and the `[lints]` tables of `Cargo.toml`.
//! Tests that read the repository start with `repository_`, so `.cargo/mutants.toml` can skip them.

#![allow(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::unwrap_used,
    reason = "test code"
)]

#[path = "guardrails/lexer.rs"]
mod lexer;
#[path = "guardrails/rules.rs"]
mod rules;

use rules::{Tree, Violation};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

type Rule = fn(&Tree) -> Vec<Violation>;

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn rust_files(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
}

fn repo_tree() -> Tree {
    let mut files = Vec::new();
    rust_files(&repo().join("src"), &mut files);
    assert!(files.len() > 5, "src/ was not found, so nothing would be checked");
    Tree::new(files.into_iter().map(|path| {
        let name = path.strip_prefix(repo()).unwrap().to_string_lossy().replace('\\', "/");
        (name, fs::read_to_string(&path).unwrap())
    }))
}

fn assert_clean(violations: &[Violation]) {
    let list = violations.iter().fold(String::new(), |mut list, v| {
        writeln!(list, "{v}").unwrap();
        list
    });
    assert!(violations.is_empty(), "{} violation(s):\n{list}", violations.len());
}

#[test]
fn repository_layers_import_only_lower_layers() {
    assert_clean(&rules::layers(&repo_tree()));
}

#[test]
fn repository_engines_are_isolated() {
    assert_clean(&rules::engine_isolation(&repo_tree()));
}

#[test]
fn repository_has_no_plain_comments() {
    assert_clean(&rules::plain_comments(&repo_tree()));
}

#[test]
fn repository_doc_comments_are_short() {
    assert_clean(&rules::doc_length(&repo_tree()));
}

#[test]
fn repository_has_no_ticket_tags() {
    assert_clean(&rules::ticket_tags(&repo_tree()));
}

#[test]
fn repository_builds_sql_only_in_engine_sql_modules() {
    assert_clean(&rules::sql_text(&repo_tree()));
}

#[test]
fn repository_classifies_sql_only_in_capability() {
    assert_clean(&rules::sql_classification(&repo_tree()));
}

#[test]
fn repository_files_are_small() {
    assert_clean(&rules::file_size(&repo_tree()));
}

#[test]
fn repository_lint_escapes_belong_to_owners() {
    assert_clean(&rules::lint_escapes(&repo_tree()));
}

#[test]
fn repository_docs_name_only_paths_that_exist() {
    let mut found = Vec::new();
    for doc in ["CLAUDE.md", "ARCHITECTURE.md", "CONTRIBUTING.md"] {
        let text = fs::read_to_string(repo().join(doc)).unwrap();
        found.extend(rules::doc_paths(doc, &text, |path| repo().join(path).exists()));
    }
    assert_clean(&found);
}

#[test]
fn repository_docs_link_only_to_files_that_exist() {
    let mut found = Vec::new();
    for entry in fs::read_dir(repo()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "md") {
            let doc = path.file_name().unwrap().to_string_lossy();
            let text = fs::read_to_string(&path).unwrap();
            found.extend(rules::doc_links(&doc, &text, |target| repo().join(target).exists()));
        }
    }
    assert_clean(&found);
}

#[test]
fn repository_mcp_config_works_on_any_machine() {
    let config = fs::read_to_string(repo().join(".mcp.json")).unwrap();
    assert!(
        !config.contains("\"/"),
        "use ${{VAR:-default}} instead of an absolute path:\n{config}"
    );
}

fn lines(rule: Rule, files: &[(&str, &str)]) -> Vec<usize> {
    let files = files.iter().map(|(path, text)| ((*path).to_string(), (*text).to_string()));
    rule(&Tree::new(files)).iter().map(|v| v.line).collect()
}

#[track_caller]
fn flags(rule: Rule, path: &str, code: &str) {
    assert!(!lines(rule, &[(path, code)]).is_empty(), "must be flagged in {path}: {code}");
}

#[track_caller]
fn passes(rule: Rule, path: &str, code: &str) {
    let found = lines(rule, &[(path, code)]);
    assert!(found.is_empty(), "must pass in {path}: {code}");
}

#[test]
fn layers_flag_upward_imports_in_every_spelling() {
    for (path, code) in [
        ("src/error.rs", "use crate::output::Envelope;"),
        ("src/output.rs", "use crate::{error::Result, engine::QueryResult};"),
        ("src/output.rs", "fn f() { let _ = crate::config::load(); }"),
        ("src/engine/mod.rs", "use super::config::Store;"),
        ("src/engine/mysql/mod.rs", "use super::super::config as c;"),
        ("src/engine/mysql/sql.rs", "use plenum::config::{self};"),
        ("src/config/mod.rs", "fn f() -> crate::commands::query::Args { todo!() }"),
        ("src/config/store.rs", "mod inner { use super::super::super::mcp::serve; }"),
        ("src/capability/mod.rs", "use crate::engine::{DatabaseType, Capabilities};"),
        ("src/capability/mod.rs", "use crate::engine;"),
        ("src/engine/mod.rs", "use crate::*;"),
        ("src/dsn.rs", "fn f() {}"),
        ("src/helpers.rs", "fn f() {}"),
        ("src/engine/mod.rs", "use crate::r#config::Store;"),
    ] {
        flags(rules::layers, path, code);
    }
}

#[test]
fn layers_pass_downward_imports_and_test_code() {
    for (path, code) in [
        ("src/output.rs", "use crate::error::PlenumError;"),
        ("src/capability/mod.rs", "use crate::engine::DatabaseType;"),
        ("src/engine/mysql/mod.rs", "use super::{QueryResult, super::error::Result};"),
        ("src/config/store.rs", "use super::credentials::read; use crate::engine::SslMode;"),
        ("src/main.rs", "use plenum::{commands::query, mcp::serve}; mod wizard;"),
        ("src/error.rs", "#[cfg(test)] mod tests { use crate::engine::DatabaseType; }"),
        ("src/error.rs", "/// See crate::engine::X\nconst S: &str = \"crate::engine::X\";"),
        ("src/lib.rs", "pub mod engine; pub use engine::QueryResult;"),
        ("src/engine/mod.rs", "pub(crate) fn f() {} pub(super) fn g() {}"),
    ] {
        passes(rules::layers, path, code);
    }
}

#[test]
fn layers_see_through_crate_root_re_exports() {
    let lib = ("src/lib.rs", "pub use config::Store; pub use error::Result as Outcome;");
    assert_eq!(lines(rules::layers, &[lib, ("src/engine/mod.rs", "use crate::Store;")]), [1]);
    let allowed = lines(rules::layers, &[lib, ("src/engine/mod.rs", "use crate::Outcome;")]);
    assert_eq!(allowed, Vec::<usize>::new());
}

#[test]
fn engine_isolation_flags_foreign_engines() {
    for (path, code) in [
        ("src/engine/mysql/mod.rs", "use crate::engine::postgres::quote;"),
        ("src/engine/mysql/mod.rs", "use super::{sqlite, QueryResult};"),
        ("src/engine/mysql/mod.rs", "use super::*; fn f() { sqlite::quote(); }"),
        ("src/mcp.rs", "use crate::engine; fn f() { engine::duckdb::open(); }"),
        ("src/lib.rs", "pub use engine::sqlite::SqliteEngine;"),
        ("src/main.rs", "fn f() { MySqlEngine::execute(); }"),
        ("src/engine/shared/mod.rs", "fn f() {}"),
    ] {
        flags(rules::engine_isolation, path, code);
    }
}

#[test]
fn engine_isolation_passes_the_selector_and_an_engines_own_folder() {
    for (path, code) in [
        ("src/engine/mod.rs", "pub mod mysql; fn f() { mysql::MySqlEngine::execute(); }"),
        (
            "src/engine/duckdb/mod.rs",
            "use duckdb::Config; use crate::engine::duckdb::sql; struct DuckDbEngine;",
        ),
        ("src/mcp.rs", "fn f() { crate::engine::execute(DatabaseType::MySQL, \"mysql::x\"); }"),
        ("src/engine/mysql/mod.rs", "use crate::engine::{DatabaseEngine, QueryResult};"),
    ] {
        passes(rules::engine_isolation, path, code);
    }
}

#[test]
fn plain_comments_flag_every_form() {
    for code in [
        "// note",
        "fn f() {} // note",
        "/* note */",
        "/* a /* nested */ b */ fn f() {}",
        "//// four slashes",
        "/**/",
        "#[cfg(test)] mod tests { // note\n }",
        "const Q: char = '\"'; // note",
        "fn f<'a>(x: &'a str) {} // note",
    ] {
        flags(rules::plain_comments, "src/a.rs", code);
    }
}

#[test]
fn plain_comments_pass_docs_and_strings() {
    for code in [
        "//! module\n/// item\n/** block */ fn f() {}",
        "const A: &str = \"https://example.com /* no */\";",
        "const A: &str = r#\"a \" // no\"#; const B: &[u8] = br\"// no\";",
        "const A: &str = \"\\\" // no\"; const C: [char; 3] = ['/', '\\'', '\"'];",
        "const A: u8 = b'\"'; const B: &str = \"// no\"; fn r#type() {}",
    ] {
        passes(rules::plain_comments, "src/a.rs", code);
    }
}

#[test]
fn doc_length_flags_only_blocks_over_the_limit() {
    let item = |n| format!("{}fn f() {{}}", "/// x\n".repeat(n));
    let module = |n| "//! x\n".repeat(n);
    flags(rules::doc_length, "src/a.rs", &item(rules::MAX_ITEM_DOC_LINES + 1));
    passes(rules::doc_length, "src/a.rs", &item(rules::MAX_ITEM_DOC_LINES));
    flags(rules::doc_length, "src/a.rs", &module(rules::MAX_MODULE_DOC_LINES + 1));
    passes(rules::doc_length, "src/a.rs", &module(rules::MAX_MODULE_DOC_LINES));
    flags(rules::doc_length, "src/a.rs", "/** a\nb\nc\nd\ne\nf */ fn f() {}");
}

#[test]
fn ticket_tags_flag_tags_anywhere() {
    for code in
        ["/// See REF-12", "const A: &str = \"REF-7\";", "fn ref_281_works() {}", "//! Phase 3"]
    {
        flags(rules::ticket_tags, "src/a.rs", code);
    }
    for code in
        ["/// SHA-256 and RUSTSEC-2026-0391", "let href_1 = xref_2;", "/// a two-phase commit"]
    {
        passes(rules::ticket_tags, "src/a.rs", code);
    }
}

#[test]
fn sql_text_flags_assembled_sql() {
    for code in [
        "fn f() { format!(\"PRAGMA table_info({t})\"); }",
        "fn f() { format!(\"EXPLAIN (FORMAT JSON) {sql}\"); }",
        "fn f() { format!(\"SET statement_timeout = '{ms}ms'\"); }",
        "fn f() { format!(r#\"SELECT id\n FROM \"{t}\"\"#); }",
        "fn f() { write!(out, \" WHERE {column} = 1\"); }",
        "fn f() { sql.push_str(\" LIMIT 5\"); }",
        "fn f() { \"SELECT * FROM \".to_string() + table; }",
        "fn f() { format!(\n    \"/* hint */ SELECT a FROM {t}\"\n); }",
    ] {
        flags(rules::sql_text, "src/engine/mysql/mod.rs", code);
    }
}

#[test]
fn sql_text_passes_builders_constants_and_messages() {
    let builder = "fn f() { format!(\"PRAGMA table_info({t})\"); }";
    passes(rules::sql_text, "src/engine/sqlite/sql.rs", builder);
    flags(rules::sql_text, "src/engine/sql.rs", builder);
    flags(rules::sql_text, "src/sql.rs", builder);
    for code in [
        "fn f() { conn.prepare(\"SELECT name FROM sqlite_master\"); }",
        "fn f() { format!(\"EXPLAIN failed: {e}\"); }",
        "fn f() { format!(\"Failed to read EXPLAIN JSON: {e}\"); }",
        "fn f() { format!(\"Select a connection from {path}\"); }",
        "#[test] fn t() { format!(\"DROP TABLE {t}\"); }",
    ] {
        passes(rules::sql_text, "src/engine/sqlite/mod.rs", code);
    }
}

#[test]
fn sql_classification_flags_text_inspection() {
    for code in [
        "fn f() { q.starts_with(\"SELECT\"); }",
        "fn f() { upper.contains(\" INTO \"); }",
        "fn f() { text.trim().starts_with(\"insert \"); }",
        "fn f() { sql.trim_start().to_uppercase(); }",
        "fn f() { inner_sql.as_str().contains(';'); }",
        "fn f() { q.starts_with(&[\"SHOW\", \"DESC\"]); }",
        "fn f() { matches!(word, \"SELECT\" | \"WITH\"); }",
        "fn f() { if word == \"PRAGMA\" {} }",
        "fn f() { match word { \"EXPLAIN\" => 1, _ => 0 }; }",
    ] {
        flags(rules::sql_classification, "src/engine/mysql/mod.rs", code);
        passes(rules::sql_classification, "src/capability/lexer.rs", code);
    }
}

#[test]
fn sql_classification_passes_other_text_checks() {
    for code in [
        "fn f() { type_name.starts_with(\"DECIMAL(\"); version.to_uppercase(); }",
        "fn f() { dsn.strip_prefix(\"mysql://\"); index_def.contains(\"UNIQUE INDEX\"); }",
        "fn f() { sql.is_empty(); run(sql).contains(\"timeout\"); }",
        "const PROBE: &str = \"SELECT\"; fn f() { conn.execute(\"SELECT 1\"); }",
        "#[cfg(test)] mod tests { fn f() { q.starts_with(\"SELECT\"); } }",
    ] {
        passes(rules::sql_classification, "src/engine/mysql/mod.rs", code);
    }
}

#[test]
fn file_size_counts_only_code_outside_tests() {
    let code = "fn f() {}\n".repeat(rules::MAX_CODE_LINES);
    let tests = "#[cfg(test)]\nmod tests {\n    fn t() {}\n\n}\n";
    passes(rules::file_size, "src/a.rs", &format!("{code}{tests}"));
    flags(rules::file_size, "src/a.rs", &format!("{code}fn g() {{}}\n{tests}"));
    flags(rules::file_size, "src/a.rs", &format!("#[cfg(not(test))]\n{code}"));
}

#[test]
fn files_reached_only_through_test_modules_are_test_code() {
    let sql = "fn f() { format!(\"DROP TABLE {t}\"); }";
    let parent = ("src/engine/mysql/mod.rs", "#[cfg(test)]\nmod tests;\n#[cfg(kani)] mod proofs;");
    for path in [
        "src/engine/mysql/tests.rs",
        "src/engine/mysql/tests/more.rs",
        "src/engine/mysql/proofs.rs",
    ] {
        assert!(lines(rules::sql_text, &[parent, (path, sql)]).is_empty(), "{path}");
    }
    assert_eq!(lines(rules::sql_text, &[parent, ("src/engine/mysql/run.rs", sql)]), [1]);
}

#[test]
fn a_test_item_does_not_hide_the_code_after_it() {
    let bad = "fn f() { format!(\"DROP TABLE {t}\"); }";
    for test_item in [
        "#[cfg(test)] use a::{b, c};",
        "#[cfg(test)] fn t<A, B>(x: [u8; 3]) -> u8 { 1 }",
        "#[cfg(test)] #[derive(Debug)] struct S;",
        "struct S { #[cfg(test)] a: u8, b: u8 }",
        "#[test] fn t() { let s = \"}\"; let c = '{'; }",
        "#[cfg(any(test, feature = \"x\"))] ",
    ] {
        flags(rules::sql_text, "src/a.rs", &format!("{test_item} {bad}"));
    }
}

#[test]
fn lint_escapes_flag_allow_and_expect_outside_owners() {
    for (path, code) in [
        ("src/a.rs", "#[allow(dead_code, reason = \"later\")] fn f() {}"),
        ("src/a.rs", "#![allow(clippy::panic)]"),
        ("src/a.rs", "#[cfg_attr(not(test), allow(dead_code))] fn f() {}"),
        ("src/config/store.rs", "#![expect(clippy::disallowed_methods, reason = \"x\")]"),
        (
            "src/commands/query.rs",
            "#[expect(clippy::disallowed_methods, reason = \"x\")] fn f() {}",
        ),
        ("src/engine/mod.rs", "#[expect(clippy::print_stdout, reason = \"x\")] fn f() {}"),
        ("src/config/store.rs", "#[expect(clippy::disallowed_types, reason = \"x\")] fn f() {}"),
    ] {
        flags(rules::lint_escapes, path, code);
    }
}

#[test]
fn lint_escapes_pass_owners_and_test_builds() {
    for (path, code) in [
        ("src/config/store.rs", "#[expect(clippy::disallowed_methods, reason = \"x\")] fn f() {}"),
        ("src/output.rs", "#[expect(clippy::print_stdout, reason = \"x\")] fn f() {}"),
        ("src/engine/mod.rs", "#[expect(clippy::cast_lossless, reason = \"x\")] fn f() {}"),
        ("src/lib.rs", "#![cfg_attr(test, allow(clippy::disallowed_methods, reason = \"x\"))]"),
        ("src/a.rs", "#[arg(allow_hyphen_values = true)] struct S;"),
    ] {
        passes(rules::lint_escapes, path, code);
    }
}

#[test]
fn doc_paths_flag_only_missing_paths() {
    let known = [
        "src",
        "src/engine",
        "src/engine/mod.rs",
        "tests/live/mysql",
        "tests/live/postgres",
        "src/a.rs",
    ];
    let missing = |text: &str| {
        let found =
            rules::doc_paths("X.md", text, |path| known.contains(&path.trim_end_matches('/')));
        found.iter().map(|v| v.line).collect::<Vec<_>>()
    };
    assert_eq!(missing("ok\nsee `src/engines/`."), [2]);
    assert_eq!(missing("run tests/live/{mysql,sqlite}/ now"), [1]);
    assert_eq!(missing("src/engine/\n├── mod.rs  # x\n└── gone/\n    └── mod.rs"), [3, 4]);
    assert_eq!(missing("see [x](GONE.md)"), [1]);
    for fine in [
        "`src/engine/`, src/a.rs. (src/**/*.rs) and `tests/live/{mysql,postgres}/`",
        "src/\n├── engine/\n│   └── mod.rs\n└── a.rs",
        "/home/user/src/x.rs and ~/.config/plenum/connections.json and .plenum/config.json",
    ] {
        assert!(missing(fine).is_empty(), "{fine}");
    }
}

#[test]
fn doc_links_flag_only_missing_relative_targets() {
    let missing = |text: &str| {
        let found = rules::doc_links("X.md", text, |target| ["A.md", "schemas/"].contains(&target));
        found.iter().map(|v| v.line).collect::<Vec<_>>()
    };
    assert_eq!(missing("[a](A.md)\n[a](A.md) or [b](LICENSE-MIT)"), [2]);
    assert_eq!(missing("[b](gone/B.md#part)"), [1]);
    let fine = "[a](A.md#part) [b](schemas/) [c](#part) [d](https://x.org/y) [e](mailto:a@x.org)";
    assert_eq!(missing(fine), Vec::<usize>::new());
}

/// Snippets with the clippy or rustc lint that must reject them.
const CLIPPY_BAD: &[(&str, &str)] = &[
    ("clippy::unwrap_used", "pub fn f(x: Option<u8>) -> u8 { x.unwrap() }"),
    ("clippy::expect_used", "pub fn f(x: Option<u8>) -> u8 { x.expect(\"x\") }"),
    ("clippy::panic", "pub fn f() { panic!(\"x\") }"),
    ("clippy::unreachable", "pub fn f() { unreachable!() }"),
    ("clippy::todo", "pub fn f() { todo!() }"),
    ("clippy::unimplemented", "pub fn f() { unimplemented!() }"),
    ("clippy::dbg_macro", "pub fn f(x: u8) -> u8 { dbg!(x) }"),
    ("clippy::print_stdout", "pub fn f() { println!(\"x\") }"),
    ("clippy::print_stderr", "pub fn f() { eprintln!(\"x\") }"),
    ("clippy::as_conversions", "pub fn f(x: u64) -> u32 { x as u32 }"),
    ("clippy::disallowed_types", "pub type T = std::collections::HashMap<u8, u8>;"),
    ("clippy::disallowed_types", "pub type T = std::collections::HashSet<u8>;"),
    ("clippy::disallowed_methods", "pub fn f() -> bool { std::fs::write(\"a\", \"b\").is_ok() }"),
    ("clippy::disallowed_methods", "pub fn f() -> bool { std::fs::File::create(\"a\").is_ok() }"),
    (
        "clippy::disallowed_methods",
        "pub fn f() -> std::fs::OpenOptions { std::fs::OpenOptions::new() }",
    ),
    ("clippy::disallowed_methods", "pub fn f() -> bool { std::env::var(\"A\").is_ok() }"),
    (
        "clippy::disallowed_methods",
        "pub fn f() -> std::process::Command { std::process::Command::new(\"a\") }",
    ),
    ("clippy::disallowed_methods", "pub fn f() -> std::io::Stdout { std::io::stdout() }"),
    ("clippy::disallowed_macros", "pub fn f(x: u8) { assert!(x > 1) }"),
    (
        "clippy::allow_attributes",
        "#[allow(clippy::panic, reason = \"x\")] pub fn f() { panic!(\"x\") }",
    ),
    (
        "clippy::allow_attributes_without_reason",
        "#[expect(clippy::panic)] pub fn f() { panic!(\"x\") }",
    ),
    (
        "clippy::too_many_arguments",
        "pub fn f(_: u8, _: u8, _: u8, _: u8, _: u8, _: u8, _: u8, _: u8) {}",
    ),
    ("unsafe_code", "pub fn f() { unsafe {} }"),
    ("dead_code", "fn f() {}"),
];

const CLIPPY_GOOD: &str = r#"
use std::collections::{BTreeMap, BTreeSet};
pub fn f(x: Option<u8>, _: u8, _: u8, _: u8, _: u8, _: u8, _: u8) -> u64 {
    x.map_or(0, u64::from)
}
pub fn millis(x: u128) -> u64 {
    u64::try_from(x).unwrap_or(u64::MAX)
}
pub fn sizes(a: &BTreeMap<u8, u8>, b: &BTreeSet<u8>) -> usize {
    a.len() + b.len()
}
#[expect(clippy::disallowed_methods, reason = "this module owns writing the config file")]
pub fn store() -> bool {
    std::fs::write("a", "b").is_ok()
}
#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        std::env::var("A").unwrap();
        assert_eq!(1_u64 as u32, 1);
        println!("x");
    }
}
"#;

/// The line `src/lib.rs` and `src/main.rs` carry: clippy checks shipped code in the non-test build.
const TEST_BUILD_EXEMPTION: &str = r#"#![cfg_attr(test, allow(
    clippy::as_conversions, clippy::disallowed_macros, clippy::disallowed_methods, clippy::disallowed_types,
    clippy::unreachable, reason = "test code"))]"#;

/// Runs clippy with this repository's real `[lints]` and `clippy.toml` on a throwaway crate.
#[test]
fn repository_clippy_configuration_rejects_each_banned_call() {
    let manifest = fs::read_to_string(repo().join("Cargo.toml")).unwrap();
    let mut lints = String::new();
    let mut in_lints = false;
    for line in manifest.lines() {
        if line.starts_with('[') {
            in_lints = line.starts_with("[lints");
        }
        if in_lints {
            writeln!(lints, "{line}").unwrap();
        }
    }

    let fixture = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clippy-fixture");
    fs::create_dir_all(fixture.join("src")).unwrap();
    let package =
        "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[workspace]\n";
    fs::write(fixture.join("Cargo.toml"), format!("{package}{lints}")).unwrap();
    let mut lib = format!("//! Fixture.\n{TEST_BUILD_EXEMPTION}\npub mod good;\n");
    fs::write(fixture.join("src/good.rs"), CLIPPY_GOOD).unwrap();
    for (n, (_, code)) in CLIPPY_BAD.iter().enumerate() {
        writeln!(lib, "pub mod bad_{n};").unwrap();
        fs::write(fixture.join(format!("src/bad_{n}.rs")), code).unwrap();
    }
    fs::write(fixture.join("src/lib.rs"), lib).unwrap();

    let output = Command::new(env!("CARGO"))
        .args(["clippy", "--offline", "--all-targets", "--message-format=json", "--target-dir"])
        .arg(fixture.join("target"))
        .current_dir(&fixture)
        .env("CLIPPY_CONF_DIR", repo())
        .env_remove("RUSTFLAGS")
        .output()
        .unwrap();
    let hits: Vec<(String, String)> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|json| {
            let message = &json["message"];
            let file = message["spans"][0]["file_name"].as_str()?;
            Some((file.to_string(), message["code"]["code"].as_str().unwrap_or("").to_string()))
        })
        .collect();
    let log = String::from_utf8_lossy(&output.stderr);
    for (n, (lint, code)) in CLIPPY_BAD.iter().enumerate() {
        let hit = (format!("src/bad_{n}.rs"), (*lint).to_string());
        assert!(hits.contains(&hit), "{lint} must reject: {code}\n{hits:?}\n{log}");
    }
    let banned = |lint: &str| CLIPPY_BAD.iter().any(|(bad, _)| *bad == lint);
    let good = hits.iter().filter(|(file, lint)| !file.starts_with("src/bad_") && banned(lint));
    let good: Vec<_> = good.collect();
    assert!(good.is_empty(), "allowed code was rejected: {good:?}\n{log}");
}
