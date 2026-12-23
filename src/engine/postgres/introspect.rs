//! Schema introspection.

use std::collections::BTreeMap;

use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Row};

use super::error::engine_error;
use super::sql;
use super::values::column;
use crate::engine::{
    CheckConstraintInfo, ColumnInfo, ForeignKeyInfo, IndexInfo, IndexSummary, IntrospectOperation,
    IntrospectResult, TableFields, TableInfo, ViewInfo,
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
            let tables = names(client, sql::TABLES, &[&schema, &None::<&str>], &action).await?;
            Ok(IntrospectResult::TableList { tables })
        }
        IntrospectOperation::ListViews => {
            let schema = target_schema(client, schema).await?;
            let action = format!("list views in schema '{schema}'");
            let params: [&(dyn ToSql + Sync); 3] = [&schema, &None::<&str>, &false];
            let views = names(client, sql::VIEWS, &params, &action).await?;
            Ok(IntrospectResult::ViewList { views })
        }
        IntrospectOperation::ListIndexes { table } => {
            let schema = target_schema(client, schema).await?;
            let indexes = indexes(client, &schema, table.as_deref()).await?;
            Ok(IntrospectResult::IndexList { indexes })
        }
        IntrospectOperation::TableDetails { name, fields } => {
            let schema = target_schema(client, schema).await?;
            let table =
                tables(client, &schema, Some(name), fields).await?.pop().ok_or_else(|| {
                    PlenumError::invalid_input(format!(
                        "Table '{name}' not found in schema '{schema}'"
                    ))
                })?;
            Ok(IntrospectResult::TableDetails { table })
        }
        IntrospectOperation::ViewDetails { name } => {
            let schema = target_schema(client, schema).await?;
            let view = views(client, &schema, Some(name)).await?.pop().ok_or_else(|| {
                PlenumError::invalid_input(format!("View '{name}' not found in schema '{schema}'"))
            })?;
            Ok(IntrospectResult::ViewDetails { view })
        }
        IntrospectOperation::DescribeSchema => {
            let schema = target_schema(client, schema).await?;
            Ok(IntrospectResult::SchemaDetails {
                tables: tables(client, &schema, None, &TableFields::all()).await?,
                views: views(client, &schema, None).await?,
            })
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

/// One table, or every table when `table` is `None`.
async fn tables(
    client: &Client,
    schema: &str,
    table: Option<&str>,
    fields: &TableFields,
) -> Result<Vec<TableInfo>> {
    let action = format!("query tables in schema '{schema}'");
    let rows = query(client, sql::TABLES, &[&schema, &table], &action).await?;
    let scope = (schema, table);
    let mut columns = by_table(client, sql::COLUMNS, scope, fields.columns, column_info).await?;
    let mut primary_keys = by_table(client, sql::PRIMARY_KEYS, scope, fields.primary_key, |row| {
        column(row, 1, "primary key columns")
    })
    .await?;
    let mut foreign_keys =
        by_table(client, sql::FOREIGN_KEYS, scope, fields.foreign_keys, foreign_key).await?;
    let mut indexes = by_table(client, sql::INDEXES, scope, fields.indexes, index).await?;
    let mut checks =
        by_table(client, sql::CHECK_CONSTRAINTS, scope, fields.check_constraints, |row| {
            Ok(CheckConstraintInfo {
                name: column(row, 1, "constraint name")?,
                expression: column(row, 2, "check expression")?,
            })
        })
        .await?;
    rows.iter()
        .map(|row| {
            let name: String = column(row, 0, "table name")?;
            let estimate: i64 = column(row, 2, "row estimate")?;
            Ok(TableInfo {
                schema: Some(schema.to_string()),
                columns: columns.remove(&name).unwrap_or_default(),
                primary_key: primary_keys.remove(&name).and_then(|mut keys| keys.pop()),
                foreign_keys: foreign_keys.remove(&name).unwrap_or_default(),
                indexes: indexes.remove(&name).unwrap_or_default(),
                check_constraints: checks.remove(&name).unwrap_or_default(),
                comment: column(row, 1, "table comment")?,
                row_estimate: Some(estimate).filter(|rows| *rows >= 0),
                incomplete: false,
                name,
            })
        })
        .collect()
}

/// One view, or every view when `view` is `None`.
async fn views(client: &Client, schema: &str, view: Option<&str>) -> Result<Vec<ViewInfo>> {
    let action = format!("query views in schema '{schema}'");
    let rows = query(client, sql::VIEWS, &[&schema, &view, &true], &action).await?;
    let mut columns = by_table(client, sql::COLUMNS, (schema, view), true, column_info).await?;
    rows.iter()
        .map(|row| {
            let name: String = column(row, 0, "view name")?;
            Ok(ViewInfo {
                schema: Some(schema.to_string()),
                definition: column(row, 2, "view definition")?,
                materialized: column(row, 1, "view kind")?,
                columns: columns.remove(&name).unwrap_or_default(),
                incomplete: false,
                name,
            })
        })
        .collect()
}

/// The rows of a query for one table or all, grouped by the table name in the first column.
/// Nothing when the part is not `wanted`.
async fn by_table<T>(
    client: &Client,
    sql: &str,
    (schema, table): (&str, Option<&str>),
    wanted: bool,
    read: fn(&Row) -> Result<T>,
) -> Result<BTreeMap<String, Vec<T>>> {
    let mut groups: BTreeMap<String, Vec<T>> = BTreeMap::new();
    if wanted {
        let action = format!("query table details in schema '{schema}'");
        for row in &query(client, sql, &[&schema, &table], &action).await? {
            groups.entry(column(row, 0, "table name")?).or_default().push(read(row)?);
        }
    }
    Ok(groups)
}

fn column_info(row: &Row) -> Result<ColumnInfo> {
    Ok(ColumnInfo {
        name: column(row, 1, "column name")?,
        data_type: column(row, 2, "data type")?,
        enum_values: column(row, 3, "enum values")?,
        nullable: column(row, 4, "nullable status")?,
        default: column(row, 5, "column default")?,
        generated: column(row, 6, "generation expression")?,
        comment: column(row, 7, "column comment")?,
    })
}

fn foreign_key(row: &Row) -> Result<ForeignKeyInfo> {
    Ok(ForeignKeyInfo {
        name: column(row, 1, "constraint name")?,
        columns: column(row, 2, "key columns")?,
        referenced_schema: column(row, 3, "referenced schema")?,
        referenced_table: column(row, 4, "referenced table")?,
        referenced_columns: column(row, 5, "referenced columns")?,
    })
}

fn index(row: &Row) -> Result<IndexInfo> {
    Ok(IndexInfo {
        name: column(row, 1, "index name")?,
        columns: column(row, 2, "index columns")?,
        unique: column(row, 3, "unique flag")?,
        partial: column(row, 4, "partial flag")?,
        invalid: column(row, 5, "invalid flag")?,
    })
}

async fn indexes(client: &Client, schema: &str, table: Option<&str>) -> Result<Vec<IndexSummary>> {
    let action = format!("list indexes in schema '{schema}'");
    query(client, sql::INDEXES, &[&schema, &table], &action)
        .await?
        .iter()
        .map(|row| {
            let IndexInfo { name, columns, unique, partial, invalid } = index(row)?;
            let table = column(row, 0, "table name")?;
            Ok(IndexSummary { name, table, unique, partial, invalid, columns })
        })
        .collect()
}
