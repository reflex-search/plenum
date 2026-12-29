//! The CLI and the MCP server are two spellings of the same commands.
//!
//! Every request here is written once, as MCP tool arguments, and sent to the compiled binary both
//! ways: as CLI flags and as a `tools/call`. Both must give the same data or the same error code.

#![allow(
    clippy::as_conversions,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "test code"
)]
#![cfg(feature = "sqlite")]

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_plenum");

/// A project with saved connections, and an unrelated directory to run from.
struct Project {
    root: PathBuf,
}

impl Project {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("plenum-parity-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["project/.plenum", "elsewhere", "xdg"] {
            std::fs::create_dir_all(root.join(dir)).expect("create scratch dir");
        }
        let project = Self { root };
        seed(
            &project.db("app.db"),
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL CHECK (email LIKE '%@%'));
             CREATE UNIQUE INDEX idx_email ON users (email);
             CREATE VIEW emails AS SELECT email FROM users;
             INSERT INTO users (email) VALUES ('a@x'), ('b@x'), ('c@x'), ('d@x');",
        );
        seed(&project.db("next.db"), "CREATE TABLE orders (id INTEGER PRIMARY KEY);");
        let config = json!({
            "connections": {
                "app": { "engine": "sqlite", "file": project.db("app.db") },
                "next": { "engine": "sqlite", "file": project.db("next.db") }
            },
            "default": "app"
        });
        std::fs::write(project.dir("project/.plenum/config.json"), config.to_string())
            .expect("write config");
        project
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn db(&self, name: &str) -> PathBuf {
        self.root.join("project").join(name)
    }

    fn command(&self, args: &[String]) -> Command {
        let mut command = Command::new(BIN);
        command
            .args(args)
            .current_dir(self.dir("elsewhere"))
            .env("HOME", self.dir("xdg"))
            .env("XDG_CONFIG_HOME", self.dir("xdg"))
            .env("PARITY_SECRET", "s3cret-value")
            .env("PARITY_EMPTY", "");
        command
    }

    fn run_cli(&self, args: &[&str]) -> Output {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        self.command(&args).stdin(Stdio::null()).output().expect("run plenum")
    }

    fn cli_envelope(&self, command: &str, arguments: &Value) -> Value {
        let mut args = vec![command.to_string()];
        args.extend(["--project-path".to_string(), text(&self.dir("project"))]);
        args.extend(to_flags(arguments));
        let output = self.command(&args).stdin(Stdio::null()).output().expect("run plenum");
        envelope(&output)
    }

    fn cli(&self, command: &str, arguments: &Value) -> Outcome {
        Outcome::from_envelope(&self.cli_envelope(command, arguments))
    }

    fn mcp_response(&self, server_args: &[&str], method: &str, params: &Value) -> Value {
        let mut args = vec!["mcp".to_string()];
        args.extend(server_args.iter().map(ToString::to_string));
        let mut child = self
            .command(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn plenum mcp");
        let mut params = params.clone();
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(child.stdin.take().expect("stdin"), "{request}").expect("send request");
        let output = child.wait_with_output().expect("read response");
        serde_json::from_slice(&output.stdout).expect("one JSON-RPC response on stdout")
    }

    fn mcp_call(&self, tool: &str, arguments: &Value) -> Value {
        self.mcp_response(
            &["--project-path", &text(&self.dir("project"))],
            "tools/call",
            &json!({ "name": tool, "arguments": arguments }),
        )
    }

    fn mcp(&self, tool: &str, arguments: &Value) -> Outcome {
        Outcome::from_response(&self.mcp_call(tool, arguments))
    }

    /// Send one request both ways, require the same outcome, and return it.
    fn both(&self, command: &str, arguments: &Value) -> Outcome {
        let cli = self.cli(command, arguments);
        let mcp = self.mcp(command, arguments);
        assert_eq!(cli, mcp, "CLI (left) and MCP (right) differ for {command} {arguments}");
        cli
    }

    fn both_data(&self, command: &str, arguments: &Value) -> Value {
        match self.both(command, arguments) {
            Outcome::Data(data) => data,
            Outcome::Code(code) => panic!("{command} {arguments} failed with {code}"),
        }
    }

    fn both_fail(&self, command: &str, arguments: &Value, code: &str) {
        assert_eq!(
            self.both(command, arguments),
            Outcome::Code(code.to_string()),
            "{command} {arguments}"
        );
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// What a caller can act on: the data, or the error code.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Data(Value),
    Code(String),
}

impl Outcome {
    fn from_envelope(envelope: &Value) -> Self {
        if envelope["ok"] == json!(true) {
            Self::Data(without_timing(envelope["data"].clone()))
        } else {
            Self::Code(envelope["error"]["code"].as_str().unwrap_or("<no code>").to_string())
        }
    }

    fn from_response(response: &Value) -> Self {
        let result = &response["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{response}"));
        let content: Value = serde_json::from_str(text).expect("tool result is JSON");
        if result["isError"] == json!(true) {
            Self::Code(content["code"].as_str().unwrap_or("<no code>").to_string())
        } else {
            Self::Data(without_timing(content))
        }
    }
}

