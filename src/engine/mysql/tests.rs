use mysql_async::consts::ColumnType;
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Value};

use super::access::{read_grant, Grant};
use super::connect::{self, build_options};
use super::explain::{normalize_query_block, normalize_table};
use super::introspect::{enum_values, plain_expression};
use super::values::{json_to_param, value_to_json};
use super::{parse_version, MySqlEngine};
use crate::engine::{
    Capabilities, ConnectionConfig, DatabaseEngine, DatabaseType, Deadline, IntrospectOperation,
    IntrospectResult, Right, SslMode, TableFields, TlsConfig,
};

/// The `#[ignore]`d tests here expect `root:password@localhost:3306` and a `test` database.
fn local_config(database: &str) -> ConnectionConfig {
    ConnectionConfig::mysql(
        "localhost".to_string(),
        3306,
        "root".to_string(),
        "password".to_string(),
        database.to_string(),
    )
}

/// A writable connection for fixtures, which the engine's read-only session cannot create.
async fn setup_client() -> Conn {
    Conn::new(build_options(&local_config("test")).expect("options")).await.expect("connect")
}

/// The rights a row of `SHOW GRANTS` gives: server-wide, on an object, unclear.
fn rights(row: &str) -> [Vec<String>; 3] {
    let Some(Grant::Rights(rights)) = read_grant(row) else { panic!("no rights read from {row}") };
    let mut found = [const { Vec::new() }; 3];
    for right in rights {
        let (kind, text) = match right {
            Right::Server(text) => (0, text),
            Right::Object(text) => (1, text),
            Right::Unclear(text) => (2, text),
        };
        found[kind].push(text);
    }
    found
}

#[test]
fn grants_that_only_read_give_no_right() {
    for row in [
        "GRANT USAGE ON *.* TO `u`@`%`",
        "GRANT SELECT, PROCESS, SHOW DATABASES, CREATE TEMPORARY TABLES, SHOW VIEW ON *.* TO `u`@`%`",
        "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO `u`@`%`",
        "GRANT SHOW_ROUTINE ON *.* TO `u`@`%`",
        "GRANT SELECT (`insert`, `to`) ON `on`.`a, INSERT ON b` TO `GRANT OPTION`@`%`",
        "REVOKE INSERT ON `mysql`.* FROM `u`@`%`",
    ] {
        assert_eq!(rights(row), [const { Vec::<String>::new() }; 3], "{row}");
    }
}

#[test]
fn grants_that_write_are_named_with_their_scope() {
    for (row, server, object, unclear) in [
        ("GRANT SELECT, FILE ON *.* TO `u`@`%`", vec!["FILE on *.*"], vec![], vec![]),
        (
            "GRANT BINLOG_ADMIN,NEW_IN_NEXT_VERSION ON *.* TO `u`@`%`",
            vec!["BINLOG_ADMIN on *.*", "NEW_IN_NEXT_VERSION on *.*"],
            vec![],
            vec![],
        ),
        (
            "GRANT USAGE ON *.* TO `u`@`%` WITH GRANT OPTION",
            vec!["GRANT OPTION on *.*"],
            vec![],
            vec![],
        ),
        (
            r"GRANT SELECT, ALTER ROUTINE ON `shop\_eu`.* TO `u`@`%`",
            vec![],
            vec![r"ALTER ROUTINE on `shop\_eu`.*"],
            vec![],
        ),
        (
            "GRANT ALL PRIVILEGES ON `shop`.* TO `u`@`%`",
            vec![],
            vec!["ALL PRIVILEGES on shop.*"],
            vec![],
        ),
        (
            "GRANT SELECT (`a`), UPDATE (`b`, `c d`) ON `shop`.`t` TO `u`@`%`",
            vec![],
            vec!["UPDATE on shop.t(b)", "UPDATE on shop.t(`c d`)"],
            vec![],
        ),
        ("GRANT DELETE ON \"shop\".\"t\" TO \"u\"@\"%\"", vec![], vec!["DELETE on shop.t"], vec![]),
        (
            "GRANT EXECUTE, ALTER ROUTINE ON FUNCTION `shop`.`f` TO `u`@`%`",
            vec![],
            vec!["ALTER ROUTINE on function shop.f"],
            vec!["EXECUTE on function shop.f"],
        ),
        ("GRANT PROXY ON ``@`` TO `u`@`%`", vec![], vec!["PROXY on ``@``"], vec![]),
    ] {
        assert_eq!(rights(row), [server, object, unclear], "{row}");
    }
}

