//! Every SQL text this engine writes itself.

use std::time::Duration;

pub(super) const SET_SESSION_READ_ONLY: &str = "SET SESSION TRANSACTION READ ONLY";

pub(super) const SERVER_INFO: &str = "SELECT VERSION(), DATABASE(), CURRENT_USER()";

pub(super) const CURRENT_DATABASE: &str = "SELECT DATABASE()";

/// Does nothing, but empties the session's diagnostics.
pub(super) const CLEAR_DIAGNOSTICS: &str = "DO 0";

pub(super) const DATABASES: &str = "SHOW DATABASES";

/// `?` schema.
pub(super) const TABLE_NAMES: &str = "
    SELECT table_name
    FROM information_schema.tables
    WHERE table_schema = ? AND table_type = 'BASE TABLE'
    ORDER BY table_name";

/// `?` schema, then the table or `NULL` for every table, twice. A view is found by its name only.
/// The row count is `NULL` for a view.
pub(super) const TABLES: &str = "
    SELECT table_name, table_comment, table_rows
    FROM information_schema.tables
    WHERE table_schema = ? AND (? IS NULL AND table_type = 'BASE TABLE' OR table_name = ?)
    ORDER BY table_name";

/// `?` schema, then the view or `NULL` for every view, twice. The definition is empty without the
/// `SHOW VIEW` privilege.
pub(super) const VIEWS: &str = "
    SELECT table_name, view_definition
    FROM information_schema.views
    WHERE table_schema = ? AND (? IS NULL OR table_name = ?)
    ORDER BY table_name";

/// A row when the server can index an expression: `MySQL` from 8.0.13, but not `MariaDB`.
pub(super) const HAS_EXPRESSION_INDEXES: &str = "
    SELECT column_name
    FROM information_schema.columns
    WHERE table_schema = 'information_schema' AND table_name = 'STATISTICS'
    AND column_name = 'EXPRESSION'";

/// `?` schema, then the table or `NULL` for every table, twice. One row per index part: a column
/// or an expression. The server reports a prefix length for a spatial index too, which has none.
pub(super) fn indexes(has_expressions: bool) -> String {
    let expression = if has_expressions { "expression" } else { "NULL" };
    format!(
        "
    SELECT table_name, index_name, non_unique, column_name, {expression},
           CASE WHEN index_type != 'SPATIAL' THEN sub_part END
    FROM information_schema.statistics
    WHERE table_schema = ? AND (? IS NULL OR table_name = ?)
    AND index_name != 'PRIMARY'
    ORDER BY table_name, index_name, seq_in_index"
    )
}

/// `?` schema, then the table or view, or `NULL` for all, twice.
pub(super) const COLUMNS: &str = "
    SELECT table_name, column_name, column_type, is_nullable, column_default,
           extra LIKE '%DEFAULT_GENERATED%', generation_expression, column_comment
    FROM information_schema.columns
    WHERE table_schema = ? AND (? IS NULL OR table_name = ?)
    ORDER BY table_name, ordinal_position";

/// `?` schema, then the table or `NULL` for every table, twice. One row per key column. Unlike
/// `key_column_usage`, this view does not leave out the key columns the user may not read.
pub(super) const PRIMARY_KEYS: &str = "
    SELECT table_name, column_name
    FROM information_schema.statistics
    WHERE table_schema = ? AND (? IS NULL OR table_name = ?)
    AND index_name = 'PRIMARY'
    ORDER BY table_name, seq_in_index";

/// `?` schema, then the table or `NULL` for every table, twice. One row per key column, without
/// the columns the user may not read.
pub(super) const FOREIGN_KEYS: &str = "
    SELECT table_name, constraint_name, column_name,
           NULLIF(referenced_table_schema, table_schema),
           referenced_table_name, referenced_column_name
    FROM information_schema.key_column_usage
    WHERE table_schema = ? AND (? IS NULL OR table_name = ?)
    AND referenced_table_name IS NOT NULL
    ORDER BY table_name, constraint_name, ordinal_position";

