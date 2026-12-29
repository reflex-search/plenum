use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_postgres::types::{Kind, Type};
use tokio_postgres::{Client, Config, NoTls};

use super::connect::{build_config, tls_connector, Session};
use super::error::{is_statement_timeout, refused_parameter};
use super::explain::normalize_plan_node;
use super::introspect::target_schema;
use super::text::{array_to_json, scalar_to_json};
use super::values::json_to_param;
use super::PostgresEngine;
use crate::engine::{
    Capabilities, ConnectionConfig, DatabaseEngine, DatabaseType, Deadline, ExplainFormat,
    IntrospectOperation, IntrospectResult, SslMode, TlsConfig,
};
use crate::error::PlenumError;

/// The `#[ignore]`d tests here expect `postgres:postgres@localhost:5432`.
fn local_config(database: &str) -> ConnectionConfig {
    ConnectionConfig::postgres(
        "localhost".to_string(),
        5432,
        "postgres".to_string(),
        "postgres".to_string(),
        database.to_string(),
    )
}

/// A writable connection for fixtures, which the engine's read-only session cannot create.
async fn setup_client(config: &ConnectionConfig) -> Client {
    let (client, connection) =
        build_config(config).expect("options").connect(NoTls).await.expect("connect");
    tokio::spawn(connection);
    client
}

#[test]
fn test_wildcard_database_config() {
    let config = local_config("*");

    assert_eq!(config.database, Some("*".to_string()));

    let result = build_config(&config);
    assert!(result.is_ok(), "Failed to build Postgres config with wildcard: {:?}", result.err());
}

#[test]
fn test_missing_database_error() {
    let config = ConnectionConfig {
        engine: DatabaseType::Postgres,
        host: Some("localhost".to_string()),
        port: Some(5432),
        user: Some("postgres".to_string()),
        password: Some("postgres".to_string()),
        database: None,
        file: None,
        tls: None,
        isolated: false,
    };

    let result = build_config(&config);
    assert!(result.is_err());
    let error = result.unwrap_err();
    assert!(error.message().contains("PostgreSQL requires 'database' parameter"));
    assert!(error.message().contains("\"*\""));
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_validate_connection() {
    let config = local_config("postgres");

    let result = PostgresEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok(), "Connection validation failed: {:?}", result.err());

    let info = result.unwrap();
    assert_ne!(info.database_version, "");
    assert!(info.server_info.contains("PostgreSQL"));
    assert_eq!(info.connected_database, "postgres");
    assert_eq!(info.user, "postgres");
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_validate_connection_wildcard() {
    let config = local_config("*");

    let result = PostgresEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok(), "Wildcard connection validation failed: {:?}", result.err());

    let info = result.unwrap();
    assert_ne!(info.database_version, "");
    assert!(info.server_info.contains("PostgreSQL"));
    assert!(info.connected_database.contains("wildcard mode"));
    assert!(info.connected_database.contains("postgres"));
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_query_pg_database_wildcard() {
    let config = local_config("*");

    let caps = Capabilities::default();
    let result = crate::engine::execute_sql(
        &config,
        "SELECT datname FROM pg_catalog.pg_database WHERE datistemplate = false",
        &[],
        &caps,
    )
    .await;
    assert!(result.is_ok(), "pg_database query failed: {:?}", result.err());

    let query_result = result.unwrap();
    assert_eq!(query_result.columns.len(), 1);
    assert_ne!(query_result.rows.len(), 0);
}

#[tokio::test]
async fn test_validate_connection_wrong_engine() {
    let mut config = local_config("postgres");
    config.engine = DatabaseType::SQLite;

    let result = PostgresEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().message().contains("Expected PostgreSQL engine"));
}

