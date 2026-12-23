//! Which rights to write the connected user holds.

use std::collections::BTreeSet;

use tokio_postgres::Client;

use super::error::query_error;
use super::sql;
use super::values::column;
use crate::engine::{Right, WriteAccess};
use crate::error::Result;

/// Reads catalogs only. A failure makes the answer unknown, not the connection test fail.
pub(super) async fn write_access(client: &Client) -> WriteAccess {
    let rights = write_rights(client).await;
    WriteAccess::from_rights(rights.unwrap_or_else(|e| [Right::Unclear(e.message())].into()))
}

async fn write_rights(client: &Client) -> Result<BTreeSet<Right>> {
    let failed = |e| query_error("read the user's rights", &e);
    let version = client.query_one(sql::SERVER_VERSION_NUMBER, &[]).await.map_err(failed)?;
    let query = sql::write_rights(column(&version, 0, "server version number")?);
    let rows = client.query(&query, &[]).await.map_err(failed)?;
    rows.iter()
        .map(|row| {
            let text = column(row, 1, "right")?;
            Ok(match column::<i32>(row, 0, "reach of a right")? {
                0 => Right::Server(text),
                1 => Right::Object(text),
                _ => Right::Unclear(text),
            })
        })
        .collect()
}
