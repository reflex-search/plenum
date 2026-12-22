//! Schema introspection from `sqlite_master` and the pragma table-valued functions.

use rusqlite::{Connection, OptionalExtension, Params, Row};
use std::collections::BTreeMap;

use super::{driver_error, sql};
use crate::engine::{
    ColumnInfo, ForeignKeyInfo, IndexInfo, IndexSummary, IntrospectOperation, IntrospectResult,
    TableFields, TableInfo, ViewInfo,
};
use crate::error::{PlenumError, Result};

pub(super) fn run(conn: &Connection, operation: &IntrospectOperation) -> Result<IntrospectResult> {
    match operation {
        IntrospectOperation::ListDatabases => Err(PlenumError::invalid_input(
            "SQLite does not support ListDatabases operation (each file is a separate database)",
        )),
        IntrospectOperation::ListSchemas => Err(PlenumError::invalid_input(
            "SQLite does not support ListSchemas operation (SQLite has no schema concept)",
        )),
        IntrospectOperation::ListTables => {
            let tables = collect(conn, "list tables", sql::TABLES, [], |row| row.get(0))?;
            Ok(IntrospectResult::TableList { tables })
        }
        IntrospectOperation::ListViews => {
            let views = collect(conn, "list views", sql::VIEWS, [], |row| row.get(0))?;
            Ok(IntrospectResult::ViewList { views })
        }
        IntrospectOperation::ListIndexes { table } => {
            Ok(IntrospectResult::IndexList { indexes: list_indexes(conn, table.as_deref())? })
        }
        IntrospectOperation::TableDetails { name, fields } => {
            Ok(IntrospectResult::TableDetails { table: table_details(conn, name, fields)? })
        }
        IntrospectOperation::ViewDetails { name } => {
            Ok(IntrospectResult::ViewDetails { view: view_details(conn, name)? })
        }
    }
}

fn collect<T>(
    conn: &Connection,
    action: &str,
    sql: &str,
    params: impl Params,
    map: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare(sql).map_err(driver_error(action))?;
    let rows = stmt.query_map(params, map).map_err(driver_error(action))?;
    rows.collect::<rusqlite::Result<_>>().map_err(driver_error(action))
}

fn list_indexes(conn: &Connection, table: Option<&str>) -> Result<Vec<IndexSummary>> {
    let mut indexes = collect(conn, "list indexes", sql::INDEXES, [table], |row| {
        Ok(IndexSummary {
            name: row.get(0)?,
            table: row.get(1)?,
            unique: row.get(2)?,
            columns: Vec::new(),
        })
    })?;
    for index in &mut indexes {
        index.columns = index_columns(conn, &index.name)?;
    }
    Ok(indexes)
}

fn index_columns(conn: &Connection, index: &str) -> Result<Vec<String>> {
    collect(conn, "read index columns", sql::INDEX_COLUMNS, [index], |row| row.get(0))
}

fn table_details(conn: &Connection, name: &str, fields: &TableFields) -> Result<TableInfo> {
    let exists: bool = conn
        .query_row(sql::TABLE_EXISTS, [name], |row| row.get(0))
        .map_err(driver_error("check table existence"))?;
    if !exists {
        return Err(PlenumError::invalid_input(format!("Table '{name}' not found")));
    }

    let columns = columns(conn, name)?;
    let key: BTreeMap<i64, String> = columns
        .iter()
        .filter(|(_, key_position)| fields.primary_key && *key_position > 0)
        .map(|(column, key_position)| (*key_position, column.name.clone()))
        .collect();
    let primary_key: Vec<String> = key.into_values().collect();

    Ok(TableInfo {
        name: name.to_string(),
        schema: None,
        columns: if fields.columns {
            columns.into_iter().map(|(column, _)| column).collect()
        } else {
            Vec::new()
        },
        primary_key: (!primary_key.is_empty()).then_some(primary_key),
        foreign_keys: if fields.foreign_keys { foreign_keys(conn, name)? } else { Vec::new() },
        indexes: if fields.indexes { table_indexes(conn, name)? } else { Vec::new() },
        comment: None,
        row_estimate: row_estimate(conn, name),
    })
}

