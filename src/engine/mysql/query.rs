//! Checked statements, their limits and their results.

use std::time::{Duration, Instant};

use mysql_async::prelude::{Protocol, Queryable};
use mysql_async::{Conn, Params, Value};

use super::error::{engine_error, is_not_preparable, query_error};
use super::values::{json_to_param, row_to_json};
use super::{explain, sql};
use crate::capability::ReadOnlySql;
use crate::engine::{Capabilities, ExplainFormat, Page, QueryResult};
use crate::error::{PlenumError, Result};

/// The server's own `MAX_EXECUTION_TIME` is this much longer than the client's deadline.
const SERVER_TIMEOUT_GRACE: Duration = Duration::from_secs(5);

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
        return Ok(QueryResult { plan: Some(plan), ..QueryResult::default() });
    }

    let params = params.iter().map(json_to_param).collect::<Result<_>>()?;
    run_statement(conn, statement.as_str(), params, "execute query", caps).await
}

/// Run one statement over the binary protocol, which sends each value in its own type.
///
/// Some statements, such as transaction control, only run over the text protocol. That one runs
/// every statement in the string, but a server that finds a statement not preparable has parsed
/// it as a single one.
pub(super) async fn run_statement(
    conn: &mut Conn,
    sql: &str,
    params: Vec<Value>,
    action: &str,
    caps: &Capabilities,
) -> Result<QueryResult> {
    match conn.prep(sql).await {
        Ok(prepared) => {
            read(conn.exec_iter(prepared, Params::Positional(params)).await, action, caps).await
        }
        Err(e) if params.is_empty() && is_not_preparable(&e) => {
            conn.query_drop(sql::CLEAR_DIAGNOSTICS).await.map_err(|e| query_error(action, &e))?;
            read(conn.query_iter(sql).await, action, caps).await
        }
        Err(e) => Err(query_error(action, &e)),
    }
}

/// Read rows until a limit is reached. The rest stays unread.
async fn read<P: Protocol>(
    result: mysql_async::Result<mysql_async::QueryResult<'_, '_, P>>,
    action: &str,
    caps: &Capabilities,
) -> Result<QueryResult> {
    let mut result = result.map_err(|e| query_error(action, &e))?;
    let columns: Vec<_> =
        result.columns_ref().iter().map(|column| column.name_str().to_string()).collect();
    if columns.is_empty() {
        let affected = result.affected_rows();
        result.drop_result().await.map_err(|e| query_error(action, &e))?;
        return Ok(QueryResult { rows_affected: Some(affected), ..QueryResult::default() });
    }
    let mut to_skip = caps.offset.unwrap_or(0);
    let mut page = Page::new(caps);
    while let Some(row) = result.next().await.map_err(|e| query_error(action, &e))? {
        if to_skip > 0 {
            to_skip -= 1;
        } else if !page.push(row_to_json(row)?) {
            break;
        }
    }
    Ok(page.into_result(columns))
}

/// Whether the server may still be working on the statement that gave `result`.
pub(super) const fn left_early(result: &Result<QueryResult>) -> bool {
    match result {
        Ok(result) => result.rows_truncated,
        Err(e) => matches!(e, PlenumError::QueryTimeout(_)),
    }
}
