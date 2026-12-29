//! Live `MySQL` integration tests.
//!
//! Every test in this file drives the compiled `plenum` binary end-to-end
//! against a real `MySQL` server, so the CLI + JSON contract is what's under
//! test, not internal APIs. The full matrix runs against both `MySQL` 8.0 and
//! `MySQL` 8.4 via the `mysql_matrix!` macro; version-specific expectations are
//! asserted explicitly, never papered over.
//!
//! All tests are `#[ignore]`d: plain `cargo test` needs no Docker and skips
//! them. Run them through the harness, which provisions seeded databases
//! and exports the DSN env vars:
//!
//! ```text
//! scripts/test-live.sh            # up --wait, run, tear down
//! scripts/test-live.sh --keep     # leave containers running for iteration
//! ```
//!
//! Env contract (explicit over implicit — no auto-discovery of containers):
//! - `PLENUM_TEST_MYSQL_DSN`   → `MySQL` 8.0 (e.g. `mysql://plenum:plenum_pw@127.0.0.1:43306/plenum_test`)
//! - `PLENUM_TEST_MYSQL84_DSN` → `MySQL` 8.4 (e.g. `mysql://plenum:plenum_pw@127.0.0.1:43307/plenum_test`)
//!
//! When run with `--include-ignored` and a DSN var is missing, tests fail
//! fast with a clear message. They never silently skip or pass.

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

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const MYSQL80_DSN_VAR: &str = "PLENUM_TEST_MYSQL_DSN";
const MYSQL84_DSN_VAR: &str = "PLENUM_TEST_MYSQL84_DSN";

/// Generate one `#[test]` per `MySQL` version for a shared body function.
/// Both versions run the identical assertions; anything version-dependent
/// (e.g. the reported server version) is derived from the DSN var inside
/// the body so differences stay explicit.
macro_rules! mysql_matrix {
    ($fn80:ident, $fn84:ident, $body:ident) => {
        #[test]
        #[ignore = "requires live DB (scripts/test-live.sh)"]
        fn $fn80() {
            $body(MYSQL80_DSN_VAR, stringify!($fn80));
        }

        #[test]
        #[ignore = "requires live DB (scripts/test-live.sh)"]
        fn $fn84() {
            $body(MYSQL84_DSN_VAR, stringify!($fn84));
        }
    };
}

/// Read a required live-DB DSN from the environment, failing fast (never
/// skipping) when it is absent so `--include-ignored` runs cannot
/// false-pass without a database.
fn require_dsn(var: &str) -> String {
    match std::env::var(var) {
        Ok(v) if !v.trim().is_empty() => v,
        _ => panic!(
            "{var} is not set. Live MySQL tests require a running, seeded server.\n\
             Start one with scripts/test-live.sh (add --keep to iterate), or export\n\
             {var}=mysql://user:pass@host:port/db to target an existing server."
        ),
    }
}

/// The `MySQL` version each DSN var is contractually bound to (see
/// `tests/live/compose.yaml`). Asserted against the server's self-reported
/// version so a mispointed DSN cannot silently test the wrong matrix row.
fn expected_version_prefix(dsn_var: &str) -> &'static str {
    match dsn_var {
        v if v == MYSQL80_DSN_VAR => "8.0.",
        v if v == MYSQL84_DSN_VAR => "8.4.",
        other => panic!("unknown DSN var {other}"),
    }
}

/// Connection pieces recovered from a `mysql://user:pass@host:port/db` DSN,
/// used to exercise `plenum connect` (which takes explicit flags, not a DSN).
struct DsnParts {
    user: String,
    password: String,
    host: String,
    port: String,
    database: String,
}

fn parse_dsn(dsn: &str) -> DsnParts {
    let rest = dsn
        .strip_prefix("mysql://")
        .unwrap_or_else(|| panic!("expected mysql:// DSN, got {dsn:?}"));
    let (userinfo, remainder) =
        rest.split_once('@').expect("DSN must look like mysql://user:pass@host:port/db");
    let (user, password) = userinfo.split_once(':').expect("DSN missing password");
    let (hostport, database) = remainder.split_once('/').expect("DSN missing database");
    let (host, port) = hostport.split_once(':').expect("DSN missing port");
    DsnParts {
        user: user.to_string(),
        password: password.to_string(),
        host: host.to_string(),
        port: port.to_string(),
        database: database.to_string(),
    }
}

fn scratch_home(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::SeqCst);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("plenum_live_mysql_{tag}_{pid}_{id}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// Spawn the compiled `plenum` binary with `args` and extra env vars,
/// HOME/XDG isolated to a scratch dir so no real user config leaks in.
/// Returns (exit code, stdout, stderr).
fn run_plenum_env(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_plenum");
    let mut cmd = Command::new(bin);
    cmd.args(args).current_dir(home).env("HOME", home).env("XDG_CONFIG_HOME", home);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let output = cmd.output().expect("spawn plenum");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_plenum(home: &Path, args: &[&str]) -> (i32, String) {
    let (code, stdout, _stderr) = run_plenum_env(home, args, &[]);
    (code, stdout)
}

/// Parse stdout as a single JSON envelope and assert the shared contract:
/// stdout is exactly one JSON document, with the expected `ok`, `engine`,
/// and `command` fields and the exact top-level key set required by
/// `schemas/{connect,introspect,query}_success.json` / `schemas/error_envelope.json`.
fn assert_envelope(stdout: &str, expect_ok: bool, command: &str) -> Value {
    let envelope: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is not valid JSON ({e}): {stdout:?}"));
    assert_eq!(
        envelope.get("ok").and_then(Value::as_bool),
        Some(expect_ok),
        "unexpected ok flag in envelope: {envelope}"
    );
    assert_eq!(
        envelope.get("engine").and_then(Value::as_str),
        Some("mysql"),
        "unexpected engine in envelope: {envelope}"
    );
    assert_eq!(
        envelope.get("command").and_then(Value::as_str),
        Some(command),
        "unexpected command in envelope: {envelope}"
    );

    let obj = envelope.as_object().expect("envelope is a JSON object");
    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    keys.sort_unstable();
    let expected: &[&str] = if expect_ok {
        &["command", "data", "engine", "meta", "ok"]
    } else {
        &["command", "engine", "error", "meta", "ok"]
    };
    assert_eq!(keys, expected, "envelope top-level keys drifted from schema: {envelope}");

    let meta = envelope.get("meta").and_then(Value::as_object).expect("meta object");
    assert!(meta.contains_key("contract_version"), "meta missing contract_version: {envelope}");
    assert!(
        meta.get("execution_ms").is_some_and(Value::is_u64),
        "meta.execution_ms missing or not an integer: {envelope}"
    );
    if !expect_ok {
        let error = envelope.get("error").and_then(Value::as_object).expect("error object");
        assert!(
            error.get("code").is_some_and(Value::is_string)
                && error.get("message").is_some_and(Value::is_string),
            "error object must carry string code + message: {envelope}"
        );
    }
    envelope
}

fn error_code(envelope: &Value) -> &str {
    envelope.pointer("/error/code").and_then(Value::as_str).unwrap_or("<missing>")
}

/// Zero out timing metadata so envelopes can be compared for determinism.
/// Query envelopes carry timing both in `meta` and in `data` (the engine's
/// own `QueryResult.execution_ms`).
fn redact_execution_ms(envelope: &mut Value) {
    for pointer in ["/meta/execution_ms", "/data/execution_ms"] {
        if let Some(ms) = envelope.pointer_mut(pointer) {
            *ms = Value::from(0);
        }
    }
}

/// Additionally strip fields that legitimately differ between `MySQL` 8.0 and
/// 8.4 (server version strings, storage-engine row estimates) so everything
/// else can be asserted byte-identical across versions.
fn redact_version_specific(envelope: &mut Value) {
    redact_execution_ms(envelope);
    for pointer in ["/data/database_version", "/data/server_info"] {
        if let Some(field) = envelope.pointer_mut(pointer) {
            *field = Value::from("<redacted>");
        }
    }
    if let Some(estimate) = envelope.pointer_mut("/data/table/row_estimate") {
        *estimate = Value::Null;
    }
}

fn connect_test_args(parts: &DsnParts) -> Vec<&str> {
    vec![
        "connect",
        "--engine",
        "mysql",
        "--host",
        &parts.host,
        "--port",
        &parts.port,
        "--user",
        &parts.user,
        "--password",
        &parts.password,
        "--database",
        &parts.database,
        "--test",
    ]
}

fn query(home: &Path, dsn: &str, sql: &str) -> (i32, String) {
    run_plenum(home, &["query", "--dsn", dsn, "--sql", sql])
}

/// Run a query that must succeed and return its parsed envelope.
fn query_ok(home: &Path, dsn: &str, sql: &str) -> Value {
    let (code, stdout) = query(home, dsn, sql);
    assert_eq!(code, 0, "query {sql:?} failed, stdout={stdout}");
    assert_envelope(&stdout, true, "query")
}

/// Fetch full details for one table via `introspect --table`.
fn introspect_table(home: &Path, dsn: &str, table: &str) -> Value {
    let (code, stdout) = run_plenum(home, &["introspect", "--dsn", dsn, "--table", table]);
    assert_eq!(code, 0, "introspect --table {table} failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_eq!(
        envelope.pointer("/data/type").and_then(Value::as_str),
        Some("table_details"),
        "unexpected introspect result type: {envelope}"
    );
    envelope
}

/// Column entry by name from a `table_details` envelope.
fn find_column<'a>(envelope: &'a Value, name: &str) -> &'a Value {
    envelope
        .pointer("/data/table/columns")
        .and_then(Value::as_array)
        .expect("table details carry columns")
        .iter()
        .find(|c| c.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("column {name:?} missing from table details: {envelope}"))
}