#[test]
fn granted_roles_are_kept_as_printed() {
    for (row, roles) in [
        ("GRANT `r`@`%` TO `u`@`%`", Some("`r`@`%`")),
        (
            "GRANT `a``b TO c`@`%`,`r`@`h` TO `u`@`%` WITH ADMIN OPTION",
            Some("`a``b TO c`@`%`,`r`@`h`"),
        ),
        ("GRANT \"r\"@\"%\" TO \"u\"@\"%\"", Some("\"r\"@\"%\"")),
        ("GRANT INSERT ON `a", None),
        ("GRANT INSERT ON `a`.*", None),
        ("GRANT ON `a`.* TO `u`@`%`", None),
        ("SET DEFAULT ROLE `r` FOR `u`@`%`", None),
        ("", None),
    ] {
        assert_eq!(read_grant(row), roles.map(|roles| Grant::Roles(roles.to_string())), "{row}");
    }
}

#[test]
fn test_parse_version() {
    let (version, info) = parse_version("8.0.35");
    assert_eq!(version, "8.0.35");
    assert_eq!(info, "MySQL 8.0.35");

    let (version, info) = parse_version("10.11.2-MariaDB");
    assert_eq!(version, "10.11.2");
    assert_eq!(info, "MariaDB 10.11.2");
}

#[test]
fn test_wildcard_database_config() {
    let config = local_config("*");

    assert_eq!(config.database, Some("*".to_string()));

    let result = build_options(&config);
    assert!(result.is_ok(), "Failed to build MySQL opts with wildcard: {:?}", result.err());
}

#[test]
fn test_missing_database_error() {
    let config = ConnectionConfig {
        engine: DatabaseType::MySQL,
        host: Some("localhost".to_string()),
        port: Some(3306),
        user: Some("root".to_string()),
        password: Some("password".to_string()),
        database: None,
        file: None,
        tls: None,
        isolated: false,
    };

    let result = build_options(&config);
    assert!(result.is_err());
    let error = result.unwrap_err();
    assert!(error.message().contains("MySQL requires 'database' parameter"));
    assert!(error.message().contains("\"*\""));
}

#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_validate_connection() {
    let config = local_config("test");

    let result = MySqlEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok(), "Connection validation failed: {:?}", result.err());

    let info = result.unwrap();
    assert_ne!(info.database_version, "");
    assert!(info.server_info.contains("MySQL") || info.server_info.contains("MariaDB"));
}

#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_validate_connection_wildcard() {
    let config = local_config("*");

    let result = MySqlEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok(), "Wildcard connection validation failed: {:?}", result.err());

    let info = result.unwrap();
    assert_ne!(info.database_version, "");
    assert!(info.server_info.contains("MySQL") || info.server_info.contains("MariaDB"));
    assert_eq!(info.connected_database, "(no database selected)");
}

#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_query_show_databases_wildcard() {
    let config = local_config("*");

    let caps = Capabilities::default();
    let result = crate::engine::execute_sql(&config, "SHOW DATABASES", &[], &caps).await;
    assert!(result.is_ok(), "SHOW DATABASES failed: {:?}", result.err());

    let query_result = result.unwrap();
    assert_eq!(query_result.columns.len(), 1);
    assert_ne!(query_result.rows.len(), 0);
}

#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_introspect_without_schema_wildcard() {
    let config = local_config("*");

    let result = MySqlEngine::introspect(
        &config,
        &IntrospectOperation::ListTables,
        None,
        None,
        Deadline::default(),
    )
    .await;
    assert!(result.is_err());
    let error = result.unwrap_err();
    assert!(error.message().contains("wildcard database"));
    assert!(error.message().contains("--schema"));
}

#[tokio::test]
async fn test_validate_connection_wrong_engine() {
    let mut config = local_config("test");
    config.engine = DatabaseType::Postgres;

    let result = MySqlEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().message().contains("Expected MySQL engine"));
}

