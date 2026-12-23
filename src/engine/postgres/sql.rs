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

/// `$1` schema, `$2` table or `NULL` for every table. Partitions and foreign tables are tables.
/// The row count is -1 on a table that was never analyzed.
pub(super) const TABLES: &str = "
    SELECT c.relname, pg_catalog.obj_description(c.oid, 'pg_class'), c.reltuples::bigint
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND c.relkind IN ('r', 'p', 'f')
      AND (pg_catalog.pg_has_role(c.relowner, 'USAGE')
           OR pg_catalog.has_table_privilege(c.oid, 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
           OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT, INSERT, UPDATE, REFERENCES'))
    ORDER BY c.relname";

/// `$1` schema, `$2` view or `NULL` for every view, `$3` whether to read the definitions,
/// which waits for a lock on each view.
pub(super) const VIEWS: &str = "
    SELECT c.relname, c.relkind = 'm', CASE WHEN $3 THEN pg_catalog.pg_get_viewdef(c.oid) END
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND c.relkind IN ('v', 'm')
      AND (pg_catalog.pg_has_role(c.relowner, 'USAGE')
           OR pg_catalog.has_table_privilege(c.oid, 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
           OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT, INSERT, UPDATE, REFERENCES'))
    ORDER BY c.relname";

/// `$1` schema, `$2` table or view, or `NULL` for all. An enum is also found as the element of an
/// array and as the base of a domain.
pub(super) const COLUMNS: &str = "
    WITH RECURSIVE enum_types (type, enum) AS (
        SELECT oid, oid FROM pg_catalog.pg_type WHERE typtype = 'e'
        UNION ALL
        SELECT t.oid, e.enum
        FROM enum_types e
        JOIN pg_catalog.pg_type t
          ON e.type = CASE WHEN t.typtype = 'd' THEN t.typbasetype ELSE t.typelem END
    )
    SELECT c.relname, a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod),
           (SELECT array_agg(v.enumlabel::text ORDER BY v.enumsortorder)
            FROM pg_catalog.pg_enum v WHERE v.enumtypid = e.enum),
           NOT (a.attnotnull OR t.typtype = 'd' AND t.typnotnull),
           CASE WHEN a.attgenerated = '' THEN pg_catalog.pg_get_expr(d.adbin, d.adrelid) END,
           CASE WHEN a.attgenerated <> '' THEN pg_catalog.pg_get_expr(d.adbin, d.adrelid) END,
           pg_catalog.col_description(c.oid, a.attnum)
    FROM pg_catalog.pg_class c
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
    JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
    LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum
    LEFT JOIN enum_types e ON e.type = a.atttypid
    WHERE n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND c.relkind IN ('r', 'p', 'f', 'v', 'm')
      AND a.attnum > 0 AND NOT a.attisdropped
      AND (pg_catalog.pg_has_role(c.relowner, 'USAGE')
           OR pg_catalog.has_column_privilege(c.oid, a.attnum, 'SELECT, INSERT, UPDATE, REFERENCES'))
    ORDER BY c.relname, a.attnum";

/// `$1` schema, `$2` table or `NULL` for every table.
pub(super) const PRIMARY_KEYS: &str = "
    SELECT c.relname,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.conkey) WITH ORDINALITY AS part (number, position)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = part.number
                 ORDER BY part.position)
    FROM pg_catalog.pg_constraint k
    JOIN pg_catalog.pg_class c ON c.oid = k.conrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE k.contype = 'p' AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)";

/// `$1` schema, `$2` table or `NULL` for every table. A key to a partitioned table has one more
/// row for each partition, whose parent is the key itself.
pub(super) const FOREIGN_KEYS: &str = "
    SELECT c.relname, k.conname,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.conkey) WITH ORDINALITY AS part (number, position)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = part.number
                 ORDER BY part.position),
           NULLIF(target_schema.nspname, n.nspname), target.relname,
           ARRAY(SELECT a.attname::text
                 FROM unnest(k.confkey) WITH ORDINALITY AS part (number, position)
                 JOIN pg_catalog.pg_attribute a ON a.attrelid = target.oid AND a.attnum = part.number
                 ORDER BY part.position)
    FROM pg_catalog.pg_constraint k
    JOIN pg_catalog.pg_class c ON c.oid = k.conrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_catalog.pg_class target ON target.oid = k.confrelid
    JOIN pg_catalog.pg_namespace target_schema ON target_schema.oid = target.relnamespace
    WHERE k.contype = 'f' AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
      AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint parent
                      WHERE parent.oid = k.conparentid AND parent.conrelid = k.conrelid)
    ORDER BY c.relname, k.conname";

/// `$1` schema, `$2` table or `NULL` for every table. Primary keys are reported on their own.
pub(super) const INDEXES: &str = "
    SELECT c.relname, i.relname,
           ARRAY(SELECT COALESCE(a.attname::text, pg_catalog.pg_get_indexdef(x.indexrelid, part, false))
                 FROM generate_series(1, x.indnkeyatts) AS part
                 LEFT JOIN pg_catalog.pg_attribute a
                   ON a.attrelid = c.oid AND a.attnum = x.indkey[part - 1]
                 ORDER BY part),
           x.indisunique, x.indpred IS NOT NULL
    FROM pg_catalog.pg_index x
    JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid
    JOIN pg_catalog.pg_class c ON c.oid = x.indrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE NOT x.indisprimary AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
    ORDER BY i.relname";

/// `$1` schema, `$2` table or `NULL` for every table.
pub(super) const CHECK_CONSTRAINTS: &str = "
    SELECT c.relname, k.conname, pg_catalog.pg_get_expr(k.conbin, k.conrelid)
    FROM pg_catalog.pg_constraint k
    JOIN pg_catalog.pg_class c ON c.oid = k.conrelid
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
    WHERE k.contype = 'c' AND n.nspname = $1 AND ($2::text IS NULL OR c.relname = $2::text)
    ORDER BY c.relname, k.conname";

pub(super) fn set_statement_timeout(limit: Duration) -> String {
    format!("SET statement_timeout = '{}ms'", limit.as_millis())
}

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN (FORMAT JSON) {statement}")
}
