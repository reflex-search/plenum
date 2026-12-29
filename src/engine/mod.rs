//! The `DatabaseEngine` trait, and the only place that picks an engine.

use crate::capability::ReadOnlySql;
#[cfg(not(all(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "duckdb",
    feature = "clickhouse"
)))]
use crate::error::PlenumError;
use crate::error::Result;

mod connection;
mod deadline;
#[cfg(any(feature = "sqlite", feature = "duckdb"))]
mod file_access;
mod query;
mod schema;

#[cfg(feature = "sqlite")]
pub mod sqlite;

#[cfg(feature = "postgres")]
pub mod postgres;

#[cfg(feature = "mysql")]
pub mod mysql;

#[cfg(feature = "duckdb")]
pub mod duckdb;

#[cfg(feature = "clickhouse")]
pub mod clickhouse;

pub(crate) use connection::Right;
pub use connection::{
    ConnectionConfig, ConnectionInfo, DatabaseType, SslMode, TlsConfig, WriteAccess,
};
pub use deadline::Deadline;
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "duckdb",
    feature = "clickhouse"
))]
use query::Page;
pub use query::{
    apply_byte_budget, Capabilities, ExplainFormat, ExplainPlanNode, QueryResult, TimeOnlyResult,
};
pub use schema::{
    CheckConstraintInfo, ColumnChange, ColumnInfo, DefinitionChange, ForeignKeyInfo, IndexInfo,
    IndexSummary, IntrospectOperation, IntrospectResult, PrimaryKeyChange, SchemaDiff, SchemaInfo,
    TableDiff, TableFields, TableInfo, ViewDiff, ViewInfo,
};

/// A database engine. Every call opens its own connection and closes it before returning.
///
/// A deadline that passes while connecting is `CONNECTION_FAILED`, and `QUERY_TIMEOUT` afterwards.
pub trait DatabaseEngine {
    /// Connect and report what was connected to.
    fn validate_connection(
        config: &ConnectionConfig,
        deadline: Deadline,
    ) -> impl std::future::Future<Output = Result<ConnectionInfo>> + Send;

    /// Run one introspection operation.
    ///
    /// # Errors
    /// `INVALID_INPUT` when the engine does not support the operation, `database` or `schema`,
    /// or when the named table or view does not exist.
    fn introspect(
        config: &ConnectionConfig,
        operation: &IntrospectOperation,
        database: Option<&str>,
        schema: Option<&str>,
        deadline: Deadline,
    ) -> impl std::future::Future<Output = Result<IntrospectResult>> + Send;

    /// Execute checked SQL, binding `params` to the engine's native placeholders.
    fn execute(
        config: &ConnectionConfig,
        sql: &ReadOnlySql,
        params: &[serde_json::Value],
        caps: &Capabilities,
    ) -> impl std::future::Future<Output = Result<QueryResult>> + Send;
}

#[cfg(not(all(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "duckdb",
    feature = "clickhouse"
)))]
fn engine_not_enabled(engine: DatabaseType) -> PlenumError {
    PlenumError::invalid_input(format!(
        "Engine '{engine}' is not enabled. Build with --features {engine}."
    ))
}

/// Open, validate and close a connection on the engine named by `config`.
///
/// # Errors
/// Returns the engine's structured error, or `INVALID_INPUT` when it is not compiled in.
pub async fn validate_connection(
    config: &ConnectionConfig,
    deadline: Deadline,
) -> Result<ConnectionInfo> {
    match config.engine {
        #[cfg(feature = "sqlite")]
        DatabaseType::SQLite => sqlite::SqliteEngine::validate_connection(config, deadline).await,
        #[cfg(not(feature = "sqlite"))]
        DatabaseType::SQLite => Err(engine_not_enabled(DatabaseType::SQLite)),
        #[cfg(feature = "postgres")]
        DatabaseType::Postgres => {
            postgres::PostgresEngine::validate_connection(config, deadline).await
        }
        #[cfg(not(feature = "postgres"))]
        DatabaseType::Postgres => Err(engine_not_enabled(DatabaseType::Postgres)),
        #[cfg(feature = "mysql")]
        DatabaseType::MySQL => mysql::MySqlEngine::validate_connection(config, deadline).await,
        #[cfg(not(feature = "mysql"))]
        DatabaseType::MySQL => Err(engine_not_enabled(DatabaseType::MySQL)),
        #[cfg(feature = "duckdb")]
        DatabaseType::DuckDB => duckdb::DuckDbEngine::validate_connection(config, deadline).await,
        #[cfg(not(feature = "duckdb"))]
        DatabaseType::DuckDB => Err(engine_not_enabled(DatabaseType::DuckDB)),
        #[cfg(feature = "clickhouse")]
        DatabaseType::ClickHouse => {
            clickhouse::ClickHouseEngine::validate_connection(config, deadline).await
        }
        #[cfg(not(feature = "clickhouse"))]
        DatabaseType::ClickHouse => Err(engine_not_enabled(DatabaseType::ClickHouse)),
    }
}

