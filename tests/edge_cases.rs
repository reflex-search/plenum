//! Unusual values, sizes and statements through the `SQLite` engine.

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

use plenum::{Capabilities, ConnectionConfig, Deadline};

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

fn create_test_db() -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("test_edge_{}_{id}.db", std::process::id()));
    cleanup_db(&path);
    open_test_conn(&path);
    path
}

fn cleanup_db(path: &PathBuf) {
    let _ = std::fs::remove_file(path);
}

/// Explicit read-write flags avoid a read-only failure in the symlinked macOS temp dir.
fn open_test_conn(path: &PathBuf) -> rusqlite::Connection {
    use rusqlite::{Connection, OpenFlags};
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    Connection::open_with_flags(path, flags).expect("Failed to open database")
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
async fn test_large_result_set_with_max_rows() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE large_table (id INTEGER PRIMARY KEY, value TEXT)", [])
            .expect("Failed to create table");

        for i in 1..=1000 {
            conn.execute("INSERT INTO large_table (value) VALUES (?)", [format!("Value {i}")])
                .expect("Failed to insert");
        }
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities {
        max_rows: Some(100),
        deadline: Deadline::default(),
        offset: None,
        max_bytes: None,
        explain_format: None,
    };

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM large_table", &[], &caps).await;
    assert!(result.is_ok());

    let query_result = result.unwrap();
    assert_eq!(
        query_result.rows.len(),
        100,
        "Should enforce max_rows limit of 100 despite 1000 rows existing"
    );

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_very_large_result_set_without_limit() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE large_table (id INTEGER PRIMARY KEY, value INTEGER)", [])
            .expect("Failed to create table");

        for i in 1..=5000 {
            conn.execute("INSERT INTO large_table (value) VALUES (?)", [i])
                .expect("Failed to insert");
        }
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM large_table", &[], &caps).await;
    assert!(result.is_ok(), "Should handle large result sets");

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 5000, "Should return all 5000 rows");

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_unicode_characters() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE unicode_test (id INTEGER PRIMARY KEY, text TEXT)", [])
            .expect("Failed to create table");

        conn.execute(
            "INSERT INTO unicode_test (text) VALUES (?)",
            ["Hello 世界 🌍 Здравствуй мир"],
        )
        .expect("Failed to insert");

        conn.execute("INSERT INTO unicode_test (text) VALUES (?)", ["Emoji test: 🚀🔥💯✨🎉"])
            .expect("Failed to insert");

        conn.execute(
            "INSERT INTO unicode_test (text) VALUES (?)",
            ["Arabic: مرحبا بالعالم Hebrew: שלום עולם"],
        )
        .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM unicode_test ORDER BY id", &[], &caps)
            .await;
    assert!(result.is_ok(), "Should handle Unicode characters");

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 3);

    let row0 = &query_result.rows[0];
    let text0 = get_column(&query_result.columns, row0, "text").as_str().unwrap();
    assert!(text0.contains("世界"));
    assert!(text0.contains("🌍"));
    assert!(text0.contains("Здравствуй"));

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_special_sql_characters() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE special_chars (id INTEGER PRIMARY KEY, text TEXT)", [])
            .expect("Failed to create table");

        conn.execute(
            "INSERT INTO special_chars (text) VALUES (?)",
            ["Text with 'single quotes' and \"double quotes\""],
        )
        .expect("Failed to insert");

        conn.execute(
            "INSERT INTO special_chars (text) VALUES (?)",
            ["Text with; semicolons; and -- comments"],
        )
        .expect("Failed to insert");

        conn.execute(
            "INSERT INTO special_chars (text) VALUES (?)",
            ["Text with\nnewlines\nand\ttabs"],
        )
        .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM special_chars ORDER BY id", &[], &caps)
            .await;
    assert!(result.is_ok());

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 3);

    let row0 = &query_result.rows[0];
    assert!(get_column(&query_result.columns, row0, "text")
        .as_str()
        .unwrap()
        .contains("'single quotes'"));

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_binary_blob_data() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE blob_test (id INTEGER PRIMARY KEY, data BLOB)", [])
            .expect("Failed to create table");

        let binary_data: Vec<u8> = vec![0, 1, 2, 255, 128, 64, 32, 16];
        conn.execute("INSERT INTO blob_test (data) VALUES (?)", [&binary_data])
            .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result = plenum::engine::execute_sql(&config, "SELECT * FROM blob_test", &[], &caps).await;
    assert!(result.is_ok(), "Should handle BLOB data");

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 1);

    let row = &query_result.rows[0];
    let blob_value = get_column(&query_result.columns, row, "data");
    assert!(blob_value.is_string(), "BLOB should be encoded as string (base64)");

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_numeric_extremes() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute(
            "CREATE TABLE numeric_test (
                id INTEGER PRIMARY KEY,
                max_int INTEGER,
                min_int INTEGER,
                zero INTEGER,
                large_real REAL,
                small_real REAL
            )",
            [],
        )
        .expect("Failed to create table");

        conn.execute(
            "INSERT INTO numeric_test (max_int, min_int, zero, large_real, small_real) VALUES (?, ?, ?, ?, ?)",
            rusqlite::params![i64::MAX, i64::MIN, 0, 1.7976931348623157e308, 2.2250738585072014e-308],
        )
        .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM numeric_test", &[], &caps).await;
    assert!(result.is_ok(), "Should handle numeric extremes");

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 1);

    let row = &query_result.rows[0];
    assert!(get_column(&query_result.columns, row, "max_int").is_number());
    assert!(get_column(&query_result.columns, row, "min_int").is_number());
    assert_eq!(get_column(&query_result.columns, row, "zero").as_i64().unwrap(), 0);

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_empty_string_vs_null() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE null_test (id INTEGER PRIMARY KEY, value TEXT)", [])
            .expect("Failed to create table");

        conn.execute("INSERT INTO null_test (value) VALUES (?)", [""])
            .expect("Failed to insert empty string");

        conn.execute("INSERT INTO null_test (value) VALUES (NULL)", [])
            .expect("Failed to insert NULL");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM null_test ORDER BY id", &[], &caps)
            .await;
    assert!(result.is_ok());

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 2);

    let row0 = &query_result.rows[0];
    assert_eq!(get_column(&query_result.columns, row0, "value").as_str().unwrap(), "");

    let row1 = &query_result.rows[1];
    assert_eq!(get_column(&query_result.columns, row1, "value"), &serde_json::Value::Null);

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_very_long_query() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT)", [])
            .expect("Failed to create table");

        for i in 1..=10 {
            conn.execute("INSERT INTO test (value) VALUES (?)", [format!("Value {i}")])
                .expect("Failed to insert");
        }
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let mut query = "SELECT * FROM test WHERE id IN (".to_string();
    for i in 1..=1000 {
        if i > 1 {
            query.push_str(", ");
        }
        query.push_str(&i.to_string());
    }
    query.push(')');

    let result = plenum::engine::execute_sql(&config, &query, &[], &caps).await;
    assert!(result.is_ok(), "Should handle very long queries");

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_sql_injection_patterns_in_data() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE injection_test (id INTEGER PRIMARY KEY, username TEXT)", [])
            .expect("Failed to create table");

        conn.execute("INSERT INTO injection_test (username) VALUES (?)", ["admin' OR '1'='1"])
            .expect("Failed to insert");

        conn.execute(
            "INSERT INTO injection_test (username) VALUES (?)",
            ["user; DROP TABLE users;--"],
        )
        .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM injection_test", &[], &caps).await;
    assert!(result.is_ok());

    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 2);

    let row0 = &query_result.rows[0];
    assert_eq!(
        get_column(&query_result.columns, row0, "username").as_str().unwrap(),
        "admin' OR '1'='1"
    );

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_timeout_capability() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE timeout_test (id INTEGER PRIMARY KEY, value TEXT)", [])
            .expect("Failed to create table");
        conn.execute("INSERT INTO timeout_test (value) VALUES ('test')", [])
            .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities {
        max_rows: None,
        deadline: Deadline::after(Some(5000)),
        offset: None,
        max_bytes: None,
        explain_format: None,
    };

    let result =
        plenum::engine::execute_sql(&config, "SELECT * FROM timeout_test", &[], &caps).await;
    assert!(result.is_ok(), "Simple query should complete within timeout");

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_query_with_excessive_whitespace() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE test (id INTEGER PRIMARY KEY, value TEXT)", [])
            .expect("Failed to create table");
        conn.execute("INSERT INTO test (value) VALUES ('data')", []).expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let query = "  \n\n  SELECT   *   \n  FROM   test   \n\n  WHERE   id   =   1   \n\n  ";

    let result = plenum::engine::execute_sql(&config, query, &[], &caps).await;
    assert!(result.is_ok(), "Should handle queries with excessive whitespace");

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_case_sensitivity_in_table_names() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE TestTable (id INTEGER PRIMARY KEY, Value TEXT)", [])
            .expect("Failed to create table");
        conn.execute("INSERT INTO TestTable (Value) VALUES ('data')", [])
            .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result1 = plenum::engine::execute_sql(&config, "SELECT * FROM TestTable", &[], &caps).await;
    assert!(result1.is_ok());

    let result2 = plenum::engine::execute_sql(&config, "SELECT * FROM testtable", &[], &caps).await;
    assert!(result2.is_ok());

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_numeric_affinity_promotes_real_to_integer() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE affinity_test (id INTEGER PRIMARY KEY, n NUMERIC)", [])
            .expect("Failed to create table");
        conn.execute("INSERT INTO affinity_test (n) VALUES (3.0)", [])
            .expect("Failed to insert 3.0");
        conn.execute("INSERT INTO affinity_test (n) VALUES (3.5)", [])
            .expect("Failed to insert 3.5");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();
    let result =
        plenum::engine::execute_sql(&config, "SELECT n FROM affinity_test ORDER BY id", &[], &caps)
            .await;
    assert!(result.is_ok());
    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 2);

    let v_3 = get_column(&query_result.columns, &query_result.rows[0], "n");
    let v_3p5 = get_column(&query_result.columns, &query_result.rows[1], "n");

    assert_eq!(v_3.as_i64(), Some(3), "3.0 in NUMERIC affinity should return as integer 3");
    assert!(v_3p5.is_f64(), "3.5 should remain a float");
    assert!((v_3p5.as_f64().unwrap() - 3.5).abs() < 1e-12);

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_real_nan_and_infinity_become_null() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE r (id INTEGER PRIMARY KEY, v REAL)", [])
            .expect("Failed to create table");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();

    let result = plenum::engine::execute_sql(
        &config,
        "SELECT 1.0/0.0 AS pos_inf, -1.0/0.0 AS neg_inf, 0.0/0.0 AS nan",
        &[],
        &caps,
    )
    .await;
    assert!(result.is_ok(), "Query with NaN/Inf should not error");
    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 1);
    let row = &query_result.rows[0];

    for col in &query_result.columns {
        let v = get_column(&query_result.columns, row, col);
        assert!(
            v.is_null() || v.is_number(),
            "{col} should serialize as JSON null or a finite number, got {v:?}"
        );
    }

    cleanup_db(&temp_file);
}