/// The `code` and `message` that a failed tool call shows the model.
fn tool_error(response: &Value) -> Value {
    assert_eq!(response["result"]["isError"], json!(true), "{response}");
    let text = response["result"]["content"][0]["text"].as_str().expect("text");
    serde_json::from_str(text).expect("tool errors are JSON")
}

fn without_timing(mut data: Value) -> Value {
    if let Some(object) = data.as_object_mut() {
        object.remove("execution_ms");
    }
    data
}

fn text(path: &Path) -> String {
    path.to_str().expect("utf-8 path").to_string()
}

fn seed(path: &Path, sql: &str) {
    rusqlite::Connection::open(path).expect("create db").execute_batch(sql).expect("seed db");
}

fn envelope(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!("stdout is not one JSON document ({e}): {output:?}");
    })
}

/// The CLI spelling of an MCP argument name.
fn to_flag(name: &str) -> String {
    match name {
        "connection" => "--name".to_string(),
        "params" => "--param".to_string(),
        _ => format!("--{}", name.replace('_', "-")),
    }
}

fn to_flags(arguments: &Value) -> Vec<String> {
    let valued_bools = ["columns", "primary_key", "foreign_keys", "indexes", "check_constraints"];
    let mut flags = Vec::new();
    for (name, value) in arguments.as_object().expect("arguments object") {
        let flag = to_flag(name);
        match value {
            Value::Bool(on) if valued_bools.contains(&name.as_str()) => {
                flags.extend([flag, on.to_string()]);
            }
            Value::Bool(on) => flags.extend(on.then_some(flag)),
            Value::Array(items) => {
                for item in items {
                    flags.extend([flag.clone(), item.to_string()]);
                }
            }
            Value::String(s) => flags.extend([flag, s.clone()]),
            other => flags.extend([flag, other.to_string()]),
        }
    }
    flags
}

/// Whitespace costs the agent tokens. Lengths are compared because re-serializing sorts the keys.
#[test]
fn mcp_results_and_errors_are_compact_json() {
    let project = Project::new();
    for (sql, is_error) in [("SELECT * FROM users", false), ("DROP TABLE users", true)] {
        let response = project.mcp_call("query", &json!({ "sql": sql }));
        assert_eq!(response["result"]["isError"], json!(is_error), "{response}");
        let text = response["result"]["content"][0]["text"].as_str().expect("text");
        let content: Value = serde_json::from_str(text).expect("tool result is JSON");
        assert_eq!(text.lines().count(), 1, "{text}");
        assert_eq!(text.len(), content.to_string().len(), "{text}");
    }
}

#[test]
fn introspect_operations_return_the_same_data() {
    let project = Project::new();
    for arguments in [
        json!({ "list_tables": true }),
        json!({ "list_views": true }),
        json!({ "list_indexes": "users" }),
        json!({ "table": "users" }),
        json!({ "table": "users", "columns": false, "indexes": true }),
        json!({ "table": "users", "check_constraints": false }),
        json!({ "view": "emails" }),
        json!({ "describe_schema": true }),
        json!({ "connection": "next", "list_tables": true }),
        json!({ "engine": "sqlite", "file": project.db("next.db"), "list_tables": true }),
        json!({ "dsn": format!("sqlite:{}", text(&project.db("app.db"))), "list_tables": true }),
    ] {
        project.both_data("introspect", &arguments);
    }
}

