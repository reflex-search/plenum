//! Every SQL text this engine writes itself.

use std::time::Duration;

pub(super) const SET_SESSION_READ_ONLY: &str = "SET SESSION TRANSACTION READ ONLY";

pub(super) const SERVER_INFO: &str = "SELECT VERSION(), DATABASE(), CURRENT_USER()";

pub(super) const CURRENT_DATABASE: &str = "SELECT DATABASE()";

/// Does nothing, but empties the session's diagnostics.
pub(super) const CLEAR_DIAGNOSTICS: &str = "DO 0";

pub(super) const DATABASES: &str = "SHOW DATABASES";

/// `?` schema.
pub(super) const TABLES: &str = "
    SELECT table_name
    FROM information_schema.tables
    WHERE table_schema = ?
    AND table_type = 'BASE TABLE'
    ORDER BY table_name";

/// `?` schema.
pub(super) const VIEWS: &str = "
    SELECT table_name
    FROM information_schema.views
    WHERE table_schema = ?
    ORDER BY table_name";

/// `?` schema, then the table or `NULL` for every table, twice. One row per index part.
pub(super) const INDEXES: &str = "
    SELECT index_name, table_name, non_unique, column_name
    FROM information_schema.statistics
    WHERE table_schema = ? AND (? IS NULL OR table_name = ?)
    AND index_name != 'PRIMARY'
    ORDER BY table_name, index_name, seq_in_index";

/// `?` schema, `?` view.
pub(super) const VIEW_DEFINITION: &str = "
    SELECT view_definition
    FROM information_schema.views
    WHERE table_schema = ? AND table_name = ?";

/// `?` schema, `?` table or view.
pub(super) const COLUMNS: &str = "
    SELECT column_name, data_type, is_nullable, column_default, column_comment
    FROM information_schema.columns
    WHERE table_schema = ? AND table_name = ?
    ORDER BY ordinal_position";

/// `?` schema, `?` table. The row count is `NULL` for a view.
pub(super) const TABLE_META: &str = "
    SELECT table_comment, table_rows
    FROM information_schema.tables
    WHERE table_schema = ? AND table_name = ?";

/// `?` schema, `?` table.
pub(super) const PRIMARY_KEY: &str = "
    SELECT column_name
    FROM information_schema.key_column_usage
    WHERE table_schema = ?
    AND table_name = ?
    AND constraint_name = 'PRIMARY'
    ORDER BY ordinal_position";

/// `?` schema, `?` table.
pub(super) const FOREIGN_KEYS: &str = "
    SELECT constraint_name, column_name, referenced_table_name, referenced_column_name
    FROM information_schema.key_column_usage
    WHERE table_schema = ?
    AND table_name = ?
    AND referenced_table_name IS NOT NULL
    ORDER BY constraint_name, ordinal_position";

/// The server applies this limit to `SELECT` only.
pub(super) fn set_max_execution_time(limit: Duration) -> String {
    format!("SET SESSION MAX_EXECUTION_TIME = {}", limit.as_millis())
}

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN FORMAT=JSON {statement}")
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
