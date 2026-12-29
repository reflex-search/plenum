//! `DuckDB` engine. Files open read-only, so `DuckDB` itself also rejects writes.

mod explain;
mod introspect;
mod query;
mod sql;
mod timer;
mod values;

use duckdb::{AccessMode, Config, Connection};
use std::fmt::Display;
use std::future::{ready, Future};
use std::time::Instant;

use crate::capability::ReadOnlySql;
use crate::engine::file_access::write_access;
use crate::engine::{
    Capabilities, ConnectionConfig, ConnectionInfo, DatabaseEngine, DatabaseType, Deadline,
    ExplainFormat, IntrospectOperation, IntrospectResult, QueryResult,
};
use crate::error::{PlenumError, Result};
use timer::Timer;

/// `DuckDB` database engine implementation
pub struct DuckDbEngine;

const DEFAULT_SCHEMA: &str = "main";

impl DatabaseEngine for DuckDbEngine {
    fn validate_connection(
        config: &ConnectionConfig,
        deadline: Deadline,
    ) -> impl Future<Output = Result<ConnectionInfo>> + Send {
        ready(connection_info(config, deadline))
    }

    fn introspect(
        config: &ConnectionConfig,
        operation: &IntrospectOperation,
        database: Option<&str>,
        schema: Option<&str>,
        deadline: Deadline,
    ) -> impl Future<Output = Result<IntrospectResult>> + Send {
        ready(introspect(config, operation, database, schema, deadline))
    }

    fn execute(
        config: &ConnectionConfig,
        sql: &ReadOnlySql,
        params: &[serde_json::Value],
        caps: &Capabilities,
    ) -> impl Future<Output = Result<QueryResult>> + Send {
        ready(execute(config, sql, params, caps))
    }
}

fn connection_info(config: &ConnectionConfig, deadline: Deadline) -> Result<ConnectionInfo> {
    let path = database_path(config)?;
    let conn = open(path, config.isolated)?;
    let _timer = start_timer(&conn, deadline)?;
    let version: String = conn.query_row(sql::VERSION, [], |row| row.get(0)).map_err(|e| {
        PlenumError::connection_failed(format!("Failed to query DuckDB version: {e}"))
    })?;
    let file_name = std::path::Path::new(path).file_name().and_then(|name| name.to_str());

    Ok(ConnectionInfo {
        server_info: format!("DuckDB {version}"),
        database_version: version,
        connected_database: file_name.unwrap_or(path).to_string(),
        user: "N/A".to_string(),
        write_access: write_access(path),
    })
}

fn introspect(
    config: &ConnectionConfig,
    operation: &IntrospectOperation,
    database: Option<&str>,
    schema: Option<&str>,
    deadline: Deadline,
) -> Result<IntrospectResult> {
    let path = database_path(config)?;
    if database.is_some() {
        return Err(PlenumError::invalid_input(
            "DuckDB does not support --database parameter (use a different connection config to target a different database file)",
        ));
    }
    let conn = open(path, config.isolated)?;
    let _timer = start_timer(&conn, deadline)?;
    deadline.interrupted(introspect::run(&conn, operation, schema.unwrap_or(DEFAULT_SCHEMA)))
}

fn execute(
    config: &ConnectionConfig,
    sql: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let path = database_path(config)?;
    if sql.engine() != DatabaseType::DuckDB {
        return Err(PlenumError::invalid_input(format!(
            "SQL was checked for {}, not duckdb",
            sql.engine()
        )));
    }

    let conn = open(path, config.isolated)?;
    let _timer = start_timer(&conn, caps.deadline)?;

    let start = Instant::now();
    let mut result = if caps.explain_format == Some(ExplainFormat::Structured) {
        let statement = sql.explained_statement().ok_or_else(|| {
            PlenumError::invalid_input(
                "--explain-format structured requires an EXPLAIN statement; \
                 non-EXPLAIN queries must omit this flag",
            )
        })?;
        QueryResult {
            plan: Some(explain::structured_plan(&conn, &statement)?),
            ..QueryResult::default()
        }
    } else {
        query::run(&conn, sql.as_str(), params, caps)?
    };
    result.execution_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(result)
}

