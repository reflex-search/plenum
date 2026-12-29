//! `SQLite` offline parity with the live `MySQL` and `PostgreSQL` suites.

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

use plenum::engine::sqlite::SqliteEngine;
use plenum::engine::{IntrospectOperation, IntrospectResult, TableFields};
use plenum::{Capabilities, ConnectionConfig, DatabaseEngine, Deadline};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixture_path(tag: &str) -> PathBuf {
    let id = FIXTURE_COUNTER.fetch_add(1, Ordering::SeqCst);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("plenum_sqlite_parity_{tag}_{pid}_{id}.db"))
}

/// The logical dataset of `tests/live/seed`, in this engine's native types.
fn build_parity_fixture() -> PathBuf {
    use rusqlite::{Connection, OpenFlags};

    let path = fixture_path("fixture");
    let _ = std::fs::remove_file(&path);

    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    let conn = Connection::open_with_flags(&path, flags).expect("create fixture DB");

    conn.execute_batch("PRAGMA foreign_keys = ON").expect("enable FK checks");

    conn.execute_batch(
        "CREATE TABLE type_matrix (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            c_integer  INTEGER,
            c_real     REAL,
            c_numeric  NUMERIC,
            c_text     TEXT,
            c_blob     BLOB,
            c_null_col TEXT,
            c_date     TEXT,
            c_time     TEXT,
            c_datetime TEXT
        )",
    )
    .expect("create type_matrix");

    conn.execute(
        "INSERT INTO type_matrix
             (c_integer, c_real, c_numeric, c_text, c_blob,
              c_null_col, c_date, c_time, c_datetime)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        rusqlite::params![
            i64::MAX,
            2.123_456_789_012_345_f64,
            12_345_678.999_9_f64,
            "café résumé 🚀",
            b"\xDE\xAD\xBE\xEF".as_ref(),
            Option::<String>::None,
            "2024-01-15",
            "13:45:30",
            "2024-01-15 13:45:30",
        ],
    )
    .expect("insert type_matrix row 1");

    conn.execute(
        "INSERT INTO type_matrix
             (c_integer, c_real, c_numeric, c_text, c_blob,
              c_null_col, c_date, c_time, c_datetime)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        rusqlite::params![
            i64::MIN,
            -6.626_070_15_f64,
            -0.0001_f64,
            "plain ascii",
            b"\x00\x01\x02\x03".as_ref(),
            Option::<String>::None,
            "1999-12-31",
            "00:00:00",
            "1999-12-31 23:59:59",
        ],
    )
    .expect("insert type_matrix row 2");

    conn.execute(
        "INSERT INTO type_matrix
             (c_integer, c_real, c_numeric, c_text, c_blob,
              c_null_col, c_date, c_time, c_datetime)
         VALUES (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
        [],
    )
    .expect("insert type_matrix row 3");

    conn.execute_batch(
        "CREATE TABLE customers (
            id    INTEGER NOT NULL,
            name  TEXT    NOT NULL,
            email TEXT    NOT NULL,
            PRIMARY KEY (id)
        );
        CREATE UNIQUE INDEX uq_customers_email ON customers(email)",
    )
    .expect("create customers");

    conn.execute(
        "INSERT INTO customers (id, name, email) VALUES
            (1, 'Ada Lovelace',    'ada@example.com'),
            (2, 'Grace Hopper 🌟', 'grace@example.com'),
            (3, 'Annie Easley',    'annie@example.com')",
        [],
    )
    .expect("insert customers");

    conn.execute_batch(
        "CREATE TABLE orders (
            customer_id INTEGER NOT NULL,
            order_no    INTEGER NOT NULL,
            status      TEXT    NOT NULL DEFAULT 'pending',
            placed_at   TEXT    NOT NULL,
            PRIMARY KEY (customer_id, order_no),
            FOREIGN KEY (customer_id) REFERENCES customers(id)
        )",
    )
    .expect("create orders");

    conn.execute(
        "INSERT INTO orders (customer_id, order_no, status, placed_at) VALUES
            (1, 1, 'shipped',   '2024-02-01 09:00:00'),
            (1, 2, 'pending',   '2024-02-03 10:30:00'),
            (2, 1, 'cancelled', '2024-02-05 16:45:00')",
        [],
    )
    .expect("insert orders");

    conn.execute_batch(
        "CREATE TABLE order_items (
            customer_id INTEGER NOT NULL,
            order_no    INTEGER NOT NULL,
            line_no     INTEGER NOT NULL,
            sku         TEXT    NOT NULL,
            qty         INTEGER NOT NULL,
            unit_price  NUMERIC NOT NULL,
            PRIMARY KEY (customer_id, order_no, line_no),
            FOREIGN KEY (customer_id, order_no)
                REFERENCES orders(customer_id, order_no)
        );
        CREATE INDEX idx_order_items_sku ON order_items(sku)",
    )
    .expect("create order_items");

    conn.execute(
        "INSERT INTO order_items
             (customer_id, order_no, line_no, sku, qty, unit_price)
         VALUES
            (1, 1, 1, 'SKU-0001', 2, 19.99),
            (1, 1, 2, 'SKU-0002', 1, 5.00),
            (1, 2, 1, 'SKU-0003', 4, 2.50),
            (2, 1, 1, 'SKU-0001', 1, 19.99)",
        [],
    )
    .expect("insert order_items");

    conn.execute_batch(
        "CREATE TABLE bulk_rows (
            n     INTEGER NOT NULL,
            label TEXT    NOT NULL,
            PRIMARY KEY (n)
        )",
    )
    .expect("create bulk_rows");

    {
        let tx = conn.unchecked_transaction().expect("begin bulk_rows tx");
        let mut stmt = tx
            .prepare("INSERT INTO bulk_rows (n, label) VALUES (?, ?)")
            .expect("prepare bulk_rows insert");
        for i in 1_u32..=1500 {
            stmt.execute(rusqlite::params![i, format!("row-{i:04}")])
                .expect("insert bulk_rows row");
        }
        drop(stmt);
        tx.commit().expect("commit bulk_rows");
    }

    conn.execute_batch(
        "CREATE VIEW v_order_totals AS
         SELECT o.customer_id,
                o.order_no,
                o.status,
                SUM(i.qty * i.unit_price) AS total
         FROM orders o
         JOIN order_items i
           ON i.customer_id = o.customer_id
          AND i.order_no    = o.order_no
         GROUP BY o.customer_id, o.order_no, o.status",
    )
    .expect("create v_order_totals view");

    path
}

