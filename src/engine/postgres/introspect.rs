//! Schema introspection.

use std::collections::BTreeMap;

use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Row};

use super::error::engine_error;
use super::sql;
use super::values::column;
use crate::engine::{
    ColumnInfo, ForeignKeyInfo, IndexInfo, IndexSummary, IntrospectOperation, IntrospectResult,
    TableFields, TableInfo, ViewInfo,
};
use crate::error::{PlenumError, Result};

pub(super) async fn run(
    client: &Client,
    operation: &IntrospectOperation,
    schema: Option<&str>,
) -> Result<IntrospectResult> {
    match operation {
        IntrospectOperation::ListDatabases => Ok(IntrospectResult::DatabaseList {
            databases: names(client, sql::DATABASES, &[], "list databases").await?,
        }),
        IntrospectOperation::ListSchemas => Ok(IntrospectResult::SchemaList {
            schemas: names(client, sql::SCHEMAS, &[], "list schemas").await?,
        }),
        IntrospectOperation::ListTables => {
            let schema = target_schema(client, schema).await?;
            let action = format!("list tables in schema '{schema}'");
            let tables = names(client, sql::TABLES, &[&schema], &action).await?;
            Ok(IntrospectResult::TableList { tables })
        }
        IntrospectOperation::ListViews => {
            let schema = target_schema(client, schema).await?;
            let action = format!("list views in schema '{schema}'");
            let views = names(client, sql::VIEWS, &[&schema], &action).await?;
            Ok(IntrospectResult::ViewList { views })
        }
        IntrospectOperation::ListIndexes { table } => {
            let schema = target_schema(client, schema).await?;
            let indexes = indexes(client, &schema, table.as_deref()).await?;
            Ok(IntrospectResult::IndexList { indexes })
        }
        IntrospectOperation::TableDetails { name, fields } => {
            let schema = target_schema(client, schema).await?;
            let table = table_details(client, schema, name, fields).await?;
            Ok(IntrospectResult::TableDetails { table })
        }
        IntrospectOperation::ViewDetails { name } => {
            let schema = target_schema(client, schema).await?;
            let view = view_details(client, schema, name).await?;
            Ok(IntrospectResult::ViewDetails { view })
        }
    }
}

async fn query(
    client: &Client,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
    action: &str,
) -> Result<Vec<Row>> {
    client.query(sql, params).await.map_err(|e| engine_error(action, &e))
}

async fn names(
    client: &Client,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
    action: &str,
) -> Result<Vec<String>> {
    query(client, sql, params, action).await?.iter().map(|row| column(row, 0, "name")).collect()
}

pub(super) async fn target_schema(client: &Client, schema: Option<&str>) -> Result<String> {
    if let Some(schema) = schema {
        return Ok(schema.to_string());
    }
    let row = client
        .query_one(sql::CURRENT_SCHEMA, &[])
        .await
        .map_err(|e| engine_error("query current schema", &e))?;
    column::<Option<String>>(&row, 0, "current schema")?.ok_or_else(|| {
        PlenumError::engine_error(
            "postgres",
            "No current schema: search_path names no existing schema. Specify --schema.",
        )
    })
}

/// Skips primary keys, which table details report on their own.
async fn indexes(client: &Client, schema: &str, table: Option<&str>) -> Result<Vec<IndexSummary>> {
    let action = format!("list indexes in schema '{schema}'");
    let rows = query(client, sql::INDEXES, &[&schema, &table], &action).await?;
    let mut indexes = Vec::new();
    for row in &rows {
        let name: String = column(row, 0, "index name")?;
        if name.ends_with("_pkey") {
            continue;
        }
        let definition: String = column(row, 2, "index definition")?;
        indexes.push(IndexSummary {
            name,
            table: column(row, 1, "table name")?,
            unique: definition.contains("UNIQUE INDEX"),
            columns: index_columns(&definition),
        });
    }
    Ok(indexes)
}

/// The last parenthesized list of a `pg_indexes.indexdef`.
pub(super) fn index_columns(definition: &str) -> Vec<String> {
    let list = definition.rsplit_once('(').and_then(|(_, rest)| rest.rsplit_once(')'));
    list.map(|(columns, _)| columns.split(',').map(|c| c.trim().to_string()).collect())
        .unwrap_or_default()
}

async fn table_details(
    client: &Client,
    schema: String,
    name: &str,
    fields: &TableFields,
) -> Result<TableInfo> {
    let exists = client
        .query_one(sql::TABLE_EXISTS, &[&schema, &name])
        .await
        .map_err(|e| engine_error("check table existence", &e))?;
    if !column::<bool>(&exists, 0, "table existence")? {
        return Err(PlenumError::invalid_input(format!(
            "Table '{name}' not found in schema '{schema}'"
        )));
    }

    let columns = if fields.columns { columns(client, &schema, name).await? } else { Vec::new() };
    let primary_key =
        if fields.primary_key { primary_key(client, &schema, name).await? } else { None };
    let foreign_keys =
        if fields.foreign_keys { foreign_keys(client, &schema, name).await? } else { Vec::new() };
    let indexes = if fields.indexes {
        indexes(client, &schema, Some(name))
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
    let (comment, row_estimate) = table_meta(client, &schema, name).await?;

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

async fn view_details(client: &Client, schema: String, name: &str) -> Result<ViewInfo> {
    let row = client
        .query_opt(sql::VIEW_DEFINITION, &[&schema, &name])
        .await
        .map_err(|e| engine_error("query view definition", &e))?
        .ok_or_else(|| {
            PlenumError::invalid_input(format!("View '{name}' not found in schema '{schema}'"))
        })?;
    Ok(ViewInfo {
        name: name.to_string(),
        definition: column(&row, 0, "view definition")?,
        columns: columns(client, &schema, name).await?,
        schema: Some(schema),
    })
}

async fn columns(client: &Client, schema: &str, table: &str) -> Result<Vec<ColumnInfo>> {
    let action = format!("query columns for {schema}.{table}");
    query(client, sql::COLUMNS, &[&schema, &table], &action)
        .await?
        .iter()
        .map(|row| {
            Ok(ColumnInfo {
                name: column(row, 0, "column name")?,
                data_type: column(row, 1, "data type")?,
                nullable: column::<&str>(row, 2, "nullable status")? == "YES",
                default: column(row, 3, "column default")?,
                comment: column(row, 4, "column comment")?,
            })
        })
        .collect()
}

async fn table_meta(
    client: &Client,
    schema: &str,
    table: &str,
) -> Result<(Option<String>, Option<i64>)> {
    let row = client
        .query_opt(sql::TABLE_META, &[&schema, &table])
        .await
        .map_err(|e| engine_error(&format!("query table metadata for {schema}.{table}"), &e))?;
    let Some(row) = row else { return Ok((None, None)) };
    let estimate: Option<i64> = column(&row, 1, "row estimate")?;
    Ok((column(&row, 0, "table comment")?, estimate.filter(|rows| *rows >= 0)))
}

async fn primary_key(client: &Client, schema: &str, table: &str) -> Result<Option<Vec<String>>> {
    let action = format!("query primary key for {schema}.{table}");
    let columns = names(client, sql::PRIMARY_KEY, &[&schema, &table], &action).await?;
    Ok(if columns.is_empty() { None } else { Some(columns) })
}

async fn foreign_keys(client: &Client, schema: &str, table: &str) -> Result<Vec<ForeignKeyInfo>> {
    let action = format!("query foreign keys for {schema}.{table}");
    let rows = query(client, sql::FOREIGN_KEYS, &[&schema, &table], &action).await?;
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
