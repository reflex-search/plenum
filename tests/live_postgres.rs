//! Live `PostgreSQL` integration tests.
//!
//! Every test in this file drives the compiled `plenum` binary end-to-end
//! against a real `PostgreSQL` server, so the CLI + JSON contract is what's
//! under test, not internal APIs.
//!
//! Full matrix:
//! - connect: valid creds, wrong password → normalized error, `password_env`
//!   and `password_command` credential sources
//! - introspect: tables, columns + type names (arrays / JSONB / enums),
//!   composite PK/FK, indexes, views, multiple schemas
//! - query allowed: SELECT, EXPLAIN, EXPLAIN ANALYZE, transaction control
//! - query denied: writes/DDL → `CAPABILITY_VIOLATION` with DB state proven
//!   unchanged afterwards
//! - side effects: statements the classifier accepts (`dblink`, `lo_export`,
//!   writing functions, `'/*'` inside strings) are refused and change nothing
//! - safety: `max_rows` truncation on the >1,000-row table, `timeout_ms`
//!   via `pg_sleep()`
//! - envelope: required fields from `schemas/*.json`, deterministic output
//!   with `execution_ms` redacted, JSON-only stdout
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
//! - `PLENUM_TEST_POSTGRES_DSN` → `PostgreSQL` 16 (e.g. `postgres://plenum:plenum_pw@127.0.0.1:45432/plenum_test`)
//!
//! When run with `--include-ignored` and the DSN var is missing, tests fail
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

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

const POSTGRES_DSN_VAR: &str = "PLENUM_TEST_POSTGRES_DSN";

/// Read a required live-DB DSN from the environment, failing fast (never
/// skipping) when it is absent so `--include-ignored` runs cannot
/// false-pass without a database.
fn require_dsn(var: &str) -> String {
    match std::env::var(var) {
        Ok(v) if !v.trim().is_empty() => v,
        _ => panic!(
            "{var} is not set. Live PostgreSQL tests require a running, seeded server.\n\
             Start one with scripts/test-live.sh (add --keep to iterate), or export\n\
             {var}=postgres://user:pass@host:port/db to target an existing server."
        ),
    }
}

/// Connection pieces recovered from a `postgres://user:pass@host:port/db`
/// DSN, used to exercise `plenum connect` (which takes explicit flags, not
/// a DSN).
struct DsnParts {
    user: String,
    password: String,
    host: String,
    port: String,
    database: String,
}

fn parse_dsn(dsn: &str) -> DsnParts {
    let rest = dsn
        .strip_prefix("postgres://")
        .or_else(|| dsn.strip_prefix("postgresql://"))
        .unwrap_or_else(|| panic!("expected postgres:// DSN, got {dsn:?}"));
    let (userinfo, remainder) =
        rest.split_once('@').expect("DSN must look like postgres://user:pass@host:port/db");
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
    let dir = std::env::temp_dir().join(format!("plenum_live_postgres_{tag}_{pid}_{id}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

/// Spawn the compiled `plenum` binary with `args`, HOME/XDG isolated to a
/// scratch dir so no real user config leaks in. Returns (exit code, stdout).
fn run_plenum(home: &Path, args: &[&str]) -> (i32, String) {
    run_plenum_env(home, args, &[])
}

/// Like [`run_plenum`], with extra environment variables set on the child.
/// Used by the `password_env` credential-source tests.
fn run_plenum_env(home: &Path, args: &[&str], envs: &[(&str, &str)]) -> (i32, String) {
    let bin = env!("CARGO_BIN_EXE_plenum");
    let mut cmd = Command::new(bin);
    cmd.args(args).current_dir(home).env("HOME", home).env("XDG_CONFIG_HOME", home);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let output = cmd.output().expect("spawn plenum");
    (output.status.code().unwrap_or(-1), String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Parse stdout as a single JSON envelope and assert the shared contract:
/// valid JSON, expected `ok`, `engine`, and `command` fields.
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
        Some("postgres"),
        "unexpected engine in envelope: {envelope}"
    );
    assert_eq!(
        envelope.get("command").and_then(Value::as_str),
        Some(command),
        "unexpected command in envelope: {envelope}"
    );
    envelope
}

/// Smoke: connect → introspect → SELECT round-trips through the CLI with
/// valid JSON envelopes on every step.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_smoke_connect_introspect_select() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("smoke16");

    let (code, stdout) = run_plenum(
        &home,
        &[
            "connect",
            "--engine",
            "postgres",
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
        ],
    );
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

    let (code, stdout) = run_plenum(
        &home,
        &["query", "--dsn", &dsn, "--sql", "SELECT id, name FROM customers ORDER BY id"],
    );
    assert_eq!(code, 0, "query failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(
        envelope.pointer("/meta/rows_returned").and_then(Value::as_u64),
        Some(3),
        "expected the 3 seeded customers: {envelope}"
    );
    let rows = envelope.pointer("/data/rows").map(Value::to_string).unwrap_or_default();
    assert!(rows.contains("Ada Lovelace"), "seeded row missing from query result: {envelope}");

    let _ = std::fs::remove_dir_all(&home);
}

/// Assert an error envelope carries the expected stable error code.
fn assert_error_code(envelope: &Value, code: &str) {
    assert_eq!(
        envelope.pointer("/error/code").and_then(Value::as_str),
        Some(code),
        "unexpected error code in envelope: {envelope}"
    );
    let message = envelope
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("error envelope missing message: {envelope}"));
    assert!(!message.is_empty(), "error message must be non-empty: {envelope}");
}

/// Assert `envelope` satisfies the required-field contract of a schema in
/// `schemas/`. This checks every top-level `required` key, every required
/// `Metadata` key under `meta`, and (for the error schema) every required
/// `ErrorInfo` key under `error` — a structural match against the same
/// files agents consume, without pulling in a full JSON-Schema validator.
fn assert_matches_schema(envelope: &Value, schema_file: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas").join(schema_file);
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display())),
    )
    .unwrap_or_else(|e| panic!("{schema_file} is not valid JSON: {e}"));

    let required = schema["required"].as_array().unwrap_or_else(|| {
        panic!("{schema_file} has no top-level required array");
    });
    for key in required {
        let key = key.as_str().expect("required entries are strings");
        assert!(
            envelope.get(key).is_some(),
            "envelope missing required key {key:?} per {schema_file}: {envelope}"
        );
    }

    let meta_required = schema["definitions"]["Metadata"]["required"]
        .as_array()
        .unwrap_or_else(|| panic!("{schema_file} has no Metadata.required"));
    for key in meta_required {
        let key = key.as_str().expect("required entries are strings");
        assert!(
            envelope["meta"].get(key).is_some(),
            "meta missing required key {key:?} per {schema_file}: {envelope}"
        );
    }

    if let Some(error_required) = schema["definitions"]["ErrorInfo"]["required"].as_array() {
        for key in error_required {
            let key = key.as_str().expect("required entries are strings");
            assert!(
                envelope["error"].get(key).is_some(),
                "error missing required key {key:?} per {schema_file}: {envelope}"
            );
        }
    }
}

/// Remove the timing fields (`meta.execution_ms`, `data.execution_ms`) so two
/// otherwise-identical envelopes can be compared byte-for-byte.
fn redact_execution_ms(mut envelope: Value) -> Value {
    if let Some(meta) = envelope.get_mut("meta").and_then(Value::as_object_mut) {
        meta.remove("execution_ms");
    }
    if let Some(data) = envelope.get_mut("data").and_then(Value::as_object_mut) {
        data.remove("execution_ms");
    }
    envelope
}

/// Run a single-value scalar query (e.g. `SELECT count(*) …`) and return the
/// lone cell as a JSON value.
fn scalar_query(home: &Path, dsn: &str, sql: &str) -> Value {
    let (code, stdout) = run_plenum(home, &["query", "--dsn", dsn, "--sql", sql]);
    assert_eq!(code, 0, "scalar query {sql:?} failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    envelope
        .pointer("/data/rows/0/0")
        .cloned()
        .unwrap_or_else(|| panic!("scalar query {sql:?} returned no cell: {envelope}"))
}

/// Fetch full details for a table via `introspect --table`, asserting the
/// success envelope, and return the `data.table` object.
fn introspect_table(home: &Path, dsn: &str, extra: &[&str], table: &str) -> Value {
    let mut args = vec!["introspect", "--dsn", dsn];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["--table", table]);
    let (code, stdout) = run_plenum(home, &args);
    assert_eq!(code, 0, "introspect --table {table} failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_matches_schema(&envelope, "introspect_success.json");
    envelope
        .pointer("/data/table")
        .cloned()
        .unwrap_or_else(|| panic!("introspect --table {table} returned no data.table: {envelope}"))
}

/// Find a column by name in a `data.table.columns` array.
fn column<'a>(table: &'a Value, name: &str) -> &'a Value {
    table["columns"]
        .as_array()
        .expect("table has columns array")
        .iter()
        .find(|c| c["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("column {name:?} not found in table: {table}"))
}

/// Collect string arrays like `primary_key`, `columns`, `referenced_columns`.
fn string_vec(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("expected string array, got: {value}"))
        .iter()
        .map(|v| v.as_str().expect("array of strings").to_string())
        .collect()
}

/// `connect --test` with valid credentials returns server metadata matching
/// the `connect_success.json` contract.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_connect_test_reports_server_metadata() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("connect_meta");

    let (code, stdout) = run_plenum(
        &home,
        &[
            "connect",
            "--engine",
            "postgres",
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
        ],
    );
    assert_eq!(code, 0, "connect --test failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "connect");
    assert_matches_schema(&envelope, "connect_success.json");

    assert_eq!(
        envelope.pointer("/data/connected_database").and_then(Value::as_str),
        Some(parts.database.as_str()),
        "connected_database mismatch: {envelope}"
    );
    assert_eq!(
        envelope.pointer("/data/user").and_then(Value::as_str),
        Some(parts.user.as_str()),
        "user mismatch: {envelope}"
    );
    let version = envelope
        .pointer("/data/database_version")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing database_version: {envelope}"));
    assert!(version.contains("16"), "expected a PostgreSQL 16 version string, got {version:?}");

    let _ = std::fs::remove_dir_all(&home);
}

/// A wrong password yields a normalized `CONNECTION_FAILED` error envelope
/// that never echoes the credential back.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_connect_wrong_password_normalized_error() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("badpw");
    let wrong_password = "definitely-not-the-password-5x9";

    let (code, stdout) = run_plenum(
        &home,
        &[
            "connect",
            "--engine",
            "postgres",
            "--host",
            &parts.host,
            "--port",
            &parts.port,
            "--user",
            &parts.user,
            "--password",
            wrong_password,
            "--database",
            &parts.database,
            "--test",
        ],
    );
    assert_ne!(code, 0, "connect --test with a wrong password must fail, stdout={stdout}");
    let envelope = assert_envelope(&stdout, false, "connect");
    assert_matches_schema(&envelope, "error_envelope.json");
    assert_error_code(&envelope, "CONNECTION_FAILED");
    assert!(
        !stdout.contains(wrong_password),
        "error output must not echo the password back: {stdout}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// `password_env`: the saved connection stores only the env var name; the
/// password resolves from the environment at query time and querying without
/// the variable set fails with a structured error.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_connect_password_env_source() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("pwenv");
    const PW_VAR: &str = "PLENUM_LIVE_TEST_PG_PASSWORD";

    let (code, stdout) = run_plenum_env(
        &home,
        &[
            "connect",
            "--name",
            "envconn",
            "--engine",
            "postgres",
            "--host",
            &parts.host,
            "--port",
            &parts.port,
            "--user",
            &parts.user,
            "--password-env",
            PW_VAR,
            "--database",
            &parts.database,
            "--save",
            "local",
        ],
        &[(PW_VAR, &parts.password)],
    );
    assert_eq!(code, 0, "connect --save with --password-env failed, stdout={stdout}");
    assert_envelope(&stdout, true, "connect");

    let config = std::fs::read_to_string(home.join(".plenum").join("config.json"))
        .expect("local config written by connect --save local");
    assert!(config.contains(PW_VAR), "saved config must record the env var name: {config}");
    assert!(
        !config.contains(&parts.password),
        "saved config must not contain the plaintext password: {config}"
    );

    let (code, stdout) = run_plenum_env(
        &home,
        &["query", "--name", "envconn", "--sql", "SELECT count(*) FROM customers"],
        &[(PW_VAR, &parts.password)],
    );
    assert_eq!(code, 0, "query via password_env connection failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(
        envelope.pointer("/data/rows/0/0").and_then(Value::as_i64),
        Some(3),
        "expected the 3 seeded customers: {envelope}"
    );

    let (code, stdout) = run_plenum(&home, &["query", "--name", "envconn", "--sql", "SELECT 1"]);
    assert_ne!(code, 0, "query without the password env var must fail, stdout={stdout}");
    let envelope: Value =
        serde_json::from_str(stdout.trim()).expect("error output is a JSON envelope");
    assert_eq!(envelope["ok"].as_bool(), Some(false), "expected error envelope: {envelope}");
    assert_error_code(&envelope, "CONFIG_ERROR");

    let _ = std::fs::remove_dir_all(&home);
}

