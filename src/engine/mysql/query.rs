//! Checked statements, their limits and their results.

use std::time::{Duration, Instant};

use mysql_async::prelude::{Protocol, Queryable};
use mysql_async::{Conn, Params, Row};

use super::error::{engine_error, is_not_preparable, query_error};
use super::values::{json_to_param, row_to_json};
use super::{explain, sql};
use crate::capability::ReadOnlySql;
use crate::engine::{Capabilities, ExplainFormat, QueryResult};
use crate::error::{PlenumError, Result};

/// The server's own `MAX_EXECUTION_TIME` is this much longer than the client's deadline.
const SERVER_TIMEOUT_GRACE: Duration = Duration::from_secs(5);

pub(super) enum Outcome {
    Rows(Vec<Row>),
    Affected(u64),
}

pub(super) async fn run(
    conn: &mut Conn,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    let timeout = caps.timeout_ms.map(Duration::from_millis);
    if let Some(deadline) = timeout {
        conn.query_drop(sql::set_max_execution_time(server_limit(deadline)))
            .await
            .map_err(|e| engine_error("set MAX_EXECUTION_TIME", &e))?;
    }

    let start = Instant::now();
    let work = dispatch(conn, statement, params, caps);
    let mut result = if let Some(deadline) = timeout {
        tokio::time::timeout(deadline, work).await.map_err(|_| {
            PlenumError::query_timeout(format!(
                "Query exceeded the client-side timeout of {}ms",
                deadline.as_millis()
            ))
        })??
    } else {
        work.await?
    };
    result.execution_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(result)
}

pub(super) fn server_limit(client_deadline: Duration) -> Duration {
    client_deadline.saturating_add(SERVER_TIMEOUT_GRACE)
}

async fn dispatch(
    conn: &mut Conn,
    statement: &ReadOnlySql,
    params: &[serde_json::Value],
    caps: &Capabilities,
) -> Result<QueryResult> {
    if caps.explain_format == Some(ExplainFormat::Structured) {
        let explained = statement.explained_statement().ok_or_else(|| {
            PlenumError::invalid_input(
                "--explain-format structured requires an EXPLAIN statement; \
                 non-EXPLAIN queries must omit this flag",
            )
        })?;
        let plan = explain::structured(conn, &explained).await?;
        return Ok(QueryResult { plan: Some(plan), ..empty_result() });
    }

    let outcome = if params.is_empty() {
        run_text(conn, statement.as_str(), "execute query").await?
    } else {
        let params = params.iter().map(json_to_param).collect::<Result<_>>()?;
        let result = conn.exec_iter(statement.as_str(), Params::Positional(params)).await;
        collect(result, "execute query").await?
    };
    Ok(match outcome {
        Outcome::Rows(rows) => page(rows, caps)?,
        Outcome::Affected(rows) => QueryResult { rows_affected: Some(rows), ..empty_result() },
    })
}

/// Run one statement over the text protocol, which transaction control needs.
///
/// The protocol runs every statement in the string, so the server must first
/// parse it as a single one.
pub(super) async fn run_text(conn: &mut Conn, sql: &str, action: &str) -> Result<Outcome> {
    match conn.prep(sql).await {
        Ok(_) => {}
        Err(e) if is_not_preparable(&e) => {
            conn.query_drop(sql::CLEAR_DIAGNOSTICS).await.map_err(|e| query_error(action, &e))?;
        }
        Err(e) => return Err(query_error(action, &e)),
    }
    collect(conn.query_iter(sql).await, action).await
}

async fn collect<P: Protocol>(
    result: mysql_async::Result<mysql_async::QueryResult<'_, '_, P>>,
    action: &str,
) -> Result<Outcome> {
    let mut result = result.map_err(|e| query_error(action, &e))?;
    if result.columns_ref().is_empty() {
        let affected = result.affected_rows();
        result.drop_result().await.map_err(|e| query_error(action, &e))?;
        return Ok(Outcome::Affected(affected));
    }
    result.collect().await.map(Outcome::Rows).map_err(|e| query_error(action, &e))
}

/// Column names come from the first row, so an empty result has none.
fn page(rows: Vec<Row>, caps: &Capabilities) -> Result<QueryResult> {
    let columns = rows.first().map_or_else(Vec::new, |row| {
        row.columns_ref().iter().map(|column| column.name_str().to_string()).collect()
    });
    let offset = caps.offset.unwrap_or(0);
    let max_rows = caps.max_rows.unwrap_or(usize::MAX);
    Ok(QueryResult {
        columns,
        rows_truncated: rows.len().saturating_sub(offset) > max_rows,
        rows: rows
            .into_iter()
            .skip(offset)
            .take(max_rows)
            .map(row_to_json)
            .collect::<Result<_>>()?,
        ..empty_result()
    })
}

const fn empty_result() -> QueryResult {
    QueryResult {
        columns: Vec::new(),
        rows: Vec::new(),
        rows_affected: None,
        execution_ms: 0,
        rows_truncated: false,
        truncated_by: None,
        plan: None,
    }
}