fn start_timer(conn: &Connection, deadline: Deadline) -> Result<Option<Timer>> {
    let Some(left) = deadline.left() else { return Ok(None) };
    let handle = conn.interrupt_handle();
    Timer::start(left, move || handle.interrupt()).map(Some)
}

fn database_path(config: &ConnectionConfig) -> Result<&str> {
    if config.engine != DatabaseType::DuckDB {
        return Err(PlenumError::invalid_input(format!(
            "Expected DuckDB engine, got {}",
            config.engine
        )));
    }
    config
        .file
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("DuckDB requires 'file' parameter"))?
        .to_str()
        .ok_or_else(|| {
            PlenumError::invalid_input("DuckDB file path contains invalid UTF-8 characters")
        })
}

/// `:memory:` cannot open read-only, but it holds nothing to protect.
fn open(path: &str, isolated: bool) -> Result<Connection> {
    let mut config = Config::default();
    if path != ":memory:" {
        config = config
            .access_mode(AccessMode::ReadOnly)
            .map_err(driver_error("configure read-only mode"))?;
    }
    if isolated {
        config = isolate(config).map_err(driver_error("configure isolation"))?;
    }
    Connection::open_with_flags(path, config)
        .map_err(|e| PlenumError::connection_failed(format!("Failed to open DuckDB database: {e}")))
}

/// Leave SQL only the opened database: no other files, no URLs, no extensions, no way back.
fn isolate(config: Config) -> duckdb::Result<Config> {
    config
        .enable_external_access(false)?
        .enable_autoload_extension(false)?
        .with("lock_configuration", "true")
}

fn driver_error<E: Display>(action: &str) -> impl FnOnce(E) -> PlenumError + '_ {
    move |e| PlenumError::engine_error("duckdb", format!("Failed to {action}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub(super) fn fixture_path(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        std::env::temp_dir().join(format!("plenum_duckdb_{tag}_{pid}_{id}.duckdb"))
    }

    #[tokio::test]
    async fn test_validate_connection_memory() {
        let config = ConnectionConfig::duckdb(":memory:".into());
        let result = DuckDbEngine::validate_connection(&config, Deadline::default()).await;
        assert!(result.is_ok(), "validate failed: {:?}", result.err());

        let info = result.unwrap();
        assert!(info.database_version.starts_with('v'), "unexpected: {}", info.database_version);
        assert!(info.server_info.contains("DuckDB"));
        assert_eq!(info.connected_database, ":memory:");
        assert_eq!(info.user, "N/A");
    }

    #[tokio::test]
    async fn test_validate_connection_wrong_engine() {
        let mut config = ConnectionConfig::duckdb(":memory:".into());
        config.engine = DatabaseType::SQLite;

        let result = DuckDbEngine::validate_connection(&config, Deadline::default()).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message().contains("Expected DuckDB engine"));
    }

    #[tokio::test]
    async fn test_validate_connection_missing_file() {
        let config = ConnectionConfig {
            engine: DatabaseType::DuckDB,
            file: None,
            tls: None,
            isolated: false,
            host: None,
            port: None,
            user: None,
            password: None,
            database: None,
        };

        let result = DuckDbEngine::validate_connection(&config, Deadline::default()).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message().contains("DuckDB requires 'file' parameter"));
    }

    #[tokio::test]
    async fn test_validate_connection_nonexistent_file() {
        let config =
            ConnectionConfig::duckdb(std::env::temp_dir().join("plenum_no_such_file.duckdb"));
        let result = DuckDbEngine::validate_connection(&config, Deadline::default()).await;
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().error_code(), "CONNECTION_FAILED");
    }

    #[test]
    fn test_duckdb_session_read_only_enforcement() {
        let temp_file = fixture_path("session_ro");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch("CREATE TABLE t (id INTEGER)").expect("seed");
        }

        let conn =
            open(temp_file.to_str().unwrap(), false).expect("Failed to open read-only connection");

        let insert_result = conn.execute("INSERT INTO t VALUES (1)", []);
        assert!(insert_result.is_err(), "INSERT must be rejected at the DuckDB storage layer");

        let create_result = conn.execute("CREATE TABLE t2 (id INTEGER)", []);
        assert!(
            create_result.is_err(),
            "CREATE TABLE must be rejected at the DuckDB storage layer"
        );

        let _ = std::fs::remove_file(&temp_file);
    }
}