#[tokio::test]
async fn test_validate_connection_missing_host() {
    let config = ConnectionConfig {
        engine: DatabaseType::MySQL,
        host: None,
        port: Some(3306),
        user: Some("root".to_string()),
        password: Some("password".to_string()),
        database: Some("test".to_string()),
        file: None,
        tls: None,
        isolated: false,
    };

    let result = MySqlEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().message().contains("MySQL requires 'host' parameter"));
}

#[test]
fn test_mysql_verify_ca_requires_ca_cert() {
    let mut config = local_config("test");
    config.tls = Some(TlsConfig {
        sslmode: SslMode::VerifyCa,
        ca_cert: None,
        client_cert: None,
        client_key: None,
    });
    let result = build_options(&config);
    assert!(result.is_err());
    let msg = result.unwrap_err().message();
    assert!(msg.contains("CA certificate"), "expected mention of CA cert: {msg}");
    assert!(!msg.contains('/'), "must not contain file path: {msg}");
}

#[test]
fn test_mysql_verify_full_requires_ca_cert() {
    let mut config = local_config("test");
    config.tls = Some(TlsConfig {
        sslmode: SslMode::VerifyFull,
        ca_cert: None,
        client_cert: None,
        client_key: None,
    });
    let result = build_options(&config);
    assert!(result.is_err());
    let msg = result.unwrap_err().message();
    assert!(msg.contains("CA certificate"), "expected mention of CA cert: {msg}");
    assert!(!msg.contains('/'), "must not contain file path: {msg}");
}

/// The driver's own default also trusts its built-in public authorities.
#[test]
fn only_the_given_ca_is_trusted() {
    for sslmode in [SslMode::VerifyCa, SslMode::VerifyFull] {
        let (ca_cert, client_cert, client_key) = (Some("ca.pem".into()), None, None);
        let tls = Some(TlsConfig { sslmode, ca_cert, client_cert, client_key });
        let options = build_options(&ConnectionConfig { tls, ..local_config("test") }).unwrap();
        assert!(mysql_async::Opts::from(options).ssl_opts().unwrap().disable_built_in_roots());
    }
}

#[test]
fn test_mysql_require_mode_builds_without_ca() {
    let mut config = local_config("test");
    config.tls = Some(TlsConfig {
        sslmode: SslMode::Require,
        ca_cert: None,
        client_cert: None,
        client_key: None,
    });
    assert!(build_options(&config).is_ok());
}

#[test]
fn test_mysql_disable_mode_no_ssl_opts() {
    let mut config = local_config("test");
    config.tls = Some(TlsConfig {
        sslmode: SslMode::Disable,
        ca_cert: None,
        client_cert: None,
        client_key: None,
    });
    assert!(build_options(&config).is_ok());
}

/// Verify an encrypted (`sslmode=require`) connection succeeds against a `MySQL` server.
///
/// The stock `mysql:8.0` image has a self-signed certificate, so only `require` can succeed.
#[tokio::test]
#[ignore = "Requires running MySQL instance with TLS enabled"]
async fn test_mysql_tls_require_connects() {
    let mut config = local_config("test");
    config.tls = Some(TlsConfig {
        sslmode: SslMode::Require,
        ca_cert: None,
        client_cert: None,
        client_key: None,
    });
    let result = MySqlEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok(), "TLS require connection failed: {:?}", result.err());
}

/// Every engine operation runs in a connection from `connect::open`.
#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_mysql_session_read_only_enforcement() {
    let mut setup = setup_client().await;
    setup.query_drop("CREATE TABLE IF NOT EXISTS _plenum_ro_test_mysql (id INT)").await.unwrap();

    let mut conn = connect::open(&local_config("test"), Deadline::default()).await.expect("open");
    for write in [
        "INSERT INTO _plenum_ro_test_mysql VALUES (1)",
        "CREATE TABLE _plenum_ro_test_ddl (id INT)",
    ] {
        let error = conn.query_drop(write).await.expect_err("read-only session").to_string();
        assert!(error.contains("1792"), "{write}: {error}");
    }
    connect::close(conn, Ok(())).await.expect("close");

    setup.query_drop("DROP TABLE _plenum_ro_test_mysql").await.unwrap();
    setup.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_functional_index_parts_are_listed_as_expressions() {
    let mut setup = setup_client().await;
    setup.query_drop("DROP TABLE IF EXISTS plenum_functional_index_test").await.unwrap();
    setup
        .query_drop(
            "CREATE TABLE plenum_functional_index_test \
             (a INT, b VARCHAR(9), KEY expression ((LOWER(b))), UNIQUE KEY mixed (a, (LOWER(b)), b))",
        )
        .await
        .unwrap();

    let operation =
        IntrospectOperation::ListIndexes { table: Some("plenum_functional_index_test".into()) };
    let result =
        MySqlEngine::introspect(&local_config("test"), &operation, None, None, Deadline::default())
            .await;
    setup.query_drop("DROP TABLE plenum_functional_index_test").await.unwrap();
    setup.disconnect().await.unwrap();

    let IntrospectResult::IndexList { indexes } = result.expect("introspect") else {
        panic!("expected an index list")
    };
    let found: Vec<_> =
        indexes.iter().map(|i| (i.name.as_str(), i.unique, i.columns.join(","))).collect();
    assert_eq!(
        found,
        [
            ("expression", false, "lower(`b`)".to_string()),
            ("mixed", true, "a,lower(`b`),b".to_string())
        ]
    );
}

