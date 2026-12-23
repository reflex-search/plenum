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

const SLEEP_UNTIL_TERMINATED: &str = "SELECT pg_sleep(20) AS plenum_error_cause";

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
        ("SELECT $1::numeric::text", "1.10", serde_json::json!("1.1")),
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
        ("plenum", Some(true), &["superuser"]),
        (
            "access_owner",
            Some(true),
            &[
                "EXECUTE on SECURITY DEFINER function write_access.run_as_superuser()",
                "owner of schema write_access",
                "owner of table write_access.owned",
            ],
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
