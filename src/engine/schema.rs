//! What introspection asks for and returns, and the difference between two schemas.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Schema introspection result
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SchemaInfo {
    /// List of tables in the schema
    pub tables: Vec<TableInfo>,
}

/// Table information
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TableInfo {
    /// Table name
    pub name: String,

    /// Schema name (for engines that support schemas)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,

    /// Table columns
    pub columns: Vec<ColumnInfo>,

    /// Primary key columns
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_key: Option<Vec<String>>,

    /// Foreign keys
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_keys: Vec<ForeignKeyInfo>,

    /// Indexes
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indexes: Vec<IndexInfo>,

    /// Check constraints that the engine enforces
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub check_constraints: Vec<CheckConstraintInfo>,

    /// Table-level comment or description; null when not set or not supported by the engine
    pub comment: Option<String>,

    /// Estimated row count from engine statistics; null when not available
    pub row_estimate: Option<i64>,

    /// Present and true when the user may not see every column. Any other part can then be
    /// missing too, but a listed key, index or check is always whole
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// Column information
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ColumnInfo {
    /// Column name
    pub name: String,

    /// The engine's own full type text, such as `character varying(255)` or `int unsigned`
    pub data_type: String,

    /// Allowed values in the engine's order; absent when the type is not an enum
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enum_values: Option<Vec<String>>,

    /// Whether column allows NULL values
    pub nullable: bool,

    /// Default value (if any)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,

    /// Expression that computes the column; absent when the column is not generated
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated: Option<String>,

    /// Column comment; null when not set or not supported by the engine
    pub comment: Option<String>,
}

/// Foreign key information
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ForeignKeyInfo {
    /// Foreign key constraint name
    pub name: String,

    /// Column names in this table
    pub columns: Vec<String>,

    /// Schema of the referenced table; absent when it is the schema of this table
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referenced_schema: Option<String>,

    /// Referenced table name
    pub referenced_table: String,

    /// Referenced column names
    pub referenced_columns: Vec<String>,
}

/// Check constraint information
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CheckConstraintInfo {
    /// Check constraint name; made up from the table name when the engine stores none
    pub name: String,

    /// The condition, as the engine writes it
    pub expression: String,
}

/// Index information
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IndexInfo {
    /// Index name
    pub name: String,

    /// Key columns in order. An expression appears as its text, a `MySQL` prefix as `name(10)`
    pub columns: Vec<String>,

    /// Whether the index guarantees unique values
    pub unique: bool,

    /// Present and true when a condition limits the index, so `unique` holds only for some rows
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,

    /// Present and true when building the index failed or is not finished; `unique` is then false
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invalid: bool,
}

/// What to introspect; each operation has a matching [`IntrospectResult`] variant.
#[derive(Debug, Clone)]
pub enum IntrospectOperation {
    /// List all databases (requires wildcard connection)
    ListDatabases,

    /// List all schemas (Postgres only - `MySQL` uses database=schema, `SQLite` has none)
    ListSchemas,

    /// List all table names
    ListTables,

    /// List all view names
    ListViews,

    /// List all indexes (optionally filtered to a specific table)
    ListIndexes {
        /// Optional table name to filter indexes
        table: Option<String>,
    },

    /// Get full details for a specific table
    TableDetails {
        /// Table name to introspect
        name: String,
        /// Which fields to include in the result
        fields: TableFields,
    },

    /// Get details for a specific view
    ViewDetails {
        /// View name to introspect
        name: String,
    },

    /// Get full details for every table and view
    DescribeSchema,
}

/// Which parts of a table to include; the default is all of them.
#[expect(clippy::struct_excessive_bools, reason = "five independent selectors")]
#[derive(Debug, Clone)]
pub struct TableFields {
    /// Include column information
    pub columns: bool,
    /// Include primary key
    pub primary_key: bool,
    /// Include foreign keys
    pub foreign_keys: bool,
    /// Include indexes
    pub indexes: bool,
    /// Include check constraints
    pub check_constraints: bool,
}

impl Default for TableFields {
    fn default() -> Self {
        Self::all()
    }
}

impl TableFields {
    /// Create field selectors with all fields enabled
    #[must_use]
    pub const fn all() -> Self {
        Self {
            columns: true,
            primary_key: true,
            foreign_keys: true,
            indexes: true,
            check_constraints: true,
        }
    }
}

/// Introspection result
///
/// The result type depends on which `IntrospectOperation` was requested.
/// Only the relevant variant will be populated.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IntrospectResult {
    /// List of database names
    DatabaseList {
        /// Database names
        databases: Vec<String>,
    },

    /// List of schema names
    SchemaList {
        /// Schema names
        schemas: Vec<String>,
    },

    /// List of table names
    TableList {
        /// Table names
        tables: Vec<String>,
    },

    /// List of view names
    ViewList {
        /// View names
        views: Vec<String>,
    },

    /// List of indexes
    IndexList {
        /// Index summaries
        indexes: Vec<IndexSummary>,
    },

    /// Full table details
    TableDetails {
        /// Table information
        table: TableInfo,
    },

    /// View details
    ViewDetails {
        /// View information
        view: ViewInfo,
    },

    /// Every table and view of a schema with full details, sorted by name
    SchemaDetails {
        /// Tables
        tables: Vec<TableInfo>,
        /// Views, with their definitions
        views: Vec<ViewInfo>,
    },
}