fn cleanup(path: &PathBuf) {
    let _ = std::fs::remove_file(path);
}

fn get_col<'a>(cols: &[String], row: &'a [serde_json::Value], name: &str) -> &'a serde_json::Value {
    let idx = cols
        .iter()
        .position(|c| c == name)
        .unwrap_or_else(|| panic!("column '{name}' not found in {cols:?}"));
    &row[idx]
}

#[tokio::test]
async fn parity_connect_valid_path() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok(), "validate_connection failed: {:?}", result.err());
    let info = result.unwrap();
    assert!(!info.database_version.is_empty(), "database_version must not be empty");
    assert!(info.server_info.contains("SQLite"), "server_info must mention SQLite");
    assert!(!info.connected_database.is_empty(), "connected_database must not be empty");
    cleanup(&path);
}

#[tokio::test]
async fn parity_connect_nonexistent_file() {
    let path = PathBuf::from("/nonexistent/plenum_parity_test.db");
    let config = ConnectionConfig::sqlite(path);
    let result = SqliteEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_err(), "expected connection failure for nonexistent path");
    let err = result.unwrap_err();
    assert_eq!(
        err.error_code(),
        "CONNECTION_FAILED",
        "nonexistent file must produce CONNECTION_FAILED, got: {}",
        err.error_code()
    );
}