#[tokio::test]
async fn test_blob_with_valid_utf8_bytes_is_base64_encoded() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE b (id INTEGER PRIMARY KEY, data BLOB, txt TEXT)", [])
            .expect("Failed to create table");

        let utf8_bytes: Vec<u8> = b"Hello".to_vec();
        conn.execute(
            "INSERT INTO b (data, txt) VALUES (?, ?)",
            rusqlite::params![utf8_bytes, "Hello"],
        )
        .expect("Failed to insert");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();
    let result = plenum::engine::execute_sql(&config, "SELECT data, txt FROM b", &[], &caps).await;
    assert!(result.is_ok());
    let query_result = result.unwrap();
    let row = &query_result.rows[0];

    let blob_val = get_column(&query_result.columns, row, "data");
    let text_val = get_column(&query_result.columns, row, "txt");

    assert_eq!(
        blob_val.as_str(),
        Some("SGVsbG8="),
        "BLOB with valid UTF-8 bytes must still be base64-encoded for round-trip safety"
    );
    assert_eq!(text_val.as_str(), Some("Hello"));
}

#[tokio::test]
async fn test_dynamic_typing_all_storage_classes() {
    let temp_file = create_test_db();

    {
        let conn = open_test_conn(&temp_file);
        conn.execute("CREATE TABLE dyn (id INTEGER PRIMARY KEY, v)", [])
            .expect("Failed to create table");
        conn.execute("INSERT INTO dyn (v) VALUES (42)", []).expect("integer");
        conn.execute("INSERT INTO dyn (v) VALUES (3.14)", []).expect("real");
        conn.execute("INSERT INTO dyn (v) VALUES ('hi')", []).expect("text");
        conn.execute("INSERT INTO dyn (v) VALUES (x'48656c6c6f')", []).expect("blob hex");
        conn.execute("INSERT INTO dyn (v) VALUES (NULL)", []).expect("null");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());
    let caps = Capabilities::default();
    let result =
        plenum::engine::execute_sql(&config, "SELECT v FROM dyn ORDER BY id", &[], &caps).await;
    assert!(result.is_ok());
    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 5);

    let v = |i: usize| get_column(&query_result.columns, &query_result.rows[i], "v");

    assert_eq!(v(0).as_i64(), Some(42));
    assert!(v(1).is_f64());
    #[expect(clippy::approx_constant, reason = "the stored value, not pi")]
    let expected_float = 3.14_f64;
    assert!((v(1).as_f64().unwrap() - expected_float).abs() < 1e-12);
    assert_eq!(v(2).as_str(), Some("hi"));
    assert_eq!(v(3).as_str(), Some("SGVsbG8="), "BLOB x'48656c6c6f' must be base64");
    assert!(v(4).is_null());

    cleanup_db(&temp_file);
}
