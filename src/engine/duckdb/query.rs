//! Execution of a checked statement.

use duckdb::{params_from_iter, Connection, Statement};

use super::values;
use crate::engine::{Capabilities, QueryResult};
use crate::error::{PlenumError, Result};

pub(super) fn run(
    conn: &Connection,
    query: &str,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let mut stmt = conn.prepare(query).map_err(query_error("prepare query"))?;
    let params = params.iter().map(values::from_json).collect::<Result<Vec<_>>>()?;
    let mut cursor = stmt.query(params_from_iter(params)).map_err(query_error("execute query"))?;
    let columns = cursor.as_ref().map(Statement::column_names).unwrap_or_default();

    let mut to_skip = caps.offset.unwrap_or(0);
    let mut rows = Vec::new();
    let mut rows_truncated = false;
    while let Some(row) = cursor.next().map_err(query_error("fetch row"))? {
        if to_skip > 0 {
            to_skip -= 1;
            continue;
        }
        if caps.max_rows.is_some_and(|max| rows.len() >= max) {
            rows_truncated = true;
            break;
        }
        let values = (0..columns.len()).map(|idx| {
            let value = row.get_ref(idx).map_err(query_error("read column"))?;
            values::to_json(&value.to_owned())
        });
        rows.push(values.collect::<Result<Vec<_>>>()?);
    }

    Ok(QueryResult { columns, rows, rows_truncated, ..QueryResult::default() })
}

pub(super) fn query_error(action: &str) -> impl FnOnce(duckdb::Error) -> PlenumError + '_ {
    move |e| {
        if is_interrupt(&e) {
            PlenumError::query_timeout("Query interrupted by DuckDB server-side timeout")
        } else {
            PlenumError::query_failed(format!("Failed to {action}: {e}"))
        }
    }
}

