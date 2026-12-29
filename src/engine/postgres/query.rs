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

/// The second limit, on the side that should not end the work, is this much later.
const TIMEOUT_GRACE: Duration = Duration::from_secs(5);

pub(super) async fn run(
    client: &mut Client,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let Some(left) = caps.deadline.left() else {
        return timed(client, statement, params, caps).await;
    };
    caps.deadline.work(limit_server(client, left)).await?;
    let work = timed(client, statement, params, caps);
    tokio::time::timeout(with_grace(left), work).await.unwrap_or_else(|_| {
        Err(PlenumError::query_timeout(format!(
            "No answer {}ms after the time ran out (server-side statement_timeout should have fired first)",
            TIMEOUT_GRACE.as_millis()
        )))
    })
}

pub(super) const fn with_grace(limit: Duration) -> Duration {
    limit.saturating_add(TIMEOUT_GRACE)
}

/// Let the server cancel each later statement that takes longer than `limit`.
pub(super) async fn limit_server(client: &Client, limit: Duration) -> Result<()> {
    let set = client.execute(&sql::set_statement_timeout(limit), &[]).await;
    set.map(|_| ()).map_err(|e| engine_error("set statement_timeout", &e))
}

async fn timed(
    client: &mut Client,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let start = Instant::now();
    let mut result = dispatch(client, statement, params, caps).await?;
    result.execution_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(result)
}

async fn dispatch(
    client: &mut Client,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    if caps.explain_format != Some(ExplainFormat::Structured) {
        return fetch(client, statement.as_str(), params, caps).await;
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

    cursor::read(client, &statement, &params, caps).await
}