#[test]
fn test_enum_values_are_read_as_the_server_writes_them() {
    let values = |column_type| enum_values(column_type).map(|values| values.join("|"));
    assert_eq!(values("int unsigned"), None);
    assert_eq!(values("enum('a')").as_deref(), Some("a"));
    assert_eq!(values("set('a','b')").as_deref(), Some("a|b"));
    let quoted = values(r"enum('','x,y','it''s','''',')','\\','n\\n')");
    assert_eq!(quoted.as_deref(), Some(r"|x,y|it's|'|)|\|n\n"));
    assert_eq!(values(r"enum('\0\n\r\Z')").as_deref(), Some("\0\n\rZ"));
}

/// Expected texts are from `MySQL` 8.0, `MySQL` 5.7 and `MariaDB` 11.4.
#[test]
fn test_only_escaped_expressions_are_unescaped() {
    for (stored, plain) in [
        (r"concat(`a`,_utf8mb4\'-\\\\x\\\'\')", r"concat(`a`,_utf8mb4'-\\x\'')"),
        (r"concat(`col`,'-\\x\'')", r"concat(`col`,'-\\x\'')"),
        ("(`id` * 2)", "(`id` * 2)"),
    ] {
        assert_eq!(plain_expression(stored.to_string()), plain);
    }
}

/// `MAX_EXECUTION_TIME` must not fire first: `SLEEP` swallows it and reports success.
#[test]
fn test_server_limit_is_after_the_client_deadline() {
    let deadline = std::time::Duration::from_millis(500);
    assert!(super::query::server_limit(deadline) > deadline);
}

#[test]
fn test_values_convert_without_loss() {
    let max = serde_json::json!(u64::MAX);
    assert_eq!(json_to_param(&max).expect("bind"), Value::UInt(u64::MAX));
    assert_eq!(value_to_json(Value::UInt(u64::MAX), ColumnType::MYSQL_TYPE_LONGLONG), max);
}

#[test]
fn the_column_type_decides_the_json_type() {
    use ColumnType::{
        MYSQL_TYPE_BLOB as BLOB, MYSQL_TYPE_DATE as DATE, MYSQL_TYPE_DATETIME as DATETIME,
        MYSQL_TYPE_LONGLONG as BIGINT, MYSQL_TYPE_NEWDECIMAL as DECIMAL, MYSQL_TYPE_TIME as TIME,
        MYSQL_TYPE_VAR_STRING as VARCHAR,
    };
    let bytes = |text: &str| Value::Bytes(text.as_bytes().to_vec());
    for (value, column, expected) in [
        (bytes("18446744073709551615"), BIGINT, serde_json::json!(u64::MAX)),
        (bytes("-1"), BIGINT, serde_json::json!(-1)),
        (bytes("1"), VARCHAR, "1".into()),
        (bytes("1.10"), DECIMAL, "1.10".into()),
        (Value::Bytes(vec![0xff, 0]), BLOB, "/wA=".into()),
        (Value::NULL, BIGINT, serde_json::Value::Null),
        (Value::Date(2024, 1, 2, 0, 0, 0, 0), DATE, "2024-01-02".into()),
        (Value::Date(2024, 0, 10, 0, 0, 0, 0), DATE, "2024-00-10".into()),
        (Value::Date(2024, 1, 2, 0, 0, 0, 0), DATETIME, "2024-01-02T00:00:00".into()),
        (Value::Date(0, 0, 0, 0, 0, 0, 0), DATETIME, "0000-00-00T00:00:00".into()),
        (Value::Date(2024, 1, 2, 3, 4, 5, 60_000), DATETIME, "2024-01-02T03:04:05.060".into()),
        (Value::Date(2024, 1, 2, 3, 4, 5, 60_001), DATETIME, "2024-01-02T03:04:05.060001".into()),
        (Value::Time(false, 0, 1, 2, 3, 0), TIME, "01:02:03".into()),
        (Value::Time(true, 2, 1, 2, 3, 4), TIME, "-49:02:03.000004".into()),
    ] {
        assert_eq!(value_to_json(value.clone(), column), expected, "{value:?} as {column:?}");
    }
}

