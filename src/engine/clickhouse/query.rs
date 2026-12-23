//! Checked statements, their limits and their results.

use std::time::{Duration, Instant};

use super::connect::Session;
use super::error::query_error;
use super::{explain, params};
use crate::capability::ReadOnlySql;
use crate::engine::{Capabilities, ExplainFormat, QueryResult};
use crate::error::{PlenumError, Result};

/// The deadline holds on both sides: the server gets it as `max_execution_time`, and the client
/// closes the connection, which also ends the query on the server.
pub(super) async fn run(
    session: &Session,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let start = Instant::now();
    let work = dispatch(session, statement, params, caps);
    let mut result = if let Some(limit) = caps.timeout_ms.map(Duration::from_millis) {
        tokio::time::timeout(limit, work).await.map_err(|_| {
            PlenumError::query_timeout(format!(
                "Query exceeded the client-side timeout of {}ms",
                limit.as_millis()
            ))
        })??
    } else {
        work.await?
    };
    result.execution_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(result)
}

async fn dispatch(
    session: &Session,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let params = params::bind(&statement.clickhouse_placeholders(), params)?;
    let limit = caps.timeout_ms.map(Duration::from_millis);
    if caps.explain_format == Some(ExplainFormat::Structured) {
        let explained = statement.explained_statement().ok_or_else(|| {
            PlenumError::invalid_input(
                "--explain-format structured requires an EXPLAIN statement; \
                 non-EXPLAIN queries must omit this flag",
            )
        })?;
        let plan = explain::structured(session, &explained, &params, limit).await?;
        return Ok(QueryResult { plan: Some(plan), ..QueryResult::default() });
    }
    if statement.asks_for_clickhouse_totals() {
        return Err(PlenumError::invalid_input(
            "The server sends the WITH TOTALS row outside the result, where it would be lost. Use \
             WITH ROLLUP, or compute the totals in a second query",
        ));
    }

    let mut answer =
        session.rows(statement.as_str(), &params, limit).await.map_err(|e| query_error(&e))?;
    let mut result =
        QueryResult { columns: std::mem::take(&mut answer.columns), ..QueryResult::default() };
    let mut to_skip = caps.offset.unwrap_or(0);
    while let Some(row) = answer.next().await.map_err(|e| query_error(&e))? {
        if to_skip > 0 {
            to_skip -= 1;
        } else if caps.max_rows.is_some_and(|max| result.rows.len() >= max) {
            result.rows_truncated = true;
            break;
        } else {
            result.rows.push(row);
        }
    }
    Ok(result)
}