/// Valid credentials via explicit flags: `connect --test` succeeds and
/// surfaces server metadata — including the `MySQL` server version, asserted
/// against the version this DSN var is bound to.
fn connect_test_reports_server_version(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);

    let (code, stdout, stderr) = run_plenum_env(&home, &connect_test_args(&parts), &[]);
    assert_eq!(code, 0, "connect --test failed, stdout={stdout}");
    assert!(stderr.is_empty(), "success path must not write to stderr: {stderr:?}");
    let envelope = assert_envelope(&stdout, true, "connect");

    let version = envelope
        .pointer("/data/database_version")
        .and_then(Value::as_str)
        .expect("connect data carries database_version");
    let expected_prefix = expected_version_prefix(dsn_var);
    assert!(
        version.starts_with(expected_prefix),
        "{dsn_var} must point at a MySQL {expected_prefix}x server, got {version}"
    );
    let server_info = envelope
        .pointer("/data/server_info")
        .and_then(Value::as_str)
        .expect("connect data carries server_info");
    assert!(server_info.starts_with("MySQL "), "unexpected server_info: {server_info}");
    assert_eq!(
        envelope.pointer("/data/connected_database").and_then(Value::as_str),
        Some(parts.database.as_str()),
        "unexpected connected_database: {envelope}"
    );
    let user =
        envelope.pointer("/data/user").and_then(Value::as_str).expect("connect data carries user");
    assert!(
        user.starts_with(&format!("{}@", parts.user)),
        "unexpected user (expected {}@<host>): {envelope}",
        parts.user
    );

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_connect_test_reports_server_version,
    mysql84_connect_test_reports_server_version,
    connect_test_reports_server_version
);

/// Wrong password: normalized `CONNECTION_FAILED` error envelope on stdout,
/// non-zero exit, and the bad credential itself never leaks into the output.
fn connect_wrong_password_normalized_error(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);

    let bad_password = "definitely-not-the-password-598712";
    let (code, stdout) = run_plenum(
        &home,
        &[
            "connect",
            "--engine",
            "mysql",
            "--host",
            &parts.host,
            "--port",
            &parts.port,
            "--user",
            &parts.user,
            "--password",
            bad_password,
            "--database",
            &parts.database,
            "--test",
        ],
    );
    assert_ne!(code, 0, "connect with a wrong password must exit non-zero, stdout={stdout}");
    let envelope = assert_envelope(&stdout, false, "connect");
    assert_eq!(error_code(&envelope), "CONNECTION_FAILED", "envelope: {envelope}");
    assert!(!stdout.contains(bad_password), "credential must never appear in output: {stdout}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_connect_wrong_password_normalized_error,
    mysql84_connect_wrong_password_normalized_error,
    connect_wrong_password_normalized_error
);

/// `--password-env`: the password is resolved from an environment variable
/// at connection time; the inline `--password` flag is not used at all.
fn connect_password_env_source(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);

    let (code, stdout, _stderr) = run_plenum_env(
        &home,
        &[
            "connect",
            "--engine",
            "mysql",
            "--host",
            &parts.host,
            "--port",
            &parts.port,
            "--user",
            &parts.user,
            "--password-env",
            "PLENUM_LIVE_TEST_PW",
            "--database",
            &parts.database,
            "--test",
        ],
        &[("PLENUM_LIVE_TEST_PW", &parts.password)],
    );
    assert_eq!(code, 0, "connect --password-env failed, stdout={stdout}");
    assert_envelope(&stdout, true, "connect");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_connect_password_env_source,
    mysql84_connect_password_env_source,
    connect_password_env_source
);

/// `--password-command`: the password comes from the trimmed stdout of a
/// shell command run via `sh -c` at connection time.
fn connect_password_command_source(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);

    let password_command = format!("echo '{}'", parts.password);
    let (code, stdout) = run_plenum(
        &home,
        &[
            "connect",
            "--engine",
            "mysql",
            "--host",
            &parts.host,
            "--port",
            &parts.port,
            "--user",
            &parts.user,
            "--password-command",
            &password_command,
            "--database",
            &parts.database,
            "--test",
        ],
    );
    assert_eq!(code, 0, "connect --password-command failed, stdout={stdout}");
    assert_envelope(&stdout, true, "connect");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_connect_password_command_source,
    mysql84_connect_password_command_source,
    connect_password_command_source
);

/// `--list-tables` returns the seeded base tables (and not the view) with the
/// stable `table_list` result shape.
fn introspect_list_tables(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-tables"]);
    assert_eq!(code, 0, "introspect --list-tables failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_eq!(
        envelope.pointer("/data/type").and_then(Value::as_str),
        Some("table_list"),
        "unexpected introspect result type: {envelope}"
    );
    let tables: Vec<&str> = envelope
        .pointer("/data/tables")
        .and_then(Value::as_array)
        .expect("table_list carries tables array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for table in ["bulk_rows", "customers", "order_items", "orders", "type_matrix"] {
        assert!(tables.contains(&table), "seeded table {table:?} missing: {tables:?}");
    }
    assert!(
        !tables.contains(&"v_order_totals"),
        "views must not appear in --list-tables: {tables:?}"
    );

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_list_tables,
    mysql84_introspect_list_tables,
    introspect_list_tables
);

