//! Schema introspection.

use std::collections::BTreeMap;

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Params, Row};

use super::error::engine_error;
use super::sql;
use super::values::column;
use crate::engine::{
    ColumnInfo, ForeignKeyInfo, IndexInfo, IndexSummary, IntrospectOperation, IntrospectResult,
    TableFields, TableInfo, ViewInfo,
};
use crate::error::{PlenumError, Result};

pub(super) async fn run(
    conn: &mut Conn,
    operation: &IntrospectOperation,
    schema: Option<&str>,
) -> Result<IntrospectResult> {
    match operation {
        IntrospectOperation::ListDatabases => Ok(IntrospectResult::DatabaseList {
            databases: names(conn, sql::DATABASES, (), "list databases").await?,
        }),
        IntrospectOperation::ListSchemas => Err(PlenumError::invalid_input(
            "MySQL does not have separate schemas. In MySQL, databases and schemas are synonymous. Use --list-databases instead.",
        )),
        IntrospectOperation::ListTables => {
            let schema = target_schema(conn, schema).await?;
            let tables = names(conn, sql::TABLES, (schema,), "list tables").await?;
            Ok(IntrospectResult::TableList { tables })
        }
        IntrospectOperation::ListViews => {
            let schema = target_schema(conn, schema).await?;
            let views = names(conn, sql::VIEWS, (schema,), "list views").await?;
            Ok(IntrospectResult::ViewList { views })
        }
        IntrospectOperation::ListIndexes { table } => {
            let schema = target_schema(conn, schema).await?;
            let indexes = indexes(conn, &schema, table.as_deref()).await?;
            Ok(IntrospectResult::IndexList { indexes })
        }
        IntrospectOperation::TableDetails { name, fields } => {
            let schema = target_schema(conn, schema).await?;
            let table = table_details(conn, schema, name, fields).await?;
            Ok(IntrospectResult::TableDetails { table })
        }
        IntrospectOperation::ViewDetails { name } => {
            let schema = target_schema(conn, schema).await?;
            let view = view_details(conn, schema, name).await?;
            Ok(IntrospectResult::ViewDetails { view })
        }
    }
}

async fn query(
    conn: &mut Conn,
    sql: &str,
    params: impl Into<Params> + Send,
    action: &str,
) -> Result<Vec<Row>> {
    conn.exec(sql, params).await.map_err(|e| engine_error(action, &e))
}

async fn names(
    conn: &mut Conn,
    sql: &str,
    params: impl Into<Params> + Send,
    action: &str,
) -> Result<Vec<String>> {
    query(conn, sql, params, action).await?.iter().map(|row| column(row, 0, "name")).collect()
}

async fn target_schema(conn: &mut Conn, schema: Option<&str>) -> Result<String> {
    if let Some(schema) = schema {
        return Ok(schema.to_string());
    }
    let rows = query(conn, sql::CURRENT_DATABASE, (), "query current database").await?;
    let database = rows.first().map(|row| column(row, 0, "current database")).transpose()?;
    database.flatten().ok_or_else(|| {
        PlenumError::engine_error(
            "mysql",
            "No database selected. When using wildcard database connection (\"*\"), you must specify --schema or --database parameter.",
        )
    })
}

/// An expression part of a functional index has no column name and is left out.
async fn indexes(conn: &mut Conn, schema: &str, table: Option<&str>) -> Result<Vec<IndexSummary>> {
    let rows = query(conn, sql::INDEXES, (schema, table, table), "list indexes").await?;
    let mut indexes: Vec<IndexSummary> = Vec::new();
    for row in &rows {
        let name: String = column(row, 0, "index name")?;
        let table: String = column(row, 1, "table name")?;
        let part: Option<String> = column(row, 3, "column name")?;
        match indexes.last_mut().filter(|index| index.name == name && index.table == table) {
            Some(index) => index.columns.extend(part),
            None => indexes.push(IndexSummary {
                name,
                table,
                unique: column::<i64>(row, 2, "non_unique flag")? == 0,
                columns: part.into_iter().collect(),
            }),
        }
    }
    Ok(indexes)
}