#[tokio::test]
async fn only_internal_tables_are_hidden() {
    let (path, config) = seeded_db("prefix", "CREATE TABLE sqlite3data (id INTEGER PRIMARY KEY);");
    let operation = plenum::engine::IntrospectOperation::ListTables;
    let listed =
        plenum::engine::introspect(&config, &operation, None, None, Deadline::default()).await;
    let listed = serde_json::to_value(listed.expect("list tables")).expect("serialize");
    assert_eq!(listed["tables"], serde_json::json!(["sqlite3data"]));
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn composite_primary_key_columns_are_in_key_order() {
    let (path, config) =
        seeded_db("key_order", "CREATE TABLE t (a INTEGER, b INTEGER, PRIMARY KEY (b, a));");
    let operation = plenum::engine::IntrospectOperation::TableDetails {
        name: "t".to_string(),
        fields: plenum::engine::TableFields::default(),
    };
    let table =
        plenum::engine::introspect(&config, &operation, None, None, Deadline::default()).await;
    let table = serde_json::to_value(table.expect("table details")).expect("serialize");
    assert_eq!(table["table"]["primary_key"], serde_json::json!(["b", "a"]));
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn parity_introspect_list_tables() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok(), "ListTables failed: {:?}", result.err());
    let IntrospectResult::TableList { tables } = result.unwrap() else {
        panic!("Expected TableList variant");
    };
    for expected in &["type_matrix", "customers", "orders", "order_items", "bulk_rows"] {
        assert!(
            tables.iter().any(|t| t == expected),
            "table '{expected}' missing from ListTables result; got: {tables:?}"
        );
    }
    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_type_matrix_columns_and_affinity() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "type_matrix".to_string(),
            fields: TableFields::all(),
        },
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok(), "TableDetails(type_matrix) failed: {:?}", result.err());
    let IntrospectResult::TableDetails { table } = result.unwrap() else {
        panic!("Expected TableDetails variant");
    };

    assert_eq!(table.name, "type_matrix");

    let col_type: std::collections::HashMap<&str, &str> =
        table.columns.iter().map(|c| (c.name.as_str(), c.data_type.as_str())).collect();

    assert_eq!(col_type.get("c_integer").copied(), Some("INTEGER"));
    assert_eq!(col_type.get("c_real").copied(), Some("REAL"));
    assert_eq!(col_type.get("c_numeric").copied(), Some("NUMERIC"));
    assert_eq!(col_type.get("c_text").copied(), Some("TEXT"));
    assert_eq!(col_type.get("c_blob").copied(), Some("BLOB"));
    assert_eq!(col_type.get("c_date").copied(), Some("TEXT"));
    assert_eq!(col_type.get("c_datetime").copied(), Some("TEXT"));

    assert_eq!(
        table.primary_key.as_deref(),
        Some(["id".to_string()].as_slice()),
        "type_matrix PK must be [id]"
    );

    let null_col =
        table.columns.iter().find(|c| c.name == "c_null_col").expect("c_null_col column");
    assert!(null_col.nullable, "c_null_col must be nullable");

    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_customers_pk_and_unique_index() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "customers".to_string(),
            fields: TableFields::all(),
        },
        None,
        None,
        Deadline::default(),
    )
    .await
    .expect("TableDetails(customers) failed");
    let IntrospectResult::TableDetails { table } = result else { panic!("Expected TableDetails") };

    assert_eq!(
        table.primary_key.as_deref(),
        Some(["id".to_string()].as_slice()),
        "customers PK must be [id]"
    );

    let email_idx = table.indexes.iter().find(|i| i.columns.contains(&"email".to_string()));
    assert!(email_idx.is_some(), "expected a UNIQUE index on email; indexes: {:?}", table.indexes);
    assert!(email_idx.unwrap().unique, "email index must be unique");

    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_orders_composite_pk_and_fk() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "orders".to_string(),
            fields: TableFields::all(),
        },
        None,
        None,
        Deadline::default(),
    )
    .await
    .expect("TableDetails(orders) failed");
    let IntrospectResult::TableDetails { table } = result else { panic!("Expected TableDetails") };

    let pk = table.primary_key.as_ref().expect("orders must have a PK");
    assert!(
        pk.contains(&"customer_id".to_string()) && pk.contains(&"order_no".to_string()),
        "composite PK must include customer_id and order_no; got {pk:?}"
    );

    let fk = table
        .foreign_keys
        .iter()
        .find(|fk| fk.referenced_table == "customers")
        .expect("expected FK referencing customers");
    assert!(
        fk.columns.contains(&"customer_id".to_string()),
        "FK must include customer_id; got {:?}",
        fk.columns
    );

    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_order_items_composite_fk_and_index() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "order_items".to_string(),
            fields: TableFields::all(),
        },
        None,
        None,
        Deadline::default(),
    )
    .await
    .expect("TableDetails(order_items) failed");
    let IntrospectResult::TableDetails { table } = result else { panic!("Expected TableDetails") };

    let pk = table.primary_key.as_ref().expect("order_items must have a PK");
    assert_eq!(pk.len(), 3, "composite PK must have 3 columns; got {pk:?}");
    for col in &["customer_id", "order_no", "line_no"] {
        assert!(pk.contains(&(*col).to_string()), "composite PK must contain {col}");
    }

    let fk = table
        .foreign_keys
        .iter()
        .find(|fk| fk.referenced_table == "orders")
        .expect("expected composite FK referencing orders");
    assert_eq!(fk.columns.len(), 2, "composite FK must have 2 columns; got {:?}", fk.columns);

    assert!(
        table.indexes.iter().any(|i| i.columns.contains(&"sku".to_string())),
        "expected an index on sku; indexes: {:?}",
        table.indexes
    );

    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_list_views() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListViews,
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok(), "ListViews failed: {:?}", result.err());
    let IntrospectResult::ViewList { views } = result.unwrap() else {
        panic!("Expected ViewList variant");
    };
    assert!(
        views.contains(&"v_order_totals".to_string()),
        "v_order_totals missing from view list; got: {views:?}"
    );
    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_view_details() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ViewDetails { name: "v_order_totals".to_string() },
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok(), "ViewDetails failed: {:?}", result.err());
    let IntrospectResult::ViewDetails { view } = result.unwrap() else {
        panic!("Expected ViewDetails variant");
    };
    assert_eq!(view.name, "v_order_totals");
    assert!(view.definition.is_some(), "view definition must be present");
    assert!(
        view.definition.as_ref().unwrap().contains("order_items"),
        "view definition must reference order_items"
    );
    assert!(!view.columns.is_empty(), "view must report its columns");
    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_list_indexes_for_table() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListIndexes { table: Some("order_items".to_string()) },
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok(), "ListIndexes(order_items) failed: {:?}", result.err());
    let IntrospectResult::IndexList { indexes } = result.unwrap() else {
        panic!("Expected IndexList variant");
    };
    assert!(
        indexes.iter().any(|i| i.columns.contains(&"sku".to_string())),
        "expected sku index in ListIndexes result; got: {indexes:?}"
    );
    cleanup(&path);
}

#[tokio::test]
async fn parity_introspect_stable_json_shape() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());

    let r1 = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await
    .unwrap();
    let r2 = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await
    .unwrap();

    let j1 = serde_json::to_string(&r1).expect("serialize r1");
    let j2 = serde_json::to_string(&r2).expect("serialize r2");
    assert_eq!(j1, j2, "successive introspect results must be identical");

    cleanup(&path);
}

#[tokio::test]
async fn parity_query_select_type_matrix_numeric_null_blob() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let result = plenum::engine::execute_sql(
        &config,
        "SELECT c_integer, c_real, c_text, c_blob, c_null_col \
         FROM type_matrix ORDER BY id",
        &[],
        &caps,
    )
    .await;
    assert!(result.is_ok(), "SELECT type_matrix failed: {:?}", result.err());
    let qr = result.unwrap();
    assert_eq!(qr.rows.len(), 3, "expected 3 rows");
    assert!(qr.rows_affected.is_none(), "SELECT must not set rows_affected");

    let r1 = &qr.rows[0];
    assert!(get_col(&qr.columns, r1, "c_integer").is_number(), "c_integer must be a number");
    assert!(get_col(&qr.columns, r1, "c_real").is_number(), "c_real must be a number");
    let text = get_col(&qr.columns, r1, "c_text").as_str().expect("c_text must be string");
    assert!(text.contains('🚀'), "emoji must survive round-trip; got: {text:?}");
    assert!(get_col(&qr.columns, r1, "c_blob").is_string(), "BLOB must be base64-encoded string");
    assert!(get_col(&qr.columns, r1, "c_null_col").is_null(), "c_null_col must be JSON null");

    let r3 = &qr.rows[2];
    assert!(get_col(&qr.columns, r3, "c_integer").is_null(), "row-3 c_integer must be null");
    assert!(get_col(&qr.columns, r3, "c_real").is_null(), "row-3 c_real must be null");
    assert!(get_col(&qr.columns, r3, "c_text").is_null(), "row-3 c_text must be null");
    assert!(get_col(&qr.columns, r3, "c_blob").is_null(), "row-3 c_blob must be null");

    cleanup(&path);
}

