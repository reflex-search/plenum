//! Reads a bound statement through a server-side portal, so the server stops at the limits.

use std::future::Future;
use std::pin::pin;
use std::time::{Duration, Instant};

use futures_util::{Stream, TryStreamExt};
use serde_json::Value;
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Client, Error, Portal, SimpleQueryMessage, Statement, Transaction};

use super::error::{execute_error, query_error};
use super::sql;
use super::text::{self, TextColumn};
use super::values::{column, is_native, row_to_json};
use crate::engine::{Capabilities, Page, QueryResult};
use crate::error::{PlenumError, Result};

/// The protocol counts rows in an `i32`.
const LARGEST_BATCH: usize = 0x7fff_ffff;

/// The user's statement, bound unchanged in a transaction that is never committed.
struct Cursor<'a> {
    transaction: Transaction<'a>,
    portal: Portal,
    types: &'a [Type],
    text: Option<TextOutput>,
}

/// Set when a column has no binary conversion: every column is then read as the server's text.
struct TextOutput {
    portal: String,
    columns: Vec<TextColumn>,
}

/// Run `statement` and return the rows within the limits.
///
/// The server's `statement_timeout` starts again with every request, so each one after the first
/// is given only the time left until `deadline`. `PostgreSQL` starts no parallel workers for a
/// statement that is read in parts or as text.
pub(super) async fn read(
    client: &mut Client,
    statement: &Statement,
    params: &[&(dyn ToSql + Sync)],
    caps: &Capabilities,
    deadline: Option<Instant>,
) -> Result<QueryResult> {
    let cursor = Cursor::open(client, statement, params).await?;
    let mut time_left = None;

    let mut to_skip = caps.offset.unwrap_or(0);
    while to_skip > 0 {
        let count = to_skip.min(LARGEST_BATCH);
        if cursor.skip(count, time_left).await? < count {
            break;
        }
        to_skip -= count;
        time_left = deadline;
    }

    let mut page = Page::new(caps);
    loop {
        let one_past_limit = caps.max_rows.map(|max| (max - page.rows.len()).saturating_add(1));
        let count = one_past_limit.into_iter().chain(page.next_batch()).min();
        let count = count.map(|count| count.min(LARGEST_BATCH));
        let expected = count.map(|count| page.rows.len().saturating_add(count));
        let wants_more = cursor.fetch(count, time_left, &mut page).await?;
        if !wants_more || expected.is_none_or(|expected| page.rows.len() < expected) {
            break;
        }
        time_left = deadline;
    }
    let columns = statement.columns().iter().map(|c| c.name().to_string()).collect();
    Ok(page.into_result(columns))
}

impl<'a> Cursor<'a> {
    async fn open(
        client: &'a mut Client,
        statement: &'a Statement,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Self> {
        let types = statement.params();
        let transaction =
            client.transaction().await.map_err(|e| query_error("start a transaction", &e))?;
        let as_text = statement.columns().iter().any(|column| !is_native(column.type_()));
        if as_text {
            transaction
                .batch_execute(sql::SET_EXACT_TEXT_OUTPUT)
                .await
                .map_err(|e| query_error("set the text output formats", &e))?;
        }
        let portal =
            transaction.bind(statement, params).await.map_err(|e| execute_error(&e, types))?;
        let mut cursor = Self { transaction, portal, types, text: None };
        if as_text {
            cursor.text = Some(TextOutput {
                portal: cursor.portal_name().await?,
                columns: text::columns(&cursor.transaction, statement).await?,
            });
        }
        Ok(cursor)
    }

    /// The driver names the portal but keeps the name to itself.
    async fn portal_name(&self) -> Result<String> {
        let row = self
            .transaction
            .query_one(sql::PORTAL_NAME, &[])
            .await
            .map_err(|e| query_error("find the portal", &e))?;
        column(&row, 0, "portal name")
    }

    /// Pass over `count` rows without sending them. Returns how many there were.
    async fn skip(&self, count: usize, deadline: Option<Instant>) -> Result<usize> {
        let portal = match &self.text {
            Some(text) => &text.portal,
            None => &self.portal_name().await?,
        };
        let skip = sql::skip_rows(portal, count);
        let messages = self.step(deadline, self.transaction.simple_query(&skip)).await?;
        let moved = messages.iter().find_map(|message| match message {
            SimpleQueryMessage::CommandComplete(rows) => usize::try_from(*rows).ok(),
            _ => None,
        });
        Ok(moved.unwrap_or(0))
    }

    /// Add the next `count` rows, or all that are left, to `page`. `false` once it needs no more.
    async fn fetch(
        &self,
        count: Option<usize>,
        deadline: Option<Instant>,
        page: &mut Page,
    ) -> Result<bool> {
        let Some(text) = &self.text else {
            let count = count.map_or(0, |count| i32::try_from(count).unwrap_or(i32::MAX));
            let request = async {
                let rows = self.transaction.query_portal_raw(&self.portal, count).await?;
                add_rows(rows.map_ok(|row| Some(row_to_json(&row))), page).await
            };
            return self.step(deadline, request).await?;
        };
        let fetch = sql::fetch_rows(&text.portal, count);
        let request = async {
            let messages = self.transaction.client().simple_query_raw(&fetch).await?;
            let rows = messages.map_ok(|message| match message {
                SimpleQueryMessage::Row(row) => Some(text::row_to_json(&row, &text.columns)),
                _ => None,
            });
            add_rows(rows, page).await
        };
        self.step(deadline, request).await?
    }

    /// Wait for one request, which the server may work on until `deadline`.
    async fn step<T>(
        &self,
        deadline: Option<Instant>,
        request: impl Future<Output = std::result::Result<T, Error>>,
    ) -> Result<T> {
        let Some(deadline) = deadline else {
            return request.await.map_err(|e| execute_error(&e, self.types));
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if left < Duration::from_millis(1) {
            return Err(PlenumError::query_timeout("The query's time ran out between two batches"));
        }
        let limit = sql::set_statement_timeout(left);
        let limit = self.transaction.batch_execute(&limit);
        tokio::try_join!(biased; limit, request)
            .map(|((), value)| value)
            .map_err(|e| execute_error(&e, self.types))
    }
}

/// Convert each row as it arrives, so that rows the page has no room for are never held together.
async fn add_rows(
    rows: impl Stream<Item = std::result::Result<Option<Result<Vec<Value>>>, Error>>,
    page: &mut Page,
) -> std::result::Result<Result<bool>, Error> {
    let mut rows = pin!(rows);
    while let Some(row) = rows.try_next().await? {
        let Some(row) = row else { continue };
        match row.map(|row| page.push(row)) {
            Ok(true) => {}
            finished => return Ok(finished),
        }
    }
    Ok(Ok(true))
}
