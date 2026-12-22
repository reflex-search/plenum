//! Execution of a checked statement.

use rusqlite::{params_from_iter, Connection, ErrorCode};

use super::values;
use crate::engine::{Capabilities, QueryResult};
use crate::error::{PlenumError, Result};

pub(super) fn run(
    conn: &Connection,
    query: &str,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let mut stmt = conn
        .prepare(query)
        .map_err(|e| PlenumError::query_failed(format!("Failed to prepare query: {e}")))?;
    let columns: Vec<String> = stmt.column_names().iter().map(ToString::to_string).collect();
    let params = params.iter().map(values::from_json).collect::<Result<Vec<_>>>()?;

    if columns.is_empty() {
        stmt.execute(params_from_iter(params)).map_err(|e| execute_error(&e))?;
        return Ok(QueryResult { rows_affected: Some(conn.changes()), ..QueryResult::default() });
    }

    let mut cursor = stmt.query(params_from_iter(params)).map_err(|e| execute_error(&e))?;
    let mut to_skip = caps.offset.unwrap_or(0);
    let mut rows = Vec::new();
    let mut rows_truncated = false;
    while let Some(row) = cursor.next().map_err(|e| fetch_error(&e))? {
        if to_skip > 0 {
            to_skip -= 1;
            continue;
        }
        if caps.max_rows.is_some_and(|max| rows.len() >= max) {
            rows_truncated = true;
            break;
        }
        let values = (0..columns.len()).map(|idx| values::to_json(row, idx));
        rows.push(values.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| fetch_error(&e))?);
    }

    Ok(QueryResult { columns, rows, rows_truncated, ..QueryResult::default() })
}

fn execute_error(e: &rusqlite::Error) -> PlenumError {
    if is_interrupt(e) {
        PlenumError::query_timeout("Query interrupted by SQLite server-side timeout")
    } else {
        PlenumError::query_failed(format!("Failed to execute query: {e}"))
    }
}

fn fetch_error(e: &rusqlite::Error) -> PlenumError {
    if is_interrupt(e) {
        PlenumError::query_timeout(
            "Query interrupted by SQLite server-side timeout during row fetch",
        )
    } else {
        PlenumError::query_failed(format!("Failed to fetch row: {e}"))
    }
}