async fn table_details(
    conn: &mut Conn,
    schema: String,
    name: &str,
    fields: &TableFields,
) -> Result<TableInfo> {
    let columns = if fields.columns { columns(conn, &schema, name).await? } else { Vec::new() };
    let primary_key =
        if fields.primary_key { primary_key(conn, &schema, name).await? } else { None };
    let foreign_keys =
        if fields.foreign_keys { foreign_keys(conn, &schema, name).await? } else { Vec::new() };
    let indexes = if fields.indexes {
        indexes(conn, &schema, Some(name))
            .await?
            .into_iter()
            .map(|index| IndexInfo {
                name: index.name,
                columns: index.columns,
                unique: index.unique,
            })
            .collect()
    } else {
        Vec::new()
    };
    let (comment, row_estimate) = table_meta(conn, &schema, name).await?;

    Ok(TableInfo {
        name: name.to_string(),
        schema: Some(schema),
        columns,
        primary_key,
        foreign_keys,
        indexes,
        comment,
        row_estimate,
    })
}

async fn view_details(conn: &mut Conn, schema: String, name: &str) -> Result<ViewInfo> {
    let rows = query(conn, sql::VIEW_DEFINITION, (&schema, name), "query view definition").await?;
    let row = rows.first().ok_or_else(|| {
        PlenumError::engine_error("mysql", format!("View '{name}' not found in schema '{schema}'"))
    })?;
    Ok(ViewInfo {
        name: name.to_string(),
        definition: column(row, 0, "view definition")?,
        columns: columns(conn, &schema, name).await?,
        schema: Some(schema),
    })
}

async fn columns(conn: &mut Conn, schema: &str, table: &str) -> Result<Vec<ColumnInfo>> {
    let action = format!("query columns for {schema}.{table}");
    query(conn, sql::COLUMNS, (schema, table), &action)
        .await?
        .iter()
        .map(|row| {
            Ok(ColumnInfo {
                name: column(row, 0, "column name")?,
                data_type: column(row, 1, "data type")?,
                nullable: column::<String>(row, 2, "nullable status")? == "YES",
                default: column(row, 3, "column default")?,
                comment: non_empty(column(row, 4, "column comment")?),
            })
        })
        .collect()
}

async fn table_meta(
    conn: &mut Conn,
    schema: &str,
    table: &str,
) -> Result<(Option<String>, Option<i64>)> {
    let action = format!("query table metadata for {schema}.{table}");
    let rows = query(conn, sql::TABLE_META, (schema, table), &action).await?;
    let Some(row) = rows.first() else { return Ok((None, None)) };
    Ok((non_empty(column(row, 0, "table comment")?), column(row, 1, "row estimate")?))
}

/// The server stores a missing comment as an empty string.
fn non_empty(comment: Option<String>) -> Option<String> {
    comment.filter(|comment| !comment.is_empty())
}

async fn primary_key(conn: &mut Conn, schema: &str, table: &str) -> Result<Option<Vec<String>>> {
    let action = format!("query primary key for {schema}.{table}");
    let columns = names(conn, sql::PRIMARY_KEY, (schema, table), &action).await?;
    Ok(if columns.is_empty() { None } else { Some(columns) })
}

async fn foreign_keys(conn: &mut Conn, schema: &str, table: &str) -> Result<Vec<ForeignKeyInfo>> {
    let action = format!("query foreign keys for {schema}.{table}");
    let rows = query(conn, sql::FOREIGN_KEYS, (schema, table), &action).await?;
    let mut keys: BTreeMap<String, ForeignKeyInfo> = BTreeMap::new();
    for row in &rows {
        let name: String = column(row, 0, "constraint name")?;
        let referenced_table: String = column(row, 2, "referenced table")?;
        let key = keys.entry(name.clone()).or_insert_with(|| ForeignKeyInfo {
            name,
            columns: Vec::new(),
            referenced_table,
            referenced_columns: Vec::new(),
        });
        key.columns.push(column(row, 1, "column name")?);
        key.referenced_columns.push(column(row, 3, "referenced column")?);
    }
    Ok(keys.into_values().collect())
}
