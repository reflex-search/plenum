//! Every SQL text this engine writes itself.

use std::time::Duration;

pub(super) const SET_SESSION_READ_ONLY: &str = "SET default_transaction_read_only = ON";

pub(super) const SERVER_INFO: &str = "SELECT version(), current_database(), current_user";

pub(super) const CURRENT_SCHEMA: &str = "SELECT current_schema()";

pub(super) const DATABASES: &str = "
    SELECT datname
    FROM pg_catalog.pg_database
    WHERE datistemplate = false
    ORDER BY datname";

pub(super) const SCHEMAS: &str = "
    SELECT schema_name
    FROM information_schema.schemata
    WHERE schema_name NOT IN ('pg_catalog', 'information_schema', 'pg_toast', 'pg_temp_1', 'pg_toast_temp_1')
    ORDER BY schema_name";

/// `$1` schema.
pub(super) const TABLES: &str = "
    SELECT table_name
    FROM information_schema.tables
    WHERE table_schema = $1
    AND table_type = 'BASE TABLE'
    ORDER BY table_name";

/// `$1` schema.
pub(super) const VIEWS: &str = "
    SELECT table_name
    FROM information_schema.views
    WHERE table_schema = $1
    ORDER BY table_name";

/// `$1` schema, `$2` table or `NULL` for every table.
pub(super) const INDEXES: &str = "
    SELECT indexname, tablename, indexdef
    FROM pg_indexes
    WHERE schemaname = $1 AND ($2::text IS NULL OR tablename = $2::text)
    ORDER BY indexname";

/// `$1` schema, `$2` table.
pub(super) const TABLE_EXISTS: &str = "
    SELECT COUNT(*) > 0
    FROM information_schema.tables
    WHERE table_schema = $1 AND table_name = $2 AND table_type = 'BASE TABLE'";

/// `$1` schema, `$2` view. The definition is `NULL` without privileges on the view.
pub(super) const VIEW_DEFINITION: &str = "
    SELECT view_definition
    FROM information_schema.views
    WHERE table_schema = $1 AND table_name = $2";

/// `$1` schema, `$2` table or view.
pub(super) const COLUMNS: &str = "
    SELECT c.column_name, c.data_type, c.is_nullable, c.column_default,
           pgd.description
    FROM information_schema.columns c
    LEFT JOIN pg_catalog.pg_statio_all_tables st
        ON st.schemaname = c.table_schema AND st.relname = c.table_name
    LEFT JOIN pg_catalog.pg_description pgd
        ON pgd.objoid = st.relid AND pgd.objsubid = c.ordinal_position
    WHERE c.table_schema = $1 AND c.table_name = $2
    ORDER BY c.ordinal_position";

/// `$1` schema, `$2` table. The row count is -1 on a table that was never analyzed.
pub(super) const TABLE_META: &str = "
    SELECT obj_description(c.oid, 'pg_class'), c.reltuples::bigint
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND c.relname = $2";

/// `$1` schema, `$2` table.
pub(super) const PRIMARY_KEY: &str = "
    SELECT kcu.column_name
    FROM information_schema.table_constraints tc
    JOIN information_schema.key_column_usage kcu
      ON tc.constraint_name = kcu.constraint_name
      AND tc.table_schema = kcu.table_schema
    WHERE tc.constraint_type = 'PRIMARY KEY'
      AND tc.table_schema = $1
      AND tc.table_name = $2
    ORDER BY kcu.ordinal_position";

/// `$1` schema, `$2` table. `position_in_unique_constraint` pairs the columns of a composite key.
pub(super) const FOREIGN_KEYS: &str = "
    SELECT
        tc.constraint_name,
        kcu.column_name,
        ccu.table_name AS foreign_table_name,
        ccu.column_name AS foreign_column_name
    FROM information_schema.table_constraints AS tc
    JOIN information_schema.key_column_usage AS kcu
      ON kcu.constraint_name = tc.constraint_name
      AND kcu.table_schema = tc.table_schema
    JOIN information_schema.referential_constraints AS rc
      ON rc.constraint_name = tc.constraint_name
      AND rc.constraint_schema = tc.table_schema
    JOIN information_schema.key_column_usage AS ccu
      ON ccu.constraint_name = rc.unique_constraint_name
      AND ccu.constraint_schema = rc.unique_constraint_schema
      AND ccu.ordinal_position = kcu.position_in_unique_constraint
    WHERE tc.constraint_type = 'FOREIGN KEY'
      AND tc.table_schema = $1
      AND tc.table_name = $2
    ORDER BY tc.constraint_name, kcu.ordinal_position";

pub(super) fn set_statement_timeout(limit: Duration) -> String {
    format!("SET statement_timeout = '{}ms'", limit.as_millis())
}

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN (FORMAT JSON) {statement}")
}

/// Text that [`super::text`] reads back without loss. Matches the server's defaults, so it only
/// has an effect where a role or database changed them. The date field order is kept.
pub(super) const SET_EXACT_TEXT_OUTPUT: &str = "
    SET LOCAL datestyle = 'ISO';
    SET LOCAL bytea_output = 'hex';
    SET LOCAL extra_float_digits = 3";

/// The one portal the session holds, besides the unnamed one that runs this query.
pub(super) const PORTAL_NAME: &str =
    "SELECT pg_catalog.quote_ident(name) FROM pg_catalog.pg_cursors WHERE name <> ''";

/// `$1` type. No row when it is not an array type, although it may have elements.
pub(super) const ARRAY_DELIMITER: &str = "
    SELECT typdelim FROM pg_catalog.pg_type WHERE typarray = $1";

/// `portal` is a quoted name.
pub(super) fn skip_rows(portal: &str, count: usize) -> String {
    format!("MOVE FORWARD {count} IN {portal}")
}

/// `portal` is a quoted name. Without `count`, all rows that are left.
pub(super) fn fetch_rows(portal: &str, count: Option<usize>) -> String {
    let count = count.map_or_else(|| "ALL".to_string(), |count| count.to_string());
    format!("FETCH FORWARD {count} FROM {portal}")
}
