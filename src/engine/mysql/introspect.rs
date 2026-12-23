//! Schema introspection.

use std::collections::{BTreeMap, BTreeSet};

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Error, Params, Row};

use super::error::{engine_error, is_access_denied};
use super::sql;
use super::values::column;
use crate::engine::{
    CheckConstraintInfo, ColumnInfo, ForeignKeyInfo, IndexInfo, IndexSummary, IntrospectOperation,
    IntrospectResult, TableFields, TableInfo, ViewInfo,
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
            let tables = names(conn, sql::TABLE_NAMES, (schema,), "list tables").await?;
            Ok(IntrospectResult::TableList { tables })
        }
        IntrospectOperation::ListViews => {
            let schema = target_schema(conn, schema).await?;
            let views = names(conn, sql::VIEWS, one_or_all(&schema, None), "list views").await?;
            Ok(IntrospectResult::ViewList { views })
        }
        IntrospectOperation::ListIndexes { table } => {
            let schema = target_schema(conn, schema).await?;
            let indexes = indexes(conn, &schema, table.as_deref()).await?;
            Ok(IntrospectResult::IndexList { indexes })
        }
        IntrospectOperation::TableDetails { name, fields } => {
            let schema = target_schema(conn, schema).await?;
            let table = tables(conn, &schema, Some(name), fields).await?.pop().ok_or_else(|| {
                PlenumError::invalid_input(format!("Table '{name}' not found in schema '{schema}'"))
            })?;
            Ok(IntrospectResult::TableDetails { table })
        }
        IntrospectOperation::ViewDetails { name } => {
            let schema = target_schema(conn, schema).await?;
            let view = views(conn, &schema, Some(name)).await?.pop().ok_or_else(|| {
                PlenumError::invalid_input(format!("View '{name}' not found in schema '{schema}'"))
            })?;
            Ok(IntrospectResult::ViewDetails { view })
        }
        IntrospectOperation::DescribeSchema => {
            let schema = target_schema(conn, schema).await?;
            Ok(IntrospectResult::SchemaDetails {
                tables: tables(conn, &schema, None, &TableFields::all()).await?,
                views: views(conn, &schema, None).await?,
            })
        }
    }
}

type OneOrAll<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