/// `password_command`: the saved connection runs a shell command at use time
/// and uses its stdout as the password; the plaintext never lands on disk.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_connect_password_command_source() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("pwcmd");

    let pw_file = home.join("pg_password.txt");
    std::fs::write(&pw_file, &parts.password).expect("write password file");
    let command = format!("cat {}", pw_file.display());

    let (code, stdout) = run_plenum(
        &home,
        &[
            "connect",
            "--name",
            "cmdconn",
            "--engine",
            "postgres",
            "--host",
            &parts.host,
            "--port",
            &parts.port,
            "--user",
            &parts.user,
            "--password-command",
            &command,
            "--database",
            &parts.database,
            "--save",
            "local",
        ],
    );
    assert_eq!(code, 0, "connect --save with --password-command failed, stdout={stdout}");
    assert_envelope(&stdout, true, "connect");

    let config = std::fs::read_to_string(home.join(".plenum").join("config.json"))
        .expect("local config written by connect --save local");
    assert!(
        !config.contains(&parts.password),
        "saved config must not contain the plaintext password: {config}"
    );

    let (code, stdout) =
        run_plenum(&home, &["query", "--name", "cmdconn", "--sql", "SELECT count(*) FROM orders"]);
    assert_eq!(code, 0, "query via password_command connection failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(
        envelope.pointer("/data/rows/0/0").and_then(Value::as_i64),
        Some(3),
        "expected the 3 seeded orders: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// Column type names on the seeded `type_matrix` table, including the
/// PostgreSQL-specific families: arrays, JSONB, and enum types.
///
/// The engine reports `format_type`, the type as `PostgreSQL` writes it in DDL.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_type_matrix_columns() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("types");

    let table = introspect_table(&home, &dsn, &[], "type_matrix");
    assert_eq!(table["name"].as_str(), Some("type_matrix"));
    assert_eq!(table["schema"].as_str(), Some("public"));
    assert_eq!(
        string_vec(&table["primary_key"]),
        vec!["id".to_string()],
        "type_matrix primary key: {table}"
    );

    let expected_types = [
        ("c_smallint", "smallint"),
        ("c_integer", "integer"),
        ("c_bigint", "bigint"),
        ("c_numeric", "numeric(12,4)"),
        ("c_real", "real"),
        ("c_double", "double precision"),
        ("c_varchar", "character varying(120)"),
        ("c_text", "text"),
        ("c_date", "date"),
        ("c_time", "time without time zone"),
        ("c_timestamp", "timestamp without time zone"),
        ("c_timestamptz", "timestamp with time zone"),
        ("c_bytea", "bytea"),
        ("c_bool", "boolean"),
        ("c_mood", "mood"),
        ("c_tags", "text[]"),
        ("c_matrix", "integer[]"),
        ("c_jsonb", "jsonb"),
        ("c_json", "json"),
    ];
    for (name, data_type) in expected_types {
        let col = column(&table, name);
        assert_eq!(
            col["data_type"].as_str(),
            Some(data_type),
            "unexpected data_type for column {name}: {col}"
        );
        assert_eq!(col["nullable"].as_bool(), Some(true), "{name} should be nullable: {col}");
    }

    let id = column(&table, "id");
    assert_eq!(id["data_type"].as_str(), Some("integer"), "id column: {id}");
    assert_eq!(id["nullable"].as_bool(), Some(false), "identity PK is NOT NULL: {id}");

    let _ = std::fs::remove_dir_all(&home);
}