/// Run an introspection operation on the engine named by `config`.
///
/// # Errors
/// Returns the engine's structured error, or `INVALID_INPUT` when it is not compiled in.
pub async fn introspect(
    config: &ConnectionConfig,
    operation: &IntrospectOperation,
    database: Option<&str>,
    schema: Option<&str>,
    deadline: Deadline,
) -> Result<IntrospectResult> {
    match config.engine {
        #[cfg(feature = "sqlite")]
        DatabaseType::SQLite => {
            sqlite::SqliteEngine::introspect(config, operation, database, schema, deadline).await
        }
        #[cfg(not(feature = "sqlite"))]
        DatabaseType::SQLite => Err(engine_not_enabled(DatabaseType::SQLite)),
        #[cfg(feature = "postgres")]
        DatabaseType::Postgres => {
            postgres::PostgresEngine::introspect(config, operation, database, schema, deadline)
                .await
        }
        #[cfg(not(feature = "postgres"))]
        DatabaseType::Postgres => Err(engine_not_enabled(DatabaseType::Postgres)),
        #[cfg(feature = "mysql")]
        DatabaseType::MySQL => {
            mysql::MySqlEngine::introspect(config, operation, database, schema, deadline).await
        }
        #[cfg(not(feature = "mysql"))]
        DatabaseType::MySQL => Err(engine_not_enabled(DatabaseType::MySQL)),
        #[cfg(feature = "duckdb")]
        DatabaseType::DuckDB => {
            duckdb::DuckDbEngine::introspect(config, operation, database, schema, deadline).await
        }
        #[cfg(not(feature = "duckdb"))]
        DatabaseType::DuckDB => Err(engine_not_enabled(DatabaseType::DuckDB)),
        #[cfg(feature = "clickhouse")]
        DatabaseType::ClickHouse => {
            clickhouse::ClickHouseEngine::introspect(config, operation, database, schema, deadline)
                .await
        }
        #[cfg(not(feature = "clickhouse"))]
        DatabaseType::ClickHouse => Err(engine_not_enabled(DatabaseType::ClickHouse)),
    }
}

/// Execute checked SQL on the engine named by `config`.
///
/// # Errors
/// Returns the engine's structured error, or `INVALID_INPUT` when it is not compiled in.
pub async fn execute(
    config: &ConnectionConfig,
    sql: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let mut result: QueryResult = match config.engine {
        #[cfg(feature = "sqlite")]
        DatabaseType::SQLite => sqlite::SqliteEngine::execute(config, sql, params, caps).await,
        #[cfg(not(feature = "sqlite"))]
        DatabaseType::SQLite => Err(engine_not_enabled(DatabaseType::SQLite)),
        #[cfg(feature = "postgres")]
        DatabaseType::Postgres => {
            postgres::PostgresEngine::execute(config, sql, params, caps).await
        }
        #[cfg(not(feature = "postgres"))]
        DatabaseType::Postgres => Err(engine_not_enabled(DatabaseType::Postgres)),
        #[cfg(feature = "mysql")]
        DatabaseType::MySQL => mysql::MySqlEngine::execute(config, sql, params, caps).await,
        #[cfg(not(feature = "mysql"))]
        DatabaseType::MySQL => Err(engine_not_enabled(DatabaseType::MySQL)),
        #[cfg(feature = "duckdb")]
        DatabaseType::DuckDB => duckdb::DuckDbEngine::execute(config, sql, params, caps).await,
        #[cfg(not(feature = "duckdb"))]
        DatabaseType::DuckDB => Err(engine_not_enabled(DatabaseType::DuckDB)),
        #[cfg(feature = "clickhouse")]
        DatabaseType::ClickHouse => {
            clickhouse::ClickHouseEngine::execute(config, sql, params, caps).await
        }
        #[cfg(not(feature = "clickhouse"))]
        DatabaseType::ClickHouse => Err(engine_not_enabled(DatabaseType::ClickHouse)),
    }?;
    if let Some(max_bytes) = caps.max_bytes {
        apply_byte_budget(&mut result, max_bytes);
    }
    Ok(result)
}