/// The parameters of a query for one table or view, or for every one when `name` is `None`.
const fn one_or_all<'a>(schema: &'a str, name: Option<&'a str>) -> OneOrAll<'a> {
    (schema, name, name)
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

async fn indexes(conn: &mut Conn, schema: &str, table: Option<&str>) -> Result<Vec<IndexSummary>> {
    let expressions = names(conn, sql::HAS_EXPRESSION_INDEXES, (), "look for expressions").await?;
    let sql = sql::indexes(!expressions.is_empty());
    let rows = query(conn, &sql, one_or_all(schema, table), "list indexes").await?;
    let mut indexes: Vec<IndexSummary> = Vec::new();
    for row in &rows {
        let table: String = column(row, 0, "table name")?;
        let name: String = column(row, 1, "index name")?;
        let prefix: Option<u64> = column(row, 5, "prefix length")?;
        let part = match (column::<Option<String>>(row, 3, "column name")?, prefix) {
            (Some(column), Some(length)) => format!("{column}({length})"),
            (Some(column), None) => column,
            (None, _) => plain_expression(column(row, 4, "index expression")?),
        };
        match indexes.last_mut().filter(|index| index.name == name && index.table == table) {
            Some(index) => index.columns.push(part),
            None => indexes.push(IndexSummary {
                name,
                table,
                unique: column::<i64>(row, 2, "non_unique flag")? == 0,
                partial: false,
                invalid: false,
                columns: vec![part],
            }),
        }
    }
    Ok(indexes)
}

/// One table, or every table when `table` is `None`.
async fn tables(
    conn: &mut Conn,
    schema: &str,
    table: Option<&str>,
    fields: &TableFields,
) -> Result<Vec<TableInfo>> {
    let scope = one_or_all(schema, table);
    let rows = query(conn, sql::TABLES, scope, "query tables").await?;
    let incomplete = with_hidden_columns(conn, schema, &rows).await?;
    let mut columns = if fields.columns {
        by_table(conn, sql::COLUMNS, scope, column_info).await?
    } else {
        BTreeMap::new()
    };
    let mut primary_keys = if fields.primary_key {
        by_table(conn, sql::PRIMARY_KEYS, scope, |row| column(row, 1, "column name")).await?
    } else {
        BTreeMap::new()
    };
    let mut foreign_keys =
        if fields.foreign_keys { foreign_keys(conn, scope).await? } else { BTreeMap::new() };
    foreign_keys.retain(|table, _| !incomplete.contains(table));
    let mut table_indexes: BTreeMap<String, Vec<IndexInfo>> = BTreeMap::new();
    if fields.indexes {
        for IndexSummary { name, table, unique, partial, invalid, columns } in
            indexes(conn, schema, table).await?
        {
            let index = IndexInfo { name, columns, unique, partial, invalid };
            table_indexes.entry(table).or_default().push(index);
        }
    }
    let mut checks = if fields.check_constraints {
        check_constraints(conn, scope).await?
    } else {
        BTreeMap::new()
    };
    rows.iter()
        .map(|row| {
            let name: String = column(row, 0, "table name")?;
            Ok(TableInfo {
                schema: Some(schema.to_string()),
                columns: columns.remove(&name).unwrap_or_default(),
                primary_key: primary_keys.remove(&name),
                foreign_keys: foreign_keys.remove(&name).unwrap_or_default(),
                indexes: table_indexes.remove(&name).unwrap_or_default(),
                check_constraints: checks.remove(&name).unwrap_or_default(),
                comment: non_empty(column(row, 1, "table comment")?),
                row_estimate: column(row, 2, "row estimate")?,
                incomplete: incomplete.contains(&name),
                name,
            })
        })
        .collect()
}

/// One view, or every view when `view` is `None`.
async fn views(conn: &mut Conn, schema: &str, view: Option<&str>) -> Result<Vec<ViewInfo>> {
    let scope = one_or_all(schema, view);
    let rows = query(conn, sql::VIEWS, scope, "query views").await?;
    let incomplete = with_hidden_columns(conn, schema, &rows).await?;
    let mut columns = by_table(conn, sql::COLUMNS, scope, column_info).await?;
    rows.iter()
        .map(|row| {
            let name: String = column(row, 0, "view name")?;
            Ok(ViewInfo {
                schema: Some(schema.to_string()),
                definition: non_empty(column(row, 1, "view definition")?),
                materialized: false,
                columns: columns.remove(&name).unwrap_or_default(),
                incomplete: incomplete.contains(&name),
                name,
            })
        })
        .collect()
}

/// Those of the listed tables or views that have columns the user may not read. The server is
/// asked about each one only when the user has rights to single columns, or keeps its rights secret.
async fn with_hidden_columns(
    conn: &mut Conn,
    schema: &str,
    tables: &[Row],
) -> Result<BTreeSet<String>> {
    let grants: mysql_async::Result<Vec<String>> = conn.query(sql::GRANTS).await;
    if grants.is_ok_and(|grants| grants.iter().all(|grant| !grant.contains('('))) {
        return Ok(BTreeSet::new());
    }
    let mut hidden = BTreeSet::new();
    for row in tables {
        let table: String = column(row, 0, "table name")?;
        match conn.prep(sql::every_column(schema, &table)).await {
            Err(e) if is_access_denied(&e) => {
                hidden.insert(table);
            }
            Ok(_) | Err(Error::Server(_)) => {}
            Err(e) => return Err(engine_error("look for hidden columns", &e)),
        }
    }
    Ok(hidden)
}

/// The rows of a query for one table or all, grouped by the table name in the first column.
async fn by_table<T>(
    conn: &mut Conn,
    sql: &str,
    scope: OneOrAll<'_>,
    read: fn(&Row) -> Result<T>,
) -> Result<BTreeMap<String, Vec<T>>> {
    let mut groups: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for row in &query(conn, sql, scope, "query table details").await? {
        groups.entry(column(row, 0, "table name")?).or_default().push(read(row)?);
    }
    Ok(groups)
}

/// `MariaDB` gives a generated column the default `NULL`, which means nothing there.
fn column_info(row: &Row) -> Result<ColumnInfo> {
    let data_type: String = column(row, 2, "data type")?;
    let default: Option<String> = column(row, 4, "column default")?;
    let default_is_expression: bool = column(row, 5, "default kind")?;
    let generated = non_empty(column(row, 6, "generation expression")?).map(plain_expression);
    Ok(ColumnInfo {
        name: column(row, 1, "column name")?,
        enum_values: enum_values(&data_type),
        data_type,
        nullable: column::<String>(row, 3, "nullable status")? == "YES",
        default: match default {
            _ if generated.is_some() => None,
            Some(expression) if default_is_expression => Some(plain_expression(expression)),
            default => default,
        },
        generated,
        comment: non_empty(column(row, 7, "column comment")?),
    })
}

/// The values listed in an `enum(...)` or `set(...)` type, which the server always quotes alike.
pub(super) fn enum_values(column_type: &str) -> Option<Vec<String>> {
    let list = column_type.strip_prefix("enum(").or_else(|| column_type.strip_prefix("set("))?;
    let mut values = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = list.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' if quoted && chars.next_if_eq(&'\'').is_some() => value.push('\''),
            '\'' if quoted => {
                values.push(std::mem::take(&mut value));
                quoted = false;
            }
            '\'' => quoted = true,
            '\\' if quoted => value.extend(chars.next().map(|escaped| match escaped {
                '0' => '\0',
                'n' => '\n',
                'r' => '\r',
                other => other,
            })),
            other if quoted => value.push(other),
            _ => {}
        }
    }
    Some(values)
}