#[tokio::test]
async fn parity_query_select_customers_emoji_survives() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let qr = plenum::engine::execute_sql(
        &config,
        "SELECT id, name FROM customers ORDER BY id",
        &[],
        &caps,
    )
    .await
    .expect("SELECT customers failed");
    assert_eq!(qr.rows.len(), 3);
    let name2 = get_col(&qr.columns, &qr.rows[1], "name").as_str().unwrap();
    assert!(name2.contains('🌟'), "emoji in customer name must survive; got: {name2:?}");
    cleanup(&path);
}

#[tokio::test]
async fn parity_query_select_view() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let result = plenum::engine::execute_sql(
        &config,
        "SELECT customer_id, order_no, total \
         FROM v_order_totals ORDER BY customer_id, order_no",
        &[],
        &caps,
    )
    .await;
    assert!(result.is_ok(), "SELECT from view failed: {:?}", result.err());
    assert!(!result.unwrap().rows.is_empty(), "v_order_totals must return rows");
    cleanup(&path);
}

#[tokio::test]
async fn parity_query_explain_select_allowed() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let result =
        plenum::engine::execute_sql(&config, "EXPLAIN SELECT * FROM customers", &[], &caps).await;
    assert!(result.is_ok(), "EXPLAIN SELECT must be allowed: {:?}", result.err());
    assert!(!result.unwrap().rows.is_empty(), "EXPLAIN must return opcode rows");
    cleanup(&path);
}

#[tokio::test]
async fn parity_query_explain_query_plan_allowed() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let result = plenum::engine::execute_sql(
        &config,
        "EXPLAIN QUERY PLAN SELECT * FROM customers WHERE id = 1",
        &[],
        &caps,
    )
    .await;
    assert!(result.is_ok(), "EXPLAIN QUERY PLAN must be allowed: {:?}", result.err());
    cleanup(&path);
}

#[tokio::test]
async fn parity_query_pragma_table_info_allowed() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let result =
        plenum::engine::execute_sql(&config, "PRAGMA table_info(customers)", &[], &caps).await;
    assert!(result.is_ok(), "PRAGMA table_info must be allowed: {:?}", result.err());
    let qr = result.unwrap();
    assert!(!qr.rows.is_empty(), "PRAGMA table_info must return column rows");
    cleanup(&path);
}

#[tokio::test]
async fn parity_query_pragma_index_list_allowed() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let result =
        plenum::engine::execute_sql(&config, "PRAGMA index_list(order_items)", &[], &caps).await;
    assert!(result.is_ok(), "PRAGMA index_list must be allowed: {:?}", result.err());
    cleanup(&path);
}

/// The engine itself may still reject the statement, e.g. `ROLLBACK` with no transaction.
async fn assert_not_capability_violation(config: &ConnectionConfig, sql: &str) {
    let result = plenum::engine::execute_sql(config, sql, &[], &Capabilities::default()).await;
    if let Err(ref err) = result {
        assert_ne!(
            err.error_code(),
            "CAPABILITY_VIOLATION",
            "'{sql}' must not be rejected as CAPABILITY_VIOLATION; got error_code={}",
            err.error_code()
        );
    }
}

#[tokio::test]
async fn parity_query_transaction_begin_not_capability_violation() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = plenum::engine::execute_sql(&config, "BEGIN", &[], &Capabilities::default()).await;
    assert!(
        result.is_ok(),
        "BEGIN must succeed on a read-only SQLite connection: {:?}",
        result.err()
    );
    cleanup(&path);
}

#[tokio::test]
async fn parity_query_transaction_control_not_capability_violations() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    assert_not_capability_violation(&config, "COMMIT").await;
    assert_not_capability_violation(&config, "ROLLBACK").await;
    assert_not_capability_violation(&config, "SAVEPOINT parity_sp").await;
    assert_not_capability_violation(&config, "RELEASE parity_sp").await;
    cleanup(&path);
}

async fn assert_capability_violation_and_state_unchanged(
    config: &ConnectionConfig,
    denied_sql: &str,
    verify_sql: &str,
    expected_rows: usize,
) {
    let caps = Capabilities::default();

    let err_result = plenum::engine::execute_sql(config, denied_sql, &[], &caps).await;
    assert!(err_result.is_err(), "expected an error for: {denied_sql}");
    let err = err_result.unwrap_err();
    assert_eq!(
        err.error_code(),
        "CAPABILITY_VIOLATION",
        "'{denied_sql}' must produce CAPABILITY_VIOLATION; got: {}",
        err.error_code()
    );

    let verify = plenum::engine::execute_sql(config, verify_sql, &[], &caps)
        .await
        .unwrap_or_else(|e| panic!("verify SELECT failed after denied write: {e:?}"));
    assert_eq!(
        verify.rows.len(),
        expected_rows,
        "DB state must be unchanged after denied '{denied_sql}': \
         expected {expected_rows} rows from '{verify_sql}'"
    );
}

