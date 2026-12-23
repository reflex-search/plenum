//! Every SQL text the `DuckDB` engine writes itself. Names are bound, never interpolated.

pub(super) const VERSION: &str = "SELECT version()";

pub(super) const DATABASES: &str =
    "SELECT database_name FROM duckdb_databases() WHERE NOT internal ORDER BY database_name";

/// `DuckDB` flags the default `main` schema as internal, so this must not filter on that flag.
pub(super) const SCHEMAS: &str = "SELECT schema_name FROM duckdb_schemas()
     WHERE database_name = current_database()
     ORDER BY schema_name";

pub(super) const TABLES: &str = "SELECT table_name FROM duckdb_tables()
     WHERE NOT internal AND schema_name = ?
     ORDER BY table_name";

pub(super) const VIEWS: &str = "SELECT view_name FROM duckdb_views()
     WHERE NOT internal AND schema_name = ?
     ORDER BY view_name";

pub(super) const INDEXES: &str =
    "SELECT index_name, table_name, is_unique, CAST(expressions AS VARCHAR[])
     FROM duckdb_indexes()
     WHERE schema_name = ?1 AND (?2 IS NULL OR table_name = ?2)
     ORDER BY index_name";

pub(super) const TABLE: &str = "SELECT comment, estimated_size FROM duckdb_tables()
     WHERE NOT internal AND schema_name = ? AND table_name = ?";

pub(super) const VIEW_DEFINITION: &str = "SELECT sql FROM duckdb_views()
     WHERE schema_name = ? AND view_name = ?";

/// The enum values are still written as inside a literal, with each quote doubled.
pub(super) const COLUMNS: &str = "SELECT column_name, data_type,
            CASE WHEN data_type LIKE 'ENUM(%'
                 THEN regexp_extract_all(data_type, '''((?:[^'']|'''')*)''', 1) END,
            is_nullable,
            CASE WHEN NOT is_generated THEN column_default END,
            CASE WHEN is_generated THEN generation_expression END,
            comment
     FROM duckdb_columns()
     WHERE schema_name = ? AND table_name = ?
     ORDER BY column_index";

pub(super) const PRIMARY_KEY: &str = "SELECT constraint_column_names FROM duckdb_constraints()
     WHERE schema_name = ? AND table_name = ? AND constraint_type = 'PRIMARY KEY'";

pub(super) const FOREIGN_KEYS: &str =
    "SELECT constraint_column_names, referenced_table, referenced_column_names
     FROM duckdb_constraints()
     WHERE schema_name = ? AND table_name = ? AND constraint_type = 'FOREIGN KEY'
     ORDER BY constraint_index";

pub(super) const CHECK_CONSTRAINTS: &str = "SELECT constraint_name, expression
     FROM duckdb_constraints()
     WHERE schema_name = ? AND table_name = ? AND constraint_type = 'CHECK'
     ORDER BY constraint_index";

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN (FORMAT JSON) {statement}")
}

/// The name a quoted identifier stands for; any other expression is returned unchanged.
pub(super) fn unquote_identifier(expression: String) -> String {
    match expression.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        Some(quoted) => quoted.replace("\"\"", "\""),
        None => expression,
    }
}