/// The driver gives every engine error the same code; only the message prefix tells them apart.
fn is_interrupt(e: &duckdb::Error) -> bool {
    matches!(e, duckdb::Error::DuckDBFailure(_, Some(message))
        if message.starts_with("INTERRUPT Error"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::duckdb::tests::fixture_path;
    use crate::engine::{ConnectionConfig, ExplainFormat};

    #[tokio::test]
    async fn test_execute_select_query() {
        let temp_file = fixture_path("select");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);
                 INSERT INTO users VALUES (1, 'Alice')",
            )
            .expect("seed");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let caps = Capabilities::default();
        let result = crate::engine::execute_sql(&config, "SELECT * FROM users", &[], &caps).await;
        assert!(result.is_ok(), "select failed: {:?}", result.err());

        let query_result = result.unwrap();
        assert_eq!(query_result.columns, vec!["id".to_string(), "name".to_string()]);
        assert_eq!(query_result.rows.len(), 1);
        assert_eq!(query_result.rows[0][1], serde_json::json!("Alice"));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_insert_rejected() {
        let config = ConnectionConfig::duckdb(":memory:".into());
        let caps = Capabilities::default();
        let result =
            crate::engine::execute_sql(&config, "INSERT INTO users VALUES (1, 'Bob')", &[], &caps)
                .await;

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.error_code(), "CAPABILITY_VIOLATION");
        assert!(err.message().contains("Plenum is read-only"));
    }

    #[tokio::test]
    async fn test_execute_ddl_rejected() {
        let config = ConnectionConfig::duckdb(":memory:".into());
        let caps = Capabilities::default();
        for sql in [
            "CREATE TABLE t (id INTEGER)",
            "DROP TABLE t",
            "ALTER TABLE t ADD COLUMN c INTEGER",
            "UPDATE t SET id = 2",
            "DELETE FROM t",
            "ATTACH ':memory:' AS other",
            "COPY t TO 'out.csv'",
        ] {
            let result = crate::engine::execute_sql(&config, sql, &[], &caps).await;
            assert!(result.is_err(), "expected rejection for: {sql}");
            assert_eq!(result.unwrap_err().error_code(), "CAPABILITY_VIOLATION", "sql: {sql}");
        }
    }

    #[tokio::test]
    async fn test_execute_max_rows_limit() {
        let temp_file = fixture_path("maxrows");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch("CREATE TABLE nums AS SELECT range AS n FROM range(10)")
                .expect("seed");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let caps = Capabilities { max_rows: Some(5), ..Capabilities::default() };
        let result =
            crate::engine::execute_sql(&config, "SELECT * FROM nums ORDER BY n", &[], &caps).await;

        assert!(result.is_ok(), "query failed: {:?}", result.err());
        let query_result = result.unwrap();
        assert_eq!(query_result.rows.len(), 5);
        assert!(query_result.rows_truncated);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_offset_pagination() {
        let temp_file = fixture_path("offset");
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch("CREATE TABLE nums AS SELECT range AS n FROM range(10)").unwrap();
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let caps = Capabilities { max_rows: Some(3), offset: Some(4), ..Capabilities::default() };
        let result =
            crate::engine::execute_sql(&config, "SELECT n FROM nums ORDER BY n", &[], &caps).await;
        let qr = result.expect("query failed");
        assert_eq!(qr.rows.len(), 3);
        assert_eq!(qr.rows[0][0], serde_json::json!(4));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_all_data_types() {
        let temp_file = fixture_path("types");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch(
                "CREATE TABLE test_types (
                    c_bool BOOLEAN,
                    c_int INTEGER,
                    c_bigint BIGINT,
                    c_hugeint HUGEINT,
                    c_double DOUBLE,
                    c_decimal DECIMAL(18,4),
                    c_text VARCHAR,
                    c_blob BLOB,
                    c_date DATE,
                    c_time TIME,
                    c_timestamp TIMESTAMP,
                    c_list INTEGER[],
                    c_struct STRUCT(a INTEGER, b VARCHAR),
                    c_null VARCHAR
                );
                INSERT INTO test_types VALUES (
                    TRUE,
                    42,
                    9223372036854775807,
                    170141183460469231731687303715884105727,
                    3.5,
                    12345.6789,
                    'café résumé 🚀',
                    '\\xDE\\xAD\\xBE\\xEF'::BLOB,
                    DATE '2024-01-15',
                    TIME '13:45:30',
                    TIMESTAMP '2024-01-15 13:45:30',
                    [1, 2, 3],
                    {a: 7, b: 'x'},
                    NULL
                )",
            )
            .expect("seed");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let caps = Capabilities::default();
        let result =
            crate::engine::execute_sql(&config, "SELECT * FROM test_types", &[], &caps).await;

        assert!(result.is_ok(), "query failed: {:?}", result.err());
        let qr = result.unwrap();
        assert_eq!(qr.rows.len(), 1);
        let row = &qr.rows[0];

        assert_eq!(row[0], serde_json::json!(true));
        assert_eq!(row[1], serde_json::json!(42));
        assert_eq!(row[2], serde_json::json!(9_223_372_036_854_775_807_i64));
        assert_eq!(row[3], serde_json::json!("170141183460469231731687303715884105727"));
        assert_eq!(row[4], serde_json::json!(3.5));
        assert_eq!(row[5], serde_json::json!("12345.6789"));
        assert_eq!(row[6], serde_json::json!("café résumé 🚀"));
        assert_eq!(row[7], serde_json::json!("3q2+7w=="));
        assert_eq!(row[8], serde_json::json!("2024-01-15"));
        assert!(row[9].as_str().unwrap().starts_with("13:45:30"));
        assert!(row[10].as_str().unwrap().starts_with("2024-01-15 13:45:30"));
        assert_eq!(row[11], serde_json::json!([1, 2, 3]));
        assert_eq!(row[12], serde_json::json!({"a": 7, "b": "x"}));
        assert_eq!(row[13], serde_json::Value::Null);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_uhugeint_max_value() {
        let temp_file = fixture_path("uhugeint");
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch(
                "CREATE TABLE big (v UHUGEINT);
                 INSERT INTO big VALUES (340282366920938463463374607431768211455)",
            )
            .expect("seed");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let caps = Capabilities::default();
        let qr = crate::engine::execute_sql(&config, "SELECT v FROM big", &[], &caps)
            .await
            .expect("query failed");
        assert_eq!(qr.rows[0][0], serde_json::json!("340282366920938463463374607431768211455"));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_server_side_timeout_interrupt() {
        let config = ConnectionConfig::duckdb(":memory:".into());
        let caps = Capabilities { timeout_ms: Some(50), ..Capabilities::default() };
        let sql = "SELECT max(a.range * b.range + a.range) \
                   FROM range(200000) a, range(200000) b";

        let result = crate::engine::execute_sql(&config, sql, &[], &caps).await;

        assert!(result.is_err(), "Expected a timeout error but got Ok");
        let err = result.unwrap_err();
        assert_eq!(
            err.error_code(),
            "QUERY_TIMEOUT",
            "Expected QUERY_TIMEOUT, got {}: {}",
            err.error_code(),
            err.message()
        );
    }

    #[tokio::test]
    async fn test_execute_structured_explain() {
        let temp_file = fixture_path("explain");
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch("CREATE TABLE t AS SELECT range AS n FROM range(100)").unwrap();
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let caps = Capabilities {
            explain_format: Some(ExplainFormat::Structured),
            ..Capabilities::default()
        };
        let result =
            crate::engine::execute_sql(&config, "EXPLAIN SELECT * FROM t WHERE n > 5", &[], &caps)
                .await;
        assert!(result.is_ok(), "structured explain failed: {:?}", result.err());
        let qr = result.unwrap();
        let plan = qr.plan.expect("plan missing");
        assert_eq!(plan.node_type, "QUERY PLAN");
        assert!(!plan.children.is_empty(), "plan should have children");

        let result = crate::engine::execute_sql(&config, "SELECT 1", &[], &caps).await;
        assert!(result.is_err());

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_native_explain_passthrough() {
        let config = ConnectionConfig::duckdb(":memory:".into());
        let caps = Capabilities::default();
        let result = crate::engine::execute_sql(&config, "EXPLAIN SELECT 1", &[], &caps).await;
        assert!(result.is_ok(), "native explain failed: {:?}", result.err());
        let qr = result.unwrap();
        assert!(qr.plan.is_none());
        assert_ne!(qr.rows.len(), 0);
    }

    #[tokio::test]
    async fn test_execute_bound_params() {
        let temp_file = fixture_path("params");
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch(
                "CREATE TABLE t (id INTEGER, name TEXT, score DOUBLE);
                 INSERT INTO t VALUES (1, 'alice', 9.5), (2, 'bob', 7.0), (3, 'charlie', 8.2)",
            )
            .unwrap();
        }
        let config = ConnectionConfig::duckdb(temp_file.clone());

        let params = vec![serde_json::json!(1)];
        let qr = crate::engine::execute_sql(
            &config,
            "SELECT name FROM t WHERE id = ?",
            &params,
            &Capabilities::default(),
        )
        .await
        .expect("bound integer param");
        assert_eq!(qr.rows.len(), 1);
        assert_eq!(qr.rows[0][0], serde_json::json!("alice"));

        let params = vec![serde_json::json!("bob")];
        let qr = crate::engine::execute_sql(
            &config,
            "SELECT id FROM t WHERE name = ?",
            &params,
            &Capabilities::default(),
        )
        .await
        .expect("bound text param");
        assert_eq!(qr.rows.len(), 1);
        assert_eq!(qr.rows[0][0], serde_json::json!(2));

        let params = vec![serde_json::json!(7.5), serde_json::json!(9.0)];
        let qr = crate::engine::execute_sql(
            &config,
            "SELECT name FROM t WHERE score >= ? AND score <= ? ORDER BY score",
            &params,
            &Capabilities::default(),
        )
        .await
        .expect("multiple bound params");
        assert_eq!(qr.rows.len(), 1);
        assert_eq!(qr.rows[0][0], serde_json::json!("charlie"));

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_execute_write_still_rejected_with_params() {
        let config = ConnectionConfig::duckdb(":memory:".into());
        let params = vec![serde_json::json!(42), serde_json::json!("evil")];
        let caps = Capabilities::default();
        let result =
            crate::engine::execute_sql(&config, "INSERT INTO t VALUES (?, ?)", &params, &caps)
                .await;
        assert!(result.is_err(), "write must be rejected even with params");
        assert!(result.unwrap_err().message().contains("Plenum is read-only"));
    }

    #[tokio::test]
    async fn test_execute_show_describe_summarize_allowed() {
        let temp_file = fixture_path("show");
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch("CREATE TABLE t AS SELECT range AS n FROM range(10)").unwrap();
        }
        let config = ConnectionConfig::duckdb(temp_file.clone());
        let caps = Capabilities::default();

        for sql in ["SHOW TABLES", "DESCRIBE t", "SUMMARIZE t", "PRAGMA table_info('t')"] {
            let result = crate::engine::execute_sql(&config, sql, &[], &caps).await;
            assert!(result.is_ok(), "expected {sql} to be allowed: {:?}", result.err());
        }

        let _ = std::fs::remove_file(&temp_file);
    }
}