#[tokio::test]
async fn parity_denied_insert_capability_violation() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    assert_capability_violation_and_state_unchanged(
        &config,
        "INSERT INTO customers (id, name, email) VALUES (99, 'Hacker', 'h@example.com')",
        "SELECT id FROM customers ORDER BY id",
        3,
    )
    .await;
    cleanup(&path);
}

#[tokio::test]
async fn parity_denied_update_capability_violation() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    assert_capability_violation_and_state_unchanged(
        &config,
        "UPDATE customers SET name = 'Hacker' WHERE id = 1",
        "SELECT name FROM customers WHERE id = 1",
        1,
    )
    .await;
    let qr = plenum::engine::execute_sql(
        &config,
        "SELECT name FROM customers WHERE id = 1",
        &[],
        &Capabilities::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        qr.rows[0][0].as_str(),
        Some("Ada Lovelace"),
        "UPDATE must not have mutated the row"
    );
    cleanup(&path);
}

#[tokio::test]
async fn parity_denied_delete_capability_violation() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    assert_capability_violation_and_state_unchanged(
        &config,
        "DELETE FROM customers WHERE id = 1",
        "SELECT id FROM customers ORDER BY id",
        3,
    )
    .await;
    cleanup(&path);
}

#[tokio::test]
async fn parity_denied_create_capability_violation() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    assert_capability_violation_and_state_unchanged(
        &config,
        "CREATE TABLE hacker (id INTEGER PRIMARY KEY)",
        "SELECT name FROM sqlite_master WHERE type='table' AND name='hacker'",
        0,
    )
    .await;
    cleanup(&path);
}

#[tokio::test]
async fn parity_denied_drop_capability_violation() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    assert_capability_violation_and_state_unchanged(
        &config,
        "DROP TABLE customers",
        "SELECT id FROM customers ORDER BY id",
        3,
    )
    .await;
    cleanup(&path);
}

#[tokio::test]
async fn parity_denied_alter_capability_violation() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    assert_capability_violation_and_state_unchanged(
        &config,
        "ALTER TABLE customers ADD COLUMN phone TEXT",
        "SELECT id FROM customers ORDER BY id",
        3,
    )
    .await;
    cleanup(&path);
}

#[tokio::test]
async fn parity_safety_max_rows_truncates_bulk_table() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities { max_rows: Some(100), ..Capabilities::default() };
    let qr = plenum::engine::execute_sql(
        &config,
        "SELECT n, label FROM bulk_rows ORDER BY n",
        &[],
        &caps,
    )
    .await
    .expect("SELECT bulk_rows failed");
    assert_eq!(qr.rows.len(), 100, "max_rows=100 must limit result to 100 rows");
    assert!(qr.rows_truncated, "rows_truncated must be true when max_rows fires");
    assert_eq!(qr.rows[0][0], serde_json::json!(1), "first row must be n=1");
    cleanup(&path);
}

#[tokio::test]
async fn parity_safety_rows_returned_matches_max_rows() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities { max_rows: Some(50), ..Capabilities::default() };
    let qr = plenum::engine::execute_sql(&config, "SELECT n FROM bulk_rows ORDER BY n", &[], &caps)
        .await
        .expect("SELECT bulk_rows failed");
    assert_eq!(qr.rows.len(), 50, "rows returned must equal max_rows when truncated");
    assert!(qr.rows_truncated, "rows_truncated must be set");
    cleanup(&path);
}

#[tokio::test]
async fn parity_safety_no_truncation_when_under_max_rows() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities { max_rows: Some(5000), ..Capabilities::default() };
    let qr = plenum::engine::execute_sql(&config, "SELECT n FROM bulk_rows ORDER BY n", &[], &caps)
        .await
        .expect("SELECT bulk_rows failed");
    assert_eq!(qr.rows.len(), 1500, "all 1500 rows must be returned when max_rows=5000");
    assert!(!qr.rows_truncated, "rows_truncated must be false when not truncated");
    cleanup(&path);
}

#[tokio::test]
async fn parity_safety_timeout_ms_completes_fast_query() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities { deadline: Deadline::after(Some(5000)), ..Capabilities::default() };
    let result =
        plenum::engine::execute_sql(&config, "SELECT count(*) FROM customers", &[], &caps).await;
    assert!(result.is_ok(), "fast query must complete within 5 s timeout: {:?}", result.err());
    cleanup(&path);
}

#[tokio::test]
async fn parity_safety_timeout_ms_interrupts_long_query() {
    let config = ConnectionConfig::sqlite(":memory:".into());
    let caps = Capabilities { deadline: Deadline::after(Some(1)), ..Capabilities::default() };
    let sql = "WITH RECURSIVE cnt(x) AS \
               (VALUES(1) UNION ALL SELECT x+1 FROM cnt WHERE x < 1000000000) \
               SELECT count(*) FROM cnt";
    let result = plenum::engine::execute_sql(&config, sql, &[], &caps).await;
    assert!(result.is_err(), "long-running query must be interrupted by timeout");
    assert_eq!(
        result.unwrap_err().error_code(),
        "QUERY_TIMEOUT",
        "interrupted query must surface as QUERY_TIMEOUT"
    );
}