#[test]
fn describe_schema_and_the_check_selector_apply_on_both_surfaces() {
    let project = Project::new();
    let data = project.both_data("introspect", &json!({ "describe_schema": true }));
    assert_eq!(data["type"], json!("schema_details"));
    let checks = json!([{ "name": "check_users_0", "expression": "email LIKE '%@%'" }]);
    assert_eq!(data["tables"][0]["check_constraints"], checks);
    assert_eq!(data["views"][0]["name"], json!("emails"));
    for (wanted, expected) in [(true, checks), (false, Value::Null)] {
        let request = json!({ "table": "users", "check_constraints": wanted });
        let data = project.both_data("introspect", &request);
        assert_eq!(data["table"]["check_constraints"], expected);
    }
}

#[test]
fn an_empty_list_indexes_filter_lists_every_index() {
    let project = Project::new();
    let data = project.both_data("introspect", &json!({ "list_indexes": "" }));
    assert_eq!(data["indexes"][0]["name"], json!("idx_email"), "{data}");
}

#[test]
fn queries_return_the_same_data() {
    let project = Project::new();
    let sql = "SELECT id, email FROM users ORDER BY id";
    for arguments in [
        json!({ "sql": sql }),
        json!({ "sql": sql, "max_rows": 2 }),
        json!({ "sql": sql, "max_bytes": 20 }),
        json!({ "sql": sql, "time_only": true }),
        json!({ "sql": sql, "check_only": true }),
        json!({ "sql": sql, "explain_format": "native", "timeout_ms": 5000 }),
        json!({ "sql": "EXPLAIN QUERY PLAN SELECT * FROM users", "explain_format": "structured" }),
        json!({ "sql": "SELECT * FROM orders", "connection": "next" }),
    ] {
        project.both_data("query", &arguments);
    }
}

#[test]
fn a_refusal_gives_the_same_reason_on_both_surfaces() {
    let project = Project::new();
    let arguments = json!({ "sql": "SELECT update FROM users" });
    let cli = project.cli_envelope("query", &arguments);
    let mcp = tool_error(&project.mcp_call("query", &arguments));
    assert_eq!(cli["error"]["message"], mcp["message"]);
    assert_eq!(
        mcp["message"],
        json!(
            "Capability violation: Plenum is read-only and cannot execute this query: it contains \
             the word UPDATE, which is refused everywhere outside quotes; if it is meant as a \
             name, quote it as \"update\". Please run this query manually:\n\n\
             SELECT update FROM users"
        )
    );
}

#[test]
fn offset_skips_rows_on_both_surfaces() {
    let project = Project::new();
    let sql = "SELECT id FROM users ORDER BY id";
    let data = project.both_data("query", &json!({ "sql": sql, "max_rows": 1, "offset": 2 }));
    assert_eq!(data["rows"], json!([[3]]));
}

#[test]
fn params_are_bound_with_their_json_types_on_both_surfaces() {
    let project = Project::new();
    let sql = "SELECT id FROM users WHERE id > ? AND email <> ? ORDER BY id";
    let data = project.both_data("query", &json!({ "sql": sql, "params": [2, "d@x"] }));
    assert_eq!(data["rows"], json!([[3]]));
}

#[test]
fn a_file_override_applies_to_the_default_connection_on_both_surfaces() {
    let project = Project::new();
    let request = json!({ "file": project.db("next.db"), "list_tables": true });
    let data = project.both_data("introspect", &request);
    assert_eq!(data["tables"], json!(["orders"]));
}

#[test]
fn diff_against_resolves_in_the_bound_project() {
    let project = Project::new();
    let data = project.both_data("introspect", &json!({ "diff_against": "next" }));
    assert_eq!(data["diff"]["tables_added"], json!(["orders"]));
    assert_eq!(data["diff"]["views_removed"], json!(["emails"]));
    let other = text(&project.dir("project"));
    let request = json!({ "diff_against": "next", "diff_against_project_path": other });
    assert_eq!(project.both_data("introspect", &request), data);
}