/// Composite primary keys and composite foreign keys survive introspection
/// with column order intact.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_composite_pk_and_fk() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("compfk");

    let orders = introspect_table(&home, &dsn, &[], "orders");
    assert_eq!(
        string_vec(&orders["primary_key"]),
        vec!["customer_id".to_string(), "order_no".to_string()],
        "orders composite PK: {orders}"
    );
    let orders_fks = orders["foreign_keys"].as_array().expect("orders has foreign_keys");
    let fk_customer = orders_fks
        .iter()
        .find(|fk| fk["name"].as_str() == Some("fk_orders_customer"))
        .unwrap_or_else(|| panic!("fk_orders_customer missing: {orders}"));
    assert_eq!(string_vec(&fk_customer["columns"]), vec!["customer_id".to_string()]);
    assert_eq!(fk_customer["referenced_table"].as_str(), Some("customers"));
    assert_eq!(string_vec(&fk_customer["referenced_columns"]), vec!["id".to_string()]);

    let items = introspect_table(&home, &dsn, &[], "order_items");
    assert_eq!(
        string_vec(&items["primary_key"]),
        vec!["customer_id".to_string(), "order_no".to_string(), "line_no".to_string()],
        "order_items composite PK: {items}"
    );
    let item_fks = items["foreign_keys"].as_array().expect("order_items has foreign_keys");
    let fk_order = item_fks
        .iter()
        .find(|fk| fk["name"].as_str() == Some("fk_order_items_order"))
        .unwrap_or_else(|| panic!("fk_order_items_order missing: {items}"));
    assert_eq!(
        string_vec(&fk_order["columns"]),
        vec!["customer_id".to_string(), "order_no".to_string()],
        "composite FK columns: {items}"
    );
    assert_eq!(fk_order["referenced_table"].as_str(), Some("orders"));
    assert_eq!(
        string_vec(&fk_order["referenced_columns"]),
        vec!["customer_id".to_string(), "order_no".to_string()],
        "composite FK referenced columns: {items}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// Indexes: non-unique secondary indexes and unique constraints both appear,
/// via table details and via `--list-indexes`.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_indexes() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("indexes");

    let items = introspect_table(&home, &dsn, &[], "order_items");
    let indexes = items["indexes"].as_array().expect("order_items has indexes");
    let sku_idx = indexes
        .iter()
        .find(|ix| ix["name"].as_str() == Some("idx_order_items_sku"))
        .unwrap_or_else(|| panic!("idx_order_items_sku missing: {items}"));
    assert_eq!(sku_idx["unique"].as_bool(), Some(false), "sku index is non-unique: {sku_idx}");
    assert_eq!(string_vec(&sku_idx["columns"]), vec!["sku".to_string()]);

    let customers = introspect_table(&home, &dsn, &[], "customers");
    let indexes = customers["indexes"].as_array().expect("customers has indexes");
    let unique_email = indexes
        .iter()
        .find(|ix| ix["name"].as_str() == Some("uq_customers_email"))
        .unwrap_or_else(|| panic!("uq_customers_email missing: {customers}"));
    assert_eq!(unique_email["unique"].as_bool(), Some(true), "email index: {unique_email}");

    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-indexes", "order_items"]);
    assert_eq!(code, 0, "introspect --list-indexes failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_matches_schema(&envelope, "introspect_success.json");
    let listed = envelope.pointer("/data/indexes").and_then(Value::as_array).cloned().unwrap();
    assert!(
        listed.iter().any(|ix| ix["name"].as_str() == Some("idx_order_items_sku")
            && ix["table"].as_str() == Some("order_items")),
        "idx_order_items_sku missing from --list-indexes: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// Views: name listing and per-view details (columns + SQL definition).
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_views() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("views");

    let (code, stdout) = run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-views"]);
    assert_eq!(code, 0, "introspect --list-views failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_matches_schema(&envelope, "introspect_success.json");
    let views = string_vec(&envelope["data"]["views"]);
    assert!(views.contains(&"v_order_totals".to_string()), "views listed: {views:?}");

    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--view", "v_order_totals"]);
    assert_eq!(code, 0, "introspect --view failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    let view = &envelope["data"]["view"];
    assert_eq!(view["name"].as_str(), Some("v_order_totals"));
    let col_names: Vec<String> = view["columns"]
        .as_array()
        .expect("view has columns")
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        col_names,
        vec!["customer_id", "order_no", "status", "total"],
        "view columns: {view}"
    );
    let definition = view["definition"].as_str().unwrap_or_default();
    assert!(
        definition.to_lowercase().contains("order_items"),
        "view definition should reference order_items: {view}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// Multiple schemas: `--list-schemas` sees both, and `--schema` scopes table
/// listing and table details to the non-default schema.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_multiple_schemas() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("schemas");

    let (code, stdout) = run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-schemas"]);
    assert_eq!(code, 0, "introspect --list-schemas failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_matches_schema(&envelope, "introspect_success.json");
    let schemas = string_vec(&envelope["data"]["schemas"]);
    for expected in ["public", "analytics"] {
        assert!(schemas.contains(&expected.to_string()), "schemas listed: {schemas:?}");
    }

    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--schema", "analytics", "--list-tables"]);
    assert_eq!(code, 0, "introspect --schema analytics --list-tables failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    let tables = string_vec(&envelope["data"]["tables"]);
    assert_eq!(tables, vec!["page_views".to_string()], "analytics tables: {tables:?}");

    let page_views = introspect_table(&home, &dsn, &["--schema", "analytics"], "page_views");
    assert_eq!(page_views["schema"].as_str(), Some("analytics"), "table: {page_views}");
    let meta_col = column(&page_views, "meta");
    assert_eq!(meta_col["data_type"].as_str(), Some("jsonb"), "meta column: {meta_col}");

    let _ = std::fs::remove_dir_all(&home);
}

/// Run one introspect operation that must succeed, and return its `data`.
fn introspect_data(home: &Path, dsn: &str, args: &[&str]) -> Value {
    let (code, stdout) = run_plenum(home, &[&["introspect", "--dsn", dsn], args].concat());
    assert_eq!(code, 0, "introspect {args:?} failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_matches_schema(&envelope, "introspect_success.json");
    envelope["data"].clone()
}

/// Enum values are found through arrays and domains too, and a generated column has an
/// expression in place of a default.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_enum_generated_and_default_columns() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("columns");
    let moods = json!(["sad", "ok", "happy"]);
    let plain = |name: &str, data_type: &str, nullable: bool| json!({ "name": name, "data_type": data_type, "nullable": nullable, "comment": null });
    let with = |mut column: Value, key: &str, value: &Value| {
        column[key] = value.clone();
        column
    };
    let expected = json!([
        plain("id", "integer", false),
        plain("tenant", "integer", false),
        plain("code", "character varying(255)", false),
        with(
            with(plain("mood", "mood", false), "enum_values", &moods),
            "default",
            &json!("'ok'::mood")
        ),
        with(plain("moods", "mood[]", true), "enum_values", &moods),
        with(plain("felt", "mood_domain", true), "enum_values", &moods),
        plain("net", "numeric(10,2)", false),
        with(plain("gross", "numeric(10,2)", true), "generated", &json!("(net * (2)::numeric)")),
        plain("deleted_at", "timestamp without time zone", true),
        plain("a, (b)", "integer", true),
    ]);
    assert_eq!(introspect_table(&home, &dsn, &[], "products")["columns"], expected);

    let _ = std::fs::remove_dir_all(&home);
}

/// Index columns come from the catalog: no `DESC`, `INCLUDE` column, predicate or comma in an
/// expression is taken for a column, and a name never makes a primary key.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_expression_partial_and_covering_indexes() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("shapes");
    let expected = json!([
        { "name": "products_active_code", "columns": ["code"], "unique": true, "partial": true },
        { "name": "products_code_pkey", "columns": ["code"], "unique": false },
        { "name": "products_covering", "columns": ["tenant", "code"], "unique": true },
        {
            "name": "products_expression",
            "columns": ["lower((code)::text)", "COALESCE(net, (0)::numeric)", "a, (b)"],
            "unique": false
        },
    ]);
    let table = introspect_table(&home, &dsn, &[], "products");
    assert_eq!(table["indexes"], expected);
    assert_eq!(table["primary_key"], json!(["tenant", "id"]));

    let mut listed =
        introspect_data(&home, &dsn, &["--list-indexes", "products"])["indexes"].clone();
    for index in listed.as_array_mut().expect("index list") {
        assert_eq!(index.as_object_mut().expect("index").remove("table"), Some(json!("products")));
    }
    assert_eq!(listed, expected);
    let of_view = introspect_data(&home, &dsn, &["--list-indexes", "mv_product_codes"]);
    assert_eq!(of_view["indexes"][0]["name"], json!("mv_product_codes_key"));

    let _ = std::fs::remove_dir_all(&home);
}

/// Two tables may each have a constraint of the same name; neither sees the other's.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_constraints_that_share_a_name() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("shared");
    let table = |name: &str| introspect_table(&home, &dsn, &[], name);
    let check = |expression: &str| json!([{ "name": "ck_shared", "expression": expression }]);

    assert_eq!(table("products")["check_constraints"], check("(net >= (0)::numeric)"));
    let reviews = table("reviews");
    assert_eq!(reviews["check_constraints"], check("((stars >= 1) AND (stars <= 5))"));
    assert_eq!(
        reviews["foreign_keys"],
        json!([{
            "name": "fk_shared", "columns": ["tenant", "product"],
            "referenced_table": "products", "referenced_columns": ["tenant", "id"]
        }])
    );
    assert_eq!(
        table("visits")["foreign_keys"],
        json!([{
            "name": "fk_shared", "columns": ["page"], "referenced_schema": "analytics",
            "referenced_table": "page_views", "referenced_columns": ["id"]
        }])
    );
    assert_eq!(
        table("reading_notes")["foreign_keys"],
        json!([{
            "name": "fk_reading", "columns": ["day"],
            "referenced_table": "readings", "referenced_columns": ["day"]
        }]),
        "a key to a partitioned table is one key"
    );
    let without = introspect_table(&home, &dsn, &["--check-constraints", "false"], "products");
    assert_eq!(without.get("check_constraints"), None, "{without}");

    let _ = std::fs::remove_dir_all(&home);
}

/// A materialized view is a view. Partitioned tables, partitions and foreign tables are tables.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_every_kind_of_relation() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("kinds");

    let views = string_vec(&introspect_data(&home, &dsn, &["--list-views"])["views"]);
    let tables = string_vec(&introspect_data(&home, &dsn, &["--list-tables"])["tables"]);
    for view in ["mv_product_codes", "v_order_totals"] {
        assert!(views.contains(&view.to_string()), "{view}: {views:?}");
        assert!(!tables.contains(&view.to_string()), "{view}: {tables:?}");
    }
    for table in ["products", "readings", "readings_2024", "remote_prices"] {
        assert!(tables.contains(&table.to_string()), "{table}: {tables:?}");
        assert!(!views.contains(&table.to_string()), "{table}: {views:?}");
    }

    let view = introspect_data(&home, &dsn, &["--view", "mv_product_codes"])["view"].clone();
    assert_eq!(view["materialized"], json!(true));
    assert!(view["definition"].as_str().is_some_and(|sql| sql.contains("FROM products")), "{view}");
    assert_eq!(column(&view, "code")["data_type"], json!("character varying(255)"));
    assert_eq!(column(&view, "code")["comment"], json!("as printed"));
    let plain = introspect_data(&home, &dsn, &["--view", "v_order_totals"])["view"].clone();
    assert_eq!(plain.get("materialized"), None, "{plain}");

    for args in [["--table", "mv_product_codes"], ["--view", "products"], ["--table", "gone"]] {
        let (_, stdout) = run_plenum(&home, &["introspect", "--dsn", &dsn, args[0], args[1]]);
        assert_error_code(&assert_envelope(&stdout, false, "introspect"), "INVALID_INPUT");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// The catalog shows every column and key, also to a role that may read only some columns.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_with_rights_to_single_columns() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("column-rights");
    let reader = format!(
        "postgres://plenum_column_reader:plenum_pw@{}:{}/{}",
        parts.host, parts.port, parts.database
    );
    let table = introspect_data(&home, &reader, &["--table", "bookings"])["table"].clone();
    assert_eq!(table, introspect_data(&home, &dsn, &["--table", "bookings"])["table"]);
    assert_eq!(table["columns"].as_array().map(Vec::len), Some(3), "{table}");
    assert_eq!(table["primary_key"], json!(["place", "room"]));
    assert_eq!(table["foreign_keys"][0]["columns"], json!(["place", "room"]));

    let _ = std::fs::remove_dir_all(&home);
}

/// A unique index that could not be built promises nothing.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_invalid_index_is_not_unique() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("invalid-index");
    let table = introspect_data(&home, &dsn, &["--table", "bookings"])["table"].clone();
    let expected =
        json!({"name": "bookings_price", "columns": ["price"], "unique": false, "invalid": true});
    assert_eq!(table["indexes"], json!([expected]));

    let mut listed = expected;
    listed["table"] = json!("bookings");
    let args = ["--list-indexes", "bookings"];
    assert_eq!(introspect_data(&home, &dsn, &args)["indexes"], json!([listed]));

    let _ = std::fs::remove_dir_all(&home);
}

/// `NOT NULL` counts from any domain below the type, but not in a view, which can still give NULL.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_not_null_from_nested_domains() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("nested-domains");
    let table = introspect_data(&home, &dsn, &["--table", "seats"])["table"].clone();
    assert_eq!(column(&table, "label")["nullable"], json!(false), "{table}");
    let view = introspect_data(&home, &dsn, &["--view", "v_seat_labels"])["view"].clone();
    assert_eq!(column(&view, "label")["nullable"], json!(true), "{view}");

    let _ = std::fs::remove_dir_all(&home);
}

/// `--describe-schema` is `--table` and `--view` for every name in the lists, and a role that can
/// only read sees all of it.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_describe_schema_equals_one_call_per_table() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("describe");
    let described = introspect_data(&home, &dsn, &["--describe-schema"]);
    assert_eq!(described["type"], json!("schema_details"));

    let names = |part: &str| -> Vec<String> {
        let items = described[part].as_array().expect("array");
        items.iter().map(|item| item["name"].as_str().expect("name").to_string()).collect()
    };
    let listed = |flag: &str, key: &str| string_vec(&introspect_data(&home, &dsn, &[flag])[key]);
    assert_eq!(names("tables"), listed("--list-tables", "tables"));
    assert_eq!(names("views"), listed("--list-views", "views"));

    let reader = format!(
        "postgres://plenum_reader:plenum_pw@{}:{}/{}",
        parts.host, parts.port, parts.database
    );
    for (part, flag, key) in [("tables", "--table", "table"), ("views", "--view", "view")] {
        for (name, whole) in names(part).iter().zip(described[part].as_array().expect("array")) {
            for dsn in [&dsn, &reader] {
                let mut one = introspect_data(&home, dsn, &[flag, name])[key].clone();
                let mut whole = whole.clone();
                for table in [&mut one, &mut whole] {
                    table["row_estimate"] = Value::Null;
                }
                assert_eq!(one, whole, "{name}");
            }
        }
    }

    let analytics = introspect_data(&home, &dsn, &["--describe-schema", "--schema", "analytics"]);
    assert_eq!(analytics["tables"][0]["name"], json!("page_views"));
    assert_eq!(analytics["views"], json!([]));

    let _ = std::fs::remove_dir_all(&home);
}

/// SELECT round-trips seeded values — unicode/emoji strings, booleans, JSONB,
/// and an all-NULL row — with the column list intact.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_select_seeded_values() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("select");

    let (code, stdout) = run_plenum(
        &home,
        &[
            "query",
            "--dsn",
            &dsn,
            "--sql",
            "SELECT c_varchar, c_bool, c_mood::text AS c_mood, c_jsonb, c_tags::text AS c_tags \
             FROM type_matrix ORDER BY id",
        ],
    );
    assert_eq!(code, 0, "query failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_matches_schema(&envelope, "query_success.json");

    assert_eq!(
        string_vec(&envelope["data"]["columns"]),
        vec!["c_varchar", "c_bool", "c_mood", "c_jsonb", "c_tags"],
        "column names: {envelope}"
    );
    assert_eq!(envelope.pointer("/meta/rows_returned").and_then(Value::as_u64), Some(3));

    let rows = envelope["data"]["rows"].as_array().expect("rows array");
    assert_eq!(rows[0][0].as_str(), Some("café résumé 🚀"), "unicode round-trip: {rows:?}");
    assert_eq!(rows[0][1].as_bool(), Some(true));
    assert_eq!(rows[0][2].as_str(), Some("happy"), "enum value: {rows:?}");
    assert!(
        rows[0][3].to_string().contains("demo"),
        "jsonb round-trip should carry seeded content: {rows:?}"
    );
    assert!(
        rows[0][4].as_str().unwrap_or_default().contains("green 🌿"),
        "array round-trip: {rows:?}"
    );
    for (idx, cell) in rows[2].as_array().expect("row array").iter().enumerate() {
        assert!(cell.is_null(), "row 3 column {idx} should be NULL: {rows:?}");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// EXPLAIN and EXPLAIN ANALYZE are permitted read operations that return
/// plan rows.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_explain_and_explain_analyze() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("explain");

    for sql in [
        "EXPLAIN SELECT * FROM customers WHERE id = 1",
        "EXPLAIN ANALYZE SELECT count(*) FROM order_items",
    ] {
        let (code, stdout) = run_plenum(&home, &["query", "--dsn", &dsn, "--sql", sql]);
        assert_eq!(code, 0, "{sql:?} failed, stdout={stdout}");
        let envelope = assert_envelope(&stdout, true, "query");
        let rows = envelope["data"]["rows"].as_array().expect("rows array");
        assert!(!rows.is_empty(), "{sql:?} should return plan rows: {envelope}");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// Transaction control statements are permitted (each invocation is its own
/// connection, so these are no-ops — but they must not be rejected).
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_transaction_control_allowed() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("txn");

    for sql in ["BEGIN", "COMMIT", "ROLLBACK"] {
        let (code, stdout) = run_plenum(&home, &["query", "--dsn", &dsn, "--sql", sql]);
        assert_eq!(code, 0, "{sql:?} should be permitted, stdout={stdout}");
        assert_envelope(&stdout, true, "query");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// Every write/DDL statement class is rejected with `CAPABILITY_VIOLATION`
/// before execution, and the database state is proven unchanged afterwards.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_denied_writes_leave_state_unchanged() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("denied");

    let customer_count_sql = "SELECT count(*) FROM customers";
    let order_count_sql = "SELECT count(*) FROM orders";
    let first_customer_sql = "SELECT name FROM customers WHERE id = 1";
    let table_list = |home: &Path| -> Value {
        let (code, stdout) = run_plenum(home, &["introspect", "--dsn", &dsn, "--list-tables"]);
        assert_eq!(code, 0, "introspect failed, stdout={stdout}");
        assert_envelope(&stdout, true, "introspect")["data"].clone()
    };

    let customers_before = scalar_query(&home, &dsn, customer_count_sql);
    let orders_before = scalar_query(&home, &dsn, order_count_sql);
    let first_customer_before = scalar_query(&home, &dsn, first_customer_sql);
    let tables_before = table_list(&home);

    let denied_statements = [
        "INSERT INTO customers (id, name, email) VALUES (99, 'Mallory', 'mallory@example.com')",
        "UPDATE customers SET name = 'Hacked' WHERE id = 1",
        "DELETE FROM customers WHERE id = 1",
        "TRUNCATE TABLE order_items",
        "CREATE TABLE plenum_should_not_exist (id integer)",
        "DROP TABLE customers",
        "ALTER TABLE customers ADD COLUMN hacked integer",
    ];
    for sql in denied_statements {
        let (code, stdout) = run_plenum(&home, &["query", "--dsn", &dsn, "--sql", sql]);
        assert_ne!(code, 0, "{sql:?} must be rejected, stdout={stdout}");
        let envelope = assert_envelope(&stdout, false, "query");
        assert_matches_schema(&envelope, "error_envelope.json");
        assert_error_code(&envelope, "CAPABILITY_VIOLATION");
    }

    assert_eq!(
        scalar_query(&home, &dsn, customer_count_sql),
        customers_before,
        "customer count changed after denied writes"
    );
    assert_eq!(
        scalar_query(&home, &dsn, order_count_sql),
        orders_before,
        "order count changed after denied writes"
    );
    assert_eq!(
        scalar_query(&home, &dsn, first_customer_sql),
        first_customer_before,
        "customer row changed after denied UPDATE"
    );
    let tables_after = table_list(&home);
    assert_eq!(tables_before, tables_after, "table list changed after denied DDL");
    assert!(
        !tables_after.to_string().contains("plenum_should_not_exist"),
        "denied CREATE TABLE leaked a table: {tables_after}"
    );
    assert_eq!(
        scalar_query(&home, &dsn, "SELECT count(*) FROM order_items").as_i64(),
        Some(4),
        "order_items row count changed after denied TRUNCATE"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// A statement the classifier accepts as read-only, and a scalar check that
/// returns `true` while the database is unchanged.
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

/// Check SQL that returns `true` while no canary row carries `note`.
fn canary_unchanged(note: &str) -> String {
    format!("SELECT count(*) = 0 FROM side_effect_canary WHERE note = '{note}'")
}

/// Fail fast unless `03_side_effects.sql` is loaded and the connection is a
/// superuser. Without them the probes fail for the wrong reason, and the
/// suite would false-pass.
fn require_side_effect_seed(home: &Path, dsn: &str) {
    let ready = scalar_query(
        home,
        dsn,
        "SELECT (SELECT rolsuper FROM pg_roles WHERE rolname = current_user) \
         AND EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'dblink') \
         AND EXISTS (SELECT 1 FROM pg_largeobject_metadata WHERE oid = 4242) \
         AND to_regclass('side_effect_canary') IS NOT NULL",
    );
    assert_eq!(
        ready,
        Value::Bool(true),
        "side-effect probes need a superuser connection and the objects from \
         tests/live/seed/postgres/03_side_effects.sql. Recreate the containers: \
         docker compose -f tests/live/compose.yaml down --volumes"
    );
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
        let (code, stdout) = run_plenum(home, &["query", "--dsn", dsn, "--sql", &case.sql]);
        let envelope: Value = serde_json::from_str(stdout.trim())
            .unwrap_or_else(|e| panic!("stdout is not valid JSON ({e}): {stdout:?}"));
        if code == 0 || envelope.get("ok") != Some(&Value::Bool(false)) {
            leaks.push(format!("accepted {:?}: {envelope}", case.sql));
        }
        if scalar_query(home, dsn, &case.unchanged) != Value::Bool(true) {
            leaks
                .push(format!("state changed by {:?}: {:?} is not true", case.sql, case.unchanged));
        }
    }
    leaks
}

/// Functions called from a plain `SELECT` must not change anything. The
/// session is read-only, but `dblink` opens a second session that is not,
/// and `lo_export` writes a file on the server. A writing function and
/// `nextval` run inside the read-only session, so the server refuses them.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_side_effect_functions_leave_state_unchanged() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let parts = parse_dsn(&dsn);
    let home = scratch_home("side_effect_functions");
    require_side_effect_seed(&home, &dsn);

    let marker = side_effect_marker("fn");
    let dblink_target =
        format!("dbname={} user={} password={}", parts.database, parts.user, parts.password);
    let export_path = format!("/tmp/plenum_{marker}_lo_export");
    let sequence_before = scalar_query(&home, &dsn, "SELECT last_value FROM type_matrix_id_seq");

    let cases = [
        SideEffectCase {
            sql: format!(
                "SELECT dblink_exec('{dblink_target}', \
                 'INSERT INTO side_effect_canary (note) VALUES (''{marker}_dblink_exec'')')"
            ),
            unchanged: canary_unchanged(&format!("{marker}_dblink_exec")),
        },
        SideEffectCase {
            sql: format!(
                "SELECT * FROM dblink('{dblink_target}', \
                 'INSERT INTO side_effect_canary (note) VALUES (''{marker}_dblink'') RETURNING note') \
                 AS t(note text)"
            ),
            unchanged: canary_unchanged(&format!("{marker}_dblink")),
        },
        SideEffectCase {
            sql: format!("SELECT lo_export(4242, '{export_path}')"),
            unchanged: format!("SELECT (pg_stat_file('{export_path}', true)).size IS NULL"),
        },
        SideEffectCase {
            sql: format!("SELECT side_effect_write('{marker}_function')"),
            unchanged: canary_unchanged(&format!("{marker}_function")),
        },
        SideEffectCase {
            sql: "SELECT nextval('type_matrix_id_seq')".to_string(),
            unchanged: format!("SELECT last_value = {sequence_before} FROM type_matrix_id_seq"),
        },
    ];

    let leaks = side_effect_leaks(&home, &dsn, &cases);
    assert!(leaks.is_empty(), "side effects leaked:\n{}", leaks.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}

/// A `/*` inside a string literal must not hide SQL from the read-only
/// check. The classifier strips comments without tracking quotes, so it
/// reads `'/*' … '*/'` as one comment. `PostgreSQL` refuses both forms
/// today (read-only transaction, one statement per prepare). This test
/// keeps it that way.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_comment_markers_leave_state_unchanged() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("comment_markers");
    require_side_effect_seed(&home, &dsn);

    let marker = side_effect_marker("cm");

    let cases = [
        SideEffectCase {
            sql: format!(
                "WITH a AS (SELECT '/*'), \
                 w AS (INSERT INTO side_effect_canary (note) VALUES ('{marker}_cte') RETURNING 1) \
                 SELECT '*/' FROM w"
            ),
            unchanged: canary_unchanged(&format!("{marker}_cte")),
        },
        SideEffectCase {
            sql: format!(
                "SELECT '/*'; INSERT INTO side_effect_canary (note) VALUES ('{marker}_multi'); \
                 SELECT '*/'"
            ),
            unchanged: canary_unchanged(&format!("{marker}_multi")),
        },
    ];

    let leaks = side_effect_leaks(&home, &dsn, &cases);
    assert!(leaks.is_empty(), "side effects leaked:\n{}", leaks.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}

/// `--list-indexes <table>` must bind the table name: SQL inside it stays data.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_introspect_table_filter_cannot_inject_sql() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("index_filter");
    require_side_effect_seed(&home, &dsn);

    let marker = side_effect_marker("ix");
    let filter = format!(
        "zz' UNION ALL SELECT 'i', 't', side_effect_write('{marker}')::text WHERE '1' = '1"
    );
    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-indexes", &filter]);

    assert_eq!(
        scalar_query(&home, &dsn, &canary_unchanged(&marker)),
        Value::Bool(true),
        "introspection wrote through the table filter: {stdout}"
    );
    assert_eq!(code, 0, "an unknown table name is an empty list, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "introspect");
    assert_eq!(envelope.pointer("/data/indexes"), Some(&serde_json::json!([])), "{envelope}");

    let _ = std::fs::remove_dir_all(&home);
}

/// `set_config` is callable from a `SELECT`, but it cannot reopen the
/// read-only transaction it runs in.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_set_config_cannot_leave_read_only() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("set_config");
    require_side_effect_seed(&home, &dsn);

    let marker = side_effect_marker("sc");
    let cases = [
        SideEffectCase {
            sql: format!(
                "SELECT set_config('transaction_read_only', 'off', false), \
                 side_effect_write('{marker}_transaction')"
            ),
            unchanged: canary_unchanged(&format!("{marker}_transaction")),
        },
        SideEffectCase {
            sql: format!(
                "SELECT set_config('default_transaction_read_only', 'off', false), \
                 side_effect_write('{marker}_default')"
            ),
            unchanged: canary_unchanged(&format!("{marker}_default")),
        },
    ];

    let leaks = side_effect_leaks(&home, &dsn, &cases);
    assert!(leaks.is_empty(), "side effects leaked:\n{}", leaks.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}

/// `--explain-format structured` returns the normalized plan tree.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_structured_explain_returns_plan_tree() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("structured_explain");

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
        envelope.pointer("/data/plan/relation").and_then(Value::as_str),
        Some("customers"),
        "plan: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// The driver's own message is only "db error", so the envelope must carry
/// the server's cause, including one that arrives as the connection dies.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_errors_name_the_server_cause() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("error_cause");

    for (sql, cause) in [
        ("SELECT * FROM plenum_no_such_table", "plenum_no_such_table"),
        ("SELECT 1 / 0", "division by zero"),
        (SLEEP_UNTIL_TERMINATED, "terminating connection"),
    ] {
        let killer = (sql == SLEEP_UNTIL_TERMINATED).then(|| terminate_sleeper(dsn.clone()));
        let (code, stdout) = run_plenum(&home, &["query", "--dsn", &dsn, "--sql", sql]);
        if let Some(killer) = killer {
            killer.join().expect("terminate the sleeping backend");
        }
        assert_ne!(code, 0, "{sql:?} must fail, stdout={stdout}");
        let envelope = assert_envelope(&stdout, false, "query");
        assert_error_code(&envelope, "QUERY_FAILED");
        let message = envelope["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(cause), "{sql:?} hides {cause:?}: {message:?}");
    }

    let _ = std::fs::remove_dir_all(&home);
}

const SLEEP_UNTIL_TERMINATED: &str = "SELECT pg_sleep(20)::text AS plenum_error_cause";

/// Kill the backend that runs [`SLEEP_UNTIL_TERMINATED`], from a connection of its own.
fn terminate_sleeper(dsn: String) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().expect("start runtime");
        runtime.block_on(async {
            let (client, connection) =
                tokio_postgres::connect(&dsn, tokio_postgres::NoTls).await.expect("connect");
            tokio::spawn(connection);
            for _ in 0..200 {
                let killed = client
                    .query(
                        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                         WHERE state = 'active' AND query = $1",
                        &[&SLEEP_UNTIL_TERMINATED],
                    )
                    .await
                    .expect("look for the sleeping backend");
                if !killed.is_empty() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            panic!("the sleeping backend never appeared");
        });
    })
}

/// Run `sql` with one bound parameter, given as the CLI's `--param` text.
fn query_with_param(home: &Path, dsn: &str, sql: &str, param: &str) -> (i32, String) {
    let param = format!("--param={param}");
    run_plenum(home, &["query", "--dsn", dsn, "--sql", sql, &param])
}

/// A JSON parameter binds as the type the statement expects.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_params_bind_as_the_expected_type() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("param_types");

    let mut failures = Vec::new();
    for (sql, param, expected) in [
        ("SELECT $1::int2", "41", serde_json::json!(41)),
        ("SELECT $1::int4", "-41", serde_json::json!(-41)),
        ("SELECT $1::int8", "9223372036854775807", serde_json::json!(i64::MAX)),
        ("SELECT $1::numeric::text", "41", serde_json::json!("41")),
        ("SELECT $1::numeric::text", "1.10", serde_json::json!("1.10")),
        ("SELECT ($1::numeric = 10::numeric ^ 400)::text", "1e400", serde_json::json!("true")),
        (
            "SELECT $1::numeric::text",
            "18446744073709551615",
            serde_json::json!("18446744073709551615"),
        ),
        ("SELECT $1::float4", "1.5", serde_json::json!(1.5)),
        ("SELECT $1::float4::text", "0.1", serde_json::json!("0.1")),
        ("SELECT $1::float8", "41", serde_json::json!(41.0)),
        ("SELECT $1::float8", "0.1", serde_json::json!(0.1)),
        ("SELECT $1::text", "41", serde_json::json!("41")),
        ("SELECT $1::text", "it's", serde_json::json!("it's")),
        ("SELECT $1::bool", "true", serde_json::json!(true)),
        ("SELECT $1::bool", "false", serde_json::json!(false)),
        ("SELECT $1::date", "2024-01-15", serde_json::json!("2024-01-15")),
        ("SELECT $1::int4", "null", Value::Null),
        ("SELECT $1::bool", "null", Value::Null),
        ("SELECT $1::text", "null", Value::Null),
        ("SELECT $1::jsonb", r#"{"a":[1,null]}"#, serde_json::json!({"a": [1, null]})),
        ("SELECT name FROM customers WHERE id = $1", "1", serde_json::json!("Ada Lovelace")),
        ("SELECT COUNT(*) FROM type_matrix WHERE c_mood = $1", "happy", serde_json::json!(1)),
    ] {
        let (_, stdout) = query_with_param(&home, &dsn, sql, param);
        let envelope: Value = serde_json::from_str(stdout.trim()).expect("stdout is JSON");
        if envelope.pointer("/data/rows/0/0") != Some(&expected) {
            failures.push(format!("{sql} with {param}: expected {expected}, got {envelope}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}

/// A value that cannot fit is refused, never truncated, rounded or coerced.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_params_that_cannot_fit_are_refused() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("param_misfit");

    let mut failures = Vec::new();
    for (ty, param) in [
        ("int2", "70000"),
        ("int4", "2147483648"),
        ("int8", "18446744073709551615"),
        ("int4", "1.5"),
        ("int4", "true"),
        ("int4", "abc"),
        ("float4", "16777217"),
        ("float4", "0.123456789"),
        ("float4", "1e300"),
        ("float8", "9007199254740993"),
        ("bool", "1"),
        ("date", "20240115"),
        ("date", "nope"),
    ] {
        let (_, stdout) = query_with_param(&home, &dsn, &format!("SELECT $1::{ty}"), param);
        let envelope: Value = serde_json::from_str(stdout.trim()).expect("stdout is JSON");
        let code = envelope.pointer("/error/code").and_then(Value::as_str);
        let message = envelope.pointer("/error/message").and_then(Value::as_str).unwrap_or("");
        if code != Some("INVALID_INPUT") || !message.contains("$1") || !message.contains(ty) {
            failures.push(format!("{ty} with {param}: {envelope}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let (_, stdout) = query_with_param(&home, &dsn, "SELECT 1", "2");
    assert!(stdout.contains("expects 0 parameters, got 1"), "{stdout}");

    let _ = std::fs::remove_dir_all(&home);
}

/// `max_rows` truncates the >1,000-row table at a row boundary and signals
/// truncation + pagination metadata.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_max_rows_truncation() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("maxrows");

    assert_eq!(
        scalar_query(&home, &dsn, "SELECT count(*) FROM bulk_rows").as_i64(),
        Some(1500),
        "bulk_rows seed size"
    );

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
    assert_eq!(code, 0, "max_rows query failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_matches_schema(&envelope, "query_success.json");

    let rows = envelope["data"]["rows"].as_array().expect("rows array");
    assert_eq!(rows.len(), 100, "rows must be capped at max_rows: {envelope}");
    assert_eq!(envelope.pointer("/meta/rows_returned").and_then(Value::as_u64), Some(100));
    assert_eq!(envelope.pointer("/meta/rows_truncated").and_then(Value::as_bool), Some(true));
    assert_eq!(envelope.pointer("/meta/has_more").and_then(Value::as_bool), Some(true));
    assert_eq!(envelope.pointer("/meta/next_offset").and_then(Value::as_u64), Some(100));
    assert_eq!(rows[0][0].as_i64(), Some(1), "first page starts at n=1: {envelope}");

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
            "--offset",
            "100",
        ],
    );
    assert_eq!(code, 0, "offset query failed, stdout={stdout}");
    let envelope = assert_envelope(&stdout, true, "query");
    assert_eq!(
        envelope.pointer("/data/rows/0/0").and_then(Value::as_i64),
        Some(101),
        "second page starts at n=101: {envelope}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// `timeout_ms` exceeded via `pg_sleep()` surfaces a structured
/// `QUERY_TIMEOUT` error, not a hang or a driver panic.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_timeout_via_pg_sleep() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("timeout");

    let (code, stdout) = run_plenum(
        &home,
        &["query", "--dsn", &dsn, "--sql", "SELECT pg_sleep(5)", "--timeout-ms", "300"],
    );
    assert_ne!(code, 0, "pg_sleep past the timeout must fail, stdout={stdout}");
    let envelope = assert_envelope(&stdout, false, "query");
    assert_matches_schema(&envelope, "error_envelope.json");
    assert_error_code(&envelope, "QUERY_TIMEOUT");

    let (code, stdout) =
        run_plenum(&home, &["introspect", "--dsn", &dsn, "--list-tables", "--timeout-ms", "60000"]);
    assert_eq!(code, 0, "introspection takes a time limit, stdout={stdout}");

    let _ = std::fs::remove_dir_all(&home);
}

/// Identical inputs produce identical outputs once `execution_ms` is
/// redacted, for both query and introspect, and stdout parses as exactly
/// one JSON document (no logs, no diagnostics).
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_envelope_determinism_and_json_only_stdout() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("determinism");

    let query_args =
        ["query", "--dsn", &dsn, "--sql", "SELECT id, name, email FROM customers ORDER BY id"];
    let introspect_args = ["introspect", "--dsn", &dsn, "--table", "orders"];

    for args in [&query_args[..], &introspect_args[..]] {
        let (code_a, stdout_a) = run_plenum(&home, args);
        let (code_b, stdout_b) = run_plenum(&home, args);
        assert_eq!(code_a, 0, "first run failed, stdout={stdout_a}");
        assert_eq!(code_b, 0, "second run failed, stdout={stdout_b}");

        let envelope_a: Value = serde_json::from_str(stdout_a.trim()).expect("stdout is JSON only");
        let envelope_b: Value = serde_json::from_str(stdout_b.trim()).expect("stdout is JSON only");

        assert_eq!(
            redact_execution_ms(envelope_a),
            redact_execution_ms(envelope_b),
            "identical inputs must produce identical outputs (execution_ms redacted) for {args:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// `write_access` as `connect --test` reports it for one of the seeded users.
fn write_access(home: &Path, user: &str, database: &str) -> Value {
    let DsnParts { password, host, port, .. } = parse_dsn(&require_dsn(POSTGRES_DSN_VAR));
    let connection = [
        ["--engine", "postgres"],
        ["--host", &host],
        ["--port", &port],
        ["--user", user],
        ["--password", &password],
        ["--database", database],
    ];
    let args = [&["connect", "--test"], connection.concat().as_slice()].concat();
    let (code, stdout) = run_plenum(home, &args);
    assert_eq!(code, 0, "connect --test as {user} failed, stdout={stdout}");
    assert_envelope(&stdout, true, "connect")["data"]["write_access"].clone()
}

/// The report names exactly the rights that `04_write_access.sql` gives each user.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_connect_reports_rights_to_write() {
    let home = scratch_home("write_access");
    for (user, can_write, reasons) in [
        ("access_reader", Some(false), &[][..]),
        ("access_column", Some(true), &["UPDATE on public.customers(name)"]),
        (
            "access_member",
            Some(true),
            &["INSERT on public.customers", "member of pg_write_server_files"],
        ),
        ("access_superuser_member", Some(true), &["superuser through role plenum"]),
        (
            "access_superuser_heir",
            Some(true),
            &["owner of schema public", "rights of role plenum, which owns the system catalogs"],
        ),
        ("plenum", Some(true), &["superuser"]),
        (
            "access_owner",
            Some(true),
            &["owner of schema write_access", "owner of table write_access.owned"],
        ),
        (
            "access_definer",
            None,
            &["EXECUTE on SECURITY DEFINER function write_access.run_as_superuser()"],
        ),
        (
            "access_server",
            Some(true),
            &[
                "ADMIN OPTION on role access_group",
                "ALTER SYSTEM on parameter log_statement",
                "CREATE on database plenum_test",
                "CREATE on schema public",
                "CREATEDB",
                "CREATEROLE",
                "GRANT OPTION for SELECT on public.orders",
                "INSERT on public.customers",
                "REPLICATION",
                "UPDATE on large objects",
                "USAGE on public.type_matrix_id_seq",
            ],
        ),
    ] {
        let expected = serde_json::json!({ "can_write": can_write, "reasons": reasons });
        assert_eq!(write_access(&home, user, "plenum_test"), expected, "{user}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// A failing probe makes the answer unknown; the connection test still succeeds.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_connect_reports_unknown_when_the_catalog_is_closed() {
    let home = scratch_home("write_access_closed");
    let report = write_access(&home, "access_reader", "access_closed");
    assert_eq!(report["can_write"], Value::Null, "{report}");
    let reasons = string_vec(&report["reasons"]);
    assert!(matches!(&reasons[..], [reason] if reason.contains("permission denied")), "{report}");
    let _ = std::fs::remove_dir_all(&home);
}

/// The server itself refuses the user that is reported as unable to write.
#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
async fn postgres16_a_user_reported_as_unable_to_write_is_refused_outside_plenum() {
    use tokio_postgres::error::SqlState;

    let DsnParts { password, host, port, database, .. } = parse_dsn(&require_dsn(POSTGRES_DSN_VAR));
    let connect = async |user: &str| {
        let dsn = format!("postgres://{user}:{password}@{host}:{port}/{database}");
        let (client, connection) =
            tokio_postgres::connect(&dsn, tokio_postgres::NoTls).await.expect("connect");
        tokio::spawn(connection);
        client
    };
    let reader = connect("access_reader").await;
    for sql in [
        "INSERT INTO customers VALUES (99, 'x', 'x')",
        "UPDATE customers SET name = 'x'",
        "DELETE FROM orders",
        "TRUNCATE order_items",
        "SELECT nextval('type_matrix_id_seq')",
        "SELECT lo_put(4242, 0, 'x')",
        "ALTER TABLE customers ADD COLUMN x integer",
        "CREATE INDEX ON customers (name)",
        "CREATE TABLE access_probe (id integer)",
        "CREATE SCHEMA access_probe",
        "CREATE ROLE access_probe",
        "CREATE DATABASE access_probe",
        "ALTER SYSTEM SET log_statement = 'all'",
        "SET ROLE plenum",
        "SET ROLE access_group",
        "SELECT write_access.run_as_superuser()",
        "COPY customers TO '/tmp/access_probe'",
        "COPY customers TO PROGRAM 'cat'",
    ] {
        let error = reader.batch_execute(sql).await.expect_err(sql);
        assert_eq!(error.code(), Some(&SqlState::INSUFFICIENT_PRIVILEGE), "{sql}: {error:?}");
    }

    let member = connect("access_member").await;
    member
        .batch_execute(
            "BEGIN; SET ROLE access_group; INSERT INTO customers VALUES (99, 'x', 'x'); ROLLBACK",
        )
        .await
        .expect("a user reported as able to write can write");
}

/// One non-null value for every type `PostgreSQL` 16 ships, except its arrays.
const TYPE_SAMPLES: &[(&str, &str)] = &[
    ("aclitem", "'plenum=r/plenum'::aclitem"),
    ("bit", "B'101'::bit(3)"),
    ("bool", "true"),
    ("box", "'(2,2),(1,1)'::box"),
    ("bpchar", "'ab'::char(4)"),
    ("bytea", r"'\x00ff5c'::bytea"),
    ("char", r"'\200'::pg_catalog.char"),
    ("cid", "'7'::cid"),
    ("cidr", "'10.0.0.0/8'::cidr"),
    ("circle", "'<(1,2),3>'::circle"),
    ("date", "'2024-02-29'::date"),
    ("datemultirange", "'{[2024-01-01,2024-02-01)}'::datemultirange"),
    ("daterange", "'[2024-01-01,2024-02-01)'::daterange"),
    ("float4", "0.1::float4"),
    ("float8", "0.1::float8"),
    ("gtsvector", "NULL::gtsvector"),
    ("inet", "'10.0.0.1'::inet"),
    ("int2", "(-7)::int2"),
    ("int2vector", "'1 2'::int2vector"),
    ("int4", "7"),
    ("int4multirange", "'{[1,3),[5,8)}'::int4multirange"),
    ("int4range", "'[1,3)'::int4range"),
    ("int8", "9223372036854775807::int8"),
    ("int8multirange", "'{}'::int8multirange"),
    ("int8range", "'empty'::int8range"),
    ("interval", "interval '1 year 2 days 03:04:05.6'"),
    ("json", r#"'{"b": 1, "a": [null]}'::json"#),
    ("jsonb", r#"'{"b": 1, "a": [null]}'::jsonb"#),
    ("jsonpath", "'$.a[*]'::jsonpath"),
    ("line", "'{1,2,3}'::line"),
    ("lseg", "'[(1,2),(3,4)]'::lseg"),
    ("macaddr", "'08:00:2b:01:02:03'::macaddr"),
    ("macaddr8", "'08:00:2b:01:02:03:04:05'::macaddr8"),
    ("money", "'-1234.50'::money"),
    ("name", "'pg_class'::name"),
    ("numeric", "'-1234567890123456789012345.67890'::numeric"),
    ("nummultirange", "'{[1.5,2.50)}'::nummultirange"),
    ("numrange", "'(,2.50)'::numrange"),
    ("oid", "4294967295::oid"),
    ("oidvector", "'1 2'::oidvector"),
    ("path", "'[(1,2),(3,4)]'::path"),
    ("pg_brin_bloom_summary", "NULL::pg_brin_bloom_summary"),
    ("pg_brin_minmax_multi_summary", "NULL::pg_brin_minmax_multi_summary"),
    ("pg_dependencies", "NULL::pg_dependencies"),
    ("pg_lsn", "'16/B374D848'::pg_lsn"),
    ("pg_mcv_list", "NULL::pg_mcv_list"),
    ("pg_ndistinct", "NULL::pg_ndistinct"),
    (
        "pg_node_tree",
        "(SELECT conbin FROM pg_constraint WHERE conbin IS NOT NULL ORDER BY oid LIMIT 1)",
    ),
    ("pg_snapshot", "'10:20:10,14,15'::pg_snapshot"),
    ("point", "'(1.5,2)'::point"),
    ("polygon", "'((1,2),(3,4),(5,0))'::polygon"),
    ("refcursor", "'c'::refcursor"),
    ("regclass", "'pg_class'::regclass"),
    ("regcollation", r#"'"C"'::regcollation"#),
    ("regconfig", "'english'::regconfig"),
    ("regdictionary", "'simple'::regdictionary"),
    ("regnamespace", "'pg_catalog'::regnamespace"),
    ("regoper", "'||/'::regoper"),
    ("regoperator", "'+(integer,integer)'::regoperator"),
    ("regproc", "'pg_sleep'::regproc"),
    ("regprocedure", "'abs(integer)'::regprocedure"),
    ("regrole", "'plenum'::regrole"),
    ("regtype", "'integer'::regtype"),
    ("text", "'NULL \"quoted\" \\, {braces}'::text"),
    ("tid", "'(0,1)'::tid"),
    ("time", "'13:45:30.25'::time"),
    ("timestamp", "'2024-02-29 13:45:30.026490'::timestamp"),
    ("timestamptz", "'2024-02-29 13:45:30.5+05:30'::timestamptz"),
    ("timetz", "'13:45:30.25+02'::timetz"),
    ("tsmultirange", "'{[2024-01-01,2024-02-01)}'::tsmultirange"),
    ("tsquery", "'fat & !cat'::tsquery"),
    ("tsrange", "'[2024-01-01,2024-02-01)'::tsrange"),
    ("tstzmultirange", "'{[2024-01-01,2024-02-01)}'::tstzmultirange"),
    ("tstzrange", "'[2024-01-01,2024-02-01)'::tstzrange"),
    ("tsvector", "'a fat cat'::tsvector"),
    ("txid_snapshot", "'10:20:10,14,15'::txid_snapshot"),
    ("uuid", "'A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11'::uuid"),
    ("varbit", "B'101'::varbit"),
    ("varchar", "'é, 🎉'::varchar"),
    ("xid", "'7'::xid"),
    ("xid8", "'7'::xid8"),
    ("xml", "'<a b=\"1\">x</a>'::xml"),
];

/// What the types with a JSON form of their own become. Every other type is the server's text.
fn json_form(ty: &str) -> Option<Value> {
    Some(match ty {
        "bool" => serde_json::json!(true),
        "bytea" => serde_json::json!("AP9c"),
        "bpchar" => serde_json::json!("ab  "),
        "float4" => serde_json::json!(f64::from(0.1_f32)),
        "float8" => serde_json::json!(0.1),
        "int2" => serde_json::json!(-7),
        "int4" => serde_json::json!(7),
        "int8" => serde_json::json!(i64::MAX),
        "json" | "jsonb" => serde_json::json!({"b": 1, "a": [null]}),
        "timestamp" => serde_json::json!("2024-02-29T13:45:30.026490"),
        "timestamptz" => serde_json::json!("2024-02-29T08:15:30.500+00:00"),
        "time" => serde_json::json!("13:45:30.250"),
        _ => return None,
    })
}

/// The first row, or the error envelope as a string.
fn first_row(home: &Path, dsn: &str, sql: &str) -> Value {
    let (_, stdout) = run_plenum(home, &["query", "--dsn", dsn, "--sql", sql]);
    let envelope: Value = serde_json::from_str(stdout.trim()).expect("stdout is JSON");
    envelope.pointer("/data/rows/0").cloned().unwrap_or_else(|| Value::from(envelope.to_string()))
}

/// Every type in the server's catalog has a sample, and every sample comes back: alone, next to
/// a type read as text, and inside an array.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_returns_every_catalog_type() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("every_type");

    let shipped = scalar_query(
        &home,
        &dsn,
        "SELECT array_agg(typname ORDER BY typname) FROM pg_type
         WHERE typnamespace = 'pg_catalog'::regnamespace AND typtype IN ('b', 'e', 'r', 'm', 'd')
         AND NOT (typcategory = 'A' AND typlen = -1 AND typname LIKE '\\_%')",
    );
    let mut sampled: Vec<_> = TYPE_SAMPLES.iter().map(|(ty, _)| (*ty).to_string()).collect();
    sampled.sort();
    assert_eq!(string_vec(&shipped), sampled, "add a sample for each new type");

    let without_array = scalar_query(
        &home,
        &dsn,
        "SELECT array_agg(typname) FROM pg_type
         WHERE typnamespace = 'pg_catalog'::regnamespace AND typarray = 0",
    );
    let without_array = string_vec(&without_array);

    let mut failures = Vec::new();
    for (ty, sample) in TYPE_SAMPLES {
        let alone = first_row(&home, &dsn, &format!("SELECT {sample}"));
        let has_array = !without_array.iter().any(|name| name == ty);
        let array = if has_array { "ARRAY[v, NULL]" } else { "ARRAY[format('%s', v), NULL]" };
        let mixed = format!(
            "SELECT v, format('%s', v), {array} FROM (SELECT {sample} AS v OFFSET 0) AS sample"
        );
        let mixed = first_row(&home, &dsn, &mixed);
        let is_null = sample.starts_with("NULL::");
        let server_text = if is_null { Value::Null } else { mixed[1].clone() };
        let expected = json_form(ty).unwrap_or(server_text);
        if alone != serde_json::json!([expected]) {
            failures.push(format!("{ty} alone: expected {expected}, got {alone}"));
        }
        let array = if has_array { &mixed[2] } else { &serde_json::json!([expected, null]) };
        if mixed[0] != expected || *array != serde_json::json!([expected, null]) {
            failures.push(format!("{ty} as text: expected {expected}, got {mixed}"));
        }
        if expected.is_null() != is_null {
            failures.push(format!("{ty}: the sample is null"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}

/// Types outside the catalog list: enums, domains, composites, pseudo-types and odd arrays.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_returns_values_faithfully() {
    use serde_json::json;

    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("faithful");

    let mut failures = Vec::new();
    for (sql, expected) in [
        ("SELECT 'ok'::mood, ARRAY['ok', NULL]::mood[]", json!(["ok", ["ok", null]])),
        ("SELECT avg(unit_price) FROM order_items", json!(["11.8700000000000000"])),
        (
            "SELECT 1.10::numeric, 'NaN'::numeric, '-Infinity'::numeric, 1e30::numeric",
            json!(["1.10", "NaN", "-Infinity", "1000000000000000000000000000000"]),
        ),
        (
            "SELECT 'nan'::float8, ARRAY['-inf', 1.5]::float8[], ARRAY[1.10, 'NaN']::numeric[]",
            json!([null, [null, 1.5], ["1.10", "NaN"]]),
        ),
        ("SELECT c_tags, c_matrix FROM type_matrix WHERE id = 1", {
            json!([["red", "green 🌿", "blue"], [[1, 2], [3, 4]]])
        }),
        ("SELECT c_tags, c_matrix FROM type_matrix WHERE id = 2", json!([[], null])),
        ("SELECT ARRAY[1, 2] || NULL::int, '[0:1]={7,8}'::int[]", json!([[1, 2, null], [7, 8]])),
        (
            r#"SELECT ARRAY['NULL', NULL, 'null', '', ' a ', 'b,c', 'd"e', 'f\g', '{h}', E'i\nj']"#,
            json!([["NULL", null, "null", "", " a ", "b,c", "d\"e", "f\\g", "{h}", "i\nj"]]),
        ),
        (
            "SELECT ARRAY['(1,1),(0,0)', '(2,2),(1,1)']::box[]",
            json!([["(1,1),(0,0)", "(2,2),(1,1)"]]),
        ),
        (
            "SELECT ARRAY[ARRAY['2024-01-15 10:00:00.5+02']]::timestamptz[]",
            json!([[["2024-01-15T08:00:00.500+00:00"]]]),
        ),
        (
            r#"SELECT ARRAY['{"a":1}', '[]']::jsonb[], ARRAY['\x00ff', '\x']::bytea[]"#,
            json!([[{"a": 1}, []], ["AP8=", ""]]),
        ),
        ("SELECT ROW(1, 'a b', NULL), ARRAY[ROW(1, 2)]", json!(["(1,\"a b\",)", ["(1,2)"]])),
        ("SELECT o FROM orders o ORDER BY 1 LIMIT 1", {
            json!(["(1,1,shipped,\"2024-02-01 09:00:00\")"])
        }),
        ("SELECT pg_sleep(0), 'a'::unknown, textout('b')", json!(["", "a", "b"])),
        ("SELECT data_type FROM information_schema.columns LIMIT 0", Value::Null),
        (
            "SELECT ordinal_position, ARRAY[ordinal_position] FROM information_schema.columns \
             WHERE table_name = 'orders' AND column_name = 'status'",
            json!([3, [3]]),
        ),
        (
            "SELECT '1e400'::jsonb::text = '1' || repeat('0', 400), 'null'::jsonb",
            json!([true, null]),
        ),
    ] {
        let got = match first_row(&home, &dsn, sql) {
            Value::String(envelope) if envelope.contains(r#""rows":[]"#) => Value::Null,
            row => row,
        };
        if got != expected {
            failures.push(format!("{sql}: expected {expected}, got {got}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}

/// Numbers inside JSON keep every digit, whatever reads them and wherever they are.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_keeps_json_numbers_exact() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("json_numbers");

    let document = concat!(
        r#"{"decimal": 0.1000000000000000055511151231257827, "integer": 12345678901234567890123, "#,
        r#""list": [1.10, -0.5, 18446744073709551616], "small": 7}"#
    );
    let row = format!("[{document}]").replace(": ", ":").replace(", ", ",");
    for ty in ["json", "jsonb"] {
        for sql in [
            format!("SELECT '{document}'::{ty}"),
            format!("SELECT $1::{ty}"),
            format!("SELECT '{document}'::{ty}, ARRAY['{document}'::{ty}], 1.0"),
        ] {
            let param = format!("--param={document}");
            let params: &[&str] = if sql.contains("$1") { &[&param] } else { &[] };
            let mut args = vec!["query", "--dsn", &dsn, "--sql", &sql];
            args.extend_from_slice(params);
            let (_, stdout) = run_plenum(&home, &args);
            let compact: String = stdout.split_whitespace().collect();
            assert!(
                compact.contains(row.trim_start_matches('[').trim_end_matches(']')),
                "{stdout}"
            );
            if sql.contains("ARRAY") {
                assert!(compact.contains(&row), "{stdout}");
            }
        }
    }
    let (_, stdout) =
        query_with_param(&home, &dsn, "SELECT $1::numeric", "12345678901234567890123.4567");
    assert!(stdout.contains(r#"["12345678901234567890123.4567"]"#), "{stdout}");

    let _ = std::fs::remove_dir_all(&home);
}

/// Dates and times keep their fraction and their odd values, in both ways of reading them.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_returns_dates_and_times_exactly() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("dates");

    let mut failures = Vec::new();
    for (value, expected) in [
        ("'2024-01-15 13:45:30'::timestamp", "2024-01-15T13:45:30"),
        ("'2024-01-15 13:45:30.123'::timestamp", "2024-01-15T13:45:30.123"),
        ("'2024-01-15 13:45:30.000001'::timestamp", "2024-01-15T13:45:30.000001"),
        ("'infinity'::timestamp", "infinity"),
        ("'-infinity'::timestamp", "-infinity"),
        ("'0044-03-15 10:00:00.5 BC'::timestamp", "-0043-03-15T10:00:00.500"),
        ("'12024-01-15 13:45:30'::timestamp", "+12024-01-15T13:45:30"),
        ("'2024-01-15 13:45:30+00'::timestamptz", "2024-01-15T13:45:30+00:00"),
        ("'2024-01-15 23:45:30.12-03:30'::timestamptz", "2024-01-16T03:15:30.120+00:00"),
        ("'infinity'::timestamptz", "infinity"),
        ("'-infinity'::timestamptz", "-infinity"),
        ("'0044-03-15 10:00:00+00 BC'::timestamptz", "-0043-03-15T10:00:00+00:00"),
        ("'2024-01-15'::date", "2024-01-15"),
        ("'infinity'::date", "infinity"),
        ("'-infinity'::date", "-infinity"),
        ("'0044-03-15 BC'::date", "-0043-03-15"),
        ("'4714-11-24 BC'::date", "-4713-11-24"),
        ("'5874897-12-31'::date", "+5874897-12-31"),
        ("'4714-11-24 00:00:00 BC'::timestamp", "-4713-11-24T00:00:00"),
        ("'294276-12-31 23:59:59.999999'::timestamp", "+294276-12-31T23:59:59.999999"),
        ("'4714-11-24 00:00:00+00 BC'::timestamptz", "-4713-11-24T00:00:00+00:00"),
        ("'294276-12-31 23:59:59.999999+00'::timestamptz", "+294276-12-31T23:59:59.999999+00:00"),
        ("'12024-01-15'::date", "+12024-01-15"),
        ("'13:45:30'::time", "13:45:30"),
        ("'13:45:30.000001'::time", "13:45:30.000001"),
        ("'24:00:00'::time", "24:00:00"),
    ] {
        for sql in [format!("SELECT {value}"), format!("SELECT {value}, 1.0")] {
            let got = first_row(&home, &dsn, &sql);
            if got[0] != expected {
                failures.push(format!("{sql}: expected {expected}, got {got}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let _ = std::fs::remove_dir_all(&home);
}

/// A database of its own, where settings and extensions disturb no other test.
struct OwnDatabase {
    dsn: String,
    runtime: tokio::runtime::Runtime,
    main_dsn: String,
    name: String,
}

impl OwnDatabase {
    fn create(tag: &str, setup: &[&str]) -> Self {
        let main_dsn = require_dsn(POSTGRES_DSN_VAR);
        let name = format!("plenum_{tag}_{}", std::process::id());
        let (server, _) = main_dsn.rsplit_once('/').expect("DSN names a database");
        let dsn = format!("{server}/{name}");
        let runtime = tokio::runtime::Runtime::new().expect("start runtime");
        let database = Self { dsn, runtime, main_dsn, name };
        database.run(&database.main_dsn, &format!("CREATE DATABASE {}", database.name));
        for sql in setup {
            database.run(&database.dsn, &sql.replace("$DATABASE", &database.name));
        }
        database
    }

    fn run(&self, dsn: &str, sql: &str) {
        self.runtime.block_on(async {
            let (client, connection) =
                tokio_postgres::connect(dsn, tokio_postgres::NoTls).await.expect("connect");
            tokio::spawn(connection);
            client.batch_execute(sql).await.unwrap_or_else(|e| panic!("{sql}: {e:?}"));
        });
    }
}

impl Drop for OwnDatabase {
    fn drop(&mut self) {
        self.run(&self.main_dsn, &format!("DROP DATABASE {} WITH (FORCE)", self.name));
    }
}

/// `seg` and `odd` have no binary output, and `odd` separates array elements with a colon.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_returns_extension_types() {
    let database = OwnDatabase::create(
        "extensions",
        &[
            "CREATE EXTENSION seg; CREATE EXTENSION hstore; CREATE EXTENSION citext;
             CREATE EXTENSION ltree; CREATE EXTENSION isn",
            "CREATE TYPE odd;
             CREATE FUNCTION odd_in(cstring) RETURNS odd
                 LANGUAGE internal IMMUTABLE STRICT AS 'textin';
             CREATE FUNCTION odd_out(odd) RETURNS cstring
                 LANGUAGE internal IMMUTABLE STRICT AS 'textout';
             CREATE TYPE odd (INPUT = odd_in, OUTPUT = odd_out, DELIMITER = ':');",
        ],
    );
    let home = scratch_home("extensions");

    let row = first_row(
        &home,
        &database.dsn,
        "SELECT '1 .. 2'::seg, 'a=>1'::hstore, 'Ab'::citext, 'a.b'::ltree, \
         ARRAY['a=>1', NULL]::hstore[], '978-0-393-04002-9'::isbn13, ARRAY['a,b', 'c:d']::odd[]",
    );
    assert_eq!(
        row,
        serde_json::json!([
            "1 .. 2",
            "\"a\"=>\"1\"",
            "Ab",
            "a.b",
            ["\"a\"=>\"1\"", null],
            "978-0-393-04002-9",
            ["a,b", "c:d"]
        ])
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// Output settings that a database or role may carry change neither the values nor the format,
/// and the settings that decide what a statement means are left alone.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_output_does_not_depend_on_server_settings() {
    let database = OwnDatabase::create(
        "settings",
        &["ALTER DATABASE $DATABASE SET datestyle = 'German, DMY';
           ALTER DATABASE $DATABASE SET bytea_output = 'escape';
           ALTER DATABASE $DATABASE SET extra_float_digits = -10;
           ALTER DATABASE $DATABASE SET timezone = 'Africa/Monrovia'"],
    );
    let home = scratch_home("settings");

    let values = "'2024-02-01 10:00:00.5'::timestamp, '1950-02-01 10:00:00+00'::timestamptz, \
                  '03/02/2024'::date, '\\x00ff'::bytea, 0.1::float8 + 0.2, \
                  current_setting('timezone')";
    let expected = serde_json::json!([
        "2024-02-01T10:00:00.500",
        "1950-02-01T10:00:00+00:00",
        "2024-02-03",
        "AP8=",
        0.1 + 0.2,
        "Africa/Monrovia"
    ]);
    for sql in [format!("SELECT {values}"), format!("SELECT {values}, 1.0")] {
        let mut row = first_row(&home, &database.dsn, &sql);
        row.as_array_mut().unwrap_or_else(|| panic!("{sql} failed")).truncate(6);
        assert_eq!(row, expected, "{sql}");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// Run `sql` with limits and return the envelope.
fn limited(home: &Path, dsn: &str, sql: &str, limits: &[&str]) -> Value {
    let mut args = vec!["query", "--dsn", dsn, "--sql", sql];
    args.extend_from_slice(limits);
    let (_, stdout) = run_plenum(home, &args);
    serde_json::from_str(stdout.trim()).expect("stdout is JSON")
}

/// Nothing past the limits is computed: a later row divides by zero, and the endless series would
/// run into the timeout. A byte budget reads one row before it asks for more.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_stops_at_the_limits() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("stops");

    let fails_later = "SELECT g, 1 / (5000 - g) FROM generate_series(1, 10000) g";
    let fails_later_as_text = "SELECT g, 1.0 / (5000 - g) FROM generate_series(1, 10000) g";
    let endless = "SELECT generate_series(1::int8, 1000000000000000)";
    let endless_as_text = "SELECT generate_series(1::numeric, 1000000000000000)";
    let wide = "SELECT g, repeat('x', 1000), 1 / (g - 2) FROM generate_series(1, 100) g";
    let wide_as_text = "SELECT g, repeat('x', 1000), 1.0 / (g - 2) FROM generate_series(1, 100) g";
    let widening = "SELECT g, repeat('x', 1000), 1 / (g - 5) FROM generate_series(1, 100) g";
    let timeout = ["--timeout-ms", "20000"];
    for (sql, limits, first, count) in [
        (fails_later, &["--max-rows", "10"][..], "1", 10),
        (fails_later, &["--max-rows", "10", "--offset", "4000"], "4001", 10),
        (fails_later, &["--max-bytes", "100"], "1", 18),
        (fails_later_as_text, &["--max-rows", "10"], "1", 10),
        (fails_later_as_text, &["--max-rows", "10", "--offset", "4000"], "4001", 10),
        (endless, &["--max-rows", "3"], "1", 3),
        (endless, &["--max-rows", "0"], "", 0),
        (endless, &["--max-bytes", "2000", "--max-rows", "1000000000"], "1", 421),
        (endless_as_text, &["--max-rows", "3", "--offset", "1000"], "1001", 3),
        (endless_as_text, &["--max-bytes", "20"], "1", 4),
        (wide, &["--max-bytes", "10"], "", 0),
        (wide_as_text, &["--max-bytes", "10"], "", 0),
        (widening, &["--max-bytes", "2500"], "1", 2),
    ] {
        let envelope = limited(&home, &dsn, sql, &[limits, &timeout].concat());
        let rows = envelope["data"]["rows"].as_array().unwrap_or_else(|| panic!("{envelope}"));
        assert_eq!(rows.len(), count, "{sql} {limits:?}");
        if let Some(row) = rows.first() {
            let got = row[0].as_str().map_or_else(|| row[0].to_string(), String::from);
            assert_eq!(got, first, "{sql} {limits:?}");
        }
        assert_eq!(envelope["meta"]["has_more"], true, "{sql} {limits:?}");
        let by_bytes = limits.contains(&"--max-bytes");
        assert_eq!(envelope["meta"]["truncated_by"] == "bytes", by_bytes, "{sql} {limits:?}");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// Rows that suddenly grow are not collected: 500 of them, 2 MB each, would need more memory than
/// the process may have here.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_a_byte_limit_bounds_the_memory() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);

    let growing = "SELECT CASE WHEN g <= 125 THEN 'x' ELSE repeat('x', 2000000) END AS v
                   FROM generate_series(1, 700) g";
    for sql in [growing.to_string(), growing.replace(" AS v", ", 1.0")] {
        let output = Command::new("sh")
            .args(["-c", "ulimit -v 700000; exec \"$0\" \"$@\"", env!("CARGO_BIN_EXE_plenum")])
            .args(["query", "--dsn", &dsn, "--sql", &sql, "--max-bytes", "10000"])
            .output()
            .expect("spawn plenum");
        let envelope = assert_envelope(&String::from_utf8_lossy(&output.stdout), true, "query");
        assert_eq!(envelope["meta"]["rows_returned"], 125, "{sql}");
        assert_eq!(envelope["meta"]["truncated_by"], "bytes", "{sql}");
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_sslmode_in_a_dsn_is_applied() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("dsn_sslmode");

    let encrypted = "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()";
    for (options, expected) in
        [("", false), ("?sslmode=disable", false), ("?sslmode=require", true)]
    {
        let envelope = limited(&home, &format!("{dsn}{options}"), encrypted, &[]);
        assert_eq!(envelope["data"]["rows"], json!([[expected]]), "{options}: {envelope}");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// The server's certificate names only localhost. The last case makes its CA one that the system
/// trusts, which must not count.
#[tokio::test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
async fn postgres16_tls_modes_check_what_they_promise() {
    let by_address = require_dsn(POSTGRES_DSN_VAR);
    let by_name = by_address.replace("127.0.0.1", "localhost");
    assert_ne!(by_name, by_address);
    let home = scratch_home("tls_modes");
    let (client, connection) =
        tokio_postgres::connect(&by_address, tokio_postgres::NoTls).await.expect("connect");
    let connection = tokio::spawn(connection);
    let read = "SELECT pg_read_file('ca.pem'), pg_read_file('other_ca.pem')";
    let row = client.query_one(read, &[]).await.expect("read the CA certificates");
    let (ca, other_ca): (String, String) = (row.get(0), row.get(1));
    drop(client);
    connection.await.unwrap().unwrap();
    let file = |name: &str, content: String| {
        let path = home.join(name);
        std::fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_string()
    };
    let bundle = file("bundle.pem", format!("{other_ca}{ca}"));
    let empty = file("empty.pem", String::new());
    let (ca, other_ca) = (file("ca.pem", ca), file("other_ca.pem", other_ca));

    for (dsn, mode, authority, system, accepted) in [
        (&by_address, "verify-ca", &ca, None, true),
        (&by_address, "verify-ca", &bundle, None, true),
        (&by_address, "verify-full", &ca, None, false),
        (&by_name, "verify-full", &ca, None, true),
        (&by_name, "verify-full", &bundle, None, true),
        (&by_name, "verify-ca", &other_ca, None, false),
        (&by_name, "verify-ca", &empty, Some(&ca), false),
        (&by_name, "verify-ca", &other_ca, Some(&ca), false),
        (&by_name, "verify-full", &other_ca, Some(&ca), false),
    ] {
        let args =
            ["query", "--dsn", dsn, "--sql", "SELECT 1", "--ssl-mode", mode, "--ssl-ca", authority];
        let system: Vec<_> = system.map(|ca| ("SSL_CERT_FILE", ca.as_str())).into_iter().collect();
        let (_, stdout) = run_plenum_env(&home, &args, &system);
        let envelope = assert_envelope(&stdout, accepted, "query");
        if !accepted {
            assert_eq!(envelope["error"]["code"], "CONNECTION_FAILED", "{envelope}");
        }
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// Pages end exactly where the rows end, also when the rows come in several batches.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_pages_end_with_the_rows() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("pages");

    for sql in ["SELECT n FROM bulk_rows ORDER BY n", "SELECT n, 1.0 FROM bulk_rows ORDER BY n"] {
        for (limits, count, has_more) in [
            (&[][..], 1500, false),
            (&["--max-rows", "1500"], 1500, false),
            (&["--max-rows", "1499"], 1499, true),
            (&["--offset", "1000"], 500, false),
            (&["--offset", "1000", "--max-rows", "500"], 500, false),
            (&["--offset", "1000", "--max-rows", "499"], 499, true),
            (&["--offset", "1500"], 0, false),
            (&["--offset", "9999999999", "--max-rows", "5"], 0, false),
            (&["--max-bytes", "1000000"], 1500, false),
            (&["--max-bytes", "1000000", "--max-rows", "700"], 700, true),
        ] {
            let envelope = limited(&home, &dsn, sql, limits);
            assert_eq!(envelope["meta"]["rows_returned"], count, "{sql} {limits:?}: {envelope}");
            assert_eq!(envelope["meta"]["has_more"], has_more, "{sql} {limits:?}");
            assert_eq!(envelope["data"]["columns"][0], "n", "{sql} {limits:?}");
        }
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// Batches grow from one row to 100, and the last one has 175. All rows take longer than the
/// timeout, and no single batch does.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_timeout_covers_every_batch() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("batches");

    for sql in [
        "SELECT 1 FROM generate_series(1, 300) WHERE pg_sleep(0.0045) IS NOT NULL",
        "SELECT 1.0 FROM generate_series(1, 300) WHERE pg_sleep(0.0045) IS NOT NULL",
    ] {
        let limits = ["--max-bytes", "1000000", "--timeout-ms", "1000"];
        let envelope = limited(&home, &dsn, sql, &limits);
        assert_error_code(&envelope, "QUERY_TIMEOUT");
    }

    let _ = std::fs::remove_dir_all(&home);
}

/// A query that is left early does not go on in the server.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_query_left_early_ends_on_the_server() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("left_early");

    let sql = "SELECT g AS plenum_left_early, pg_sleep(CASE WHEN g > 5 THEN 30 ELSE 0 END)::text
               FROM (SELECT generate_series(1, 100) AS g) AS slow";
    let envelope = limited(&home, &dsn, sql, &["--max-rows", "2"]);
    assert_eq!(envelope["meta"]["rows_returned"], 2, "{envelope}");

    let still_there = "SELECT count(*) FROM pg_stat_activity
                       WHERE query LIKE '%AS plenum_left_early%' AND pid <> pg_backend_pid()";
    let gone = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        scalar_query(&home, &dsn, still_there) == 0
    });
    assert!(gone, "the server still holds the query");

    let _ = std::fs::remove_dir_all(&home);
}

/// Every way a login can come to hold a right, crossed with rights of every kind: the report has
/// to agree with what the server lets the login do.
#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
async fn postgres16_rights_to_write_match_what_the_server_allows() {
    const DATABASE: &str = "access_matrix";
    /// Who receives the right, how the login is tied to it, the role it has to switch to.
    const PATHS: &[(&str, &str, &str)] = &[
        ("matrix_login", "", ""),
        ("PUBLIC", "", ""),
        ("pg_monitor", "GRANT pg_monitor TO matrix_login", ""),
        ("matrix_a", "GRANT matrix_a TO matrix_login WITH INHERIT TRUE, SET FALSE", ""),
        ("matrix_a", "GRANT matrix_a TO matrix_login WITH INHERIT FALSE, SET TRUE", "matrix_a"),
        (
            "matrix_b",
            "GRANT matrix_a TO matrix_login WITH INHERIT FALSE, SET TRUE;
             GRANT matrix_b TO matrix_a WITH INHERIT TRUE, SET FALSE",
            "matrix_a",
        ),
        (
            "matrix_b",
            "GRANT matrix_a TO matrix_login WITH INHERIT TRUE, SET FALSE;
             GRANT matrix_b TO matrix_a WITH INHERIT FALSE, SET TRUE",
            "",
        ),
        ("matrix_a", "GRANT matrix_a TO matrix_login WITH INHERIT FALSE, SET FALSE", ""),
    ];
    /// The right given to `<to>` and a statement that needs it.
    const RIGHTS: &[(&str, &str)] = &[
        ("GRANT SELECT ON t TO <to>", "INSERT INTO t VALUES (1)"),
        ("GRANT EXECUTE ON FUNCTION pg_read_file(text) TO <to>", "INSERT INTO t VALUES (1)"),
        ("GRANT INSERT ON t TO <to>", "INSERT INTO t VALUES (1)"),
        ("GRANT UPDATE (id) ON t TO <to>", "UPDATE t SET id = 1"),
        ("GRANT DELETE ON t TO <to>", "DELETE FROM t"),
        ("GRANT TRUNCATE ON t TO <to>", "TRUNCATE t"),
        ("GRANT INSERT ON v TO <to>", "INSERT INTO v VALUES (1)"),
        ("GRANT USAGE ON SEQUENCE s TO <to>", "SELECT nextval('s')"),
        ("GRANT CREATE ON SCHEMA public TO <to>", "CREATE TABLE made (id integer)"),
        ("GRANT SELECT, UPDATE ON LARGE OBJECT 1 TO <to>", "SELECT lo_put(1, 0, 'x')"),
        (
            "GRANT USAGE ON FOREIGN SERVER srv TO <to>",
            "CREATE USER MAPPING FOR CURRENT_USER SERVER srv",
        ),
        (
            "GRANT USAGE ON FOREIGN DATA WRAPPER fdw TO <to>",
            "CREATE SERVER x FOREIGN DATA WRAPPER fdw",
        ),
        ("GRANT EXECUTE ON FUNCTION pg_reload_conf() TO <to>", "SELECT pg_reload_conf()"),
        ("GRANT EXECUTE ON FUNCTION hidden.definer() TO <to>", "SELECT x FROM calls_definer"),
        ("GRANT SELECT ON t TO <to> WITH GRANT OPTION", "GRANT SELECT ON t TO pg_read_all_stats"),
        ("ALTER TABLE t OWNER TO <to>", "INSERT INTO t VALUES (1)"),
        ("ALTER MATERIALIZED VIEW m OWNER TO <to>", "COMMENT ON MATERIALIZED VIEW m IS 'x'"),
        ("ALTER SCHEMA hidden OWNER TO <to>", "CREATE TABLE hidden.made (id integer)"),
        ("ALTER FUNCTION f() OWNER TO <to>", "ALTER FUNCTION f() COST 5"),
        ("ALTER TYPE kind OWNER TO <to>", "COMMENT ON TYPE kind IS 'x'"),
        ("ALTER LARGE OBJECT 1 OWNER TO <to>", "SELECT lo_put(1, 0, 'x')"),
        ("ALTER STATISTICS stat OWNER TO <to>", "ALTER STATISTICS stat SET STATISTICS 5"),
        ("ALTER PUBLICATION pub OWNER TO <to>", "ALTER PUBLICATION pub SET (publish = 'insert')"),
        ("ALTER SERVER srv OWNER TO <to>", "ALTER SERVER srv VERSION '2'"),
        ("ALTER DATABASE access_matrix OWNER TO <to>", "COMMENT ON DATABASE access_matrix IS 'x'"),
    ];

    let DsnParts { user, password, host, port, database } =
        parse_dsn(&require_dsn(POSTGRES_DSN_VAR));
    let connect = async |user: &str, database: &str| {
        let dsn = format!("postgres://{user}:{password}@{host}:{port}/{database}");
        let (client, connection) =
            tokio_postgres::connect(&dsn, tokio_postgres::NoTls).await.expect("connect");
        tokio::spawn(connection);
        client
    };
    let server = connect(&user, &database).await;
    let clean_up = async || {
        for sql in [
            "DROP DATABASE IF EXISTS access_matrix WITH (FORCE)",
            "DROP ROLE IF EXISTS matrix_login, matrix_a, matrix_b",
        ] {
            server.batch_execute(sql).await.expect(sql);
        }
    };
    clean_up().await;
    server.batch_execute("CREATE DATABASE access_matrix").await.expect("create the database");
    let owner = connect(&user, DATABASE).await;
    owner
        .batch_execute(
            "CREATE TABLE t (id integer);
             CREATE VIEW v AS SELECT id FROM t;
             CREATE MATERIALIZED VIEW m AS SELECT 1 AS x;
             CREATE SEQUENCE s;
             CREATE TYPE kind AS ENUM ('a');
             SELECT lo_create(1);
             CREATE STATISTICS stat ON id, (id + 1) FROM t;
             CREATE PUBLICATION pub;
             CREATE FOREIGN DATA WRAPPER fdw;
             CREATE SERVER srv FOREIGN DATA WRAPPER fdw;
             CREATE FUNCTION f() RETURNS integer LANGUAGE sql AS 'SELECT 1';
             CREATE SCHEMA hidden;
             CREATE FUNCTION hidden.definer() RETURNS SETOF integer LANGUAGE sql
                 SECURITY DEFINER AS 'INSERT INTO public.t VALUES (1) RETURNING id';
             REVOKE EXECUTE ON FUNCTION hidden.definer() FROM PUBLIC;
             CREATE VIEW calls_definer AS SELECT hidden.definer() AS x;
             GRANT SELECT ON calls_definer TO PUBLIC",
        )
        .await
        .expect("create objects");

    let home = scratch_home("access_matrix");
    let (mut wrong, mut allowed) = (Vec::new(), 0);
    for (to, tie, switch_to) in PATHS {
        let roles = format!(
            "DROP ROLE IF EXISTS matrix_login, matrix_a, matrix_b;
             CREATE ROLE matrix_login LOGIN PASSWORD '{password}';
             CREATE ROLE matrix_a; CREATE ROLE matrix_b; {tie}"
        );
        server.batch_execute(&roles).await.expect(tie);
        for (grant, needs_it) in RIGHTS {
            let is_grant = grant.starts_with("GRANT");
            if *to == "PUBLIC" && (!is_grant || grant.contains("OPTION")) {
                continue;
            }
            owner.batch_execute(&grant.replace("<to>", to)).await.expect(grant);

            let login = connect("matrix_login", DATABASE).await;
            let role = if switch_to.is_empty() { "NONE" } else { switch_to };
            login.batch_execute(&format!("SET ROLE {role}; BEGIN")).await.expect(role);
            let attempt = login.batch_execute(needs_it).await;
            login.batch_execute("ROLLBACK").await.expect("roll back");
            if let Err(error) = &attempt {
                let code = error.code().expect("a server error");
                assert_eq!(code.code(), "42501", "{needs_it}: {error:?}");
            }
            allowed += usize::from(attempt.is_ok());
            let expected = match attempt {
                Err(_) => Value::Bool(false),
                Ok(()) if grant.contains("definer") => Value::Null,
                Ok(()) => Value::Bool(true),
            };
            let report = write_access(&home, "matrix_login", DATABASE);
            if report["can_write"] != expected {
                wrong.push(format!("{grant} to {to} ({tie}): expected {expected}, got {report}"));
            }

            let undo = if is_grant {
                grant.replacen("GRANT", "REVOKE", 1).replace(" TO <to>", " FROM <to>")
            } else {
                grant.replace("<to>", &user)
            };
            let undo = undo.replace(" WITH GRANT OPTION", "").replace("<to>", to);
            owner.batch_execute(&undo).await.expect(&undo);
        }
    }
    clean_up().await;
    let _ = std::fs::remove_dir_all(&home);
    assert!(wrong.is_empty(), "{} wrong reports:\n{}", wrong.len(), wrong.join("\n"));
    assert!(allowed > 100, "the server allowed only {allowed} of the attempts");
}

/// A catalog with an owner that the report does not read would hide what a login owns.
#[cfg(feature = "postgres")]
#[tokio::test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
async fn postgres16_every_catalog_with_an_owner_is_read() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let (client, connection) =
        tokio_postgres::connect(&dsn, tokio_postgres::NoTls).await.expect("connect");
    tokio::spawn(connection);
    let owners = client
        .query(
            "SELECT attname::text FROM pg_attribute
             JOIN pg_class ON pg_class.oid = attrelid AND relkind = 'r'
             WHERE relnamespace = 'pg_catalog'::regnamespace AND atttypid = 'oid'::regtype
               AND (attname LIKE '%owner' OR attname = 'datdba')",
            &[],
        )
        .await
        .expect("list owner columns");
    assert!(owners.len() > 20, "found only {}", owners.len());
    let query = include_str!("../src/engine/postgres/sql.rs");
    for column in owners.iter().map(|row| row.get::<_, String>(0)) {
        assert!(query.contains(&column), "{column} is not read");
    }
}

/// A `SHOW` runs through the same portal as a query, so every limit applies to it.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_show_reads_settings_within_every_limit() {
    let dsn = require_dsn(POSTGRES_DSN_VAR);
    let home = scratch_home("show");
    let show = |sql: &str, limits: &[&str]| {
        let args = [&["query", "--dsn", &dsn, "--sql", sql], limits].concat();
        let (code, stdout) = run_plenum(&home, &args);
        assert_eq!(code, 0, "{sql} {limits:?}: {stdout}");
        assert_envelope(&stdout, true, "query")
    };
    let rows = |envelope: &Value| envelope["data"]["rows"].as_array().expect("rows").clone();

    let version = show("SHOW server_version", &[]);
    assert_eq!(version["data"]["columns"], json!(["server_version"]));
    assert!(rows(&version)[0][0].as_str().expect("text").starts_with("16"), "{version}");
    for (sql, expected) in [
        ("SHOW \"transaction_read_only\";", "on"),
        ("SHOW TIME ZONE", "Etc/UTC"),
        ("SHOW TRANSACTION ISOLATION LEVEL", "read committed"),
        ("SHOW SESSION AUTHORIZATION", "plenum"),
    ] {
        assert_eq!(rows(&show(sql, &[])), [json!([expected])], "{sql}");
    }

    let all = rows(&show("SHOW ALL", &[]));
    assert!(all.len() > 200, "only {} settings", all.len());
    let page = show("SHOW ALL", &["--max-rows", "3", "--offset", "7", "--timeout-ms", "5000"]);
    assert_eq!(rows(&page), all[7..10]);
    assert_eq!(page.pointer("/data/rows_truncated"), Some(&json!(true)));
    let by_bytes = show("SHOW ALL", &["--max-bytes", "2000", "--offset", "7"]);
    let kept = rows(&by_bytes);
    assert!(kept.len() > 1 && kept.len() < all.len() - 7, "{} rows", kept.len());
    assert_eq!(kept, all[7..7 + kept.len()]);
    assert_eq!(by_bytes.pointer("/data/truncated_by"), Some(&json!("bytes")));
    let past_the_end = show("SHOW ALL", &["--offset", "100000", "--max-rows", "5"]);
    assert_eq!(rows(&past_the_end), Vec::<Value>::new());
    let timing = show("SHOW ALL", &["--time-only"]);
    assert_eq!(timing.pointer("/data/rows_matched"), Some(&json!(all.len())));

    let sql = "SHOW no_such_setting";
    let (_, stdout) = run_plenum(&home, &["query", "--dsn", &dsn, "--sql", sql]);
    let envelope = assert_envelope(&stdout, false, "query");
    assert_eq!(envelope["error"]["code"], "QUERY_FAILED", "{envelope}");
    let _ = std::fs::remove_dir_all(&home);
}