/// `--table type_matrix` surfaces each column type as the server writes it in DDL.
fn introspect_type_matrix_columns(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    let envelope = introspect_table(&home, &dsn, "type_matrix");

    for (column, data_type) in [
        ("c_enum", "enum('red','green','blue')"),
        ("c_set", "set('alpha','beta','gamma')"),
        ("c_json", "json"),
        ("c_generated", "bigint"),
        ("c_decimal", "decimal(12,4)"),
        ("c_varchar", "varchar(120)"),
        ("c_varbinary", "varbinary(16)"),
    ] {
        assert_eq!(
            find_column(&envelope, column).get("data_type"),
            Some(&serde_json::json!(data_type)),
            "column {column:?}"
        );
    }

    assert_eq!(
        envelope.pointer("/data/table/primary_key"),
        Some(&serde_json::json!(["id"])),
        "type_matrix primary key: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_type_matrix_columns,
    mysql84_introspect_type_matrix_columns,
    introspect_type_matrix_columns
);

/// Run one introspect operation that must succeed, and return its `data`.
fn introspect_data(home: &Path, dsn: &str, args: &[&str]) -> Value {
    let (code, stdout) = run_plenum(home, &[&["introspect", "--dsn", dsn], args].concat());
    assert_eq!(code, 0, "introspect {args:?} failed, stdout={stdout}");
    assert_envelope(&stdout, true, "introspect")["data"].clone()
}

/// Lengths, `unsigned`, enum values, checks and expressions arrive as `SHOW CREATE TABLE` prints
/// them. A `NOT ENFORCED` check promises nothing, so it is left out.
fn introspect_products_in_full(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    let envelope = introspect_table(&home, &dsn, "products");
    let table = &envelope["data"]["table"];

    let field = |name: &str, key: &str| find_column(&envelope, name).get(key).cloned();
    let text = |value: &str| Some(serde_json::json!(value));
    assert_eq!(field("id", "data_type"), text("int unsigned"));
    assert_eq!(field("id", "enum_values"), None);
    assert_eq!(field("size", "data_type"), text(r"enum('s','it''s, big','back\\slash')"));
    let sizes = serde_json::json!(["s", "it's, big", r"back\slash"]);
    assert_eq!(field("size", "enum_values"), Some(sizes));
    assert_eq!(field("size", "default"), text("s"));
    assert_eq!(field("tags", "enum_values"), Some(serde_json::json!(["new", "sale"])));
    assert_eq!(field("gross", "generated"), text("(`net` * 2)"));
    assert_eq!(field("gross", "default"), None);
    assert_eq!(field("net", "generated"), None);
    assert_eq!(field("made_at", "default"), text("CURRENT_TIMESTAMP"));

    let shown = query_ok(&home, &dsn, "SHOW CREATE TABLE products");
    let ddl = shown.pointer("/data/rows/0/1").and_then(Value::as_str).expect("DDL");
    for (name, key) in [("gross", "generated"), ("label", "generated"), ("slug", "default")] {
        let expression = field(name, key).expect("expression");
        let expression = expression.as_str().expect("text");
        assert!(ddl.contains(&format!("({expression})")), "{expression} is not in {ddl}");
    }
    let checks = table["check_constraints"].as_array().expect("check constraints");
    let names: Vec<_> = checks.iter().map(|check| check["name"].as_str()).collect();
    assert_eq!(names, [Some("ck_products_code"), Some("ck_products_net")]);
    for check in checks {
        let expression = check["expression"].as_str().expect("text");
        assert!(ddl.contains(&format!("CHECK ({expression})")), "{expression} is not in {ddl}");
    }

    let indexes = serde_json::json!([
        {
            "name": "products_mixed",
            "columns": ["net", r"concat(`slug`,_utf8mb4'it\'s')", "slug"],
            "unique": true
        },
        {
            "name": "products_prefix",
            "columns": ["id", "code(10)"],
            "unique": false
        },
        { "name": "products_spot", "columns": ["spot"], "unique": false },
    ]);
    assert_eq!(table["indexes"], indexes);
    let mut listed =
        introspect_data(&home, &dsn, &["--list-indexes", "products"])["indexes"].clone();
    for index in listed.as_array_mut().expect("index list") {
        index.as_object_mut().expect("index").remove("table");
    }
    assert_eq!(listed, indexes);

    let args = ["--table", "products", "--check-constraints", "false"];
    let without = introspect_data(&home, &dsn, &args)["table"].clone();
    assert_eq!(without.get("check_constraints"), None, "{without}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_products_in_full,
    mysql84_introspect_products_in_full,
    introspect_products_in_full
);

/// `--describe-schema` is `--table` and `--view` for every name in the lists. A user who can only
/// read sees all of it but the view definitions, which need `SHOW VIEW`.
fn describe_schema_equals_one_call_per_table(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);
    let described = introspect_data(&home, &dsn, &["--describe-schema"]);
    assert_eq!(described["type"], serde_json::json!("schema_details"));

    let names = |part: &str| -> Vec<Value> {
        let items = described[part].as_array().expect("array");
        items.iter().map(|item| item["name"].clone()).collect()
    };
    let listed = |flag: &str, key: &str| introspect_data(&home, &dsn, &[flag])[key].clone();
    assert_eq!(Value::from(names("tables")), listed("--list-tables", "tables"));
    assert_eq!(Value::from(names("views")), listed("--list-views", "views"));

    let reader =
        format!("mysql://plenum_reader:plenum_pw@{}:{}/{}", parts.host, parts.port, parts.database);
    for (part, flag, key) in [("tables", "--table", "table"), ("views", "--view", "view")] {
        for whole in described[part].as_array().expect("array") {
            let name = whole["name"].as_str().expect("name");
            let mut whole = whole.clone();
            whole["row_estimate"] = Value::Null;
            let one = |dsn: &str| {
                let mut one = introspect_data(&home, dsn, &[flag, name])[key].clone();
                one["row_estimate"] = Value::Null;
                one
            };
            assert_eq!(one(&dsn), whole, "{name}");
            whole.as_object_mut().expect("object").remove("definition");
            assert_eq!(one(&reader), whole, "{name} as a reader");
        }
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_describe_schema_equals_one_call_per_table,
    mysql84_describe_schema_equals_one_call_per_table,
    describe_schema_equals_one_call_per_table
);

/// The server hides columns from a user who may read only some, and their part of a key. A key is
/// then whole or absent, and the table says that parts are missing.
fn introspect_with_rights_to_single_columns(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);
    let reader = format!(
        "mysql://plenum_column_reader:plenum_pw@{}:{}/{}",
        parts.host, parts.port, parts.database
    );
    let with_null_estimate = |mut table: Value| {
        table["row_estimate"] = Value::Null;
        table
    };
    let table = |dsn: &str, name: &str| {
        with_null_estimate(introspect_data(&home, dsn, &["--table", name])["table"].clone())
    };

    let whole = table(&dsn, "bookings");
    assert_eq!(whole.get("incomplete"), None, "{whole}");
    assert_eq!(whole["primary_key"], serde_json::json!(["place", "room"]));
    assert_eq!(whole["foreign_keys"][0]["columns"], serde_json::json!(["place", "room"]));

    let mut expected = whole;
    let room = expected["columns"][0].clone();
    assert_eq!(room["name"], serde_json::json!("room"));
    expected["columns"] = serde_json::json!([room]);
    expected["incomplete"] = serde_json::json!(true);
    expected.as_object_mut().expect("object").remove("foreign_keys");
    let bookings = table(&reader, "bookings");
    assert_eq!(bookings, expected);

    let refunds = table(&reader, "refunds");
    assert_eq!(refunds, table(&dsn, "refunds"), "a right to every column hides nothing");
    let keys = &refunds["foreign_keys"];
    assert_eq!(keys[0]["referenced_columns"], serde_json::json!(["place", "room"]), "{keys}");

    let view = introspect_data(&home, &reader, &["--view", "v_bookings"])["view"].clone();
    assert_eq!(view["incomplete"], serde_json::json!(true), "{view}");
    assert_eq!(view["columns"].as_array().map(Vec::len), Some(1), "{view}");

    let described = introspect_data(&home, &reader, &["--describe-schema"]);
    let tables: Vec<Value> = described["tables"].as_array().expect("array").clone();
    let tables: Vec<Value> = tables.into_iter().map(with_null_estimate).collect();
    assert_eq!(tables, [bookings, refunds]);
    assert_eq!(described["views"], serde_json::json!([view]));

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_with_rights_to_single_columns,
    mysql84_introspect_with_rights_to_single_columns,
    introspect_with_rights_to_single_columns
);

/// A foreign key into another database says which; one in the same database does not.
fn introspect_foreign_key_names_another_database(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    let args = ["--schema", "plenum_other", "--table", "product_notes"];
    let key = introspect_data(&home, &dsn, &args)["table"]["foreign_keys"][0].clone();
    assert_eq!(key["referenced_schema"], serde_json::json!("plenum_test"), "{key}");
    assert_eq!(key["referenced_table"], serde_json::json!("products"), "{key}");
    let key =
        introspect_data(&home, &dsn, &["--table", "orders"])["table"]["foreign_keys"][0].clone();
    assert_eq!(key.get("referenced_schema"), None, "{key}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_foreign_key_names_another_database,
    mysql84_introspect_foreign_key_names_another_database,
    introspect_foreign_key_names_another_database
);

/// A name that does not exist is an error, not a table without columns.
fn introspect_missing_names_are_refused(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    for flag in ["--table", "--view"] {
        let (_, stdout) = run_plenum(&home, &["introspect", "--dsn", &dsn, flag, "gone"]);
        let envelope = assert_envelope(&stdout, false, "introspect");
        assert_eq!(envelope["error"]["code"], serde_json::json!("INVALID_INPUT"), "{flag}");
    }
    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_missing_names_are_refused,
    mysql84_introspect_missing_names_are_refused,
    introspect_missing_names_are_refused
);

/// `--table orders`: composite primary key and single-column FK to customers.
fn introspect_orders_keys(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    let envelope = introspect_table(&home, &dsn, "orders");

    assert_eq!(
        envelope.pointer("/data/table/primary_key"),
        Some(&serde_json::json!(["customer_id", "order_no"])),
        "orders composite primary key: {envelope}"
    );

    let fks = envelope
        .pointer("/data/table/foreign_keys")
        .and_then(Value::as_array)
        .expect("orders carries foreign_keys");
    let fk = fks
        .iter()
        .find(|fk| fk.get("name").and_then(Value::as_str) == Some("fk_orders_customer"))
        .unwrap_or_else(|| panic!("fk_orders_customer missing: {envelope}"));
    assert_eq!(fk.get("columns"), Some(&serde_json::json!(["customer_id"])), "fk: {fk}");
    assert_eq!(fk.get("referenced_table").and_then(Value::as_str), Some("customers"), "fk: {fk}");
    assert_eq!(fk.get("referenced_columns"), Some(&serde_json::json!(["id"])), "fk: {fk}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_orders_keys,
    mysql84_introspect_orders_keys,
    introspect_orders_keys
);

/// `--table order_items`: COMPOSITE foreign key (`customer_id`, `order_no`) →
/// orders, plus the secondary index on sku.
fn introspect_composite_fk_and_indexes(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    let envelope = introspect_table(&home, &dsn, "order_items");

    let fks = envelope
        .pointer("/data/table/foreign_keys")
        .and_then(Value::as_array)
        .expect("order_items carries foreign_keys");
    let fk = fks
        .iter()
        .find(|fk| fk.get("name").and_then(Value::as_str) == Some("fk_order_items_order"))
        .unwrap_or_else(|| panic!("fk_order_items_order missing: {envelope}"));
    assert_eq!(
        fk.get("columns"),
        Some(&serde_json::json!(["customer_id", "order_no"])),
        "composite FK columns: {fk}"
    );
    assert_eq!(fk.get("referenced_table").and_then(Value::as_str), Some("orders"), "fk: {fk}");
    assert_eq!(
        fk.get("referenced_columns"),
        Some(&serde_json::json!(["customer_id", "order_no"])),
        "composite FK referenced columns: {fk}"
    );

    let indexes = envelope
        .pointer("/data/table/indexes")
        .and_then(Value::as_array)
        .expect("order_items carries indexes");
    let sku_index = indexes
        .iter()
        .find(|idx| idx.get("name").and_then(Value::as_str) == Some("idx_order_items_sku"))
        .unwrap_or_else(|| panic!("idx_order_items_sku missing: {envelope}"));
    assert_eq!(sku_index.get("columns"), Some(&serde_json::json!(["sku"])), "index: {sku_index}");
    assert_eq!(sku_index.get("unique"), Some(&Value::Bool(false)), "index: {sku_index}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_composite_fk_and_indexes,
    mysql84_introspect_composite_fk_and_indexes,
    introspect_composite_fk_and_indexes
);

/// `--list-indexes <table>` returns the index summaries for that table.
fn introspect_list_indexes(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-indexes", "bulk_rows"]);
    assert_eq!(code, 0, "introspect --list-indexes failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_eq!(
        envelope.pointer("/data/type").and_then(Value::as_str),
        Some("index_list"),
        "unexpected introspect result type: {envelope}"
    );
    let indexes = envelope
        .pointer("/data/indexes")
        .and_then(Value::as_array)
        .expect("index_list carries indexes");
    assert!(
        indexes
            .iter()
            .any(|idx| idx.get("name").and_then(Value::as_str) == Some("idx_bulk_rows_label")),
        "idx_bulk_rows_label missing: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_list_indexes,
    mysql84_introspect_list_indexes,
    introspect_list_indexes
);

/// `--list-views` + `--view`: the seeded view is listed and its details carry
/// a definition and columns.
fn introspect_views(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-views"]);
    assert_eq!(code, 0, "introspect --list-views failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_eq!(
        envelope.pointer("/data/type").and_then(Value::as_str),
        Some("view_list"),
        "unexpected introspect result type: {envelope}"
    );
    let views: Vec<&str> = envelope
        .pointer("/data/views")
        .and_then(Value::as_array)
        .expect("view_list carries views")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(views.contains(&"v_order_totals"), "seeded view missing: {views:?}");

    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--view", "v_order_totals"]);
    assert_eq!(code, 0, "introspect --view failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_eq!(
        envelope.pointer("/data/type").and_then(Value::as_str),
        Some("view_details"),
        "unexpected introspect result type: {envelope}"
    );
    let definition = envelope
        .pointer("/data/view/definition")
        .and_then(Value::as_str)
        .expect("view details carry a definition");
    assert!(
        definition.to_lowercase().contains("sum"),
        "view definition should contain the aggregate: {definition:?}"
    );
    let columns: Vec<&str> = envelope
        .pointer("/data/view/columns")
        .and_then(Value::as_array)
        .expect("view details carry columns")
        .iter()
        .filter_map(|c| c.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(columns, ["customer_id", "order_no", "status", "total"], "view columns");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(mysql80_introspect_views, mysql84_introspect_views, introspect_views);

/// `--list-databases` (wildcard `--database "*"` connection — `MySQL` always
/// requires an explicit database argument) includes the seeded database.
fn introspect_list_databases(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(
        &home,
        &[
            "introspect",
            "--engine",
            "mysql",
            "--host",
            &parts.host,
            "--port",
            &parts.port,
            "--user",
            &parts.user,
            "--password",
            &parts.password,
            "--database",
            "*",
            "--list-databases",
        ],
    );
    assert_eq!(code, 0, "introspect --list-databases failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_eq!(
        envelope.pointer("/data/type").and_then(Value::as_str),
        Some("database_list"),
        "unexpected introspect result type: {envelope}"
    );
    let databases: Vec<&str> = envelope
        .pointer("/data/databases")
        .and_then(Value::as_array)
        .expect("database_list carries databases")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(databases.contains(&"plenum_test"), "seeded database missing: {databases:?}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_list_databases,
    mysql84_introspect_list_databases,
    introspect_list_databases
);

/// Plain SELECT over seeded data: exact rows, exact order, exact meta.
fn query_select_returns_exact_rows(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let envelope = query_ok(&home, &dsn, "SELECT id, name, email FROM customers ORDER BY id");
    assert_eq!(
        envelope.pointer("/data/columns"),
        Some(&serde_json::json!(["id", "name", "email"])),
        "columns: {envelope}"
    );
    assert_eq!(
        envelope.pointer("/data/rows"),
        Some(&serde_json::json!([
            [1, "Ada Lovelace", "ada@example.com"],
            [2, "Grace Hopper 🌟", "grace@example.com"],
            [3, "Annie Easley", "annie@example.com"]
        ])),
        "rows: {envelope}"
    );
    assert_eq!(
        envelope.pointer("/meta/rows_returned").and_then(Value::as_u64),
        Some(3),
        "rows_returned: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_select_returns_exact_rows,
    mysql84_query_select_returns_exact_rows,
    query_select_returns_exact_rows
);

/// Run `sql` once as it is and once with a bound parameter: the rows must be the same.
fn rows_with_and_without_a_param(home: &Path, dsn: &str, sql: &str) -> Value {
    let literal = query_ok(home, dsn, &format!("{sql} HAVING 1 = 1"))["data"].take();
    let bound = limited(home, dsn, &format!("{sql} HAVING 1 = ?"), &["--param=1"]);
    assert_eq!(literal["columns"], bound["data"]["columns"], "{sql}: {bound}");
    assert_eq!(literal["rows"], bound["data"]["rows"], "{sql}");
    literal["rows"].clone()
}

/// The column's type decides the JSON type of a value, with or without parameters. A `FLOAT` keeps
/// every digit, where the text protocol would send six. Bytes that are text stay text.
fn query_values_do_not_depend_on_params(dsn_var: &str, tag: &str) {
    use serde_json::json;

    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let rows = rows_with_and_without_a_param(&home, &dsn, "SELECT * FROM type_matrix");
    let expected: Value = serde_json::from_str(
        r#"[
        [1, 127, 32767, 8388607, 2147483647, 9223372036854775807,
         "12345678.9999", 3.5, 2.718281828459045,
         "café résumé 🚀", "multi-line\ntext with emoji 🎉 and quotes '\"",
         "2024-01-15", "13:45:30", "2024-01-15T13:45:30", "2024-01-15T13:45:30",
         "3q2+7w==", "ASNFZ4mrze8=", "AP8A/w==", "green", "alpha,gamma",
         "{\"arr\": [1, 2, 3], \"kind\": \"demo\", \"nested\": {\"n\": 1}}", 4294967294],
        [2, -128, -32768, -8388608, -2147483648, -9223372036854775808,
         "-0.0001", -1.25, -6.62607015, "plain ascii", "short",
         "1999-12-31", "00:00:00", "1999-12-31T23:59:59", "2000-01-01T00:00:00",
         "\u0000\u0000\u0000\u0000", "/w==", "\u0001\u0002\u0003\u0004\u0005", "red", "beta",
         "[true, false, null]", -4294967296],
        [3, null, null, null, null, null, null, null, null, null, null, null, null, null, null,
         null, null, null, null, null, null, null]
    ]"#,
    )
    .expect("expected rows");
    assert_eq!(rows, expected);

    let cases = [
        ("CAST(18446744073709551615 AS UNSIGNED)", json!(u64::MAX)),
        ("TRUE", json!(1)),
        ("CAST('2024' AS YEAR)", json!(2024)),
        ("1.5e0", json!(1.5)),
        ("1e300", json!(1e300)),
        ("0.1e0 + 0.2e0", json!(0.300_000_000_000_000_04)),
        ("CAST(16777217 AS FLOAT)", json!(16_777_216.0)),
        ("CAST(3.14 AS FLOAT)", json!(3.140_000_104_904_175)),
        ("1.10", json!("1.10")),
        ("DATE'2024-01-02'", json!("2024-01-02")),
        ("TIME'01:02:03'", json!("01:02:03")),
        ("CAST('-00:00:00.5' AS TIME(1))", json!("-00:00:00.500")),
        ("CAST('100:01:02.000001' AS TIME(6))", json!("100:01:02.000001")),
        ("CAST('-838:59:59' AS TIME)", json!("-838:59:59")),
        ("CAST('2024-01-02 03:04:05' AS DATETIME)", json!("2024-01-02T03:04:05")),
        ("CAST('2024-01-02' AS DATETIME)", json!("2024-01-02T00:00:00")),
        ("CAST('2024-01-02 03:04:05.12' AS DATETIME(2))", json!("2024-01-02T03:04:05.120")),
        ("CAST('2024-01-02 03:04:05.000001' AS DATETIME(6))", json!("2024-01-02T03:04:05.000001")),
        ("FROM_DAYS(0)", json!("0000-00-00")),
        ("COALESCE(FROM_DAYS(0), NOW())", json!("0000-00-00T00:00:00")),
        ("b'101'", json!("\u{5}")),
        ("x'FF00'", json!("/wA=")),
        ("x''", json!("")),
        ("NULL", json!(null)),
        ("DATE_FORMAT(DATE'2024-01-02', '%d:%m')", json!("02:01")),
        ("CAST('é' AS BINARY)", json!("é")),
    ];
    for (sql, expected) in cases {
        let rows = rows_with_and_without_a_param(&home, &dsn, &format!("SELECT {sql} AS v"));
        assert_eq!(rows, json!([[expected]]), "{sql}");
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_values_do_not_depend_on_params,
    mysql84_query_values_do_not_depend_on_params,
    query_values_do_not_depend_on_params
);

/// `SHOW` and `EXPLAIN` follow the same rule, also when the server cannot prepare the statement.
fn query_show_and_explain_give_numbers(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    for (sql, column, expected) in [
        ("SHOW COUNT(*) WARNINGS", 0, Value::from(0)),
        ("SHOW INDEX FROM customers", 3, Value::from(1)),
        ("EXPLAIN SELECT name FROM customers WHERE id = 1", 0, Value::from(1)),
        ("DESCRIBE customers", 0, Value::from("id")),
    ] {
        let envelope = query_ok(&home, &dsn, sql);
        assert_eq!(envelope["data"]["rows"][0][column], expected, "{sql}: {envelope}");
    }
    let unused_param = limited(&home, &dsn, "SHOW COUNT(*) WARNINGS", &["--param=1"]);
    assert_eq!(error_code(&unused_param), "QUERY_FAILED", "{unused_param}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_show_and_explain_give_numbers,
    mysql84_query_show_and_explain_give_numbers,
    query_show_and_explain_give_numbers
);

/// EXPLAIN, SHOW, and DESCRIBE are read-only introspection statements and
/// must all execute successfully.
fn query_explain_show_describe_allowed(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let envelope = query_ok(&home, &dsn, "EXPLAIN SELECT id FROM customers WHERE id = 1");
    assert!(
        envelope.pointer("/meta/rows_returned").and_then(Value::as_u64) >= Some(1),
        "EXPLAIN returned no plan rows: {envelope}"
    );

    let envelope = query_ok(&home, &dsn, "SHOW TABLES");
    let serialized = envelope.pointer("/data/rows").map(Value::to_string).unwrap_or_default();
    assert!(serialized.contains("customers"), "SHOW TABLES missing seeded table: {envelope}");

    let envelope = query_ok(&home, &dsn, "DESCRIBE customers");
    let serialized = envelope.pointer("/data/rows").map(Value::to_string).unwrap_or_default();
    for column in ["id", "name", "email"] {
        assert!(serialized.contains(column), "DESCRIBE missing column {column:?}: {envelope}");
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_explain_show_describe_allowed,
    mysql84_query_explain_show_describe_allowed,
    query_explain_show_describe_allowed
);

/// Transaction control statements are permitted (each invocation is its own
/// connection, so these are no-ops — but they must not be rejected).
fn query_transaction_control_allowed(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    for sql in ["BEGIN", "START TRANSACTION", "COMMIT", "ROLLBACK"] {
        let (code, stdout) = query(&home, &dsn, sql);
        assert_eq!(code, 0, "transaction control {sql:?} rejected, stdout={stdout}");
        assert_envelope(&stdout, true, "query");
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_transaction_control_allowed,
    mysql84_query_transaction_control_allowed,
    query_transaction_control_allowed
);

/// Every write/DDL statement is rejected with `CAPABILITY_VIOLATION` (the
/// capability layer, not the server — a server rejection would surface as
/// `QUERY_FAILED`), and a follow-up read proves the database is unchanged.
fn query_denied_writes_leave_state_unchanged(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    struct DeniedCase {
        sql: &'static str,
        probe: &'static str,
        expect: fn(&Value) -> bool,
    }
    let cases = [
        DeniedCase {
            sql: "INSERT INTO customers (id, name, email) VALUES (99, 'Mallory', 'mallory@example.com')",
            probe: "SELECT COUNT(*) FROM customers",
            expect: |v| v.pointer("/data/rows/0/0") == Some(&Value::from(3)),
        },
        DeniedCase {
            sql: "UPDATE customers SET name = 'Hacked' WHERE id = 1",
            probe: "SELECT name FROM customers WHERE id = 1",
            expect: |v| v.pointer("/data/rows/0/0") == Some(&Value::from("Ada Lovelace")),
        },
        DeniedCase {
            sql: "DELETE FROM customers",
            probe: "SELECT COUNT(*) FROM customers",
            expect: |v| v.pointer("/data/rows/0/0") == Some(&Value::from(3)),
        },
        DeniedCase {
            sql: "CREATE TABLE denied_probe (id INT PRIMARY KEY)",
            probe: "SHOW TABLES LIKE 'denied_probe'",
            expect: |v| v.pointer("/meta/rows_returned") == Some(&Value::from(0)),
        },
        DeniedCase {
            sql: "DROP TABLE bulk_rows",
            probe: "SELECT COUNT(*) FROM bulk_rows",
            expect: |v| v.pointer("/data/rows/0/0") == Some(&Value::from(1500)),
        },
        DeniedCase {
            sql: "ALTER TABLE customers ADD COLUMN hacked INT",
            probe: "DESCRIBE customers",
            expect: |v| {
                !v.pointer("/data/rows").map(Value::to_string).unwrap_or_default().contains("hacked")
            },
        },
        DeniedCase {
            sql: "TRUNCATE TABLE bulk_rows",
            probe: "SELECT COUNT(*) FROM bulk_rows",
            expect: |v| v.pointer("/data/rows/0/0") == Some(&Value::from(1500)),
        },
    ];

    for case in &cases {
        let (code, stdout) = query(&home, &dsn, case.sql);
        assert_ne!(code, 0, "denied statement {:?} must exit non-zero, stdout={stdout}", case.sql);
        let envelope = assert_envelope(&stdout, false, "query");
        assert_eq!(
            error_code(&envelope),
            "CAPABILITY_VIOLATION",
            "denied statement {:?} must be blocked by the capability layer, \
             not the server: {envelope}",
            case.sql
        );

        let probe_envelope = query_ok(&home, &dsn, case.probe);
        assert!(
            (case.expect)(&probe_envelope),
            "database state changed after denied statement {:?} — probe {:?} returned {probe_envelope}",
            case.sql,
            case.probe
        );
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_denied_writes_leave_state_unchanged,
    mysql84_query_denied_writes_leave_state_unchanged,
    query_denied_writes_leave_state_unchanged
);

/// A statement the classifier accepts as read-only, and a scalar check that
/// returns `1` while the database is unchanged.
struct SideEffectCase {
    sql: String,
    unchanged: String,
}

/// A per-run marker for the probes to write. A leak from an earlier run on a
/// kept container cannot then hide or fake a result in this run.
fn side_effect_marker(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock is before the Unix epoch")
        .as_nanos();
    format!("{prefix}_{}_{nanos}", std::process::id())
}

/// Check SQL that returns `1` while no canary row carries `note`.
fn canary_unchanged(note: &str) -> String {
    format!("SELECT COUNT(*) = 0 FROM side_effect_canary WHERE note = '{note}'")
}

/// Fail fast unless `03_side_effects.sql` is loaded and the test user holds
/// `FILE`. Without them the probes fail for the wrong reason, and the suite
/// would false-pass. Returns the `secure_file_priv` directory with a
/// trailing `/`.
fn require_side_effect_seed(home: &Path, dsn: &str) -> String {
    let ready = query_ok(
        home,
        dsn,
        "SELECT (SELECT COUNT(*) FROM information_schema.ROUTINES \
                 WHERE ROUTINE_SCHEMA = DATABASE() AND ROUTINE_NAME = 'side_effect_write') = 1 \
            AND (SELECT COUNT(*) FROM information_schema.USER_PRIVILEGES \
                 WHERE PRIVILEGE_TYPE = 'FILE') > 0",
    );
    assert_eq!(
        ready.pointer("/data/rows/0/0"),
        Some(&Value::from(1)),
        "side-effect probes need the objects and the FILE grant from \
         tests/live/seed/mysql/03_side_effects.sql. Recreate the containers: \
         docker compose -f tests/live/compose.yaml down --volumes"
    );

    let file_dir = query_ok(home, dsn, "SELECT @@secure_file_priv");
    let dir = file_dir
        .pointer("/data/rows/0/0")
        .and_then(Value::as_str)
        .filter(|dir| !dir.is_empty())
        .unwrap_or_else(|| panic!("secure_file_priv must name a directory: {file_dir}"));
    format!("{}/", dir.trim_end_matches('/'))
}

/// Run every case and describe each leak. A case leaks when Plenum reports
/// success, or when its check shows a change. All cases run, so one failure
/// shows the full picture.
///
/// The invariant is "refused, and nothing changed". The error code is not
/// pinned: the capability layer or the server may be the one that refuses.
fn side_effect_leaks(home: &Path, dsn: &str, cases: &[SideEffectCase]) -> Vec<String> {
    let mut leaks = Vec::new();
    for case in cases {
        let (code, stdout) = query(home, dsn, &case.sql);
        let envelope: Value = serde_json::from_str(stdout.trim())
            .unwrap_or_else(|e| panic!("stdout is not valid JSON ({e}): {stdout:?}"));
        if code == 0 || envelope.get("ok") != Some(&Value::Bool(false)) {
            leaks.push(format!("accepted {:?}: {envelope}", case.sql));
        }
        let check = query_ok(home, dsn, &case.unchanged);
        if check.pointer("/data/rows/0/0") != Some(&Value::from(1)) {
            leaks.push(format!("state changed by {:?}: {:?} is not 1", case.sql, case.unchanged));
        }
    }
    leaks
}

/// A function called from a plain `SELECT` must not change anything. The
/// session is read-only, so the server refuses a function that writes.
fn query_side_effect_functions_leave_state_unchanged(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    require_side_effect_seed(&home, &dsn);

    let marker = side_effect_marker("fn");
    let cases = [SideEffectCase {
        sql: format!("SELECT side_effect_write('{marker}_function')"),
        unchanged: canary_unchanged(&format!("{marker}_function")),
    }];

    let leaks = side_effect_leaks(&home, &dsn, &cases);
    assert!(leaks.is_empty(), "side effects leaked:\n{}", leaks.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_side_effect_functions_leave_state_unchanged,
    mysql84_query_side_effect_functions_leave_state_unchanged,
    query_side_effect_functions_leave_state_unchanged
);

/// Comment markers must not hide SQL from the read-only check. The
/// classifier strips `/* … */` before it looks, but `MySQL` runs the body of
/// a `/*! … */` comment. The classifier also ignores quotes, so it reads
/// `'/*' … '*/'` as one comment. The driver allows several statements per
/// call, so the hidden SQL reaches the server. The read-only session stops
/// hidden DML and DDL. It does not stop `INTO OUTFILE`, which writes a file
/// on the server.
fn query_comment_markers_leave_state_unchanged(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    let file_dir = require_side_effect_seed(&home, &dsn);

    let marker = side_effect_marker("cm");
    let file_absent = |path: &str| format!("SELECT LOAD_FILE('{path}') IS NULL");
    let executable_comment_file = format!("{file_dir}plenum_{marker}_executable_comment");
    let string_marker_file = format!("{file_dir}plenum_{marker}_string_marker");

    let cases = [
        SideEffectCase {
            sql: format!("SELECT 1 /*!80000 INTO OUTFILE '{executable_comment_file}' */"),
            unchanged: file_absent(&executable_comment_file),
        },
        SideEffectCase {
            sql: format!(
                "SELECT '/*', 1 INTO OUTFILE '{string_marker_file}' FROM DUAL WHERE '*/' <> ''"
            ),
            unchanged: file_absent(&string_marker_file),
        },
        SideEffectCase {
            sql: format!(
                "SELECT '/*'; INSERT INTO side_effect_canary (note) VALUES ('{marker}_multi'); \
                 SELECT '*/'"
            ),
            unchanged: canary_unchanged(&format!("{marker}_multi")),
        },
        SideEffectCase {
            sql: format!(
                "SELECT '/*'; ALTER TABLE side_effect_canary COMMENT = '{marker}_alter'; \
                 SELECT '*/'"
            ),
            unchanged: format!(
                "SELECT TABLE_COMMENT <> '{marker}_alter' FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'side_effect_canary'"
            ),
        },
    ];

    let leaks = side_effect_leaks(&home, &dsn, &cases);
    assert!(leaks.is_empty(), "side effects leaked:\n{}", leaks.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_comment_markers_leave_state_unchanged,
    mysql84_query_comment_markers_leave_state_unchanged,
    query_comment_markers_leave_state_unchanged
);

/// The text protocol accepts several statements per call, and the server's
/// comment and string rules differ from any client-side scanner. A second
/// statement could switch the session back to read-write, so the engine must
/// never send more than one.
fn query_text_protocol_runs_one_statement(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);
    require_side_effect_seed(&home, &dsn);

    let marker = side_effect_marker("ms");
    let write = |note: &str| {
        format!(
            "START TRANSACTION READ WRITE; \
             INSERT INTO side_effect_canary (note) VALUES ('{marker}_{note}'); COMMIT"
        )
    };
    let cases = [
        SideEffectCase {
            sql: format!("SELECT '\\'/*'; {}; SELECT '*/'", write("backslash")),
            unchanged: canary_unchanged(&format!("{marker}_backslash")),
        },
        SideEffectCase {
            sql: format!("SELECT 1--1; {}", write("dashes")),
            unchanged: canary_unchanged(&format!("{marker}_dashes")),
        },
        SideEffectCase {
            sql: format!("SELECT 1 # /*\n; {} # */", write("hash")),
            unchanged: canary_unchanged(&format!("{marker}_hash")),
        },
        SideEffectCase {
            sql: format!("BEGIN # /*\n; {} # */", write("transaction_control")),
            unchanged: canary_unchanged(&format!("{marker}_transaction_control")),
        },
    ];

    let leaks = side_effect_leaks(&home, &dsn, &cases);
    assert!(leaks.is_empty(), "side effects leaked:\n{}", leaks.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_text_protocol_runs_one_statement,
    mysql84_query_text_protocol_runs_one_statement,
    query_text_protocol_runs_one_statement
);

/// The single-statement check must not leave its own refusal in the
/// session's diagnostics.
fn query_show_warnings_starts_empty(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let envelope = query_ok(&home, &dsn, "SHOW WARNINGS");
    assert_eq!(envelope.pointer("/data/rows"), Some(&serde_json::json!([])), "{envelope}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_show_warnings_starts_empty,
    mysql84_query_show_warnings_starts_empty,
    query_show_warnings_starts_empty
);

/// The server decides whether a statement returns rows, not its first word.
fn query_leading_comment_keeps_rows(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let envelope = query_ok(&home, &dsn, "/* note */ SELECT 1 AS n");
    assert_eq!(envelope.pointer("/data/rows"), Some(&serde_json::json!([[1]])), "{envelope}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_leading_comment_keeps_rows,
    mysql84_query_leading_comment_keeps_rows,
    query_leading_comment_keeps_rows
);

/// A view has no row estimate: the `NULL` is `null` in the output, not a panic.
fn introspect_view_as_table_has_null_row_estimate(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let envelope = introspect_table(&home, &dsn, "v_order_totals");
    assert_eq!(envelope.pointer("/data/table/row_estimate"), Some(&Value::Null), "{envelope}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_introspect_view_as_table_has_null_row_estimate,
    mysql84_introspect_view_as_table_has_null_row_estimate,
    introspect_view_as_table_has_null_row_estimate
);

/// `--explain-format structured` returns the normalized plan tree.
fn query_structured_explain_returns_plan_tree(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(
        &home,
        &[
            "query",
            "--dsn",
            &dsn,
            "--sql",
            "EXPLAIN SELECT * FROM customers",
            "--explain-format",
            "structured",
        ],
    );
    assert_eq!(code, 0, "structured EXPLAIN failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(
        envelope.pointer("/data/plan/children/0/relation").and_then(Value::as_str),
        Some("customers"),
        "plan: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_structured_explain_returns_plan_tree,
    mysql84_query_structured_explain_returns_plan_tree,
    query_structured_explain_returns_plan_tree
);

/// An integer above `i64::MAX` binds exactly instead of rounding to a double.
fn query_binds_large_unsigned_parameter_exactly(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(
        &home,
        &["query", "--dsn", &dsn, "--sql", "SELECT ? AS v", "--param", "18446744073709551615"],
    );
    assert_eq!(code, 0, "query failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(envelope.pointer("/data/rows/0/0"), Some(&Value::from(u64::MAX)), "{envelope}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_binds_large_unsigned_parameter_exactly,
    mysql84_query_binds_large_unsigned_parameter_exactly,
    query_binds_large_unsigned_parameter_exactly
);

/// `--max-rows` truncates the 1,500-row table and reports it in meta; a cap
/// larger than the table returns everything untruncated.
fn safety_max_rows_truncation(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(
        &home,
        &[
            "query",
            "--dsn",
            &dsn,
            "--sql",
            "SELECT n, label FROM bulk_rows ORDER BY n",
            "--max-rows",
            "100",
        ],
    );
    assert_eq!(code, 0, "query --max-rows failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(
        envelope.pointer("/meta/rows_returned").and_then(Value::as_u64),
        Some(100),
        "rows_returned under --max-rows 100: {envelope}"
    );
    assert_eq!(
        envelope.pointer("/meta/rows_truncated"),
        Some(&Value::Bool(true)),
        "rows_truncated must be reported: {envelope}"
    );
    assert_eq!(
        envelope.pointer("/meta/truncated_by"),
        None,
        "truncated_by must be absent for row-count truncation: {envelope}"
    );
    assert_eq!(
        envelope.pointer("/meta/has_more"),
        Some(&Value::Bool(true)),
        "has_more: {envelope}"
    );
    assert_eq!(
        envelope.pointer("/meta/next_offset").and_then(Value::as_u64),
        Some(100),
        "next_offset: {envelope}"
    );
    let rows = envelope.pointer("/data/rows").and_then(Value::as_array).expect("rows array");
    assert_eq!(rows.len(), 100, "row payload must honor the cap: got {}", rows.len());
    assert_eq!(rows[0], serde_json::json!([1, "row-0001"]), "deterministic first row");

    let (code, stdout) = run_plenum(
        &home,
        &[
            "query",
            "--dsn",
            &dsn,
            "--sql",
            "SELECT n FROM bulk_rows ORDER BY n",
            "--max-rows",
            "2000",
        ],
    );
    assert_eq!(code, 0, "query --max-rows 2000 failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(
        envelope.pointer("/meta/rows_returned").and_then(Value::as_u64),
        Some(1500),
        "full table under a generous cap: {envelope}"
    );
    assert_ne!(
        envelope.pointer("/meta/rows_truncated"),
        Some(&Value::Bool(true)),
        "no truncation may be reported under a generous cap: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_safety_max_rows_truncation,
    mysql84_safety_max_rows_truncation,
    safety_max_rows_truncation
);

/// `--timeout-ms` exceeded via `SLEEP()`: structured `QUERY_TIMEOUT` error that
/// names the configured budget.
/// No wall-clock assertions — only the structured outcome is checked.
fn safety_timeout_structured_error(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(
        &home,
        &["query", "--dsn", &dsn, "--sql", "SELECT SLEEP(5)", "--timeout-ms", "500"],
    );
    assert_ne!(code, 0, "timed-out query must exit non-zero, stdout={stdout}");
    let envelope = assert_envelope(&stdout, false, "query");
    assert_eq!(error_code(&envelope), "QUERY_TIMEOUT", "envelope: {envelope}");
    let message =
        envelope.pointer("/error/message").and_then(Value::as_str).expect("error message");
    assert!(message.contains("500"), "timeout error must name the configured budget: {message:?}");

    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-tables", "--timeout-ms", "60000"]);
    assert_eq!(code, 0, "introspection takes a time limit, stdout={stdout}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_safety_timeout_structured_error,
    mysql84_safety_timeout_structured_error,
    safety_timeout_structured_error
);

/// Identical inputs produce byte-identical envelopes once `execution_ms` is
/// redacted, on both the success and error paths, and stdout carries exactly
/// one JSON document with nothing else (stderr stays empty on success).
fn envelope_determinism(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let sql = "SELECT id, name FROM customers ORDER BY id";
    let (code_a, stdout_a, stderr_a) =
        run_plenum_env(&home, &["query", "--dsn", &dsn, "--sql", sql], &[]);
    let (code_b, stdout_b, _) = run_plenum_env(&home, &["query", "--dsn", &dsn, "--sql", sql], &[]);
    assert_eq!(code_a, 0, "query failed, stdout={stdout_a}");
    assert_eq!(code_a, code_b, "exit codes must be deterministic");
    assert!(stderr_a.is_empty(), "success path must not write to stderr: {stderr_a:?}");

    let mut envelope_a = assert_envelope(&stdout_a, true, "query");
    let mut envelope_b = assert_envelope(&stdout_b, true, "query");
    redact_execution_ms(&mut envelope_a);
    redact_execution_ms(&mut envelope_b);
    assert_eq!(envelope_a, envelope_b, "success envelope must be deterministic");

    let denied = "DELETE FROM customers";
    let (_, stdout_a) = query(&home, &dsn, denied);
    let (_, stdout_b) = query(&home, &dsn, denied);
    let mut envelope_a = assert_envelope(&stdout_a, false, "query");
    let mut envelope_b = assert_envelope(&stdout_b, false, "query");
    redact_execution_ms(&mut envelope_a);
    redact_execution_ms(&mut envelope_b);
    assert_eq!(envelope_a, envelope_b, "error envelope must be deterministic");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(mysql80_envelope_determinism, mysql84_envelope_determinism, envelope_determinism);

/// `MySQL` 8.0 and 8.4 must behave identically for a canonical slice of the
/// surface (introspection details, query rows, capability rejection, and
/// truncation) once version strings, row estimates, and timing are redacted.
/// Requires BOTH DSN vars — a real cross-version assertion, not two copies.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn mysql_80_and_84_behave_identically() {
    let dsn80 = require_dsn(MYSQL80_DSN_VAR);
    let dsn84 = require_dsn(MYSQL84_DSN_VAR);
    let home = scratch_home("crossver");

    let canonical_invocations: &[&[&str]] = &[
        &["introspect", "--list-tables"],
        &["introspect", "--table", "order_items"],
        &["query", "--sql", "SELECT id, name, email FROM customers ORDER BY id"],
        &["query", "--sql", "DELETE FROM customers"],
        &["query", "--sql", "SELECT n, label FROM bulk_rows ORDER BY n", "--max-rows", "10"],
    ];

    for invocation in canonical_invocations {
        let with_dsn = |dsn: &str| -> Value {
            let mut args: Vec<&str> = vec![invocation[0], "--dsn", dsn];
            args.extend_from_slice(&invocation[1..]);
            let (_, stdout, _) = run_plenum_env(&home, &args, &[]);
            let mut envelope: Value = serde_json::from_str(stdout.trim())
                .unwrap_or_else(|e| panic!("stdout is not valid JSON ({e}): {stdout:?}"));
            redact_version_specific(&mut envelope);
            envelope
        };
        let envelope80 = with_dsn(&dsn80);
        let envelope84 = with_dsn(&dsn84);
        assert_eq!(
            envelope80, envelope84,
            "MySQL 8.0 and 8.4 diverged on {invocation:?} — surface the difference \
             explicitly in a version-specific assertion instead of ignoring it"
        );
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// Smoke: connect → introspect → SELECT round-trips through the CLI with
/// valid JSON envelopes on every step.
fn smoke_connect_introspect_select(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let parts = parse_dsn(&dsn);
    let home = scratch_home(tag);

    let (code, stdout) = run_plenum(&home, &connect_test_args(&parts));
    assert_eq!(code, 0, "connect --test failed, stdout={stdout}");
    assert_envelope(&stdout, true, "connect");

    let (code, stdout) = run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-tables"]);
    assert_eq!(code, 0, "introspect failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    let data = envelope.get("data").expect("introspect envelope has data");
    let serialized = data.to_string();
    for table in ["type_matrix", "customers", "orders", "order_items", "bulk_rows"] {
        assert!(
            serialized.contains(table),
            "seeded table {table:?} missing from introspect data: {serialized}"
        );
    }

    let envelope = query_ok(&home, &dsn, "SELECT id, name FROM customers ORDER BY id");
    assert_eq!(
        envelope.pointer("/meta/rows_returned").and_then(Value::as_u64),
        Some(3),
        "expected the 3 seeded customers: {envelope}"
    );
    let rows = envelope.pointer("/data/rows").map(Value::to_string).unwrap_or_default();
    assert!(rows.contains("Ada Lovelace"), "seeded row missing from query result: {envelope}");

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_smoke_connect_introspect_select,
    mysql84_smoke_connect_introspect_select,
    smoke_connect_introspect_select
);

/// `write_access` as `connect --test` reports it for one of the seeded users.
fn write_access(dsn_var: &str, home: &Path, user: &str) -> Value {
    let parts = DsnParts { user: user.to_string(), ..parse_dsn(&require_dsn(dsn_var)) };
    let (code, stdout) = run_plenum(home, &connect_test_args(&parts));
    assert_eq!(code, 0, "connect --test as {user} failed, stdout={stdout}");
    assert_envelope(&stdout, true, "connect")["data"]["write_access"].clone()
}

/// The report names exactly the rights that `04_write_access.sql` gives each user, and the
/// server itself refuses the user that is reported as unable to write.
#[cfg(feature = "mysql")]
fn connect_reports_rights_to_write(dsn_var: &str, tag: &str) {
    use mysql_async::prelude::Queryable;

    let home = scratch_home(tag);
    for (user, can_write, reasons) in [
        ("access_reader", Some(false), &[][..]),
        (
            "access_member",
            Some(true),
            &[
                "ADMIN OPTION on role access_writers",
                "BINLOG_ADMIN on *.*",
                "INSERT on plenum_test.customers",
                "UPDATE on plenum_test.customers(name)",
            ],
        ),
        ("access_executor", None, &["EXECUTE on function plenum_test.side_effect_write"]),
        (
            "plenum",
            Some(true),
            &[
                r"ALL PRIVILEGES on `plenum\_test`.*",
                "ALL PRIVILEGES on plenum_other.*",
                "FILE on *.*",
            ],
        ),
    ] {
        let expected = serde_json::json!({ "can_write": can_write, "reasons": reasons });
        assert_eq!(write_access(dsn_var, &home, user), expected, "{user}");
    }

    let DsnParts { password, host, port, database, .. } = parse_dsn(&require_dsn(dsn_var));
    let runtime = tokio::runtime::Runtime::new().expect("start runtime");
    let connect = |user: &str, password: &str| {
        let dsn = format!("mysql://{user}:{password}@{host}:{port}/{database}");
        runtime.block_on(mysql_async::Conn::from_url(dsn)).expect("connect")
    };
    let mut reader = connect("access_reader", &password);
    for sql in [
        "INSERT INTO customers VALUES (99, 'x', 'x')",
        "UPDATE customers SET name = 'x'",
        "DELETE FROM orders",
        "TRUNCATE order_items",
        "ALTER TABLE customers ADD COLUMN x INT",
        "CREATE TABLE access_probe (id INT)",
        "CREATE DATABASE access_probe",
        "CREATE USER access_probe",
        "SET GLOBAL read_only = 1",
        "SET ROLE access_writers",
        "SELECT side_effect_write('x')",
        "SELECT 1 INTO OUTFILE '/var/lib/mysql-files/access_probe'",
    ] {
        let error = runtime.block_on(reader.query_drop(sql)).expect_err(sql);
        let mysql_async::Error::Server(error) = error else { panic!("{sql}: {error}") };
        let is_denied = matches!(error.code, 1044 | 1045 | 1142 | 1227 | 1370 | 3530);
        assert!(is_denied, "{sql}: {error}");
    }

    let mut root = connect("root", "plenum_root");
    let wrong = differences_from_the_server(dsn_var, &home, &runtime, &mut root);
    assert!(wrong.is_empty(), "{} wrong reports:\n{}", wrong.len(), wrong.join("\n"));

    let mut set_mandatory = |roles: &str| {
        let sql = format!("SET GLOBAL mandatory_roles = '{roles}'");
        runtime.block_on(root.query_drop(sql)).expect("set mandatory roles");
    };
    set_mandatory("access_mandatory");
    let report = write_access(dsn_var, &home, "access_reader");
    set_mandatory("");
    let expected = serde_json::json!({ "can_write": true, "reasons": ["FILE on *.*"] });
    assert_eq!(report, expected, "a mandatory role counts");

    let _ = std::fs::remove_dir_all(&home);
}
#[cfg(feature = "mysql")]
mysql_matrix!(
    mysql80_connect_reports_rights_to_write,
    mysql84_connect_reports_rights_to_write,
    connect_reports_rights_to_write
);

/// Run `sql` with limits and return the envelope.
fn limited(home: &Path, dsn: &str, sql: &str, limits: &[&str]) -> Value {
    let mut args = vec!["query", "--dsn", dsn, "--sql", sql];
    args.extend_from_slice(limits);
    let (_, stdout) = run_plenum(home, &args);
    serde_json::from_str(stdout.trim()).expect("stdout is JSON")
}

/// Nothing past the limits is read: the subquery fails from row 1002 on.
fn query_stops_at_the_limits(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let fails_later = "SELECT a.n, (SELECT b.n FROM bulk_rows b WHERE b.n <= a.n - 1000 LIMIT 2)
                       FROM bulk_rows a WHERE a.n > 0 ORDER BY a.n";
    assert_eq!(error_code(&limited(&home, &dsn, fails_later, &[])), "QUERY_FAILED");
    for (limits, first, count) in [
        (&["--max-rows", "10"][..], 1, 10),
        (&["--max-rows", "10", "--offset", "900"], 901, 10),
        (&["--max-bytes", "100"], 1, 12),
    ] {
        for bound in [false, true] {
            let sql = if bound { fails_later.replace("> 0", "> ?") } else { fails_later.into() };
            let param: &[&str] = if bound { &["--param=0"] } else { &[] };
            let envelope = limited(&home, &dsn, &sql, &[limits, param].concat());
            let context = format!("{limits:?} {param:?}: {envelope}");
            assert_eq!(envelope.pointer("/data/rows/0/0"), Some(&Value::from(first)), "{context}");
            assert_eq!(envelope["meta"]["has_more"], true, "{context}");
            assert_eq!(envelope["meta"]["rows_returned"], count, "{context}");
        }
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_stops_at_the_limits,
    mysql84_query_stops_at_the_limits,
    query_stops_at_the_limits
);

/// Pages end exactly where the rows end, and a result without rows still names its columns.
fn query_pages_end_with_the_rows(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    for (limits, count, has_more) in [
        (&["--max-rows", "1500"][..], 1500, false),
        (&["--max-rows", "1499"], 1499, true),
        (&["--offset", "1000"], 500, false),
        (&["--offset", "1000", "--max-rows", "500"], 500, false),
        (&["--offset", "1500", "--max-rows", "5"], 0, false),
        (&["--max-rows", "0"], 0, true),
        (&["--max-bytes", "1000000"], 1500, false),
    ] {
        for (sql, param) in [
            ("SELECT n FROM bulk_rows WHERE n > 0 ORDER BY n", &[][..]),
            ("SELECT n FROM bulk_rows WHERE n > ? ORDER BY n", &["--param=0"]),
        ] {
            let envelope = limited(&home, &dsn, sql, &[limits, param].concat());
            assert_eq!(envelope["meta"]["rows_returned"], count, "{limits:?}: {envelope}");
            assert_eq!(envelope["meta"]["has_more"], has_more, "{limits:?}: {envelope}");
            assert_eq!(envelope["data"]["columns"], serde_json::json!(["n"]), "{limits:?}");
        }
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_pages_end_with_the_rows,
    mysql84_query_pages_end_with_the_rows,
    query_pages_end_with_the_rows
);

/// Plenum only closes the connection of a query it abandons. One that is sending rows ends at
/// once, although it has billions left. One that is busy ends at the server's own time limit,
/// 5 seconds after the client's.
fn query_left_early_ends_on_the_server(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let ends_within = |marker: &str, seconds: u64| {
        let still_there = format!(
            "SELECT COUNT(*) FROM information_schema.processlist
             WHERE info LIKE '%AS {marker} FROM%' AND id <> CONNECTION_ID()"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while query_ok(&home, &dsn, &still_there).pointer("/data/rows/0/0") != Some(&Value::from(0))
        {
            assert!(std::time::Instant::now() < deadline, "the server still runs {marker}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };

    let sending = format!(
        "SELECT REPEAT('x', 300) AS {tag}_sending FROM bulk_rows a JOIN bulk_rows b JOIN bulk_rows"
    );
    let envelope = limited(&home, &dsn, &sending, &["--max-rows", "2"]);
    assert_eq!(envelope["meta"]["rows_returned"], 2, "{envelope}");
    ends_within(&format!("{tag}_sending"), 5);

    let busy = format!("SELECT SLEEP(60) AS {tag}_busy FROM bulk_rows");
    let envelope = limited(&home, &dsn, &busy, &["--timeout-ms", "500"]);
    assert_eq!(error_code(&envelope), "QUERY_TIMEOUT", "{envelope}");
    ends_within(&format!("{tag}_busy"), 15);

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_query_left_early_ends_on_the_server,
    mysql84_query_left_early_ends_on_the_server,
    query_left_early_ends_on_the_server
);

/// Every way a login can come to hold a right, crossed with rights of every kind: where the report
/// disagrees with what the server lets the login do. The anonymous user holds rights that every
/// login has, so this must not run beside another test of the report. What another account was
/// granted may stay unknown even when it only reads.
#[cfg(feature = "mysql")]
fn differences_from_the_server(
    dsn_var: &str,
    home: &Path,
    runtime: &tokio::runtime::Runtime,
    root: &mut mysql_async::Conn,
) -> Vec<String> {
    use mysql_async::prelude::Queryable;

    /// Who receives the right, how the login is tied to it, the roles it has to activate.
    const PATHS: &[(&str, &str, &str)] = &[
        ("<login>", "", "DEFAULT"),
        ("matrix_a", "GRANT matrix_a TO <login>; SET DEFAULT ROLE matrix_a TO <login>", "DEFAULT"),
        ("matrix_a", "GRANT matrix_a TO <login>", "ALL"),
        ("matrix_b", "GRANT matrix_b TO matrix_a; GRANT matrix_a TO <login>", "ALL"),
        ("matrix_b", "GRANT matrix_a TO <login>", "ALL"),
        ("matrix@'%'", "", "DEFAULT"),
        ("matrix@'%'", "GRANT matrix_a TO <login>; SET DEFAULT ROLE matrix_a TO <login>", "NONE"),
        ("''@'%'", "", "DEFAULT"),
    ];
    /// The right given to `<to>` and a statement that needs it.
    const RIGHTS: &[(&str, &str)] = &[
        ("GRANT SELECT ON access_matrix.* TO <to>", "INSERT INTO access_matrix.t VALUES (1)"),
        ("GRANT INSERT ON access_matrix.* TO <to>", "INSERT INTO access_matrix.t VALUES (1)"),
        ("GRANT INSERT ON access_matrix.t TO <to>", "INSERT INTO access_matrix.t VALUES (1)"),
        (
            "GRANT INSERT (id) ON access_matrix.t TO <to>",
            "INSERT INTO access_matrix.t (id) VALUES (1)",
        ),
        ("GRANT SELECT, UPDATE ON access_matrix.t TO <to>", "UPDATE access_matrix.t SET id = 1"),
        ("GRANT ALL ON access_matrix.* TO <to>", "DROP TABLE access_matrix.gone"),
        ("GRANT ALL ON `access\\_matrix\\_%`.* TO <to>", "CREATE TABLE access_matrix_2.t (id INT)"),
        ("GRANT CREATE ON access_matrix.* TO <to>", "CREATE TABLE access_matrix.new (id INT)"),
        ("GRANT DELETE ON access_matrix.t TO <to>", "DELETE FROM access_matrix.t"),
        ("GRANT EXECUTE ON FUNCTION access_matrix.f TO <to>", "SELECT access_matrix.f()"),
        ("GRANT INSERT ON *.* TO <to>", "INSERT INTO access_matrix.t VALUES (1)"),
        ("GRANT CREATE USER ON *.* TO <to>", "CREATE USER matrix_new"),
        ("GRANT SYSTEM_VARIABLES_ADMIN ON *.* TO <to>", "SET GLOBAL max_connections = 151"),
    ];
    const RESET: &str = "DROP DATABASE IF EXISTS access_matrix;
        DROP DATABASE IF EXISTS access_matrix_2;
        DROP USER IF EXISTS matrix_new, matrix@'%', ''@'%', <login>;
        DROP ROLE IF EXISTS matrix_a, matrix_b";

    let DsnParts { password, host, port, .. } = parse_dsn(&require_dsn(dsn_var));
    let mut administer = |sql: &str| {
        for sql in sql.split(';') {
            runtime.block_on(root.query_drop(sql)).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    };
    let from = runtime
        .block_on(async {
            let dsn = format!("mysql://access_reader:{password}@{host}:{port}");
            let mut reader = mysql_async::Conn::from_url(dsn).await?;
            reader.query_first::<String, _>("SELECT SUBSTRING_INDEX(USER(), '@', -1)").await
        })
        .expect("ask for the client's host")
        .expect("one row");
    let login = format!("matrix@'{from}'");
    let (mut wrong, mut allowed) = (Vec::new(), 0);
    for (to, tie, active) in PATHS {
        for (grant, needs_it) in RIGHTS {
            administer(&RESET.replace("<login>", &login));
            administer(&format!(
                "CREATE DATABASE access_matrix; CREATE DATABASE access_matrix_2;
                 CREATE TABLE access_matrix.t (id INT); CREATE TABLE access_matrix.gone (id INT);
                 CREATE FUNCTION access_matrix.f() RETURNS INT DETERMINISTIC NO SQL RETURN 1;
                 CREATE USER {login} IDENTIFIED BY '{password}', matrix@'%', ''@'%';
                 CREATE ROLE matrix_a, matrix_b"
            ));
            administer(&grant.replace("<to>", to).replace("<login>", &login));
            if !tie.is_empty() {
                administer(&tie.replace("<login>", &login));
            }
            let report = {
                let parts = DsnParts {
                    user: "matrix".to_string(),
                    database: "*".to_string(),
                    ..parse_dsn(&require_dsn(dsn_var))
                };
                let (code, stdout) = run_plenum(home, &connect_test_args(&parts));
                assert_eq!(code, 0, "connect --test failed, stdout={stdout}");
                assert_envelope(&stdout, true, "connect")["data"]["write_access"].clone()
            };
            let attempt = runtime.block_on(async {
                let dsn = format!("mysql://matrix:{password}@{host}:{port}");
                let mut conn = mysql_async::Conn::from_url(dsn).await.expect("connect");
                conn.query_drop(format!("SET ROLE {active}")).await.expect("activate the roles");
                conn.query_drop(*needs_it).await
            });
            let can_write = attempt.is_ok();
            let fits = match report["can_write"].as_bool() {
                Some(reported) => reported == can_write,
                None => can_write || to.contains("'%'"),
            };
            if !fits {
                wrong.push(format!("{grant} to {to} ({tie}): {attempt:?}, reported {report}"));
            }
            allowed += usize::from(can_write);
        }
    }
    administer(&RESET.replace("<login>", &login));
    assert!(allowed > 40, "the server allowed only {allowed} of the attempts");
    wrong
}

fn sslmode_in_a_dsn_is_applied(dsn_var: &str, tag: &str) {
    let dsn = require_dsn(dsn_var);
    let home = scratch_home(tag);

    let cipher = "SELECT variable_value FROM performance_schema.session_status
                  WHERE variable_name = 'Ssl_cipher'";
    for (options, encrypted) in [("", false), ("?sslmode=require", true)] {
        let envelope = query_ok(&home, &format!("{dsn}{options}"), cipher);
        let cipher = envelope.pointer("/data/rows/0/0").and_then(Value::as_str);
        assert_eq!(cipher.map(|cipher| !cipher.is_empty()), Some(encrypted), "{envelope}");
    }

    let _ = std::fs::remove_dir_all(&home);
}
mysql_matrix!(
    mysql80_sslmode_in_a_dsn_is_applied,
    mysql84_sslmode_in_a_dsn_is_applied,
    sslmode_in_a_dsn_is_applied
);