#[test]
fn connect_tests_a_saved_connection_on_both_surfaces() {
    let project = Project::new();
    let cli = project.cli("connect", &json!({ "test": true, "connection": "next" }));
    assert_eq!(cli, project.mcp("connect", &json!({ "connection": "next" })));
    assert!(matches!(cli, Outcome::Data(_)), "{cli:?}");
    let limited =
        project.cli("connect", &json!({ "test": true, "connection": "next", "timeout_ms": 5000 }));
    assert_eq!(cli, limited);
    let limited = project.mcp("connect", &json!({ "connection": "next", "timeout_ms": 5000 }));
    assert_eq!(cli, limited);
    let refused = Outcome::Code("INVALID_INPUT".to_string());
    assert_eq!(project.cli("connect", &json!({ "test": true, "timeout_ms": 0 })), refused);
    assert_eq!(project.mcp("connect", &json!({ "timeout_ms": 0 })), refused);
    let missing = Outcome::Code("CONFIG_ERROR".to_string());
    assert_eq!(project.cli("connect", &json!({ "test": true, "connection": "gone" })), missing);
    assert_eq!(project.mcp("connect", &json!({ "connection": "gone" })), missing);
}

#[test]
fn a_missing_keychain_entry_is_an_error_and_never_an_empty_password() {
    let project = Project::new();
    let request = json!({
        "engine": "postgres", "host": "127.0.0.1", "port": 1, "user": "u", "database": "d",
        "keychain_service": "plenum-test-no-such-service", "keychain_account": "none",
        "sql": "SELECT 1"
    });
    project.both_fail("query", &request, "CONFIG_ERROR");
}

#[test]
fn advice_to_bind_a_project_is_given_only_when_none_is_bound() {
    let project = Project::new();
    let empty = text(&project.dir("elsewhere"));
    let request = json!({ "name": "query", "arguments": { "sql": "SELECT 1" } });
    let bound = project.mcp_response(&["--project-path", &empty], "tools/call", &request);
    let unbound = project.mcp_response(&[], "tools/call", &request);
    assert!(!bound.to_string().contains("--project-path"), "{bound}");
    assert!(unbound.to_string().contains("--project-path"), "{unbound}");
}

#[test]
fn connect_saves_the_same_connection_on_both_surfaces() {
    let project = Project::new();
    let request = json!({
        "engine": "postgres", "host": "db", "port": 5432, "user": "u", "database": "d",
        "password_env": "PARITY_SECRET", "save": "local", "name": "pg"
    });
    let config = project.dir("project/.plenum/config.json");
    let data = project.cli("connect", &request);
    let written = std::fs::read_to_string(&config).expect("config");
    assert_eq!(data, project.mcp("connect", &request));
    let saved = |contents: &str| {
        serde_json::from_str::<Value>(contents).expect("config is JSON")["connections"]["pg"]
            .clone()
    };
    let rewritten = std::fs::read_to_string(&config).expect("config");
    assert_eq!(saved(&written), saved(&rewritten));
    assert!(!format!("{data:?}{rewritten}").contains("s3cret-value"), "{data:?}");
}

#[test]
fn failures_carry_the_same_code() {
    let project = Project::new();
    let missing = project.db("missing.db");
    for (command, arguments, code) in [
        ("query", json!({ "sql": "DELETE FROM users" }), "CAPABILITY_VIOLATION"),
        ("query", json!({ "sql": "SELECT nope FROM users" }), "QUERY_FAILED"),
        ("query", json!({}), "INVALID_INPUT"),
        ("query", json!({ "sql": "SELECT 1", "engine": "sqlite" }), "INVALID_INPUT"),
        ("query", json!({ "sql": "SELECT 1", "timeout_ms": 0 }), "INVALID_INPUT"),
        (
            "query",
            json!({ "sql": "SELECT 1", "engine": "sqlite", "file": missing }),
            "CONNECTION_FAILED",
        ),
        ("introspect", json!({}), "INVALID_INPUT"),
        ("introspect", json!({ "list_tables": true, "timeout_ms": 0 }), "INVALID_INPUT"),
        ("introspect", json!({ "list_tables": true, "list_views": true }), "INVALID_INPUT"),
        ("introspect", json!({ "list_tables": true, "columns": true }), "INVALID_INPUT"),
        (
            "introspect",
            json!({ "describe_schema": true, "check_constraints": true }),
            "INVALID_INPUT",
        ),
        (
            "introspect",
            json!({ "list_tables": true, "diff_against_project_path": "/tmp" }),
            "INVALID_INPUT",
        ),
        ("connect", json!({ "save": "cloud", "engine": "sqlite" }), "INVALID_INPUT"),
        ("connect", json!({ "save": "local", "file": "x.db" }), "INVALID_INPUT"),
        (
            "connect",
            json!({ "save": "local", "engine": "sqlite", "file": "x.db", "timeout_ms": 5000 }),
            "INVALID_INPUT",
        ),
    ] {
        project.both_fail(command, &arguments, code);
    }
}

