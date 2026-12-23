//! Every SQL text this engine writes itself.

/// Version, database, user and the `readonly` setting in force.
pub(super) const SERVER_INFO: &str =
    "SELECT version(), currentDatabase(), currentUser(), toUInt8(getSetting('readonly'))";

pub(super) const DATABASES: &str = "SELECT name FROM system.databases ORDER BY name";

/// Leaves out the hidden tables that hold the rows of materialized views.
pub(super) const TABLES: &str = "
    SELECT name
    FROM system.tables
    WHERE database = {database:String} AND NOT is_temporary
    AND engine NOT IN ('View', 'MaterializedView', 'LiveView', 'WindowView')
    AND NOT startsWith(name, '.inner')
    ORDER BY name";

pub(super) const VIEWS: &str = "
    SELECT name
    FROM system.tables
    WHERE database = {database:String} AND NOT is_temporary
    AND engine IN ('View', 'MaterializedView', 'LiveView', 'WindowView')
    ORDER BY name";

/// Data-skipping indexes. An empty `table` means every table.
pub(super) const INDEXES: &str = "
    SELECT name, table, expr
    FROM system.data_skipping_indices
    WHERE database = {database:String} AND ({table:String} = '' OR table = {table:String})
    ORDER BY table, name";

pub(super) const VIEW_DEFINITION: &str = "
    SELECT as_select
    FROM system.tables
    WHERE database = {database:String} AND name = {table:String}
    AND engine IN ('View', 'MaterializedView', 'LiveView', 'WindowView')";

/// The default is `NULL` for a computed column, whose expression is not a default.
pub(super) const COLUMNS: &str = "
    SELECT
        name,
        type,
        match(type, '^(Nullable|LowCardinality\\\\(Nullable|Variant|Dynamic)'),
        if(default_kind = 'DEFAULT', default_expression, NULL),
        nullIf(comment, '')
    FROM system.columns
    WHERE database = {database:String} AND table = {table:String}
    ORDER BY position";

/// The row count is `NULL` when the table engine does not keep one.
pub(super) const TABLE_META: &str = "
    SELECT primary_key, nullIf(comment, ''), toInt64(total_rows)
    FROM system.tables
    WHERE database = {database:String} AND name = {table:String}";

pub(super) fn explain_json(statement: &str) -> String {
    format!("EXPLAIN PLAN json = 1, description = 1 {statement}")
}
