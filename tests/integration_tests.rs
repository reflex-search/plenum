//! End-to-end behaviour of the public engine functions on a small `SQLite` database.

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

use plenum::{Capabilities, ConnectionConfig, DatabaseEngine, Deadline};

#[cfg(feature = "sqlite")]
use plenum::engine::sqlite::SqliteEngine;

fn create_test_sqlite_db() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let id = COUNTER.fetch_add(1, Ordering::SeqCst);
    let thread_id = std::thread::current().id();
    let temp_file = std::env::temp_dir().join(format!("test_integration_{thread_id:?}_{id}.db"));
    let _ = std::fs::remove_file(&temp_file);

    {
        use rusqlite::Connection;
        let conn = Connection::open(&temp_file).expect("Failed to create temp database");

        conn.execute(
            "CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                email TEXT,
                age INTEGER
            )",
            [],
        )
        .expect("Failed to create table");

        conn.execute(
            "INSERT INTO users (name, email, age) VALUES ('Alice', 'alice@example.com', 30)",
            [],
        )
        .expect("Failed to insert");
        conn.execute(
            "INSERT INTO users (name, email, age) VALUES ('Bob', 'bob@example.com', 25)",
            [],
        )
        .expect("Failed to insert");
        conn.execute("INSERT INTO users (name, email, age) VALUES ('Charlie', NULL, 35)", [])
            .expect("Failed to insert");
    }

    temp_file
}

fn cleanup_sqlite_db(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
}

