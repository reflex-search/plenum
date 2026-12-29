//! `MySQL` engine, also used for `MariaDB`.

mod access;
mod connect;
mod error;
mod explain;
mod introspect;
mod query;
mod sql;
#[cfg(test)]
mod tests;
mod values;

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row};

use self::error::connection_error;
use self::values::column;
use crate::capability::ReadOnlySql;
use crate::engine::{
    Capabilities, ConnectionConfig, ConnectionInfo, DatabaseEngine, DatabaseType, Deadline,
    IntrospectOperation, IntrospectResult, QueryResult,
};
use crate::error::{PlenumError, Result};

/// `MySQL` database engine implementation
pub struct MySqlEngine;

impl DatabaseEngine for MySqlEngine {
    async fn validate_connection(
        config: &ConnectionConfig,
        deadline: Deadline,
    ) -> Result<ConnectionInfo> {
        require_mysql(config)?;
        let mut conn = connect::open(config, deadline).await?;
        let info = deadline.connect(server_info(&mut conn)).await;
        connect::close(conn, info).await
    }

    async fn introspect(
        config: &ConnectionConfig,
        operation: &IntrospectOperation,
        database: Option<&str>,
        schema: Option<&str>,
        deadline: Deadline,
    ) -> Result<IntrospectResult> {
        require_mysql(config)?;
        let mut config = config.clone();
        if let Some(database) = database {
            config.database = Some(database.to_string());
        }
        let mut conn = connect::open(&config, deadline).await?;
        let work = async {
            query::limit_server(&mut conn, deadline).await?;
            introspect::run(&mut conn, operation, schema).await
        };
        let result = deadline.work(work).await;
        connect::close(conn, result).await
    }

    async fn execute(
        config: &ConnectionConfig,
        sql: &ReadOnlySql,
        params: &[serde_json::Value],
        caps: &Capabilities,
    ) -> Result<QueryResult> {
        require_mysql(config)?;
        if sql.engine() != DatabaseType::MySQL {
            return Err(PlenumError::invalid_input(format!(
                "SQL was checked for {}, not mysql",
                sql.engine()
            )));
        }
        let mut conn = connect::open(config, caps.deadline).await?;
        let result = query::run(&mut conn, sql, params, caps).await;
        if query::left_early(&result) {
            connect::abandon(conn).await;
            return result;
        }
        connect::close(conn, result).await
    }
}

fn require_mysql(config: &ConnectionConfig) -> Result<()> {
    if config.engine == DatabaseType::MySQL {
        return Ok(());
    }
    Err(PlenumError::invalid_input(format!("Expected MySQL engine, got {}", config.engine)))
}

async fn server_info(conn: &mut Conn) -> Result<ConnectionInfo> {
    let row: Row = conn
        .query_first(sql::SERVER_INFO)
        .await
        .map_err(|e| connection_error("query MySQL server information", &e))?
        .ok_or_else(|| PlenumError::connection_failed("No server information returned"))?;
    let (database_version, server_info) =
        parse_version(&column::<String>(&row, 0, "version string")?);
    Ok(ConnectionInfo {
        database_version,
        server_info,
        connected_database: column::<Option<String>>(&row, 1, "current database")?
            .unwrap_or_else(|| "(no database selected)".to_string()),
        user: column(&row, 2, "user")?,
        write_access: access::write_access(conn).await,
    })
}

/// `8.0.35` is `MySQL`; `10.11.2-MariaDB` is `MariaDB`.
fn parse_version(version: &str) -> (String, String) {
    let (product, number) = if version.to_lowercase().contains("mariadb") {
        ("MariaDB", version.split('-').next())
    } else {
        ("MySQL", version.split_whitespace().next())
    };
    let number = number.unwrap_or(version);
    (number.to_string(), format!("{product} {number}"))
}