#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_timeout_fires_on_heavy_query() {
    let config = local_config("test");

    let caps = Capabilities { deadline: Deadline::after(Some(1000)), ..Capabilities::default() };
    let result = crate::engine::execute_sql(
        &config,
        "SELECT COUNT(*) FROM information_schema.columns a, \
         information_schema.columns b, information_schema.columns c",
        &[],
        &caps,
    )
    .await;

    assert!(result.is_err(), "Expected timeout error, got Ok");
    let err = result.unwrap_err();
    assert_eq!(
        err.error_code(),
        "QUERY_TIMEOUT",
        "Expected QUERY_TIMEOUT error code, got: {err:?}"
    );
    assert!(
        err.message().to_lowercase().contains("timeout"),
        "Expected message to mention timeout, got: {}",
        err.message()
    );
}

/// `SELECT SLEEP(n)` swallows the server-side `MAX_EXECUTION_TIME`
/// interrupt (returns `1` instead of erroring), so relying on the server alone
/// reports partial/interrupted data as a success. The authoritative client-side
/// timeout must turn this into a distinct `QUERY_TIMEOUT` error instead.
#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_timeout_sleep_reports_error_not_partial_success() {
    let config = local_config("test");

    let caps = Capabilities { deadline: Deadline::after(Some(500)), ..Capabilities::default() };
    let result = crate::engine::execute_sql(&config, "SELECT SLEEP(3)", &[], &caps).await;

    assert!(result.is_err(), "SLEEP past the timeout must be an error, not a success");
    assert_eq!(
        result.unwrap_err().error_code(),
        "QUERY_TIMEOUT",
        "Expected QUERY_TIMEOUT for an interrupted SLEEP"
    );
}

/// transaction-control statements fail under the binary
/// prepared-statement protocol (error 1295). They must execute via the text
/// protocol instead.
#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_transaction_control_executes() {
    let config = local_config("test");

    let caps = Capabilities::default();
    for stmt in ["BEGIN", "START TRANSACTION", "COMMIT", "ROLLBACK"] {
        let result = crate::engine::execute_sql(&config, stmt, &[], &caps).await;
        assert!(result.is_ok(), "{stmt} should execute via text protocol: {:?}", result.err());
    }
}

/// `EXPLAIN` returns a result set whose rows were previously
/// dropped (classified as a non-row statement). The plan rows must be captured.
#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_explain_captures_plan_rows() {
    let config = local_config("test");

    let opts = build_options(&config).expect("opts");
    let mut setup = Conn::new(opts).await.expect("connect");
    setup.exec_drop("DROP TABLE IF EXISTS plenum_explain_test", ()).await.expect("drop");
    setup
        .exec_drop("CREATE TABLE plenum_explain_test (id INT PRIMARY KEY)", ())
        .await
        .expect("create");
    setup.disconnect().await.ok();

    let caps = Capabilities::default();

    let result = crate::engine::execute_sql(
        &config,
        "EXPLAIN SELECT id FROM plenum_explain_test",
        &[],
        &caps,
    )
    .await
    .expect("EXPLAIN should succeed");
    assert!(!result.columns.is_empty(), "EXPLAIN must return columns");
    assert!(!result.rows.is_empty(), "EXPLAIN must return plan rows");
    assert!(result.rows_affected.is_none(), "EXPLAIN is a row-returning statement");

    let json_result = crate::engine::execute_sql(
        &config,
        "EXPLAIN FORMAT=JSON SELECT id FROM plenum_explain_test",
        &[],
        &caps,
    )
    .await
    .expect("EXPLAIN FORMAT=JSON should succeed");
    assert!(!json_result.rows.is_empty(), "EXPLAIN FORMAT=JSON must return a plan row");

    let opts2 = build_options(&config).expect("opts2");
    let mut conn2 = Conn::new(opts2).await.expect("connect2");
    conn2.exec_drop("DROP TABLE IF EXISTS plenum_explain_test", ()).await.ok();
    conn2.disconnect().await.ok();
}