/// The number is too large for the database, and the error does not repeat it.
#[test]
fn a_number_the_database_cannot_hold_is_refused() {
    let project = Project::new();
    let request = serde_json::from_str(r#"{ "sql": "SELECT ?1", "params": [1e400] }"#).unwrap();
    project.both_fail("query", &request, "INVALID_INPUT");
    let response = project.mcp_call("query", &request).to_string();
    assert!(!response.contains("400"), "{response}");
}

#[test]
fn a_connection_name_that_does_not_exist_is_never_replaced_by_explicit_fields() {
    let project = Project::new();
    let file = project.db("app.db");
    for (command, arguments) in [
        ("query", json!({ "connection": "typo", "sql": "SELECT 1" })),
        (
            "query",
            json!({ "connection": "typo", "engine": "sqlite", "file": file, "sql": "SELECT 1" }),
        ),
        (
            "introspect",
            json!({ "connection": "typo", "engine": "sqlite", "file": file, "list_tables": true }),
        ),
        ("introspect", json!({ "diff_against": "typo" })),
    ] {
        project.both_fail(command, &arguments, "CONFIG_ERROR");
    }
}

#[test]
fn misspelled_choices_are_rejected_on_both_surfaces() {
    let project = Project::new();
    for (name, value) in
        [("explain_format", "structurd"), ("engine", "postgresql"), ("ssl_mode", "prefer")]
    {
        let mut arguments = json!({ "sql": "SELECT 1" });
        arguments[name] = json!(value);
        project.both_fail("query", &arguments, "INVALID_INPUT");
    }
}

#[test]
fn a_port_beyond_65535_is_rejected_on_both_surfaces() {
    let project = Project::new();
    let request = json!({
        "engine": "postgres", "host": "127.0.0.1", "port": 70000, "user": "u", "password": "p",
        "database": "d", "sql": "SELECT 1"
    });
    project.both_fail("query", &request, "INVALID_INPUT");
    let message = tool_error(&project.mcp_call("query", &request))["message"].to_string();
    assert!(message.contains("port"), "names the argument: {message}");
}

#[test]
fn credential_references_work_the_same_on_both_surfaces() {
    let project = Project::new();
    let base = json!({
        "engine": "postgres", "host": "127.0.0.1", "port": 1, "user": "u", "database": "d"
    });
    for (credential, code) in [
        (json!({ "password_env": "PARITY_SECRET" }), "CONNECTION_FAILED"),
        (json!({ "password_env": "PARITY_UNSET" }), "INVALID_INPUT"),
        (json!({ "password_env": "PARITY_EMPTY" }), "INVALID_INPUT"),
        (json!({ "keychain_service": "s" }), "INVALID_INPUT"),
        (json!({ "password_env": "PARITY_SECRET", "password": "p" }), "INVALID_INPUT"),
        (json!({}), "INVALID_INPUT"),
    ] {
        for (command, operation) in [
            ("query", json!({ "sql": "SELECT 1" })),
            ("introspect", json!({ "list_tables": true })),
        ] {
            let mut request = Map::new();
            for part in [&base, &credential, &operation] {
                request.extend(part.as_object().expect("object").clone());
            }
            project.both_fail(command, &Value::Object(request), code);
        }
    }
}

#[test]
fn a_saved_connection_moves_to_another_server_only_with_its_own_password() {
    let project = Project::new();
    let saved = json!({
        "engine": "postgres", "host": "127.0.0.1", "port": 1, "user": "u", "database": "d",
        "password_env": "PARITY_SECRET", "save": "local", "name": "pg"
    });
    assert!(matches!(project.cli("connect", &saved), Outcome::Data(_)));
    for (overrides, code) in [
        (json!({ "host": "localhost" }), "INVALID_INPUT"),
        (json!({ "port": 2 }), "INVALID_INPUT"),
        (json!({ "port": 2, "password_env": "PARITY_SECRET" }), "CONNECTION_FAILED"),
        (json!({ "database": "tenant" }), "CONNECTION_FAILED"),
    ] {
        let mut request = overrides;
        request["connection"] = json!("pg");
        assert_eq!(project.mcp("connect", &request), Outcome::Code(code.to_string()), "{request}");
        request["sql"] = json!("SELECT 1");
        project.both_fail("query", &request, code);
    }
}

#[test]
fn a_dsn_is_a_complete_connection_on_both_surfaces() {
    let project = Project::new();
    let dsn = format!("sqlite:{}", text(&project.db("app.db")));
    for (name, value) in [
        ("connection", json!("next")),
        ("engine", json!("sqlite")),
        ("host", json!("h")),
        ("file", json!("x.db")),
        ("password_env", json!("PARITY_SECRET")),
    ] {
        let mut request = json!({ "dsn": dsn, "sql": "SELECT 1" });
        request[name] = value;
        project.both_fail("query", &request, "INVALID_INPUT");
    }
}

#[test]
fn tls_paths_without_a_mode_are_not_silently_plaintext() {
    let project = Project::new();
    project.both_fail("query", &json!({ "sql": "SELECT 1", "ssl_ca": "ca.pem" }), "INVALID_INPUT");
}

#[test]
fn tls_mode_applies_to_a_dsn_on_both_surfaces() {
    let project = Project::new();
    let request = json!({
        "dsn": "postgres://u:p@127.0.0.1:1/d", "ssl_mode": "verify-ca", "sql": "SELECT 1"
    });
    let message = tool_error(&project.mcp_call("query", &request))["message"].to_string();
    assert!(message.contains("verify-ca"), "the TLS mode reached the engine: {message}");
    project.both("query", &request);
}

#[test]
fn unknown_mcp_arguments_are_rejected_by_name() {
    let project = Project::new();
    for (tool, argument) in [
        ("query", "limit"),
        ("query", "sql_file"),
        ("query", "name"),
        ("query", "project_path"),
        ("introspect", "tables"),
        ("connect", "list"),
        ("connect", "test"),
    ] {
        let mut arguments = json!({});
        arguments[argument] = json!("/etc/passwd");
        let error = tool_error(&project.mcp_call(tool, &arguments));
        assert_eq!(error["code"], json!("INVALID_INPUT"), "{error}");
        let message = error["message"].to_string();
        assert!(message.contains(argument), "names the argument: {message}");
    }
}

#[test]
fn null_mcp_arguments_count_as_absent() {
    let project = Project::new();
    let request = json!({ "connection": null, "list_views": null, "list_tables": true });
    assert!(matches!(project.mcp("introspect", &request), Outcome::Data(_)));
}

#[test]
fn mcp_refuses_shell_commands_and_plaintext_connect_passwords_with_a_code() {
    let project = Project::new();
    let marker = project.dir("executed");
    let shell = json!(format!("touch {}", text(&marker)));
    for (tool, name, value) in [
        ("query", "password_command", &shell),
        ("introspect", "password_command", &shell),
        ("connect", "password_command", &shell),
        ("connect", "password", &json!("hunter2")),
    ] {
        let mut arguments = json!({ "unknown": 1 });
        arguments[name] = value.clone();
        let response = project.mcp_call(tool, &arguments);
        assert_eq!(tool_error(&response)["code"], json!("CAPABILITY_VIOLATION"), "{response}");
        assert!(!response.to_string().contains("hunter2"), "{response}");
    }
    assert!(!marker.exists(), "the command must never run");
}

#[test]
fn dsn_passwords_never_reach_any_output() {
    let project = Project::new();
    for dsn in [
        "postgres://u:hunter2@127.0.0.1:1/d",
        "postgres://u:hunter2@127.0.0.1:1",
        "postgres://u:hunter2@127.0.0.1:notaport/d",
        "postgres://127.0.0.1/d?user=u&password=hunter2",
        "postgres:u:hunter2@127.0.0.1/d",
        "mongodb://u:hunter2@127.0.0.1/d",
    ] {
        let request = json!({ "dsn": dsn, "sql": "SELECT 1" });
        let response = project.mcp_call("query", &request).to_string();
        assert!(!response.contains("hunter2"), "MCP leaked {dsn}: {response}");
        for args in [
            vec!["query", "--sql", "SELECT 1", "--dsn", dsn],
            vec!["query", dsn],
            vec!["query", "--engine", dsn],
        ] {
            let output = format!("{:?}", project.run_cli(&args));
            assert!(!output.contains("hunter2"), "CLI leaked {args:?}: {output}");
        }
    }
}

#[test]
fn cli_usage_errors_are_json_envelopes() {
    let project = Project::new();
    for (args, command, mentions) in [
        (vec!["query", "--sqll", "SELECT 1"], "query", "--sqll"),
        (vec!["query", "--port", "70000"], "query", "--port"),
        (vec!["query", "--sql"], "query", "--sql"),
        (vec!["query", "stray"], "query", "positional"),
        (vec!["introspect", "--engine", "oracle"], "introspect", "postgres"),
        (vec!["introspect", "--list-tables", "--list-tables"], "introspect", "--list-tables"),
        (vec!["migrate"], "unknown", "subcommand"),
    ] {
        let output = project.run_cli(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let envelope = envelope(&output);
        assert_eq!(envelope["ok"], json!(false), "{args:?}");
        assert_eq!(envelope["command"], json!(command), "{args:?}");
        assert_eq!(envelope["error"]["code"], json!("INVALID_INPUT"), "{args:?}");
        let message = envelope["error"]["message"].as_str().expect("message");
        assert!(message.contains(mentions), "{args:?}: {message}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    }
}

#[test]
fn connect_list_shows_references_but_no_password_or_command() {
    let project = Project::new();
    let base =
        ["--engine", "mysql", "--host", "h", "--port", "1", "--user", "u", "--database", "d"];
    for (name, credential) in [
        ("env", ["--password-env", "PARITY_SECRET"]),
        ("shell", ["--password-command", "echo s3cret-value"]),
        ("inline", ["--password", "s3cret-value"]),
    ] {
        let mut args = vec!["connect", "--save", "global", "--name", name];
        args.extend(base);
        args.extend(credential);
        let output = project.run_cli(&args);
        assert!(output.status.success(), "{output:?}");
        assert!(!format!("{output:?}").contains("s3cret-value"), "{output:?}");
    }
    let output = project.run_cli(&["connect", "--list"]);
    let listed = envelope(&output)["data"]["connections"].clone();
    assert_eq!(listed.as_array().map(Vec::len), Some(3), "{listed}");
    assert_eq!(listed[0]["password_env"], json!("PARITY_SECRET"));
    assert_eq!(listed[2]["password_command"], json!(true));
    assert!(!format!("{output:?}").contains("s3cret-value"), "{output:?}");

    let output = project.run_cli(&["connect", "--list", "--engine", "mysql"]);
    assert_eq!(envelope(&output)["error"]["code"], json!("INVALID_INPUT"));
}

#[test]
fn connect_list_reads_the_config_of_the_given_project() {
    let project = Project::new();
    let listed = project.cli("connect", &json!({ "list": true }));
    let Outcome::Data(data) = listed else { panic!("--list failed") };
    let names: Vec<_> =
        data["connections"].as_array().unwrap().iter().map(|c| &c["name"]).collect();
    assert_eq!(names, ["app", "next"]);
    assert_eq!(data["default"], "app");
    for combined in [
        json!({ "list": true, "test": true }),
        json!({ "list": true, "name": "x" }),
        json!({ "list": true, "timeout_ms": 5000 }),
    ] {
        assert_eq!(project.cli("connect", &combined), Outcome::Code("INVALID_INPUT".to_string()));
    }
}

#[test]
fn help_and_version_stay_plain_text() {
    let project = Project::new();
    for args in [["--help"], ["--version"]] {
        let output = project.run_cli(&args);
        assert_eq!(output.status.code(), Some(0));
        assert!(String::from_utf8_lossy(&output.stdout).contains("lenum"), "{output:?}");
    }
}

/// Fields one surface has on purpose. A field missing from the other surface and from this list is
/// drift.
fn one_sided_fields() -> BTreeMap<(&'static str, &'static str), Vec<&'static str>> {
    BTreeMap::from([
        (("connect", "cli"), vec!["list", "password_command", "test"]),
        (("connect", "mcp"), vec!["connection"]),
        (("introspect", "cli"), vec!["password_command", "project_path"]),
        (("introspect", "mcp"), vec![]),
        (("query", "cli"), vec!["password_command", "project_path", "sql_file"]),
        (("query", "mcp"), vec![]),
    ])
}

#[test]
fn every_input_field_is_on_both_surfaces_or_listed_as_one_sided() {
    let project = Project::new();
    let response = project.mcp_response(&[], "tools/list", &json!({}));
    let tools = response["result"]["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), 3);
    for tool in tools {
        let name = tool["name"].as_str().expect("tool name");
        let mcp: BTreeSet<String> = tool["inputSchema"]["properties"]
            .as_object()
            .expect("properties")
            .keys()
            .cloned()
            .collect();
        let help = project.run_cli(&[name, "-h"]);
        let cli: BTreeSet<String> = String::from_utf8_lossy(&help.stdout)
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("--")?.split_whitespace().next())
            .map(|flag| match (name, flag) {
                ("introspect" | "query", "name") => "connection".to_string(),
                (_, "param") => "params".to_string(),
                _ => flag.replace('-', "_"),
            })
            .collect();
        let listed = one_sided_fields();
        let only_cli: Vec<_> = cli.difference(&mcp).map(String::as_str).collect();
        let only_mcp: Vec<_> = mcp.difference(&cli).map(String::as_str).collect();
        assert_eq!(listed.get(&(name, "cli")), Some(&only_cli), "{name}: CLI only");
        assert_eq!(listed.get(&(name, "mcp")), Some(&only_mcp), "{name}: MCP only");
    }
}

/// Property names and types 2.1 advertised, which 3.0 keeps so that existing callers still work.
#[test]
fn advertised_mcp_properties_keep_their_names_and_plain_types() {
    let project = Project::new();
    let response = project.mcp_response(&[], "tools/list", &json!({}));
    let explicit = "engine:string host:string port:number user:string password:string \
                    database:string file:string password_env:string keychain_service:string \
                    keychain_account:string connection:string";
    let expected = BTreeMap::from([
        ("connect", "save:string project_path:string name:string timeout_ms:number"),
        (
            "introspect",
            "dsn:string list_databases:boolean list_schemas:boolean list_tables:boolean \
             list_views:boolean list_indexes:string table:string view:string \
             target_database:string schema:string columns:boolean primary_key:boolean \
             foreign_keys:boolean indexes:boolean check_constraints:boolean \
             describe_schema:boolean diff_against:string \
             diff_against_project_path:string timeout_ms:number",
        ),
        (
            "query",
            "dsn:string sql:string max_rows:number max_bytes:number timeout_ms:number \
             target_database:string time_only:boolean explain_format:string",
        ),
    ]);
    for tool in response["result"]["tools"].as_array().expect("tools") {
        let name = tool["name"].as_str().expect("tool name");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], json!("object"));
        assert_eq!(
            schema["properties"]["engine"]["enum"],
            json!(["postgres", "mysql", "sqlite", "duckdb", "clickhouse"])
        );
        let required = if name == "query" { json!(["sql"]) } else { Value::Null };
        assert_eq!(schema["required"], required, "{name}");
        for property in explicit.split_whitespace().chain(expected[name].split_whitespace()) {
            let (field, kind) = property.split_once(':').expect("name:type");
            assert_eq!(schema["properties"][field]["type"], json!(kind), "{name}.{field}");
        }
        for (field, property) in schema["properties"].as_object().expect("properties") {
            assert!(property["type"].is_string(), "{name}.{field} has a plain type: {property}");
            assert!(property["description"].is_string(), "{name}.{field} is described");
            if property["type"] == json!("array") {
                assert!(property["items"].is_object(), "{name}.{field}: some clients need it");
            }
        }
    }
}
