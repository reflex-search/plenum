//! Every SQL text this engine writes itself.

/// Version, database, user and the `readonly` setting in force.
pub(super) const SERVER_INFO: &str =
    "SELECT version(), currentDatabase(), currentUser(), toUInt8(getSetting('readonly'))";

pub(super) const DATABASES: &str = "SELECT name FROM system.databases ORDER BY name";

/// Leaves out the hidden tables that hold the rows of materialized views.
pub(super) const TABLE_NAMES: &str = "
    SELECT name
    FROM system.tables
    WHERE database = {database:String} AND NOT is_temporary
    AND engine NOT IN ('View', 'MaterializedView', 'LiveView', 'WindowView')
    AND NOT startsWith(name, '.inner')
    ORDER BY name";

/// Every table like [`TABLE_NAMES`] when `name` is `NULL`. A view is found by its name only. The
/// row count is `NULL` when the table engine does not keep one.
pub(super) const TABLES: &str = "
    SELECT name, nullIf(comment, ''), toInt64(total_rows), primary_key, create_table_query
    FROM system.tables
    WHERE database = {database:String} AND NOT is_temporary
    AND if({name:Nullable(String)} IS NULL,
           engine NOT IN ('View', 'MaterializedView', 'LiveView', 'WindowView')
           AND NOT startsWith(name, '.inner'),
           name = {name:Nullable(String)})
    ORDER BY name";

/// Every view when `name` is `NULL`.
pub(super) const VIEWS: &str = "
    SELECT name, nullIf(as_select, ''), engine = 'MaterializedView', create_table_query
    FROM system.tables
    WHERE database = {database:String} AND NOT is_temporary
    AND engine IN ('View', 'MaterializedView', 'LiveView', 'WindowView')
    AND ({name:Nullable(String)} IS NULL OR name = {name:Nullable(String)})
    ORDER BY name";

/// Of every table and view when `name` is `NULL`. No statement can read an `EPHEMERAL` column: it
/// exists only while rows are inserted.
pub(super) const COLUMNS: &str = "
    SELECT
        table,
        name,
        type,
        match(type, '^(Nullable|LowCardinality.Nullable|Variant|Dynamic)'),
        default_kind,
        default_expression,
        nullIf(comment, '')
    FROM system.columns
    WHERE database = {database:String} AND default_kind != 'EPHEMERAL'
    AND ({name:Nullable(String)} IS NULL OR table = {name:Nullable(String)})
    ORDER BY table, position";

pub(super) const READ_FLOATS: &str = "SELECT {single:Array(Float32)}, {double:Array(Float64)}";

/// The settings that the user's profile changes. One row, because the profile may set `limit`.
pub(super) const CHANGED_SETTINGS: &str =
    "SELECT groupArray(name), groupArray(value) FROM system.settings WHERE changed";

/// What the user holds itself, with the roles it was given.
pub(super) const GRANTS: &str = "SHOW GRANTS";

/// What the user holds itself and through every role, also one that is not active.
pub(super) const GRANTS_WITH_ROLES: &str = "SHOW GRANTS FINAL";

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN PLAN json = 1, description = 1 {statement}")
}
