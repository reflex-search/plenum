//! Schema introspection from the `DuckDB` catalog functions.

use duckdb::types::Value;
use duckdb::{Connection, OptionalExt, Params, Row};

use super::{driver_error, sql};
use crate::engine::{
    CheckConstraintInfo, ColumnInfo, ForeignKeyInfo, IndexInfo, IndexSummary, IntrospectOperation,
    IntrospectResult, TableFields, TableInfo, ViewInfo,
};
use crate::error::{PlenumError, Result};

pub(super) fn run(
    conn: &Connection,
    operation: &IntrospectOperation,
    schema: &str,
) -> Result<IntrospectResult> {
    Ok(match operation {
        IntrospectOperation::ListDatabases => {
            let databases = collect(conn, "list databases", sql::DATABASES, [], |r| r.get(0))?;
            IntrospectResult::DatabaseList { databases }
        }
        IntrospectOperation::ListSchemas => {
            let schemas = collect(conn, "list schemas", sql::SCHEMAS, [], |r| r.get(0))?;
            IntrospectResult::SchemaList { schemas }
        }
        IntrospectOperation::ListTables => {
            IntrospectResult::TableList { tables: list_tables(conn, schema)? }
        }
        IntrospectOperation::ListViews => {
            IntrospectResult::ViewList { views: list_views(conn, schema)? }
        }
        IntrospectOperation::ListIndexes { table } => {
            IntrospectResult::IndexList { indexes: list_indexes(conn, schema, table.as_deref())? }
        }
        IntrospectOperation::TableDetails { name, fields } => {
            IntrospectResult::TableDetails { table: table_details(conn, schema, name, fields)? }
        }
        IntrospectOperation::ViewDetails { name } => {
            IntrospectResult::ViewDetails { view: view_details(conn, schema, name)? }
        }
        IntrospectOperation::DescribeSchema => IntrospectResult::SchemaDetails {
            tables: list_tables(conn, schema)?
                .iter()
                .map(|name| table_details(conn, schema, name, &TableFields::all()))
                .collect::<Result<_>>()?,
            views: list_views(conn, schema)?
                .iter()
                .map(|name| view_details(conn, schema, name))
                .collect::<Result<_>>()?,
        },
    })
}

fn collect<T>(
    conn: &Connection,
    action: &str,
    sql: &str,
    params: impl Params,
    map: impl FnMut(&Row) -> duckdb::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare(sql).map_err(driver_error(action))?;
    let rows = stmt.query_map(params, map).map_err(driver_error(action))?;
    rows.collect::<duckdb::Result<_>>().map_err(driver_error(action))
}

fn list_tables(conn: &Connection, schema: &str) -> Result<Vec<String>> {
    collect(conn, "list tables", sql::TABLES, [schema], |row| row.get(0))
}

fn list_views(conn: &Connection, schema: &str) -> Result<Vec<String>> {
    collect(conn, "list views", sql::VIEWS, [schema], |row| row.get(0))
}

fn text_list(row: &Row, idx: usize) -> duckdb::Result<Vec<String>> {
    let invalid = |value: &Value| {
        duckdb::Error::InvalidColumnType(idx, "name list".to_string(), value.data_type())
    };
    match row.get(idx)? {
        Value::List(items) => items
            .into_iter()
            .map(|item| match item {
                Value::Text(name) => Ok(name),
                other => Err(invalid(&other)),
            })
            .collect(),
        other => Err(invalid(&other)),
    }
}

fn list_indexes(conn: &Connection, schema: &str, table: Option<&str>) -> Result<Vec<IndexSummary>> {
    collect(conn, "list indexes", sql::INDEXES, duckdb::params![schema, table], |row| {
        let columns = text_list(row, 3)?.into_iter().map(sql::unquote_identifier).collect();
        Ok(IndexSummary {
            name: row.get(0)?,
            table: row.get(1)?,
            unique: row.get(2)?,
            partial: false,
            invalid: false,
            columns,
        })
    })
}

