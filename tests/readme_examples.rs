//! Every `introspect` and `query` command in the README is one Plenum accepts.

#![allow(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::panic,
    reason = "test code"
)]
#![cfg(unix)]

use plenum::{DatabaseType, ReadOnlySql};
use std::path::Path;
use std::process::Command;

fn examples(readme: &str) -> Vec<String> {
    let mut found = Vec::new();
    for block in readme.split("```bash\n").skip(1) {
        let block = block.split("```").next().unwrap_or_default().replace("\\\n", " ");
        for command in block.split("\nplenum ").flat_map(|part| part.split("\n#")) {
            let command = command.trim().trim_start_matches("plenum ");
            if command.starts_with("introspect ") || command.starts_with("query ") {
                found.push(format!("plenum {command}"));
            }
        }
    }
    found
}

#[test]
fn readme_commands_are_valid() {
    let binary = Path::new(env!("CARGO_BIN_EXE_plenum"));
    let directory = std::env::temp_dir().join(format!("plenum-readme-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("create scratch dir");
    let examples = examples(include_str!("../README.md"));
    assert!(examples.len() > 10, "found only {examples:?}");
    for example in examples {
        let output = Command::new("/bin/sh")
            .args(["-c", &example])
            .current_dir(&directory)
            .env("PATH", binary.parent().expect("binary directory"))
            .env("HOME", &directory)
            .env("XDG_CONFIG_HOME", &directory)
            .output()
            .expect("run example");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(r#""ok":"#), "{example}\nprinted no envelope: {stdout}");
        assert!(!stdout.contains("INVALID_INPUT"), "{example}\nis not valid: {stdout}");
    }
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn readme_lists_exactly_the_statements_each_engine_permits() {
    let readme = include_str!("../README.md");
    for (name, engine) in [
        ("PostgreSQL", DatabaseType::Postgres),
        ("MySQL", DatabaseType::MySQL),
        ("SQLite", DatabaseType::SQLite),
        ("DuckDB", DatabaseType::DuckDB),
        ("ClickHouse", DatabaseType::ClickHouse),
    ] {
        let refusal = ReadOnlySql::check("NOSUCH 1", engine).expect_err("must refuse").message();
        let allowed = refusal.split_once("(allowed: ").and_then(|(_, rest)| rest.split_once(')'));
        let allowed = allowed.expect("the refusal lists what is allowed").0.replace(", ", "`, `");
        let row = format!("| {name} | `{allowed}` |\n");
        assert!(readme.contains(&row), "README.md must have the row\n{row}");
    }
}