/// Columns of a table or view, each with its position in the primary key, or 0.
fn columns(conn: &Connection, relation: &str) -> Result<Vec<(ColumnInfo, i64)>> {
    collect(conn, "read columns", sql::COLUMNS, [relation], |row| {
        let column = ColumnInfo {
            name: row.get(0)?,
            data_type: row.get(1)?,
            nullable: !row.get::<_, bool>(2)?,
            default: row.get(3)?,
            comment: None,
        };
        Ok((column, row.get(4)?))
    })
}

fn foreign_keys(conn: &Connection, table: &str) -> Result<Vec<ForeignKeyInfo>> {
    let links = collect(conn, "read foreign keys", sql::FOREIGN_KEYS, [table], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut keys = BTreeMap::new();
    for (id, referenced_table, column, referenced_column) in links {
        let key = keys.entry(id).or_insert_with(|| ForeignKeyInfo {
            name: format!("fk_{table}_{id}"),
            columns: Vec::new(),
            referenced_table,
            referenced_columns: Vec::new(),
        });
        key.columns.push(column);
        key.referenced_columns.extend(referenced_column);
    }
    Ok(keys.into_values().collect())
}

fn table_indexes(conn: &Connection, table: &str) -> Result<Vec<IndexInfo>> {
    let mut indexes = collect(conn, "read table indexes", sql::TABLE_INDEXES, [table], |row| {
        Ok(IndexInfo { name: row.get(0)?, unique: row.get(1)?, columns: Vec::new() })
    })?;
    for index in &mut indexes {
        index.columns = index_columns(conn, &index.name)?;
    }
    Ok(indexes)
}

/// Absent until `ANALYZE` has created and filled `sqlite_stat1`.
fn row_estimate(conn: &Connection, table: &str) -> Option<i64> {
    let stat: String = conn.query_row(sql::ROW_ESTIMATE, [table], |row| row.get(0)).ok()?;
    stat.split_whitespace().next()?.parse().ok()
}

fn view_details(conn: &Connection, name: &str) -> Result<ViewInfo> {
    let definition = conn
        .query_row(sql::VIEW_DEFINITION, [name], |row| row.get(0))
        .optional()
        .map_err(driver_error("read view definition"))?
        .ok_or_else(|| PlenumError::invalid_input(format!("View '{name}' not found")))?;
    let columns = columns(conn, name)?.into_iter().map(|(column, _)| column).collect();
    Ok(ViewInfo { name: name.to_string(), schema: None, definition, columns })
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::engine::sqlite::SqliteEngine;
    use crate::engine::{ConnectionConfig, DatabaseEngine, IntrospectOperation, IntrospectResult};

    #[tokio::test]
    async fn test_introspect_schema() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_introspect.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute(
                "CREATE TABLE users (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    email TEXT
                )",
                [],
            )
            .expect("Failed to create table");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());

        let result = SqliteEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "users".to_string(),
                fields: crate::engine::TableFields::all(),
            },
            None,
            None,
        )
        .await;
        assert!(result.is_ok());

        let IntrospectResult::TableDetails { table } = result.unwrap() else {
            panic!("Expected TableDetails result")
        };

        assert_eq!(table.name, "users");
        assert_eq!(table.columns.len(), 3);

        assert!(table.primary_key.is_some());
        let pk = table.primary_key.as_ref().unwrap();
        assert_eq!(pk.len(), 1);
        assert_eq!(pk[0], "id");

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_foreign_keys() {
        let temp_file = std::env::temp_dir().join(format!("{}_test_fk.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("PRAGMA foreign_keys = ON", []).expect("Failed to enable FKs");
            conn.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)", [])
                .expect("Failed to create users table");
            conn.execute(
                "CREATE TABLE posts (
                    id INTEGER PRIMARY KEY,
                    user_id INTEGER,
                    FOREIGN KEY (user_id) REFERENCES users(id)
                )",
                [],
            )
            .expect("Failed to create posts table");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());

        let result = SqliteEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "posts".to_string(),
                fields: crate::engine::TableFields::all(),
            },
            None,
            None,
        )
        .await;
        assert!(result.is_ok());

        let IntrospectResult::TableDetails { table: posts_table } = result.unwrap() else {
            panic!("Expected TableDetails result")
        };

        assert_eq!(posts_table.foreign_keys.len(), 1);
        let fk = &posts_table.foreign_keys[0];
        assert_eq!(fk.referenced_table, "users");
        assert_eq!(fk.columns, vec!["user_id"]);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_indexes() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_indexes.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to create temp database");
            conn.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT)", [])
                .expect("Failed to create table");
            conn.execute("CREATE INDEX idx_email ON users(email)", [])
                .expect("Failed to create index");
            conn.execute("CREATE UNIQUE INDEX idx_email_unique ON users(email)", [])
                .expect("Failed to create unique index");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());

        let result = SqliteEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "users".to_string(),
                fields: crate::engine::TableFields::all(),
            },
            None,
            None,
        )
        .await;
        assert!(result.is_ok());

        let IntrospectResult::TableDetails { table: users_table } = result.unwrap() else {
            panic!("Expected TableDetails result")
        };

        assert!(users_table.indexes.len() >= 2);

        let unique_idx = users_table
            .indexes
            .iter()
            .find(|i| i.name == "idx_email_unique")
            .expect("unique index not found");
        assert!(unique_idx.unique);

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_comment_and_row_estimate_explicit_null() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_ref263_sqlite.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to open db");
            conn.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT NOT NULL)", [])
                .expect("Failed to create table");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let result = SqliteEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "items".to_string(),
                fields: crate::engine::TableFields::all(),
            },
            None,
            None,
        )
        .await
        .expect("Introspect failed");

        let IntrospectResult::TableDetails { table } = result else {
            panic!("Expected TableDetails")
        };

        assert!(table.comment.is_none(), "SQLite table comment must be null");
        assert!(table.row_estimate.is_none(), "row_estimate must be null before ANALYZE");

        for col in &table.columns {
            assert!(col.comment.is_none(), "SQLite column '{}' comment must be null", col.name);
        }

        let json = serde_json::to_value(&table).expect("Serialization failed");
        assert_eq!(json["comment"], serde_json::Value::Null, "comment must serialize as null");
        assert_eq!(
            json["row_estimate"],
            serde_json::Value::Null,
            "row_estimate must serialize as null"
        );
        assert_eq!(
            json["columns"][0]["comment"],
            serde_json::Value::Null,
            "column comment must serialize as null"
        );

        let _ = std::fs::remove_file(&temp_file);
    }

    #[tokio::test]
    async fn test_introspect_row_estimate_after_analyze() {
        let temp_file =
            std::env::temp_dir().join(format!("{}_test_ref263_analyze.db", std::process::id()));
        let _ = std::fs::remove_file(&temp_file);

        {
            let conn = Connection::open(&temp_file).expect("Failed to open db");
            conn.execute("CREATE TABLE things (id INTEGER PRIMARY KEY)", [])
                .expect("Failed to create table");
            for _ in 0..5 {
                conn.execute("INSERT INTO things (id) VALUES (NULL)", [])
                    .expect("Failed to insert");
            }
            conn.execute("ANALYZE", []).expect("Failed to ANALYZE");
        }

        let config = ConnectionConfig::sqlite(temp_file.clone());
        let result = SqliteEngine::introspect(
            &config,
            &IntrospectOperation::TableDetails {
                name: "things".to_string(),
                fields: crate::engine::TableFields::all(),
            },
            None,
            None,
        )
        .await
        .expect("Introspect failed");

        let IntrospectResult::TableDetails { table } = result else {
            panic!("Expected TableDetails")
        };

        assert!(table.row_estimate.is_some(), "row_estimate must be populated after ANALYZE");
        assert!(table.row_estimate.unwrap() >= 0, "row_estimate must be non-negative");

        let _ = std::fs::remove_file(&temp_file);
    }
}