#[tokio::test]
async fn parity_envelope_query_result_json_shape() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let qr = plenum::engine::execute_sql(
        &config,
        "SELECT id, name FROM customers ORDER BY id LIMIT 1",
        &[],
        &caps,
    )
    .await
    .expect("SELECT customers failed");

    let json = serde_json::to_value(&qr).expect("QueryResult must serialize to JSON");
    assert!(
        json.get("columns").is_some_and(serde_json::Value::is_array),
        "must have 'columns' array"
    );
    assert!(json.get("rows").is_some_and(serde_json::Value::is_array), "must have 'rows' array");
    assert!(json.get("execution_ms").is_some(), "must have 'execution_ms'");
    assert!(json.get("rows_affected").is_none(), "SELECT must not have 'rows_affected'");
    cleanup(&path);
}

#[tokio::test]
async fn parity_envelope_introspect_result_json_shape() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await
    .expect("ListTables failed");

    let json = serde_json::to_value(&result).expect("IntrospectResult must serialize to JSON");
    assert!(json.get("type").is_some(), "IntrospectResult must have 'type' tag");
    assert!(
        json.get("tables").is_some_and(serde_json::Value::is_array),
        "TableList must have 'tables' array"
    );
    cleanup(&path);
}

#[tokio::test]
async fn parity_envelope_deterministic_excluding_execution_ms() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let caps = Capabilities::default();
    let sql = "SELECT id, name, email FROM customers ORDER BY id";

    let r1 = plenum::engine::execute_sql(&config, sql, &[], &caps).await.expect("execute 1");
    let r2 = plenum::engine::execute_sql(&config, sql, &[], &caps).await.expect("execute 2");

    assert_eq!(r1.columns, r2.columns, "columns must be identical");
    assert_eq!(r1.rows, r2.rows, "rows must be identical");
    assert_eq!(r1.rows_truncated, r2.rows_truncated, "rows_truncated must be identical");
    cleanup(&path);
}

#[tokio::test]
async fn parity_envelope_error_has_code_and_message() {
    let config = ConnectionConfig::sqlite(PathBuf::from("/does/not/exist.db"));
    let err = SqliteEngine::validate_connection(&config, Deadline::default()).await.unwrap_err();
    assert!(!err.error_code().is_empty(), "error must have a non-empty error_code");
    assert!(!err.message().is_empty(), "error must have a non-empty message");
}

fn seeded_db(tag: &str, seed: &str) -> (PathBuf, ConnectionConfig) {
    let path = fixture_path(tag);
    rusqlite::Connection::open(&path)
        .expect("create fixture DB")
        .execute_batch(seed)
        .expect("seed fixture DB");
    let config = ConnectionConfig::sqlite(path.clone());
    (path, config)
}

async fn table_details(config: &ConnectionConfig, name: &str) -> plenum::TableInfo {
    let operation =
        IntrospectOperation::TableDetails { name: name.to_string(), fields: TableFields::all() };
    let IntrospectResult::TableDetails { table } =
        SqliteEngine::introspect(config, &operation, None, None, Deadline::default())
            .await
            .expect("TableDetails")
    else {
        panic!("Expected TableDetails variant");
    };
    table
}

async fn list_indexes(config: &ConnectionConfig, table: Option<&str>) -> Vec<plenum::IndexSummary> {
    let operation = IntrospectOperation::ListIndexes { table: table.map(ToString::to_string) };
    let IntrospectResult::IndexList { indexes } =
        SqliteEngine::introspect(config, &operation, None, None, Deadline::default())
            .await
            .expect("ListIndexes")
    else {
        panic!("Expected IndexList variant");
    };
    indexes
}

const HOSTILE_NAMES: [&str; 5] =
    ["order", "two words", "it's", "say \"hi\"", "x); SELECT 1; -- \"' ]`"];

#[tokio::test]
async fn introspect_quotes_hostile_table_index_and_view_names() {
    for name in HOSTILE_NAMES {
        let quoted = name.replace('"', "\"\"");
        let (path, config) = seeded_db(
            "hostile",
            &format!(
                "CREATE TABLE \"{quoted}\" (id INTEGER PRIMARY KEY, parent INTEGER
                     REFERENCES \"{quoted}\"(id));
                 CREATE UNIQUE INDEX \"ix {quoted}\" ON \"{quoted}\"(parent);
                 CREATE VIEW \"v {quoted}\" AS SELECT id FROM \"{quoted}\";"
            ),
        );

        let table = table_details(&config, name).await;
        assert_eq!(table.columns.len(), 2, "table {name}");
        assert_eq!(table.primary_key, Some(vec!["id".to_string()]), "table {name}");
        assert_eq!(table.foreign_keys[0].referenced_table, name);
        assert_eq!(table.indexes[0].name, format!("ix {name}"));
        assert_eq!(table.indexes[0].columns, ["parent"]);

        let indexes = list_indexes(&config, Some(name)).await;
        assert_eq!(indexes.len(), 1, "table {name}");
        assert_eq!(indexes[0].columns, ["parent"]);
        assert!(indexes[0].unique);

        let operation = IntrospectOperation::ViewDetails { name: format!("v {name}") };
        let IntrospectResult::ViewDetails { view } =
            SqliteEngine::introspect(&config, &operation, None, None, Deadline::default())
                .await
                .expect("ViewDetails")
        else {
            panic!("Expected ViewDetails variant");
        };
        assert_eq!(view.columns[0].name, "id");
        cleanup(&path);
    }
}

#[tokio::test]
async fn index_table_filter_is_data_not_sql() {
    let (path, config) =
        seeded_db("filter", "CREATE TABLE t (a INTEGER); CREATE INDEX ix_a ON t(a);");
    assert!(list_indexes(&config, Some("x' OR '1'='1")).await.is_empty());
    cleanup(&path);
}

