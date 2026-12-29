//! `PostgreSQL` engine.

mod access;
mod calendar;
mod connect;
mod cursor;
mod error;
mod explain;
mod introspect;
mod query;
mod sql;
#[cfg(test)]
mod tests;
mod text;
mod values;

use tokio_postgres::Client;

use self::connect::Session;
use self::error::connection_error;
use self::values::column;
use crate::capability::ReadOnlySql;
use crate::engine::{
    Capabilities, ConnectionConfig, ConnectionInfo, DatabaseEngine, DatabaseType, Deadline,
    IntrospectOperation, IntrospectResult, QueryResult,
};
use crate::error::{PlenumError, Result};

/// `PostgreSQL` database engine implementation
pub struct PostgresEngine;

impl DatabaseEngine for PostgresEngine {
    async fn validate_connection(
        config: &ConnectionConfig,
        deadline: Deadline,
    ) -> Result<ConnectionInfo> {
        require_postgres(config)?;
        let session = Session::open(config, deadline).await?;
        let info = deadline.connect(server_info(session.client(), config)).await;
        session.close(info).await
    }

    async fn introspect(
        config: &ConnectionConfig,
        operation: &IntrospectOperation,
        database: Option<&str>,
        schema: Option<&str>,
        deadline: Deadline,
    ) -> Result<IntrospectResult> {
        require_postgres(config)?;
        let mut config = config.clone();
        if let Some(database) = database {
            config.database = Some(database.to_string());
        }
        let session = Session::open(&config, deadline).await?;
        let work = async {
            if let Some(left) = deadline.left() {
                query::limit_server(session.client(), query::with_grace(left)).await?;
            }
            introspect::run(session.client(), operation, schema).await
        };
        let result = deadline.work(work).await;
        session.close(result).await
    }

    async fn execute(
        config: &ConnectionConfig,
        sql: &ReadOnlySql,
        params: &[serde_json::Value],
        caps: &Capabilities,
    ) -> Result<QueryResult> {
        require_postgres(config)?;
        if sql.engine() != DatabaseType::Postgres {
            return Err(PlenumError::invalid_input(format!(
                "SQL was checked for {}, not postgres",
                sql.engine()
            )));
        }
        let mut session = Session::open(config, caps.deadline).await?;
        let result = query::run(session.client_mut(), sql, params, caps).await;
        session.close(result).await
    }
}

fn require_postgres(config: &ConnectionConfig) -> Result<()> {
    if config.engine == DatabaseType::Postgres {
        return Ok(());
    }
    Err(PlenumError::invalid_input(format!("Expected PostgreSQL engine, got {}", config.engine)))
}

async fn server_info(client: &Client, config: &ConnectionConfig) -> Result<ConnectionInfo> {
    let row = client
        .query_one(sql::SERVER_INFO, &[])
        .await
        .map_err(|e| connection_error("query PostgreSQL server information", &e))?;
    let server_info: String = column(&row, 0, "server version")?;
    let database: String = column(&row, 1, "current database")?;
    let connected_database = if config.database.as_deref() == Some("*") {
        format!("{database} (wildcard mode - use --schema to introspect specific database)")
    } else {
        database
    };
    Ok(ConnectionInfo {
        database_version: server_info.split_whitespace().nth(1).unwrap_or("unknown").to_string(),
        server_info,
        connected_database,
        user: column(&row, 2, "current user")?,
        write_access: access::write_access(client).await,
    })
}