fn table_details(
    conn: &Connection,
    schema: &str,
    name: &str,
    fields: &TableFields,
) -> Result<TableInfo> {
    let (comment, row_estimate) = conn
        .query_row(sql::TABLE, [schema, name], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(driver_error("query table"))?
        .ok_or_else(|| PlenumError::invalid_input(format!("Table '{name}' not found")))?;

    Ok(TableInfo {
        name: name.to_string(),
        schema: Some(schema.to_string()),
        columns: if fields.columns { columns(conn, schema, name)? } else { Vec::new() },
        primary_key: if fields.primary_key { primary_key(conn, schema, name)? } else { None },
        foreign_keys: if fields.foreign_keys {
            foreign_keys(conn, schema, name)?
        } else {
            Vec::new()
        },
        indexes: if fields.indexes { table_indexes(conn, schema, name)? } else { Vec::new() },
        check_constraints: if fields.check_constraints {
            check_constraints(conn, schema, name)?
        } else {
            Vec::new()
        },
        comment,
        row_estimate,
        incomplete: false,
    })
}

fn columns(conn: &Connection, schema: &str, relation: &str) -> Result<Vec<ColumnInfo>> {
    collect(conn, "read columns", sql::COLUMNS, [schema, relation], |row| {
        Ok(ColumnInfo {
            name: row.get(0)?,
            data_type: row.get(1)?,
            enum_values: enum_values(row, 2)?,
            nullable: row.get(3)?,
            default: row.get(4)?,
            generated: row.get(5)?,
            comment: row.get(6)?,
        })
    })
}

fn enum_values(row: &Row, idx: usize) -> duckdb::Result<Option<Vec<String>>> {
    if matches!(row.get(idx)?, Value::Null) {
        return Ok(None);
    }
    let quoted = text_list(row, idx)?;
    Ok(Some(quoted.into_iter().map(|value| value.replace("''", "'")).collect()))
}

fn check_constraints(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<CheckConstraintInfo>> {
    collect(conn, "read check constraints", sql::CHECK_CONSTRAINTS, [schema, table], |row| {
        Ok(CheckConstraintInfo { name: row.get(0)?, expression: row.get(1)? })
    })
}

fn primary_key(conn: &Connection, schema: &str, table: &str) -> Result<Option<Vec<String>>> {
    conn.query_row(sql::PRIMARY_KEY, [schema, table], |row| text_list(row, 0))
        .optional()
        .map_err(driver_error("query primary key"))
}

fn foreign_keys(conn: &Connection, schema: &str, table: &str) -> Result<Vec<ForeignKeyInfo>> {
    let mut keys = collect(conn, "read foreign keys", sql::FOREIGN_KEYS, [schema, table], |row| {
        Ok(ForeignKeyInfo {
            name: String::new(),
            columns: text_list(row, 0)?,
            referenced_schema: None,
            referenced_table: row.get(1)?,
            referenced_columns: text_list(row, 2)?,
        })
    })?;
    for (i, key) in keys.iter_mut().enumerate() {
        key.name = format!("fk_{table}_{i}");
    }
    Ok(keys)
}

fn table_indexes(conn: &Connection, schema: &str, table: &str) -> Result<Vec<IndexInfo>> {
    let indexes = list_indexes(conn, schema, Some(table))?;
    Ok(indexes
        .into_iter()
        .map(|IndexSummary { name, unique, partial, invalid, columns, .. }| IndexInfo {
            name,
            columns,
            unique,
            partial,
            invalid,
        })
        .collect())
}

fn view_details(conn: &Connection, schema: &str, name: &str) -> Result<ViewInfo> {
    let definition = conn
        .query_row(sql::VIEW_DEFINITION, [schema, name], |row| row.get(0))
        .optional()
        .map_err(driver_error("read view definition"))?
        .ok_or_else(|| PlenumError::invalid_input(format!("View '{name}' not found")))?;
    Ok(ViewInfo {
        name: name.to_string(),
        schema: Some(schema.to_string()),
        definition,
        materialized: false,
        columns: columns(conn, schema, name)?,
        incomplete: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::duckdb::tests::fixture_path;
    use crate::engine::duckdb::DuckDbEngine;
    use crate::engine::{ConnectionConfig, DatabaseEngine, Deadline};

    #[tokio::test]
    async fn test_introspect_schema() {
        let temp_file = fixture_path("introspect");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute_batch(
                "CREATE TABLE users (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    email TEXT
                )",
            )
            .expect("Failed to create table");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "users".to_string(),
                fields: TableFields::all(),
            },
            None,
            None,
            Deadline::default(),
        )
        .await;
        assert!(result.is_ok(), "introspect failed: {:?}", result.err());

        let IntrospectResult::TableDetails { table } = result.unwrap() else {
            panic!("Expected TableDetails result")
        };

        assert_eq!(table.name, "users");
        assert_eq!(table.schema.as_deref(), Some("main"));
        assert_eq!(table.columns.len(), 3);

        let pk = table.primary_key.as_ref().expect("primary key missing");
        assert_eq!(pk, &vec!["id".to_string()]);

        let name_col = table.columns.iter().find(|c| c.name == "name").unwrap();
        assert!(!name_col.nullable);
        let email_col = table.columns.iter().find(|c| c.name == "email").unwrap();
        assert!(email_col.nullable);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_table_not_found() {
        let temp_file = fixture_path("notfound");
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch("CREATE TABLE t (id INTEGER)").unwrap();
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "missing".to_string(),
                fields: TableFields::all(),
            },
            None,
            None,
            Deadline::default(),
        )
        .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message().contains("not found"));
        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_list_schemas() {
        let temp_file = fixture_path("schemas");
        let _ = std::fs::remove_file(&temp_file);
        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch("CREATE SCHEMA analytics; CREATE TABLE analytics.t (id INTEGER)")
                .unwrap();
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::ListSchemas,
            None,
            None,
            Deadline::default(),
        )
        .await
        .expect("ListSchemas failed");

        let IntrospectResult::SchemaList { schemas } = result else {
            panic!("Expected SchemaList")
        };
        assert!(schemas.contains(&"main".to_string()));
        assert!(schemas.contains(&"analytics".to_string()));

        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::ListTables,
            None,
            Some("analytics"),
            Deadline::default(),
        )
        .await
        .expect("ListTables failed");
        let IntrospectResult::TableList { tables } = result else { panic!("Expected TableList") };
        assert_eq!(tables, vec!["t".to_string()]);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_database_override_rejected() {
        let config = ConnectionConfig::duckdb(":memory:".into());
        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::ListTables,
            Some("other"),
            None,
            Deadline::default(),
        )
        .await;
        assert!(result.is_err());
        assert!(result.unwrap_err().message().contains("--database"));
    }

    #[tokio::test]
    async fn test_introspect_foreign_keys() {
        let temp_file = fixture_path("fk");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);
                 CREATE TABLE posts (
                     id INTEGER PRIMARY KEY,
                     user_id INTEGER,
                     FOREIGN KEY (user_id) REFERENCES users(id)
                 )",
            )
            .expect("seed");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "posts".to_string(),
                fields: TableFields::all(),
            },
            None,
            None,
            Deadline::default(),
        )
        .await;
        assert!(result.is_ok(), "introspect failed: {:?}", result.err());

        let IntrospectResult::TableDetails { table } = result.unwrap() else {
            panic!("Expected TableDetails result")
        };

        assert!(!table.foreign_keys.is_empty(), "expected foreign keys");
        let fk = &table.foreign_keys[0];
        assert_eq!(fk.referenced_table, "users");
        assert_eq!(fk.columns, vec!["user_id"]);
        assert_eq!(fk.referenced_columns, vec!["id"]);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_indexes_and_views() {
        let temp_file = fixture_path("idx");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT);
                 CREATE INDEX idx_email ON users(email);
                 CREATE UNIQUE INDEX idx_email_unique ON users(email);
                 CREATE VIEW v_users AS SELECT id FROM users",
            )
            .expect("seed");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());

        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::ListIndexes { table: Some("users".to_string()) },
            None,
            None,
            Deadline::default(),
        )
        .await
        .expect("ListIndexes failed");
        let IntrospectResult::IndexList { indexes } = result else { panic!("Expected IndexList") };
        assert!(indexes.iter().any(|i| i.name == "idx_email" && !i.unique));
        let uniq = indexes.iter().find(|i| i.name == "idx_email_unique").expect("unique idx");
        assert!(uniq.unique);
        assert_eq!(uniq.columns, vec!["email"]);

        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::ListViews,
            None,
            None,
            Deadline::default(),
        )
        .await
        .expect("ListViews failed");
        let IntrospectResult::ViewList { views } = result else { panic!("Expected ViewList") };
        assert_eq!(views, vec!["v_users".to_string()]);

        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::ViewDetails { name: "v_users".to_string() },
            None,
            None,
            Deadline::default(),
        )
        .await
        .expect("ViewDetails failed");
        let IntrospectResult::ViewDetails { view } = result else { panic!("Expected ViewDetails") };
        assert_eq!(view.name, "v_users");
        assert!(view.definition.is_some());
        assert_eq!(view.columns.len(), 1);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_comments_and_row_estimate() {
        let temp_file = fixture_path("comments");
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("create");
            conn.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT);
                 COMMENT ON TABLE items IS 'inventory items';
                 COMMENT ON COLUMN items.label IS 'display label';
                 INSERT INTO items SELECT range, 'x' FROM range(5)",
            )
            .expect("seed");
        }

        let config = ConnectionConfig::duckdb(temp_file.clone());
        let result = DuckDbEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "items".to_string(),
                fields: TableFields::all(),
            },
            None,
            None,
            Deadline::default(),
        )
        .await
        .expect("introspect failed");

        let IntrospectResult::TableDetails { table } = result else {
            panic!("Expected TableDetails")
        };

        assert_eq!(table.comment.as_deref(), Some("inventory items"));
        let label = table.columns.iter().find(|c| c.name == "label").unwrap();
        assert_eq!(label.comment.as_deref(), Some("display label"));
        assert_eq!(table.row_estimate, Some(5));

        let _ = std::fs::remove_file(&temp_file);
    }
}