#[tokio::test]
async fn foreign_key_without_referenced_columns_reports_the_parent_primary_key() {
    let (path, config) = seeded_db(
        "implicit_fk",
        "CREATE TABLE parent (b INTEGER, a INTEGER, PRIMARY KEY (a, b));
         CREATE TABLE child (x INTEGER, y INTEGER, FOREIGN KEY (x, y) REFERENCES parent);",
    );
    let table = table_details(&config, "child").await;
    assert_eq!(table.foreign_keys.len(), 1);
    assert_eq!(table.foreign_keys[0].columns, ["x", "y"]);
    assert_eq!(table.foreign_keys[0].referenced_columns, ["a", "b"]);
    cleanup(&path);
}

#[tokio::test]
async fn foreign_keys_are_listed_in_constraint_order() {
    let columns = (0..12).map(|i| format!("c{i} INTEGER REFERENCES p(id)")).collect::<Vec<_>>();
    let (path, config) = seeded_db(
        "fk_order",
        &format!(
            "CREATE TABLE p (id INTEGER PRIMARY KEY); CREATE TABLE t ({});",
            columns.join(", ")
        ),
    );
    let names: Vec<String> =
        table_details(&config, "t").await.foreign_keys.into_iter().map(|fk| fk.name).collect();
    let expected: Vec<String> = (0..12).map(|i| format!("fk_t_{i}")).collect();
    assert_eq!(names, expected);
    cleanup(&path);
}

/// `UNIQUE (a, lower(b))` without its second part would say that `a` alone is unique.
#[tokio::test]
async fn expression_index_lists_each_part_in_its_position() {
    let (path, config) = seeded_db(
        "expr_index",
        "CREATE TABLE \"t (x, y)\" (a TEXT, b TEXT);
         CREATE UNIQUE INDEX \"ix (a)\" ON \"t (x, y)\" -- ON t (none)
             (a DESC, coalesce(b, ',)') COLLATE NOCASE, b, (a || b)) WHERE lower(b) <> 'x, (y';",
    );
    let expected = ["a", "coalesce(b, ',)') COLLATE NOCASE", "b", "(a || b)"];
    let index = &table_details(&config, "t (x, y)").await.indexes[0];
    assert_eq!(index.columns, expected);
    assert!(index.unique && index.partial);
    assert_eq!(list_indexes(&config, None).await[0].columns, expected);
    cleanup(&path);
}

/// A view left behind by a dropped table has no columns to report. Leaving it out would hide it.
#[tokio::test]
async fn describe_schema_names_the_view_it_cannot_describe() {
    let (path, config) = seeded_db(
        "broken_view",
        "CREATE TABLE kept (a INTEGER); CREATE TABLE gone (a INTEGER);
         CREATE VIEW v_fine AS SELECT a FROM kept; CREATE VIEW v_broken AS SELECT a FROM gone;
         DROP TABLE gone;",
    );
    for operation in [
        IntrospectOperation::DescribeSchema,
        IntrospectOperation::ViewDetails { name: "v_broken".to_string() },
    ] {
        let result =
            SqliteEngine::introspect(&config, &operation, None, None, Deadline::default()).await;
        let error = result.expect_err("the view cannot be described");
        assert_eq!(error.error_code(), "ENGINE_ERROR");
        let message = error.message();
        assert!(message.contains("'v_broken'") && message.contains("main.gone"), "{message}");
    }
    let IntrospectResult::ViewList { views } = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::ListViews,
        None,
        None,
        Deadline::default(),
    )
    .await
    .expect("ListViews") else {
        panic!("Expected ViewList variant");
    };
    assert_eq!(views, ["v_broken", "v_fine"]);
    cleanup(&path);
}

/// `pragma_table_info` leaves generated columns out, and no pragma reports a check.
#[tokio::test]
async fn checks_and_generated_columns_are_read_from_the_table_text() {
    let (path, config) = seeded_db(
        "definition",
        "CREATE TABLE t (id INTEGER PRIMARY KEY, a INT DEFAULT 1 CHECK (a > 0),
             b INT AS (a * 2) STORED, c TEXT GENERATED ALWAYS AS ('x' || a), d TEXT,
             CONSTRAINT short CHECK (length(d) < 9));
         CREATE TABLE unquoted_\u{1f600} (a INT);
         CREATE VIRTUAL TABLE docs USING fts5(body, tokenize = 'porter');",
    );
    let table = table_details(&config, "t").await;
    let columns: Vec<_> = table
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.default.as_deref(), c.generated.as_deref()))
        .collect();
    assert_eq!(
        columns,
        [
            ("id", None, None),
            ("a", Some("1"), None),
            ("b", None, Some("a * 2")),
            ("c", None, Some("'x' || a")),
            ("d", None, None),
        ]
    );
    let checks: Vec<_> = table
        .check_constraints
        .iter()
        .map(|check| (check.name.as_str(), check.expression.as_str()))
        .collect();
    assert_eq!(checks, [("check_t_0", "a > 0"), ("short", "length(d) < 9")]);

    assert_eq!(table_details(&config, "unquoted_\u{1f600}").await.columns.len(), 1);
    assert_eq!(table_details(&config, "docs").await.columns[0].name, "body");

    for (columns, check_constraints) in [(true, false), (false, true), (false, false)] {
        let fields = TableFields { columns, check_constraints, ..TableFields::all() };
        let operation = IntrospectOperation::TableDetails { name: "t".to_string(), fields };
        let IntrospectResult::TableDetails { table } =
            SqliteEngine::introspect(&config, &operation, None, None, Deadline::default())
                .await
                .expect("TableDetails")
        else {
            panic!("Expected TableDetails variant");
        };
        let generated = table.columns.iter().filter(|column| column.generated.is_some()).count();
        assert_eq!(generated, if columns { 2 } else { 0 });
        assert_eq!(table.check_constraints.len(), if check_constraints { 2 } else { 0 });
    }
    cleanup(&path);
}

