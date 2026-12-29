//! `SQLite` engine. Files open read-only, so `SQLite` itself also rejects writes.

mod definition;
mod explain;
mod introspect;
mod query;
mod sql;
mod timer;
mod values;

use rusqlite::{Connection, OpenFlags};
use std::fmt::Display;
use std::future::{ready, Future};
use std::time::{Duration, Instant};

use crate::capability::ReadOnlySql;
use crate::engine::file_access::write_access;
use crate::engine::{
    Capabilities, ConnectionConfig, ConnectionInfo, DatabaseEngine, DatabaseType, Deadline,
    ExplainFormat, IntrospectOperation, IntrospectResult, QueryResult,
};
use crate::error::{PlenumError, Result};
use timer::Timer;

/// `SQLite` database engine implementation
pub struct SqliteEngine;

impl DatabaseEngine for SqliteEngine {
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
    let conn = open_read_only(path)?;
    let _timer = start_timer(&conn, deadline)?;
    let version: String = conn.query_row(sql::VERSION, [], |row| row.get(0)).map_err(|e| {
        PlenumError::connection_failed(format!("Failed to query SQLite version: {e}"))
    })?;
    let file_name = std::path::Path::new(path).file_name().and_then(|name| name.to_str());

    Ok(ConnectionInfo {
        server_info: format!("SQLite {version}"),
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
            "SQLite does not support --database parameter (use different connection config to target different database file)",
        ));
    }
    if schema.is_some() {
        return Err(PlenumError::invalid_input(
            "SQLite does not support --schema parameter (SQLite has no schema concept)",
        ));
    }
    let conn = open_read_only(path)?;
    let _timer = start_timer(&conn, deadline)?;
    deadline.interrupted(introspect::run(&conn, operation))
}

fn execute(
    config: &ConnectionConfig,
    sql: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let path = database_path(config)?;
    if sql.engine() != DatabaseType::SQLite {
        return Err(PlenumError::invalid_input(format!(
            "SQL was checked for {}, not sqlite",
            sql.engine()
        )));
    }

    let conn = open_read_only(path)?;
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

const MAX_BUSY_TIMEOUT: Duration = Duration::from_millis(2_147_483_647);

/// Waiting for a lock cannot be interrupted, so it ends by itself just after the deadline.
fn start_timer(conn: &Connection, deadline: Deadline) -> Result<Option<Timer>> {
    let Some(left) = deadline.left() else { return Ok(None) };
    let busy = left.saturating_add(Duration::from_millis(1)).min(MAX_BUSY_TIMEOUT);
    conn.busy_timeout(busy).map_err(driver_error("set busy_timeout"))?;
    let handle = conn.get_interrupt_handle();
    Timer::start(left, move || handle.interrupt()).map(Some)
}

fn database_path(config: &ConnectionConfig) -> Result<&str> {
    if config.engine != DatabaseType::SQLite {
        return Err(PlenumError::invalid_input(format!(
            "Expected SQLite engine, got {}",
            config.engine
        )));
    }
    config
        .file
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("SQLite requires 'file' parameter"))?
        .to_str()
        .ok_or_else(|| {
            PlenumError::invalid_input("SQLite file path contains invalid UTF-8 characters")
        })
}

fn open_read_only(path: &str) -> Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| PlenumError::connection_failed(format!("Failed to open SQLite database: {e}")))
}

fn driver_error<E: Display>(action: &str) -> impl FnOnce(E) -> PlenumError + '_ {
    move |e| PlenumError::engine_error("sqlite", format!("Failed to {action}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_validate_connection_memory() {
        let config = ConnectionConfig::sqlite(":memory:".into());
        let result = SqliteEngine::validate_connection(&config, Deadline::default()).await;
        assert!(result.is_ok());

        let info = result.unwrap();
        assert!(info.database_version.starts_with("3."));
        assert!(info.server_info.contains("SQLite"));
        assert_eq!(info.connected_database, ":memory:");
        assert_eq!(info.user, "N/A");
    }

    #[tokio::test]
    async fn test_validate_connection_wrong_engine() {
        let mut config = ConnectionConfig::sqlite(":memory:".into());
        config.engine = DatabaseType::Postgres;

        let result = SqliteEngine::validate_connection(&config, Deadline::default()).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message().contains("Expected SQLite engine"));
    }

    #[tokio::test]
    async fn test_validate_connection_missing_file() {
        let config = ConnectionConfig {
            engine: DatabaseType::SQLite,
            file: None,
            tls: None,
            isolated: false,
            host: None,
            port: None,
            user: None,
            password: None,
            database: None,
        };

        let result = SqliteEngine::validate_connection(&config, Deadline::default()).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message().contains("SQLite requires 'file' parameter"));
    }

    #[test]
    fn test_sqlite_session_read_only_enforcement() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_session_ro_sqlite.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("CREATE TABLE t (id INTEGER)", []).expect("Failed to create table");
        }

        let path_str = temp_file.to_str().unwrap();
        let conn = open_read_only(path_str).expect("Failed to open read-only connection");

        let insert_result = conn.execute("INSERT INTO t (id) VALUES (1)", []);
        assert!(insert_result.is_err(), "INSERT must be rejected at the SQLite session layer");

        let create_result = conn.execute("CREATE TABLE t2 (id INTEGER)", []);
        assert!(
            create_result.is_err(),
            "CREATE TABLE must be rejected at the SQLite session layer"
        );

        let _ = std::fs::remove_file(&temp_file);
    }
}
