//! Schema introspection.

use clickhouse::error::Error;
use serde_json::Value;

use super::connect::Session;
use super::error::describe;
use super::params::escape;
use super::sql;
use super::types::split_list;
use crate::engine::{
    ColumnInfo, IndexInfo, IndexSummary, IntrospectOperation, IntrospectResult, TableFields,
    TableInfo, ViewInfo,
};
use crate::error::{PlenumError, Result};

/// `database` is `None` when the connection selected none.
pub(super) async fn run(
    session: &Session,
    operation: &IntrospectOperation,
    database: Option<&str>,
) -> Result<IntrospectResult> {
    let database = || {
        database.ok_or_else(|| {
            PlenumError::invalid_input(
                "No database selected. When using wildcard database connection (\"*\"), you must specify --schema or --database parameter.",
            )
        })
    };
    match operation {
        IntrospectOperation::ListDatabases => {
            let databases = names(session, sql::DATABASES, &[]).await?;
            Ok(IntrospectResult::DatabaseList { databases })
        }
        IntrospectOperation::ListSchemas => Err(PlenumError::invalid_input(
            "ClickHouse has no schemas inside a database. Use --list-databases instead.",
        )),
        IntrospectOperation::ListTables => {
            let tables = names(session, sql::TABLES, &[("database", database()?)]).await?;
            Ok(IntrospectResult::TableList { tables })
        }
        IntrospectOperation::ListViews => {
            let views = names(session, sql::VIEWS, &[("database", database()?)]).await?;
            Ok(IntrospectResult::ViewList { views })
        }
        IntrospectOperation::ListIndexes { table } => {
            let indexes = indexes(session, database()?, table.as_deref()).await?;
            Ok(IntrospectResult::IndexList { indexes })
        }
        IntrospectOperation::TableDetails { name, fields } => {
            let table = table_details(session, database()?, name, fields).await?;
            Ok(IntrospectResult::TableDetails { table })
        }
        IntrospectOperation::ViewDetails { name } => {
            let view = view_details(session, database()?, name).await?;
            Ok(IntrospectResult::ViewDetails { view })
        }
    }
}

async fn query<const WIDTH: usize>(
    session: &Session,
    sql: &str,
    params: &[(&str, &str)],
) -> Result<Vec<[Value; WIDTH]>> {
    let params: Vec<_> =
        params.iter().map(|(name, value)| ((*name).to_string(), escape(value))).collect();
    let failed = |e: Error| {
        PlenumError::engine_error("clickhouse", format!("Failed to introspect: {}", describe(&e)))
    };
    let mut answer = session.rows(sql, &params, None).await.map_err(failed)?;
    let mut rows = Vec::new();
    while let Some(row) = answer.next().await.map_err(failed)? {
        rows.push(row.try_into().map_err(|_| {
            PlenumError::engine_error("clickhouse", "Unexpected shape of a system table")
        })?);
    }
    Ok(rows)
}

async fn names(session: &Session, sql: &str, params: &[(&str, &str)]) -> Result<Vec<String>> {
    Ok(query(session, sql, params).await?.iter().map(|[name]| text(name)).collect())
}

fn text(value: &Value) -> String {
    optional_text(value).unwrap_or_default()
}

fn optional_text(value: &Value) -> Option<String> {
    value.as_str().map(String::from)
}

/// The parts of a key or index: columns, or expressions such as `toDate(time)`.
fn key_parts(key: &str) -> Vec<String> {
    split_list(key).into_iter().map(|part| part.trim_matches('`').to_string()).collect()
}

/// Data-skipping indexes never enforce that values are unique.
async fn indexes(
    session: &Session,
    database: &str,
    table: Option<&str>,
) -> Result<Vec<IndexSummary>> {
    let params = [("database", database), ("table", table.unwrap_or_default())];
    let rows = query(session, sql::INDEXES, &params).await?;
    let summary = |[name, table, expression]: &[Value; 3]| IndexSummary {
        name: text(name),
        table: text(table),
        unique: false,
        columns: key_parts(&text(expression)),
    };
    Ok(rows.iter().map(summary).collect())
}

async fn table_details(
    session: &Session,
    database: &str,
    name: &str,
    fields: &TableFields,
) -> Result<TableInfo> {
    let rows = query(session, sql::TABLE_META, &[("database", database), ("table", name)]).await?;
    let [primary_key, comment, row_estimate] = rows.first().ok_or_else(|| {
        PlenumError::invalid_input(format!("Table '{name}' not found in database '{database}'"))
    })?;
    let primary_key = Some(key_parts(&text(primary_key)));
    let indexes =
        if fields.indexes { indexes(session, database, Some(name)).await? } else { Vec::new() };
    Ok(TableInfo {
        name: name.to_string(),
        schema: Some(database.to_string()),
        columns: if fields.columns { columns(session, database, name).await? } else { Vec::new() },
        primary_key: primary_key.filter(|key| fields.primary_key && !key.is_empty()),
        foreign_keys: Vec::new(),
        indexes: indexes
            .into_iter()
            .map(|index| IndexInfo {
                name: index.name,
                columns: index.columns,
                unique: index.unique,
            })
            .collect(),
        comment: optional_text(comment),
        row_estimate: row_estimate.as_i64(),
    })
}

async fn view_details(session: &Session, database: &str, name: &str) -> Result<ViewInfo> {
    let params = [("database", database), ("table", name)];
    let definitions = names(session, sql::VIEW_DEFINITION, &params).await?;
    let definition = definitions.into_iter().next().ok_or_else(|| {
        PlenumError::invalid_input(format!("View '{name}' not found in database '{database}'"))
    })?;
    Ok(ViewInfo {
        name: name.to_string(),
        definition: Some(definition),
        columns: columns(session, database, name).await?,
        schema: Some(database.to_string()),
    })
}

async fn columns(session: &Session, database: &str, table: &str) -> Result<Vec<ColumnInfo>> {
    let params = [("database", database), ("table", table)];
    let rows = query(session, sql::COLUMNS, &params).await?;
    let column = |[name, data_type, nullable, default, comment]: &[Value; 5]| ColumnInfo {
        name: text(name),
        data_type: text(data_type),
        nullable: nullable.as_i64() == Some(1),
        default: optional_text(default),
        comment: optional_text(comment),
    };
    Ok(rows.iter().map(column).collect())
}