#[tokio::test]
async fn a_partial_index_says_so() {
    let (path, config) = seeded_db(
        "partial",
        "CREATE TABLE t (a TEXT, gone INT);
         CREATE UNIQUE INDEX ix_live ON t(a) WHERE gone IS NULL; CREATE INDEX ix_whole ON t(a);",
    );
    let listed = list_indexes(&config, None).await;
    assert_eq!(listed.iter().map(|i| i.partial).collect::<Vec<_>>(), [true, false]);
    let mut detailed = table_details(&config, "t").await.indexes;
    detailed.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(detailed.iter().map(|i| i.partial).collect::<Vec<_>>(), [true, false]);
    cleanup(&path);
}

#[tokio::test]
async fn describe_schema_holds_every_table_and_view_in_full() {
    let path = build_parity_fixture();
    let config = ConnectionConfig::sqlite(path.clone());
    let result = SqliteEngine::introspect(
        &config,
        &IntrospectOperation::DescribeSchema,
        None,
        None,
        Deadline::default(),
    )
    .await;
    let IntrospectResult::SchemaDetails { tables, views } = result.expect("DescribeSchema") else {
        panic!("Expected SchemaDetails variant");
    };
    let names: Vec<_> = tables.iter().map(|table| table.name.as_str()).collect();
    assert_eq!(names, ["bulk_rows", "customers", "order_items", "orders", "type_matrix"]);
    for table in tables {
        let one = serde_json::to_value(table_details(&config, &table.name).await);
        assert_eq!(serde_json::to_value(table).expect("table"), one.expect("table"));
    }
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "v_order_totals");
    assert!(
        views[0].definition.is_some() && !views[0].materialized && !views[0].columns.is_empty()
    );
    cleanup(&path);
}

#[tokio::test]
async fn max_rows_stops_reading_an_endless_result() {
    let config = ConnectionConfig::sqlite(":memory:".into());
    let caps = Capabilities {
        max_rows: Some(3),
        deadline: Deadline::after(Some(3_000)),
        ..Capabilities::default()
    };
    let sql = "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x + 1 FROM n) SELECT x FROM n";
    let result = plenum::engine::execute_sql(&config, sql, &[], &caps).await.expect("query");
    assert_eq!(result.rows.len(), 3);
    assert!(result.rows_truncated);
    assert!(result.execution_ms < 2_000, "read until the timeout: {} ms", result.execution_ms);
}

#[tokio::test]
async fn huge_timeout_does_not_panic() {
    let config = ConnectionConfig::sqlite(":memory:".into());
    let caps =
        Capabilities { deadline: Deadline::after(Some(u64::MAX)), ..Capabilities::default() };
    let result = plenum::engine::execute_sql(&config, "SELECT 1", &[], &caps).await;
    assert_eq!(result.expect("query").rows.len(), 1);
}

#[tokio::test]
async fn automatic_constraint_indexes_are_not_listed() {
    let (path, config) = seeded_db(
        "auto_index",
        "CREATE TABLE t (a TEXT PRIMARY KEY, b TEXT UNIQUE); CREATE INDEX ix_b ON t(b);",
    );
    let listed: Vec<String> =
        list_indexes(&config, Some("t")).await.into_iter().map(|index| index.name).collect();
    let detailed: Vec<String> =
        table_details(&config, "t").await.indexes.into_iter().map(|index| index.name).collect();
    assert_eq!(listed, ["ix_b"]);
    assert_eq!(detailed, ["ix_b"]);
    cleanup(&path);
}

#[test]
fn a_timeout_is_never_lost_even_when_it_fires_before_the_statement_starts() {
    let sql =
        "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n";
    for timeout_ms in [0, 1].repeat(50) {
        let (done, outcome) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let config = ConnectionConfig::sqlite(":memory:".into());
            let caps = Capabilities {
                deadline: Deadline::after(Some(timeout_ms)),
                ..Capabilities::default()
            };
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let _ =
                done.send(runtime.block_on(plenum::engine::execute_sql(&config, sql, &[], &caps)));
        });
        let result = outcome
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|e| panic!("timeout of {timeout_ms} ms was lost: {e}"));
        assert_eq!(result.expect_err("endless query").error_code(), "QUERY_TIMEOUT");
    }
}

/// Another process holds the lock for as long as it likes, and the driver by itself waits 5 seconds.
#[tokio::test]
async fn introspection_waits_for_a_lock_only_until_the_deadline() {
    let (path, config) = seeded_db("locked", "CREATE TABLE t (id INTEGER);");
    let writer = rusqlite::Connection::open(&path).expect("open");
    writer.execute_batch("BEGIN EXCLUSIVE").expect("lock");
    let introspect = |timeout_ms| {
        let deadline = Deadline::after(Some(timeout_ms));
        SqliteEngine::introspect(&config, &IntrospectOperation::ListTables, None, None, deadline)
    };
    let error = introspect(200).await.expect_err("locked");
    assert_eq!(error.error_code(), "QUERY_TIMEOUT", "{error}");
    assert!(error.message().contains("200ms"), "{error}");
    writer.execute_batch("ROLLBACK").expect("unlock");
    assert!(introspect(60_000).await.is_ok());
    cleanup(&path);
}