#[tokio::test]
#[ignore = "Requires running MySQL instance"]
async fn test_introspect_column_comment_and_row_estimate_mysql() {
    let config = local_config("test");

    let opts = build_options(&config).expect("opts");
    let mut conn = Conn::new(opts).await.expect("connect");

    conn.exec_drop("DROP TABLE IF EXISTS plenum_comment_test", ()).await.expect("drop");
    conn.exec_drop(
        "CREATE TABLE plenum_comment_test (
            id INT PRIMARY KEY AUTO_INCREMENT COMMENT 'PK column',
            label VARCHAR(100) COMMENT 'Human readable name'
        ) COMMENT='comment test table'",
        (),
    )
    .await
    .expect("create");

    conn.exec_drop("INSERT INTO plenum_comment_test (label) VALUES ('a'), ('b'), ('c')", ())
        .await
        .expect("insert");

    conn.disconnect().await.ok();

    let result = MySqlEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "plenum_comment_test".to_string(),
            fields: TableFields::all(),
        },
        None,
        Some("test"),
        Deadline::default(),
    )
    .await
    .expect("introspect");

    let IntrospectResult::TableDetails { table } = result else { panic!("Expected TableDetails") };

    assert_eq!(table.comment.as_deref(), Some("comment test table"), "table comment mismatch");

    assert!(table.row_estimate.is_some(), "row_estimate should be populated");

    let id_col = table.columns.iter().find(|c| c.name == "id").expect("id col");
    assert_eq!(id_col.comment.as_deref(), Some("PK column"));

    let label_col = table.columns.iter().find(|c| c.name == "label").expect("label col");
    assert_eq!(label_col.comment.as_deref(), Some("Human readable name"));

    let json = serde_json::to_value(&table).expect("serialize");
    assert!(json.get("comment").is_some(), "table comment key must be present in JSON");
    assert!(json.get("row_estimate").is_some(), "row_estimate key must be present in JSON");

    let opts2 = build_options(&config).expect("opts2");
    let mut conn2 = Conn::new(opts2).await.expect("connect2");
    conn2.exec_drop("DROP TABLE IF EXISTS plenum_comment_test", ()).await.ok();
    conn2.disconnect().await.ok();
}

#[test]
fn test_normalize_table_full_scan() {
    let table = serde_json::json!({
        "table_name": "users",
        "access_type": "ALL",
        "rows_examined_per_scan": 42.0,
        "cost_info": { "read_cost": "1.25" }
    });
    let result = normalize_table(&table);
    assert_eq!(result.node_type, "ALL");
    assert_eq!(result.relation, Some("users".to_string()));
    assert_eq!(result.estimated_rows, Some(42.0));
    assert_eq!(result.estimated_cost, Some(1.25));
    assert!(result.children.is_empty());
}

#[test]
fn test_normalize_table_missing_optional_fields() {
    let table = serde_json::json!({ "table_name": "orders", "access_type": "ref" });
    let result = normalize_table(&table);
    assert_eq!(result.node_type, "ref");
    assert_eq!(result.relation, Some("orders".to_string()));
    assert_eq!(result.estimated_rows, None);
    assert_eq!(result.estimated_cost, None);
}

#[test]
fn test_normalize_query_block_with_table() {
    let block = serde_json::json!({
        "cost_info": { "query_cost": "3.50" },
        "table": {
            "table_name": "items",
            "access_type": "ALL",
            "rows_examined_per_scan": 10.0
        }
    });
    let result = normalize_query_block(&block);
    assert_eq!(result.node_type, "query_block");
    assert_eq!(result.estimated_cost, Some(3.50));
    assert_eq!(result.children.len(), 1);
    assert_eq!(result.children[0].relation, Some("items".to_string()));
}