/// Check `sql` for the configured engine, then execute it.
///
/// # Errors
/// Returns `CAPABILITY_VIOLATION` when the check fails, otherwise as [`execute`].
pub async fn execute_sql(
    config: &ConnectionConfig,
    sql: &str,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    execute(config, &ReadOnlySql::check(sql, config.engine)?, params, caps).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_database_type_serialization() {
        assert_eq!(serde_json::to_string(&DatabaseType::Postgres).unwrap(), r#""postgres""#);
        assert_eq!(serde_json::to_string(&DatabaseType::MySQL).unwrap(), r#""mysql""#);
        assert_eq!(serde_json::to_string(&DatabaseType::SQLite).unwrap(), r#""sqlite""#);
        assert_eq!(serde_json::to_string(&DatabaseType::DuckDB).unwrap(), r#""duckdb""#);
        assert_eq!(serde_json::to_string(&DatabaseType::ClickHouse).unwrap(), r#""clickhouse""#);
    }

    #[test]
    fn debug_shows_whether_a_password_is_set_but_never_the_password() {
        let mut config = ConnectionConfig::postgres(
            "db.example".to_string(),
            5432,
            "app".to_string(),
            "hunter2".to_string(),
            "shop".to_string(),
        );
        for text in [format!("{config:?}"), format!("{config:#?}")] {
            assert!(!text.contains("hunter2"), "{text}");
            assert!(text.contains("db.example"), "{text}");
            assert!(text.contains("password: Some("), "{text}");
        }
        config.password = None;
        assert!(format!("{config:?}").contains("password: None"));
    }

    #[test]
    fn test_connection_config_constructors() {
        let pg_config = ConnectionConfig::postgres(
            "localhost".to_string(),
            5432,
            "user".to_string(),
            "pass".to_string(),
            "db".to_string(),
        );
        assert_eq!(pg_config.engine, DatabaseType::Postgres);
        assert_eq!(pg_config.port, Some(5432));
        assert!(pg_config.tls.is_none());

        let mysql_config = ConnectionConfig::mysql(
            "localhost".to_string(),
            3306,
            "user".to_string(),
            "pass".to_string(),
            "db".to_string(),
        );
        assert_eq!(mysql_config.engine, DatabaseType::MySQL);
        assert_eq!(mysql_config.port, Some(3306));
        assert!(mysql_config.tls.is_none());

        let clickhouse_config = ConnectionConfig::clickhouse(
            "localhost".to_string(),
            8123,
            "user".to_string(),
            "pass".to_string(),
            "db".to_string(),
        );
        assert_eq!(clickhouse_config.engine, DatabaseType::ClickHouse);
        assert_eq!(clickhouse_config.port, Some(8123));
        assert!(clickhouse_config.tls.is_none());

        let sqlite_config = ConnectionConfig::sqlite(PathBuf::from("/tmp/test.db"));
        assert_eq!(sqlite_config.engine, DatabaseType::SQLite);
        assert!(sqlite_config.file.is_some());
        assert!(sqlite_config.tls.is_none());

        let duckdb_config = ConnectionConfig::duckdb(PathBuf::from("/tmp/test.duckdb"));
        assert_eq!(duckdb_config.engine, DatabaseType::DuckDB);
        assert!(duckdb_config.file.is_some());
        assert!(duckdb_config.tls.is_none());
    }

    #[test]
    fn test_ssl_mode_serialization() {
        assert_eq!(serde_json::to_string(&SslMode::Disable).unwrap(), r#""disable""#);
        assert_eq!(serde_json::to_string(&SslMode::Require).unwrap(), r#""require""#);
        assert_eq!(serde_json::to_string(&SslMode::VerifyCa).unwrap(), r#""verify-ca""#);
        assert_eq!(serde_json::to_string(&SslMode::VerifyFull).unwrap(), r#""verify-full""#);
    }

    #[test]
    fn test_ssl_mode_default_is_disable() {
        let mode = SslMode::default();
        assert_eq!(mode, SslMode::Disable);
    }

    #[test]
    fn test_tls_config_serialization_omits_none_fields() {
        let tls = TlsConfig {
            sslmode: SslMode::Require,
            ca_cert: None,
            client_cert: None,
            client_key: None,
        };
        let json = serde_json::to_string(&tls).unwrap();
        assert!(json.contains("\"sslmode\":\"require\""));
        assert!(!json.contains("ca_cert"));
        assert!(!json.contains("client_cert"));
        assert!(!json.contains("client_key"));
    }

    #[test]
    fn test_connection_config_tls_roundtrip() {
        let mut config = ConnectionConfig::postgres(
            "localhost".to_string(),
            5432,
            "user".to_string(),
            "pass".to_string(),
            "db".to_string(),
        );
        config.tls = Some(TlsConfig {
            sslmode: SslMode::VerifyFull,
            ca_cert: Some(PathBuf::from("/etc/ssl/ca.pem")),
            client_cert: None,
            client_key: None,
        });

        let json = serde_json::to_string(&config).unwrap();
        let parsed: ConnectionConfig = serde_json::from_str(&json).unwrap();
        let tls = parsed.tls.unwrap();
        assert_eq!(tls.sslmode, SslMode::VerifyFull);
        assert_eq!(tls.ca_cert, Some(PathBuf::from("/etc/ssl/ca.pem")));
    }

    #[test]
    fn test_connection_config_tls_absent_omits_field() {
        let config = ConnectionConfig::postgres(
            "localhost".to_string(),
            5432,
            "user".to_string(),
            "pass".to_string(),
            "db".to_string(),
        );
        let json = serde_json::to_string(&config).unwrap();
        assert!(!json.contains("\"tls\""));
    }

    #[test]
    fn test_capabilities_defaults() {
        let caps = Capabilities::default();
        assert!(caps.max_rows.is_none());
        assert!(caps.max_bytes.is_none());
        assert!(caps.deadline.left().is_none());
    }

    #[test]
    fn test_apply_byte_budget_truncates_at_row_boundary() {
        use serde_json::json;
        let mut result = QueryResult {
            columns: vec!["v".to_string()],
            rows: vec![
                vec![json!("aaaaaaaaaa")],
                vec![json!("bbbbbbbbbb")],
                vec![json!("cccccccccc")],
            ],
            rows_affected: None,
            execution_ms: 0,
            rows_truncated: false,
            truncated_by: None,
            plan: None,
        };
        apply_byte_budget(&mut result, 30);
        assert_eq!(result.rows.len(), 2);
        assert!(result.rows_truncated);
        assert_eq!(result.truncated_by.as_deref(), Some("bytes"));
    }

    #[test]
    fn test_apply_byte_budget_no_truncation_when_under_budget() {
        use serde_json::json;
        let mut result = QueryResult {
            columns: vec!["v".to_string()],
            rows: vec![vec![json!(1)], vec![json!(2)]],
            rows_affected: None,
            execution_ms: 0,
            rows_truncated: false,
            truncated_by: None,
            plan: None,
        };
        apply_byte_budget(&mut result, 1_000_000);
        assert_eq!(result.rows.len(), 2);
        assert!(!result.rows_truncated);
        assert!(result.truncated_by.is_none());
    }

    #[test]
    fn test_apply_byte_budget_zero_budget_returns_empty() {
        use serde_json::json;
        let mut result = QueryResult {
            columns: vec!["v".to_string()],
            rows: vec![vec![json!(1)]],
            rows_affected: None,
            execution_ms: 0,
            rows_truncated: false,
            truncated_by: None,
            plan: None,
        };
        apply_byte_budget(&mut result, 0);
        assert_eq!(result.rows.len(), 0);
        assert!(result.rows_truncated);
        assert_eq!(result.truncated_by.as_deref(), Some("bytes"));
    }
}
