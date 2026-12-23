//! `ClickHouse` engine, over the server's HTTP interface.

mod access;
mod connect;
mod error;
mod explain;
mod introspect;
mod params;
mod query;
mod rows;
mod sql;
#[cfg(test)]
mod tests;
mod types;
mod values;

use self::connect::Session;
use crate::capability::ReadOnlySql;
use crate::engine::{
    Capabilities, ConnectionConfig, ConnectionInfo, DatabaseEngine, DatabaseType,
    IntrospectOperation, IntrospectResult, QueryResult,
};
use crate::error::{PlenumError, Result};

/// `ClickHouse` database engine implementation
pub struct ClickHouseEngine;

impl DatabaseEngine for ClickHouseEngine {
    async fn validate_connection(config: &ConnectionConfig) -> Result<ConnectionInfo> {
        require_clickhouse(config)?;
        let session = Session::open(config).await?;
        let write_access = access::write_access(&session).await;
        Ok(ConnectionInfo {
            write_access,
            server_info: format!("ClickHouse {}", session.version),
            database_version: session.version,
            connected_database: session.database,
            user: session.user,
        })
    }

    async fn introspect(
        config: &ConnectionConfig,
        operation: &IntrospectOperation,
        database: Option<&str>,
        schema: Option<&str>,
    ) -> Result<IntrospectResult> {
        require_clickhouse(config)?;
        let mut config = config.clone();
        if let Some(database) = database {
            config.database = Some(database.to_string());
        }
        let session = Session::open(&config).await?;
        let selected = schema.or_else(|| config.database.as_deref().filter(|name| *name != "*"));
        introspect::run(&session, operation, selected).await
    }

    async fn execute(
        config: &ConnectionConfig,
        sql: &ReadOnlySql,
        params: &[serde_json::Value],
        caps: &Capabilities,
    ) -> Result<QueryResult> {
        require_clickhouse(config)?;
        if sql.engine() != DatabaseType::ClickHouse {
            return Err(PlenumError::invalid_input(format!(
                "SQL was checked for {}, not clickhouse",
                sql.engine()
            )));
        }
        query::run(&Session::open(config).await?, sql, params, caps).await
    }
}

fn require_clickhouse(config: &ConnectionConfig) -> Result<()> {
    if config.engine == DatabaseType::ClickHouse {
        return Ok(());
    }
    Err(PlenumError::invalid_input(format!("Expected ClickHouse engine, got {}", config.engine)))
}