/// The columns of the server's own list of check constraints: none before `MySQL` 8.0.16, which
/// has no such constraints, and a `TABLE_NAME` only in `MariaDB`.
pub(super) const CHECK_CONSTRAINTS_SHAPE: &str = "
    SELECT UPPER(column_name)
    FROM information_schema.columns
    WHERE table_schema = 'information_schema' AND table_name = 'CHECK_CONSTRAINTS'";

/// `?` schema, then the table or `NULL` for every table, twice. `NOT ENFORCED` ones are left out.
pub(super) const CHECK_CONSTRAINTS: &str = "
    SELECT t.table_name, t.constraint_name, c.check_clause
    FROM information_schema.table_constraints t
    JOIN information_schema.check_constraints c
      ON c.constraint_schema = t.constraint_schema AND c.constraint_name = t.constraint_name
    WHERE t.constraint_type = 'CHECK' AND t.enforced = 'YES'
    AND t.table_schema = ? AND (? IS NULL OR t.table_name = ?)
    ORDER BY t.table_name, t.constraint_name";

/// Like [`CHECK_CONSTRAINTS`]. `MariaDB` allows one constraint name on many tables.
pub(super) const CHECK_CONSTRAINTS_MARIADB: &str = "
    SELECT table_name, constraint_name, check_clause
    FROM information_schema.check_constraints
    WHERE constraint_schema = ? AND (? IS NULL OR table_name = ?)
    ORDER BY table_name, constraint_name";

/// The server applies this limit to `SELECT` only.
pub(super) fn set_max_execution_time(limit: Duration) -> String {
    format!("SET SESSION MAX_EXECUTION_TIME = {}", limit.as_millis())
}

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN FORMAT=JSON {statement}")
}

/// To be prepared, never run. The server refuses it to a user who may not read every column, but
/// does not look at `INVISIBLE` ones.
pub(super) fn every_column(schema: &str, table: &str) -> String {
    format!("SELECT * FROM `{}`.`{}`", schema.replace('`', "``"), table.replace('`', "``"))
}

pub(super) const GRANTS: &str = "SHOW GRANTS";

/// The user may grant these roles to others.
pub(super) const ADMINISTERED_ROLES: &str = "
    SELECT role_name
    FROM information_schema.applicable_roles
    WHERE is_grantable = 'YES'";

/// What the user holds with `roles` active, which is a list as `SHOW GRANTS` prints it.
pub(super) fn grants_with_roles(roles: &str) -> String {
    format!("SHOW GRANTS FOR CURRENT_USER() USING {roles}")
}

pub(super) const DEACTIVATE_ROLES: &str = "SET ROLE NONE";

/// Rights to write as the server applies them, whoever they were granted to. The catalogs tell no
/// other right this way.
pub(super) const EFFECTIVE_RIGHTS: &str = "
    SELECT DISTINCT CONCAT(r.name, ' on ', c.table_schema, '.', c.table_name)
    FROM information_schema.columns c
    JOIN (SELECT 'INSERT' AS name UNION ALL SELECT 'UPDATE' UNION ALL SELECT 'REFERENCES') r
      ON FIND_IN_SET(LOWER(r.name), LOWER(c.privileges)) > 0";

/// Databases the user can see although no listed grant shows them.
pub(super) const UNEXPLAINED_DATABASES: &str = "
    SELECT s.schema_name
    FROM information_schema.schemata s
    WHERE s.schema_name NOT IN ('information_schema', 'performance_schema')
      AND NOT EXISTS (
          SELECT 1 FROM information_schema.user_privileges
          WHERE privilege_type NOT IN ('USAGE', 'PROCESS', 'REPLICATION CLIENT',
                                       'REPLICATION SLAVE', 'SHOW_ROUTINE'))
      AND NOT EXISTS (
          SELECT 1 FROM information_schema.schema_privileges p
          WHERE s.schema_name LIKE p.table_schema)
      AND NOT EXISTS (
          SELECT 1 FROM information_schema.table_privileges p
          WHERE s.schema_name = p.table_schema)
      AND NOT EXISTS (
          SELECT 1 FROM information_schema.column_privileges p
          WHERE s.schema_name = p.table_schema)";
