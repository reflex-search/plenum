//! Schema introspection.

use std::collections::BTreeMap;

use clickhouse::error::Error;
use serde_json::Value;

use super::connect::Session;
use super::error::describe;
use super::params::{escape, NULL};
use super::sql;
use super::types::{
    check_constraint, enum_values, index, key_parts, readable_column, table_elements,
};
use crate::engine::{
    CheckConstraintInfo, ColumnInfo, IndexInfo, IndexSummary, IntrospectOperation,
    IntrospectResult, TableFields, TableInfo, ViewInfo,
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
            let tables =
                names(session, sql::TABLE_NAMES, &[("database", Some(database()?))]).await?;
            Ok(IntrospectResult::TableList { tables })
        }
        IntrospectOperation::ListViews => {
            let views = views(session, database()?, None).await?;
            Ok(IntrospectResult::ViewList { views: views.into_iter().map(|v| v.name).collect() })
        }
        IntrospectOperation::ListIndexes { table } => {
            let fields = TableFields { columns: false, ..TableFields::all() };
            let tables = tables(session, database()?, table.as_deref(), &fields).await?;
            let summaries = |TableInfo { name: table, indexes, .. }: TableInfo| {
                indexes.into_iter().map(move |index| {
                    let IndexInfo { name, columns, unique, partial, invalid } = index;
                    IndexSummary { name, table: table.clone(), unique, partial, invalid, columns }
                })
            };
            let indexes = tables.into_iter().flat_map(summaries).collect();
            Ok(IntrospectResult::IndexList { indexes })
        }
        IntrospectOperation::TableDetails { name, fields } => {
            let database = database()?;
            let found = tables(session, database, Some(name), fields).await?.pop();
            let table = found.ok_or_else(|| not_found("Table", name, database))?;
            Ok(IntrospectResult::TableDetails { table })
        }
        IntrospectOperation::ViewDetails { name } => {
            let database = database()?;
            let found = views(session, database, Some(name)).await?.pop();
            let view = found.ok_or_else(|| not_found("View", name, database))?;
            Ok(IntrospectResult::ViewDetails { view })
        }
        IntrospectOperation::DescribeSchema => Ok(IntrospectResult::SchemaDetails {
            tables: tables(session, database()?, None, &TableFields::all()).await?,
            views: views(session, database()?, None).await?,
        }),
    }
}

fn not_found(kind: &str, name: &str, database: &str) -> PlenumError {
    PlenumError::invalid_input(format!("{kind} '{name}' not found in database '{database}'"))
}

/// The parameters of a query for one table or view, or for every one when `name` is `None`.
const fn one_or_all<'a>(
    database: &'a str,
    name: Option<&'a str>,
) -> [(&'static str, Option<&'a str>); 2] {
    [("database", Some(database)), ("name", name)]
}

async fn query<const WIDTH: usize>(
    session: &Session,
    sql: &str,
    params: &[(&str, Option<&str>)],
) -> Result<Vec<[Value; WIDTH]>> {
    let text = |value: Option<&str>| value.map_or_else(|| NULL.to_string(), escape);
    let params: Vec<_> =
        params.iter().map(|(name, value)| ((*name).to_string(), text(*value))).collect();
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

pub(super) async fn names(
    session: &Session,
    sql: &str,
    params: &[(&str, Option<&str>)],
) -> Result<Vec<String>> {
    Ok(query(session, sql, params).await?.iter().map(|[name]| text(name)).collect())
}

fn text(value: &Value) -> String {
    optional_text(value).unwrap_or_default()
}

fn optional_text(value: &Value) -> Option<String> {
    value.as_str().map(String::from)
}

/// Data-skipping indexes never enforce that values are unique, and cover every row.
fn index_info(element: &str) -> Option<IndexInfo> {
    let (name, expression) = index(element)?;
    Some(IndexInfo {
        name,
        columns: key_parts(expression),
        unique: false,
        partial: false,
        invalid: false,
    })
}

/// One table, or every table when `name` is `None`.
async fn tables(
    session: &Session,
    database: &str,
    name: Option<&str>,
    fields: &TableFields,
) -> Result<Vec<TableInfo>> {
    let rows = query(session, sql::TABLES, &one_or_all(database, name)).await?;
    let mut columns = columns(session, database, name).await?;
    let table = |[name, comment, row_estimate, primary_key, create]: &[Value; 5]| {
        let name = text(name);
        let create = text(create);
        let elements = table_elements(&create);
        let checks = elements.iter().filter(|_| fields.check_constraints);
        let indexes = elements.iter().filter(|_| fields.indexes);
        let primary_key = Some(key_parts(&text(primary_key)));
        let mut columns = columns.remove(&name).unwrap_or_default();
        let incomplete = hides_columns(&elements, &columns);
        columns.retain(|_| fields.columns);
        TableInfo {
            schema: Some(database.to_string()),
            columns,
            primary_key: primary_key.filter(|key| fields.primary_key && !key.is_empty()),
            foreign_keys: Vec::new(),
            indexes: indexes.filter_map(|element| index_info(element)).collect(),
            check_constraints: checks
                .filter_map(|element| check_constraint(element))
                .map(|(name, expression)| CheckConstraintInfo { name, expression })
                .collect(),
            comment: optional_text(comment),
            row_estimate: row_estimate.as_i64(),
            incomplete,
            name,
        }
    };
    Ok(rows.iter().map(table).collect())
}

/// One view, or every view when `name` is `None`.
async fn views(session: &Session, database: &str, name: Option<&str>) -> Result<Vec<ViewInfo>> {
    let rows = query(session, sql::VIEWS, &one_or_all(database, name)).await?;
    let mut columns = columns(session, database, name).await?;
    let view = |[name, definition, materialized, create]: &[Value; 4]| {
        let name = text(name);
        let columns = columns.remove(&name).unwrap_or_default();
        ViewInfo {
            schema: Some(database.to_string()),
            definition: optional_text(definition),
            materialized: materialized.as_i64() == Some(1),
            incomplete: hides_columns(&table_elements(&text(create)), &columns),
            columns,
            name,
        }
    };
    Ok(rows.iter().map(view).collect())
}

/// The server lists only the columns that the user may read, but its `CREATE` statement has all.
fn hides_columns(elements: &[&str], listed: &[ColumnInfo]) -> bool {
    let mut defined = elements.iter().filter_map(|element| readable_column(element));
    defined.any(|name| listed.iter().all(|column| column.name != name))
}

/// The columns of one table or view, or of every one when `name` is `None`, by table.
async fn columns(
    session: &Session,
    database: &str,
    name: Option<&str>,
) -> Result<BTreeMap<String, Vec<ColumnInfo>>> {
    let mut columns: BTreeMap<String, Vec<ColumnInfo>> = BTreeMap::new();
    for [table, name, data_type, nullable, kind, expression, comment] in
        &query::<7>(session, sql::COLUMNS, &one_or_all(database, name)).await?
    {
        let data_type = text(data_type);
        let generated = matches!(kind.as_str(), Some("MATERIALIZED" | "ALIAS"));
        let expression = optional_text(expression).filter(|expression| !expression.is_empty());
        columns.entry(text(table)).or_default().push(ColumnInfo {
            name: text(name),
            enum_values: enum_values(&data_type),
            data_type,
            nullable: nullable.as_i64() == Some(1),
            default: expression.clone().filter(|_| !generated),
            generated: expression.filter(|_| generated),
            comment: optional_text(comment),
        });
    }
    Ok(columns)
}
