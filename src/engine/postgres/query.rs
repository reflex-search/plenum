//! Checked statements, their limits and their results.

use std::time::{Duration, Instant};

use tokio_postgres::types::ToSql;
use tokio_postgres::Client;

use super::error::{engine_error, execute_error, query_error};
use super::values::{json_to_param, Param};
use super::{cursor, explain, sql};
use crate::capability::ReadOnlySql;
use crate::engine::{Capabilities, ExplainFormat, QueryResult};
use crate::error::{PlenumError, Result};

/// The client waits this much longer than the server's own `statement_timeout`.
const CLIENT_TIMEOUT_GRACE: Duration = Duration::from_secs(5);

pub(super) async fn run(
    client: &mut Client,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let timeout = caps.timeout_ms.map(Duration::from_millis);
    if let Some(limit) = timeout {
        client
            .execute(&sql::set_statement_timeout(limit), &[])
            .await
            .map_err(|e| engine_error("set statement_timeout", &e))?;
    }

    let start = Instant::now();
    let deadline = timeout.and_then(|limit| start.checked_add(limit));
    let work = dispatch(client, statement, params, caps, deadline);
    let mut result = if let Some(limit) = timeout {
        let backstop = client_deadline(limit);
        tokio::time::timeout(backstop, work).await.map_err(|_| {
            PlenumError::query_timeout(format!(
                "Client-side timeout of {}ms exceeded (server-side statement_timeout should have fired first)",
                backstop.as_millis()
            ))
        })??
    } else {
        work.await?
    };
    result.execution_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(result)
}

pub(super) fn client_deadline(server_limit: Duration) -> Duration {
    server_limit.saturating_add(CLIENT_TIMEOUT_GRACE)
}

async fn dispatch(
    client: &mut Client,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
    deadline: Option<Instant>,
) -> Result<QueryResult> {
    if caps.explain_format != Some(ExplainFormat::Structured) {
        return fetch(client, statement.as_str(), params, caps, deadline).await;
    }
    let explained = statement.explained_statement().ok_or_else(|| {
        PlenumError::invalid_input(
            "--explain-format structured requires an EXPLAIN statement; \
             non-EXPLAIN queries must omit this flag",
        )
    })?;
    let plan = explain::structured(client, &explained).await?;
    Ok(QueryResult { plan: Some(plan), ..QueryResult::default() })
}

async fn fetch(
    client: &mut Client,
    query: &str,
    params: &[serde_json::Value],
    caps: &Capabilities,
    deadline: Option<Instant>,
) -> Result<QueryResult> {
    let statement = client.prepare(query).await.map_err(|e| query_error("prepare query", &e))?;
    let types = statement.params();
    if params.len() != types.len() {
        return Err(PlenumError::invalid_input(format!(
            "The statement expects {} parameters, got {}",
            types.len(),
            params.len()
        )));
    }
    let params: Vec<Param> = (1..)
        .zip(params.iter().zip(types))
        .map(|(position, (value, expected))| json_to_param(position, value, expected))
        .collect::<Result<_>>()?;
    let params: Vec<&(dyn ToSql + Sync)> = params
        .iter()
        .map(|param| {
            let param: &(dyn ToSql + Sync) = param;
            param
        })
        .collect();

    if statement.columns().is_empty() {
        let affected =
            client.execute(&statement, &params).await.map_err(|e| execute_error(&e, types))?;
        return Ok(QueryResult { rows_affected: Some(affected), ..QueryResult::default() });
    }

    cursor::read(client, &statement, &params, caps, deadline).await
}