fn is_interrupt(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(ErrorCode::OperationInterrupted)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::engine::{Capabilities, ConnectionConfig};

    #[tokio::test]
    async fn test_execute_select_query() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_execute_select.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)", [])
                .expect("Failed to create table");
            conn.execute("INSERT INTO users (name) VALUES ('Alice')", [])
                .expect("Failed to insert");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let caps = Capabilities::default();
        let result = crate::engine::execute_sql(&config, "SELECT * FROM users", &[], &caps).await;
        assert!(result.is_ok());

        let query_result = result.unwrap();
        assert_eq!(query_result.columns.len(), 2);
        assert_eq!(query_result.rows.len(), 1);
        assert_eq!(query_result.rows_affected, None);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_insert_rejected() {
        let temp_file = std::env::temp_dir()
            .join(format!("{}_test_execute_insert_rejected.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)", [])
                .expect("Failed to create table");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let caps = Capabilities::default();
        let result = crate::engine::execute_sql(
            &config,
            "INSERT INTO users (name) VALUES ('Bob')",
            &[],
            &caps,
        )
        .await;

        assert!(result.is_err());
        let error_message = result.unwrap_err().message();
        assert!(error_message.contains("Plenum is read-only"));
        assert!(error_message.contains("Please run this query manually"));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_update_rejected() {
        let temp_file = std::env::temp_dir()
            .join(format!("{}_test_execute_update_rejected.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)", [])
                .expect("Failed to create table");
            conn.execute("INSERT INTO users (name) VALUES ('Alice')", [])
                .expect("Failed to insert");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let caps = Capabilities::default();
        let result = crate::engine::execute_sql(
            &config,
            "UPDATE users SET name = 'Bob' WHERE id = 1",
            &[],
            &caps,
        )
        .await;

        assert!(result.is_err());
        let error_message = result.unwrap_err().message();
        assert!(error_message.contains("Plenum is read-only"));
        assert!(error_message.contains("Please run this query manually"));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_ddl_rejected() {
        let temp_file = std::env::temp_dir()
            .join(format!("{}_test_execute_ddl_rejected.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let _ = Connection::open(&temp_file).expect("Failed to create temp database");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let caps = Capabilities::default();
        let result = crate::engine::execute_sql(
            &config,
            "CREATE TABLE users (id INTEGER PRIMARY KEY)",
            &[],
            &caps,
        )
        .await;

        assert!(result.is_err());
        let error_message = result.unwrap_err().message();
        assert!(error_message.contains("Plenum is read-only"));
        assert!(error_message.contains("Please run this query manually"));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_delete_rejected() {
        let temp_file = std::env::temp_dir()
            .join(format!("{}_test_execute_delete_rejected.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)", [])
                .expect("Failed to create table");
            conn.execute("INSERT INTO users (name) VALUES ('Alice')", [])
                .expect("Failed to insert");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let caps = Capabilities::default();
        let result =
            crate::engine::execute_sql(&config, "DELETE FROM users WHERE id = 1", &[], &caps).await;

        assert!(result.is_err());
        let error_message = result.unwrap_err().message();
        assert!(error_message.contains("Plenum is read-only"));
        assert!(error_message.contains("Please run this query manually"));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_max_rows_limit() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_max_rows.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)", [])
                .expect("Failed to create table");

            for i in 1..=10 {
                conn.execute("INSERT INTO users (name) VALUES (?)", [format!("User {i}")])
                    .expect("Failed to insert");
            }
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let caps = Capabilities { max_rows: Some(5), ..Capabilities::default() };
        let result = crate::engine::execute_sql(&config, "SELECT * FROM users", &[], &caps).await;

        assert!(result.is_ok());
        let query_result = result.unwrap();
        assert_eq!(query_result.rows.len(), 5);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_all_data_types() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_data_types.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute(
                "CREATE TABLE test_types (
                    int_col INTEGER,
                    real_col REAL,
                    text_col TEXT,
                    blob_col BLOB,
                    null_col TEXT
                )",
                [],
            )
            .expect("Failed to create table");

            conn.execute(
                "INSERT INTO test_types VALUES (?, ?, ?, ?, ?)",
                rusqlite::params![
                    42,
                    std::f64::consts::PI,
                    "hello",
                    vec![1u8, 2u8, 3u8],
                    Option::<String>::None
                ],
            )
            .expect("Failed to insert");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let caps = Capabilities::default();
        let result =
            crate::engine::execute_sql(&config, "SELECT * FROM test_types", &[], &caps).await;

        assert!(result.is_ok());
        let query_result = result.unwrap();
        assert_eq!(query_result.rows.len(), 1);

        let row = &query_result.rows[0];

        assert_eq!(row[0], serde_json::json!(42));

        let real_val = &row[1];
        assert!(real_val.is_number());

        assert_eq!(row[2], serde_json::json!("hello"));

        let blob_val = &row[3];
        assert!(blob_val.is_string());

        assert_eq!(row[4], serde_json::Value::Null);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_server_side_timeout_interrupt() {
        let config = ConnectionConfig::sqlite(":memory:".into());
        let caps = Capabilities { timeout_ms: Some(1), ..Capabilities::default() };
        let sql = "WITH RECURSIVE cnt(x) AS \
                   (VALUES(1) UNION ALL SELECT x+1 FROM cnt WHERE x < 1000000000) \
                   SELECT count(*) FROM cnt";

        let result = crate::engine::execute_sql(&config, sql, &[], &caps).await;

        assert!(result.is_err(), "Expected a timeout error but got Ok");
        let err = result.unwrap_err();
        assert_eq!(
            err.error_code(),
            "QUERY_TIMEOUT",
            "Expected QUERY_TIMEOUT, got: {}",
            err.error_code()
        );
        assert!(
            err.message().contains("interrupted"),
            "Error message should mention interrupt: {}",
            err.message()
        );
    }

    #[tokio::test]
    async fn test_execute_bound_integer_param() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_bound_int.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("open");
            conn.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)", []).unwrap();
            conn.execute("INSERT INTO t (id, name) VALUES (1, 'alice')", []).unwrap();
            conn.execute("INSERT INTO t (id, name) VALUES (2, 'bob')", []).unwrap();
        }
        let config = ConnectionConfig::sqlite(temp_file.clone());
        let params = vec![serde_json::json!(1)];
        let result = crate::engine::execute_sql(
            &config,
            "SELECT name FROM t WHERE id = ?",
            &params,
            &Capabilities::default(),
        )
        .await;
        assert!(result.is_ok(), "bound integer param should succeed: {:?}", result.err());
        let qr = result.unwrap();
        assert_eq!(qr.rows.len(), 1);
        assert_eq!(qr.rows[0][0], serde_json::json!("alice"));
        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_bound_text_param() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_bound_text.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("open");
            conn.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT)", []).unwrap();
            conn.execute("INSERT INTO t (id, name) VALUES (1, 'alice')", []).unwrap();
            conn.execute("INSERT INTO t (id, name) VALUES (2, 'bob')", []).unwrap();
        }
        let config = ConnectionConfig::sqlite(temp_file.clone());
        let params = vec![serde_json::json!("bob")];
        let result = crate::engine::execute_sql(
            &config,
            "SELECT id FROM t WHERE name = ?",
            &params,
            &Capabilities::default(),
        )
        .await;
        assert!(result.is_ok(), "bound text param should succeed: {:?}", result.err());
        let qr = result.unwrap();
        assert_eq!(qr.rows.len(), 1);
        assert_eq!(qr.rows[0][0], serde_json::json!(2));
        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_bound_multiple_params() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_bound_multi.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("open");
            conn.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, score REAL)", [])
                .unwrap();
            conn.execute("INSERT INTO t VALUES (1, 'alice', 9.5)", []).unwrap();
            conn.execute("INSERT INTO t VALUES (2, 'bob', 7.0)", []).unwrap();
            conn.execute("INSERT INTO t VALUES (3, 'charlie', 8.2)", []).unwrap();
        }
        let config = ConnectionConfig::sqlite(temp_file.clone());
        let params = vec![serde_json::json!(7.5), serde_json::json!(9.0)];
        let result = crate::engine::execute_sql(
            &config,
            "SELECT name FROM t WHERE score >= ? AND score <= ? ORDER BY score",
            &params,
            &Capabilities::default(),
        )
        .await;
        assert!(result.is_ok(), "multiple bound params should succeed: {:?}", result.err());
        let qr = result.unwrap();
        assert_eq!(qr.rows.len(), 1);
        assert_eq!(qr.rows[0][0], serde_json::json!("charlie"));
        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_bound_null_param() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_bound_null.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("open");
            conn.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, val TEXT)", []).unwrap();
            conn.execute("INSERT INTO t (id, val) VALUES (1, 'present')", []).unwrap();
            conn.execute("INSERT INTO t (id, val) VALUES (2, NULL)", []).unwrap();
        }
        let config = ConnectionConfig::sqlite(temp_file.clone());
        let params = vec![serde_json::json!("present")];
        let result = crate::engine::execute_sql(
            &config,
            "SELECT id FROM t WHERE val = ?",
            &params,
            &Capabilities::default(),
        )
        .await;
        assert!(result.is_ok(), "null-adjacent bound param should succeed: {:?}", result.err());
        let qr = result.unwrap();
        assert_eq!(qr.rows.len(), 1, "should return exactly the non-null row");
        assert_eq!(qr.rows[0][0], serde_json::json!(1));
        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_params_no_credential_leak_in_result() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_bound_noleak.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("open");
            conn.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, secret TEXT)", []).unwrap();
            conn.execute("INSERT INTO t VALUES (1, 'supersecret')", []).unwrap();
        }
        let config = ConnectionConfig::sqlite(temp_file.clone());
        let params = vec![serde_json::json!("supersecret")];
        let result = crate::engine::execute_sql(
            &config,
            "SELECT id FROM t WHERE secret = ?",
            &params,
            &Capabilities::default(),
        )
        .await;
        assert!(result.is_ok());
        let qr = result.unwrap();
        let col_json = serde_json::to_string(&qr.columns).unwrap();
        assert!(!col_json.contains("supersecret"), "param value must not appear in columns");
        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_write_still_rejected_with_params() {
        let config = ConnectionConfig::sqlite(":memory:".into());
        let params = vec![serde_json::json!(42), serde_json::json!("evil")];
        let caps = Capabilities::default();
        let result =
            crate::engine::execute_sql(&config, "INSERT INTO t VALUES (?, ?)", &params, &caps)
                .await;
        assert!(result.is_err(), "write must be rejected even with params");
        assert!(result.unwrap_err().message().contains("Plenum is read-only"));
    }
}