#[tokio::test]
async fn test_validate_connection_missing_host() {
    let config = ConnectionConfig {
        engine: DatabaseType::Postgres,
        host: None,
        port: Some(5432),
        user: Some("postgres".to_string()),
        password: Some("postgres".to_string()),
        database: Some("postgres".to_string()),
        file: None,
        tls: None,
        isolated: false,
    };

    let result = PostgresEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_err());
    assert!(result.unwrap_err().message().contains("PostgreSQL requires 'host' parameter"));
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_introspect_schema() {
    let config = local_config("postgres");

    let setup = setup_client(&config).await;
    setup.execute("DROP TABLE IF EXISTS test_users", &[]).await.expect("drop");
    setup
        .execute(
            "CREATE TABLE test_users (
            id SERIAL PRIMARY KEY,
            name VARCHAR(100) NOT NULL,
            email VARCHAR(255)
        )",
            &[],
        )
        .await
        .expect("create table");

    let result = PostgresEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "test_users".to_string(),
            fields: crate::engine::TableFields::all(),
        },
        None,
        Some("public"),
        Deadline::default(),
    )
    .await;
    assert!(result.is_ok(), "Introspection failed: {:?}", result.err());

    let IntrospectResult::TableDetails { table } = result.unwrap() else {
        panic!("Expected TableDetails result")
    };

    assert_eq!(table.name, "test_users");
    assert_eq!(table.schema, Some("public".to_string()));
    assert!(table.columns.len() >= 3);

    assert!(table.primary_key.is_some());
    let pk = table.primary_key.as_ref().unwrap();
    assert_eq!(pk.len(), 1);
    assert_eq!(pk[0], "id");

    setup.execute("DROP TABLE test_users", &[]).await.ok();
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_execute_select_query() {
    let config = local_config("postgres");

    let caps = Capabilities::default();
    let result =
        crate::engine::execute_sql(&config, "SELECT 1 AS num, 'test' AS str", &[], &caps).await;
    assert!(result.is_ok(), "Query execution failed: {:?}", result.err());

    let query_result = result.unwrap();
    assert_eq!(query_result.columns.len(), 2);
    assert_eq!(query_result.rows.len(), 1);
    assert_eq!(query_result.rows_affected, None);

    let row = &query_result.rows[0];
    assert_eq!(row[0], serde_json::json!(1));
    assert_eq!(row[1], serde_json::json!("test"));
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_execute_insert_without_capability() {
    let config = local_config("postgres");

    let caps = Capabilities::default();
    let result = crate::engine::execute_sql(
        &config,
        "INSERT INTO test_insert (name) VALUES ('test')",
        &[],
        &caps,
    )
    .await;

    assert!(result.is_err());
    assert!(result.unwrap_err().message().contains("Plenum is read-only"));
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_execute_ddl_without_capability() {
    let config = local_config("postgres");

    let caps = Capabilities::default();
    let result = crate::engine::execute_sql(
        &config,
        "CREATE TABLE test_ddl (id SERIAL PRIMARY KEY)",
        &[],
        &caps,
    )
    .await;

    assert!(result.is_err());
    assert!(result.unwrap_err().message().contains("Plenum is read-only"));
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_execute_max_rows_limit() {
    let config = local_config("postgres");

    let setup = setup_client(&config).await;
    setup.execute("DROP TABLE IF EXISTS test_limit", &[]).await.expect("drop");
    setup
        .execute("CREATE TABLE test_limit (id SERIAL PRIMARY KEY, name TEXT)", &[])
        .await
        .expect("create table");
    for i in 1..=10 {
        setup
            .execute(&format!("INSERT INTO test_limit (name) VALUES ('User {i}')"), &[])
            .await
            .expect("insert row");
    }

    let caps = Capabilities { max_rows: Some(5), ..Capabilities::default() };
    let result = crate::engine::execute_sql(&config, "SELECT * FROM test_limit", &[], &caps).await;

    assert!(result.is_ok(), "Query failed: {:?}", result.err());
    let query_result = result.unwrap();
    assert_eq!(query_result.rows.len(), 5);

    setup.execute("DROP TABLE test_limit", &[]).await.ok();
}

/// The driver's own default falls back to plaintext when the server says it has no TLS.
#[test]
fn a_tls_mode_never_falls_back_to_plaintext() {
    use tokio_postgres::config::SslMode as Driver;
    let mode = |sslmode| {
        let (ca_cert, client_cert, client_key) = (None, None, None);
        let tls = Some(TlsConfig { sslmode, ca_cert, client_cert, client_key });
        build_config(&ConnectionConfig { tls, ..local_config("app") }).unwrap().get_ssl_mode()
    };
    assert_eq!(mode(SslMode::Disable), Driver::Disable);
    for sslmode in [SslMode::Require, SslMode::VerifyCa, SslMode::VerifyFull] {
        assert_eq!(mode(sslmode.clone()), Driver::Require, "{sslmode:?}");
    }
}

#[test]
fn test_verify_ca_requires_ca_cert() {
    let tls = TlsConfig {
        sslmode: SslMode::VerifyCa,
        ca_cert: None,
        client_cert: None,
        client_key: None,
    };
    let result = tls_connector(&tls);
    assert!(result.is_err());
    let msg = result.unwrap_err().message();
    assert!(msg.contains("CA certificate"), "expected mention of CA cert");
    assert!(!msg.contains('/'), "must not contain file path in error");
}

#[test]
fn test_verify_full_requires_ca_cert() {
    let tls = TlsConfig {
        sslmode: SslMode::VerifyFull,
        ca_cert: None,
        client_cert: None,
        client_key: None,
    };
    let result = tls_connector(&tls);
    assert!(result.is_err());
    let msg = result.unwrap_err().message();
    assert!(msg.contains("CA certificate"));
    assert!(!msg.contains('/'));
}

#[test]
fn test_verify_ca_nonexistent_ca_file_no_path_leak() {
    let tls = TlsConfig {
        sslmode: SslMode::VerifyCa,
        ca_cert: Some(std::path::PathBuf::from("/nonexistent/ca.pem")),
        client_cert: None,
        client_key: None,
    };
    let result = tls_connector(&tls);
    assert!(result.is_err());
    let msg = result.unwrap_err().message();
    assert!(!msg.contains("nonexistent"), "path must not appear in error: {msg}");
    assert!(!msg.contains("/nonexistent"), "path must not appear in error: {msg}");
}

#[test]
fn test_require_mode_builds_without_ca() {
    let tls =
        TlsConfig { sslmode: SslMode::Require, ca_cert: None, client_cert: None, client_key: None };
    assert!(tls_connector(&tls).is_ok());
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance with TLS enabled"]
async fn test_tls_verify_full_connects() {
    let mut config = local_config("postgres");
    config.tls = Some(TlsConfig {
        sslmode: SslMode::VerifyFull,
        ca_cert: Some(std::path::PathBuf::from("/etc/ssl/certs/ca-certificates.crt")),
        client_cert: None,
        client_key: None,
    });
    let result = PostgresEngine::validate_connection(&config, Deadline::default()).await;
    assert!(result.is_ok(), "TLS verify-full connection failed: {:?}", result.err());
}

/// Every engine operation runs in a session from `Session::open`.
#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_postgres_session_read_only_enforcement() {
    let session =
        Session::open(&local_config("postgres"), Deadline::default()).await.expect("open");

    for write in [
        "INSERT INTO pg_catalog.pg_description SELECT * FROM pg_catalog.pg_description LIMIT 0",
        "CREATE TABLE _plenum_ro_test_pg (id INT)",
    ] {
        let error = session.client().execute(write, &[]).await.expect_err("read-only session");
        assert_eq!(
            error.code().map(tokio_postgres::error::SqlState::code),
            Some("25006"),
            "{write}: {error:?}"
        );
    }
    session.close(Ok(())).await.expect("close");
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_missing_current_schema_is_an_error_not_a_panic() {
    let session =
        Session::open(&local_config("postgres"), Deadline::default()).await.expect("open");
    session.client().execute("SET search_path = ''", &[]).await.expect("clear search_path");

    let error = target_schema(session.client(), None).await.expect_err("no current schema");
    assert!(error.message().contains("--schema"), "{error}");
}

/// A server that completes the handshake, then answers the first query with garbage.
#[tokio::test]
async fn test_broken_connection_reports_why_it_broke() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buffer = [0; 1024];
        assert_ne!(socket.read(&mut buffer).await.expect("startup"), 0);
        socket.write_all(b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I").await.expect("handshake");
        assert_ne!(socket.read(&mut buffer).await.expect("query"), 0);
        socket.write_all(b"T\0\0\0\x01").await.expect("garbage");
    });

    let mut options = Config::new();
    options.host("127.0.0.1").port(port).user("u");
    let session = Session::connect(&options, None).await.expect("connect");
    let result = session.client().simple_query("SELECT 1").await;
    let result = result.map(|_| ()).map_err(|e| PlenumError::query_failed(e.to_string()));
    let message = session.close(result).await.expect_err("broken connection").message();
    assert!(message.contains("connection closed ("), "{message}");
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_statement_timeout_fires_server_side() {
    let config = local_config("postgres");

    let caps = Capabilities { deadline: Deadline::after(Some(1000)), ..Capabilities::default() };
    let result = crate::engine::execute_sql(&config, "SELECT pg_sleep(10)", &[], &caps).await;

    assert!(result.is_err(), "Expected timeout error, got Ok");
    let err = result.unwrap_err();
    assert_eq!(
        err.error_code(),
        "QUERY_TIMEOUT",
        "Expected QUERY_TIMEOUT error code, got: {err:?}"
    );
    assert!(
        err.message().contains("statement_timeout"),
        "Expected message to mention statement_timeout, got: {}",
        err.message()
    );
}

#[test]
fn test_is_statement_timeout_with_non_timeout_error() {
    let error = "not a connection string".parse::<Config>().expect_err("invalid");
    assert!(!is_statement_timeout(&error));
}

/// The server answers the login and the first statement, then nothing more.
#[tokio::test]
async fn test_introspection_ends_when_the_server_stops_answering() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = async {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let mut buffer = [0; 1024];
        for answer in [
            &b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I"[..],
            b"1\0\0\0\x04t\0\0\0\x06\0\0n\0\0\0\x04Z\0\0\0\x05I",
            b"2\0\0\0\x04C\0\0\0\x08SET\0Z\0\0\0\x05I",
        ] {
            assert_ne!(socket.read(&mut buffer).await.expect("request"), 0);
            socket.write_all(answer).await.expect("answer");
        }
        std::future::pending::<()>().await;
    };
    let mut config = local_config("d");
    config.host = Some("127.0.0.1".to_string());
    config.port = Some(port);
    let tables = IntrospectOperation::ListTables;
    let deadline = Deadline::after(Some(1000));
    let found = PostgresEngine::introspect(&config, &tables, None, None, deadline);
    let error = tokio::select! {
        found = found => found.expect_err("no answer"),
        () = server => unreachable!("the server waits forever"),
    };
    assert_eq!(error.error_code(), "QUERY_TIMEOUT", "{error}");
}

#[test]
fn test_a_backstop_is_after_the_limit_it_backs() {
    let limit = std::time::Duration::from_millis(50);
    assert!(super::query::with_grace(limit) > limit);
}

#[test]
fn test_no_time_left_does_not_turn_the_server_timeout_off() {
    let set = |limit| super::sql::set_statement_timeout(limit);
    assert_eq!(set(std::time::Duration::ZERO), "SET statement_timeout = '1ms'");
    assert_eq!(set(std::time::Duration::from_millis(50)), "SET statement_timeout = '50ms'");
    assert_eq!(set(std::time::Duration::MAX), "SET statement_timeout = '2147483647ms'");
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_introspect_column_comment_and_row_estimate_postgres() {
    let config = local_config("postgres");

    let setup = setup_client(&config).await;
    setup.execute("DROP TABLE IF EXISTS plenum_comment_test", &[]).await.expect("drop");
    setup
        .execute(
            "CREATE TABLE plenum_comment_test (
            id SERIAL PRIMARY KEY,
            label TEXT NOT NULL
        )",
            &[],
        )
        .await
        .expect("create table");
    setup
        .execute("COMMENT ON TABLE plenum_comment_test IS 'comment test table'", &[])
        .await
        .expect("table comment");
    setup
        .execute("COMMENT ON COLUMN plenum_comment_test.id IS 'PK column'", &[])
        .await
        .expect("id comment");
    setup
        .execute("COMMENT ON COLUMN plenum_comment_test.label IS 'Human readable name'", &[])
        .await
        .expect("label comment");
    setup
        .execute(
            "INSERT INTO plenum_comment_test (label) SELECT 'row' || g FROM generate_series(1,10) g",
            &[],
        )
        .await
        .expect("insert");
    setup.execute("ANALYZE plenum_comment_test", &[]).await.expect("analyze");

    let result = PostgresEngine::introspect(
        &config,
        &IntrospectOperation::TableDetails {
            name: "plenum_comment_test".to_string(),
            fields: crate::engine::TableFields::all(),
        },
        None,
        Some("public"),
        Deadline::default(),
    )
    .await
    .expect("introspect");

    let IntrospectResult::TableDetails { table } = result else { panic!("Expected TableDetails") };

    assert_eq!(table.comment.as_deref(), Some("comment test table"), "table comment mismatch");

    assert!(table.row_estimate.is_some(), "row_estimate should be set after ANALYZE");
    assert!(table.row_estimate.unwrap() >= 0, "row_estimate must be non-negative");

    let id_col = table.columns.iter().find(|c| c.name == "id").expect("id col");
    assert_eq!(id_col.comment.as_deref(), Some("PK column"));

    let label_col = table.columns.iter().find(|c| c.name == "label").expect("label col");
    assert_eq!(label_col.comment.as_deref(), Some("Human readable name"));

    let json = serde_json::to_value(&table).expect("serialize");
    assert!(json.get("comment").is_some(), "table comment key must be present in JSON");
    assert!(json.get("row_estimate").is_some(), "row_estimate key must be present in JSON");
    for col in json["columns"].as_array().unwrap() {
        assert!(col.get("comment").is_some(), "column comment key must be present in JSON");
    }

    setup.execute("DROP TABLE IF EXISTS plenum_comment_test", &[]).await.ok();
}

#[test]
fn test_normalize_plan_node_seq_scan() {
    let node = serde_json::json!({
        "Node Type": "Seq Scan",
        "Relation Name": "users",
        "Plan Rows": 100.0,
        "Total Cost": 10.5,
        "Plans": []
    });
    let result = normalize_plan_node(&node);
    assert_eq!(result.node_type, "Seq Scan");
    assert_eq!(result.relation, Some("users".to_string()));
    assert_eq!(result.estimated_rows, Some(100.0));
    assert_eq!(result.estimated_cost, Some(10.5));
    assert!(result.children.is_empty());
}

#[test]
fn test_normalize_plan_node_missing_optional_fields() {
    let node = serde_json::json!({ "Node Type": "Hash Join" });
    let result = normalize_plan_node(&node);
    assert_eq!(result.node_type, "Hash Join");
    assert_eq!(result.relation, None);
    assert_eq!(result.estimated_rows, None);
    assert_eq!(result.estimated_cost, None);
    assert!(result.children.is_empty());
}

#[test]
fn test_normalize_plan_node_nested_children() {
    let node = serde_json::json!({
        "Node Type": "Hash Join",
        "Total Cost": 25.0,
        "Plan Rows": 50.0,
        "Plans": [
            { "Node Type": "Seq Scan", "Relation Name": "a", "Plan Rows": 10.0, "Total Cost": 5.0 },
            { "Node Type": "Hash", "Plan Rows": 20.0, "Total Cost": 8.0,
              "Plans": [{ "Node Type": "Seq Scan", "Relation Name": "b", "Plan Rows": 20.0, "Total Cost": 6.0 }]
            }
        ]
    });
    let result = normalize_plan_node(&node);
    assert_eq!(result.node_type, "Hash Join");
    assert_eq!(result.children.len(), 2);
    assert_eq!(result.children[0].node_type, "Seq Scan");
    assert_eq!(result.children[0].relation, Some("a".to_string()));
    assert_eq!(result.children[1].node_type, "Hash");
    assert_eq!(result.children[1].children.len(), 1);
    assert_eq!(result.children[1].children[0].relation, Some("b".to_string()));
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_structured_explain_postgres_live() {
    let config = local_config("postgres");
    let caps =
        Capabilities { explain_format: Some(ExplainFormat::Structured), ..Capabilities::default() };
    let result = crate::engine::execute_sql(&config, "EXPLAIN SELECT 1 AS n", &[], &caps).await;
    assert!(result.is_ok(), "structured EXPLAIN should succeed: {:?}", result.err());
    let qr = result.unwrap();
    assert!(qr.plan.is_some(), "plan must be populated");
    assert!(qr.rows.is_empty(), "raw rows must be empty in structured mode");
    let plan = qr.plan.unwrap();
    assert!(!plan.node_type.is_empty(), "node_type must not be empty");
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_structured_explain_non_explain_returns_invalid_input() {
    let config = local_config("postgres");
    let caps =
        Capabilities { explain_format: Some(ExplainFormat::Structured), ..Capabilities::default() };
    let result = crate::engine::execute_sql(&config, "SELECT 1", &[], &caps).await;
    assert!(result.is_err());
    assert_eq!(result.unwrap_err().error_code(), "INVALID_INPUT");
}

#[tokio::test]
#[ignore = "Requires running PostgreSQL instance"]
async fn test_native_explain_path_unchanged_postgres() {
    let config = local_config("postgres");
    let caps = Capabilities::default();
    let result = crate::engine::execute_sql(&config, "EXPLAIN SELECT 1 AS n", &[], &caps).await;
    assert!(result.is_ok(), "native EXPLAIN should still work");
    let qr = result.unwrap();
    assert!(qr.plan.is_none(), "plan must be absent in native mode");
    assert!(!qr.rows.is_empty(), "native mode must return raw plan rows");
}

#[test]
fn test_refused_parameter_reads_the_position_from_the_server_context() {
    assert_eq!(refused_parameter("unnamed portal parameter $12 = '...'"), Some(12));
    assert_eq!(refused_parameter("unnamed portal parameter $1"), Some(1));
    assert_eq!(refused_parameter("portal \"p0\" parameter $3 = '...'"), Some(3));
    assert_eq!(refused_parameter("SQL function \"f\" statement 1"), None);
}

#[test]
fn test_domain_parameter_follows_its_base_type() {
    let domain = Type::new("rating".into(), 1, Kind::Domain(Type::FLOAT4), "public".into());
    assert!(json_to_param(1, &serde_json::json!(1.5), &domain).is_ok());
    let error = json_to_param(3, &serde_json::json!(16_777_217), &domain).unwrap_err().to_string();
    assert!(error.contains("$3") && error.contains("rating"), "{error}");
}

#[test]
fn text_that_is_no_array_literal_is_not_read_as_one() {
    for text in ["", "1 2", "{1", "{1}2", "{1,", "{\"a}", "{{1},2", "[0:1]", "(1)", "{\"a\"b}"] {
        assert_eq!(array_to_json(&Type::TEXT, ',', text), None, "{text}");
    }
    let nested = array_to_json(&Type::INT4, ';', "[0:1][1:1]={{1};{NULL}}");
    assert_eq!(nested, Some(serde_json::json!([[1], [null]])));
}

/// Text with no JSON form of its own stays what the server wrote, and never becomes an error.
#[test]
fn text_the_conversion_cannot_read_is_kept() {
    for (kind, text) in [
        (Type::DATE, "infinity"),
        (Type::TIMESTAMPTZ, "-infinity"),
        (Type::TIME, "24:00:00"),
        (Type::BYTEA, "\\x0"),
        (Type::NUMERIC, "1.10"),
    ] {
        assert_eq!(scalar_to_json(&kind, text), text);
    }
}