/// Index summary (used in `ListIndexes` operation)
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct IndexSummary {
    /// Index name
    pub name: String,

    /// Table the index belongs to
    pub table: String,

    /// Whether the index guarantees unique values
    pub unique: bool,

    /// Present and true when a condition limits the index, so `unique` holds only for some rows
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,

    /// Present and true when building the index failed or is not finished; `unique` is then false
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invalid: bool,

    /// Key columns in order. An expression appears as its text, a `MySQL` prefix as `name(10)`
    pub columns: Vec<String>,
}

/// View information
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ViewInfo {
    /// View name
    pub name: String,

    /// Schema name (for engines that support schemas)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,

    /// View definition (SQL source, if available)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,

    /// Present and true for a materialized view, which stores its rows until it is refreshed
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub materialized: bool,

    /// View columns
    pub columns: Vec<ColumnInfo>,

    /// Present and true when the user may not see every column
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// Change to a column's properties between two schemas
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ColumnChange {
    /// Column name
    pub name: String,
    /// Column state in the base connection
    pub from: ColumnInfo,
    /// Column state in the diff-against connection
    pub to: ColumnInfo,
}

/// Change to a table's primary key between two schemas
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PrimaryKeyChange {
    /// Primary key columns in the base connection; null if no primary key
    pub from: Option<Vec<String>>,
    /// Primary key columns in the diff-against connection; null if no primary key
    pub to: Option<Vec<String>>,
}

/// Change to a view's SQL definition between two schemas
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DefinitionChange {
    /// View definition in the base connection; null if not available
    pub from: Option<String>,
    /// View definition in the diff-against connection; null if not available
    pub to: Option<String>,
}

/// Structural diff of a single table between two schemas
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TableDiff {
    /// Table name
    pub name: String,
    /// Columns present in the diff-against connection but not in the base
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns_added: Vec<ColumnInfo>,
    /// Columns present in the base connection but not in the diff-against
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns_removed: Vec<ColumnInfo>,
    /// Columns present in both connections whose definition changed
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns_changed: Vec<ColumnChange>,
    /// Primary key change; present only when the primary key differs
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_key_changed: Option<PrimaryKeyChange>,
    /// Indexes present in the diff-against connection but not in the base
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indexes_added: Vec<IndexInfo>,
    /// Indexes present in the base connection but not in the diff-against
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indexes_removed: Vec<IndexInfo>,
    /// Foreign keys present in the diff-against connection but not in the base
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_keys_added: Vec<ForeignKeyInfo>,
    /// Foreign keys present in the base connection but not in the diff-against
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_keys_removed: Vec<ForeignKeyInfo>,
    /// Check constraints present in the diff-against connection but not in the base
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub check_constraints_added: Vec<CheckConstraintInfo>,
    /// Check constraints present in the base connection but not in the diff-against
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub check_constraints_removed: Vec<CheckConstraintInfo>,
    /// Present and true when a side is incomplete, so a difference may only be a missing right
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// Structural diff of a single view between two schemas
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ViewDiff {
    /// View name
    pub name: String,
    /// SQL definition change; present only when the definition differs
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition_changed: Option<DefinitionChange>,
    /// Whether the diff-against view is materialized; present only when the base differs
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materialized_changed: Option<bool>,
    /// Columns present in the diff-against connection but not in the base
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns_added: Vec<ColumnInfo>,
    /// Columns present in the base connection but not in the diff-against
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns_removed: Vec<ColumnInfo>,
    /// Columns present in both connections whose definition changed
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns_changed: Vec<ColumnChange>,
    /// Present and true when a side is incomplete, so a difference may only be a missing right
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// Full structural schema diff between two connections
///
/// Produced by `plenum introspect --diff-against <name>`.
/// All top-level arrays are always present; identical schemas produce all-empty arrays.
/// Stable ordering: all arrays sorted alphabetically by name for deterministic output.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SchemaDiff {
    /// Tables present in the diff-against connection but not in the base
    pub tables_added: Vec<String>,
    /// Tables present in the base connection but not in the diff-against
    pub tables_removed: Vec<String>,
    /// Tables present in both connections with structural changes
    pub tables_changed: Vec<TableDiff>,
    /// Views present in the diff-against connection but not in the base
    pub views_added: Vec<String>,
    /// Views present in the base connection but not in the diff-against
    pub views_removed: Vec<String>,
    /// Views present in both connections with changes
    pub views_changed: Vec<ViewDiff>,
}