fn get_column<'a>(
    columns: &[String],
    row: &'a [serde_json::Value],
    column_name: &str,
) -> &'a serde_json::Value {
    let idx = columns
        .iter()
        .position(|c| c == column_name)
        .unwrap_or_else(|| panic!("Column '{column_name}' not found in columns: {columns:?}"));
    &row[idx]
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_select_query_structure() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result = plenum::engine::execute_sql(
        &config,
        "SELECT name, email FROM users WHERE id = 1",
        &[],
        &caps,
    )
    .await;
    assert!(result.is_ok(), "SQLite SELECT query should succeed");

    let query_result = result.unwrap();

    assert_eq!(query_result.columns.len(), 2, "Should have 2 columns");
    assert_eq!(query_result.columns[0], "name");
    assert_eq!(query_result.columns[1], "email");
    assert_eq!(query_result.rows.len(), 1, "Should have 1 row");
    assert!(query_result.rows_affected.is_none(), "SELECT should not have rows_affected");

    let row = &query_result.rows[0];
    assert!(query_result.columns.contains(&"name".to_string()));
    assert!(query_result.columns.contains(&"email".to_string()));
    assert_eq!(get_column(&query_result.columns, row, "name"), &serde_json::json!("Alice"));

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_insert_query_rejected() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result = plenum::engine::execute_sql(
        &config,
        "INSERT INTO users (name, email, age) VALUES ('David', 'david@example.com', 40)",
        &[],
        &caps,
    )
    .await;

    assert!(result.is_err(), "SQLite INSERT query should be rejected (read-only)");
    let err = result.unwrap_err();
    let error_message = err.message();
    assert!(error_message.contains("Plenum is read-only"), "Error should mention read-only");
    assert!(
        error_message.contains("Please run this query manually"),
        "Error should suggest manual execution"
    );

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_write_operation_rejected() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result = plenum::engine::execute_sql(
        &config,
        "INSERT INTO users (name, email) VALUES ('Eve', 'eve@example.com')",
        &[],
        &caps,
    )
    .await;

    assert!(result.is_err(), "Should reject INSERT (Plenum is read-only)");
    let err = result.unwrap_err();
    let error_message = err.message();
    assert!(
        error_message.contains("Plenum is read-only"),
        "Error message should mention read-only mode"
    );
    assert!(
        error_message.contains("Please run this query manually"),
        "Error message should suggest manual execution"
    );

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_ddl_operation_rejected() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result = plenum::engine::execute_sql(
        &config,
        "CREATE TABLE test (id INTEGER PRIMARY KEY)",
        &[],
        &caps,
    )
    .await;

    assert!(result.is_err(), "Should reject DDL (Plenum is read-only)");
    let err = result.unwrap_err();
    let error_message = err.message();
    assert!(
        error_message.contains("Plenum is read-only"),
        "Error message should mention read-only mode"
    );
    assert!(
        error_message.contains("Please run this query manually"),
        "Error message should suggest manual execution"
    );

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_null_handling() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result = plenum::engine::execute_sql(
        &config,
        "SELECT name, email FROM users WHERE name = 'Charlie'",
        &[],
        &caps,
    )
    .await;
    assert!(result.is_ok());

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 1);

    let row = &query_result.rows[0];
    assert_eq!(
        get_column(&query_result.columns, row, "email"),
        &serde_json::Value::Null,
        "NULL should be represented as JSON null"
    );

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_max_rows_enforcement() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities {
        max_rows: Some(2),
        deadline: Deadline::default(),
        offset: None,
        max_bytes: None,
        explain_format: None,
    };

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM users ORDER BY id", &[], &caps).await;
    assert!(result.is_ok());

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 2, "Should limit to max_rows=2 even though 3 rows exist");

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_empty_result_set() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM users WHERE id = 9999", &[], &caps)
            .await;
    assert!(result.is_ok());

    let query_result = result.unwrap();
    assert_eq!(query_result.columns.len(), 4, "Columns should still be present");
    assert_eq!(query_result.rows.len(), 0, "Should have zero rows");
    assert!(query_result.rows_affected.is_none(), "SELECT should not have rows_affected");

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_schema_introspection_structure() {
    use plenum::engine::{IntrospectOperation, IntrospectResult, TableFields};

    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());

    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok());

    let IntrospectResult::TableList { tables: table_names } = result.unwrap() else {
        panic!("Expected TableList result")
    };
    assert_eq!(table_names.len(), 1, "Should have 1 table");

    let table_result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "users".to_string(),
            fields: TableFields::all(),
        },
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(table_result.is_ok());

    let IntrospectResult::TableDetails { table } = table_result.unwrap() else {
        panic!("Expected TableDetails result")
    };

    assert_eq!(table.name, "users");
    assert_eq!(table.columns.len(), 4, "Should have 4 columns");

    assert!(table.primary_key.is_some(), "Should have primary key info");
    let pk = table.primary_key.as_ref().unwrap();
    assert_eq!(pk.len(), 1);
    assert_eq!(pk[0], "id");

    let id_col = table.columns.iter().find(|c| c.name == "id").expect("Should have id column");
    assert_eq!(id_col.name, "id");

    let name_col =
        table.columns.iter().find(|c| c.name == "name").expect("Should have name column");
    assert!(!name_col.nullable, "NOT NULL column should report as not nullable");

    let email_col =
        table.columns.iter().find(|c| c.name == "email").expect("Should have email column");
    assert!(email_col.nullable, "Nullable column should report as nullable");

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_connection_validation_structure() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());

    let result = SqliteEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok());

    let conn_info = result.unwrap();

    assert!(!conn_info.database_version.is_empty(), "Should have database version");
    assert!(!conn_info.server_info.is_empty(), "Should have server info");
    assert!(!conn_info.connected_database.is_empty(), "Should have connected database name");
    assert!(!conn_info.user.is_empty(), "Should have user (even if N/A)");

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_malformed_sql_error() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT nonexistent_column FROM users", &[], &caps)
            .await;
    assert!(result.is_err(), "Malformed SQL should error");

    let err = result.unwrap_err();
    let error_msg = err.message();
    assert!(
        error_msg.contains("column")
            || error_msg.contains("nonexistent")
            || error_msg.contains("no such column"),
        "Error message should mention SQL problem. Got: {error_msg}"
    );

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_missing_table_error() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM nonexistent_table", &[], &caps).await;
    assert!(result.is_err(), "Missing table should error");

    let err = result.unwrap_err();
    assert!(
        err.message().contains("no such table") || err.message().contains("nonexistent"),
        "Error should mention missing table"
    );

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_cross_engine_connection_failure() {
    let config = ConnectionConfig::sqlite(std::path::PathBuf::from("/nonexistent/path/db.sqlite"));

    let result = SqliteEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_err(), "Invalid path should fail connection");

    let err = result.unwrap_err();
    assert!(err.error_code() == "CONNECTION_FAILED", "Should be a connection failure error");
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_json_serialization_of_query_result() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM users ORDER BY id LIMIT 1", &[], &caps)
            .await;
    assert!(result.is_ok());

    let query_result = result.unwrap();

    let json = serde_json::to_string(&query_result);
    assert!(json.is_ok(), "QueryResult should serialize to JSON");

    let json_str = json.unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

    assert!(parsed.is_object());
    assert!(parsed.get("columns").is_some());
    assert!(parsed.get("rows").is_some());

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_json_serialization_of_schema_info() {
    use plenum::engine::IntrospectOperation;

    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());

    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok());

    let introspect_result = result.unwrap();

    let json = serde_json::to_string(&introspect_result);
    assert!(json.is_ok(), "IntrospectResult should serialize to JSON");

    let json_str = json.unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();

    assert!(parsed.is_object());
    assert!(parsed.get("tables").is_some(), "Should have 'tables' field for TableList result");
    assert!(parsed.get("tables").unwrap().is_array());

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_deterministic_query_results() {
    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let sql = "SELECT name, email FROM users ORDER BY id";

    let result1 = plenum::engine::execute_sql(&config, sql, &[], &caps).await.unwrap();
    let result2 = plenum::engine::execute_sql(&config, sql, &[], &caps).await.unwrap();

    assert_eq!(result1.columns, result2.columns, "Columns should be identical");
    assert_eq!(result1.rows, result2.rows, "Rows should be identical");
    assert_eq!(result1.rows_affected, result2.rows_affected, "Rows affected should be identical");

    cleanup_sqlite_db(&temp_file);
}

#[tokio::test]
#[cfg(feature = "sqlite")]
async fn test_deterministic_introspection() {
    use plenum::engine::{IntrospectOperation, IntrospectResult};

    let temp_file = create_test_sqlite_db();
    let config = ConnectionConfig::sqlite(temp_file.clone());

    let result1 = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await
    .unwrap();
    let result2 = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await
    .unwrap();

    let IntrospectResult::TableList { tables: tables1 } = result1 else {
        panic!("Expected TableList result")
    };
    let IntrospectResult::TableList { tables: tables2 } = result2 else {
        panic!("Expected TableList result")
    };

    assert_eq!(tables1.len(), tables2.len(), "Table count should be identical");
    assert_eq!(tables1, tables2, "Table names should be identical");

    cleanup_sqlite_db(&temp_file);
}