/// `MySQL` 8 stores an expression with each quote and backslash escaped once more, unlike
/// `SHOW CREATE TABLE`. A quote without a backslash shows that the server did not do so.
pub(super) fn plain_expression(stored: String) -> String {
    let mut plain = String::with_capacity(stored.len());
    let mut chars = stored.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => return stored,
            '\\' => plain.extend(chars.next()),
            other => plain.push(other),
        }
    }
    plain
}

/// The server stores a missing text as an empty string.
fn non_empty(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
}

async fn foreign_keys(
    conn: &mut Conn,
    scope: OneOrAll<'_>,
) -> Result<BTreeMap<String, Vec<ForeignKeyInfo>>> {
    let mut keys: BTreeMap<String, Vec<ForeignKeyInfo>> = BTreeMap::new();
    for row in &query(conn, sql::FOREIGN_KEYS, scope, "query foreign keys").await? {
        let table_keys = keys.entry(column(row, 0, "table name")?).or_default();
        let name: String = column(row, 1, "constraint name")?;
        let key_column: String = column(row, 2, "column name")?;
        let referenced_column: String = column(row, 5, "referenced column")?;
        match table_keys.last_mut().filter(|key| key.name == name) {
            Some(key) => {
                key.columns.push(key_column);
                key.referenced_columns.push(referenced_column);
            }
            None => table_keys.push(ForeignKeyInfo {
                name,
                columns: vec![key_column],
                referenced_schema: column(row, 3, "referenced schema")?,
                referenced_table: column(row, 4, "referenced table")?,
                referenced_columns: vec![referenced_column],
            }),
        }
    }
    Ok(keys)
}

async fn check_constraints(
    conn: &mut Conn,
    scope: OneOrAll<'_>,
) -> Result<BTreeMap<String, Vec<CheckConstraintInfo>>> {
    let shape = names(conn, sql::CHECK_CONSTRAINTS_SHAPE, (), "look for check constraints").await?;
    let sql = if shape.is_empty() {
        return Ok(BTreeMap::new());
    } else if shape.iter().any(|name| name == "TABLE_NAME") {
        sql::CHECK_CONSTRAINTS_MARIADB
    } else {
        sql::CHECK_CONSTRAINTS
    };
    by_table(conn, sql, scope, |row| {
        Ok(CheckConstraintInfo {
            name: column(row, 1, "constraint name")?,
            expression: plain_expression(column(row, 2, "check clause")?),
        })
    })
    .await
}
