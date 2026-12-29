//! `introspect`: one schema operation on one connection.

mod diff;

use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::connection::{Binding, Selection};
use super::{elapsed_ms, failed_on, find_connection, start_deadline, Failure, Reply};
use crate::engine::{self, IntrospectOperation, IntrospectResult, SchemaDiff, TableFields};
use crate::error::{PlenumError, Result};
use crate::output::Metadata;

#[derive(Default, clap::Args, Deserialize, JsonSchema)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is a public flag name; `operation` turns them into one enum"
)]
pub struct IntrospectInput {
    #[command(flatten)]
    #[serde(flatten)]
    pub selection: Selection,

    /// Operation: list databases (postgres/mysql/clickhouse). Works with database "*".
    #[arg(long)]
    #[serde(default)]
    pub list_databases: bool,

    /// Operation: list schemas (postgres only).
    #[arg(long)]
    #[serde(default)]
    pub list_schemas: bool,

    /// Operation: list table names. The usual starting point.
    #[arg(long)]
    #[serde(default)]
    pub list_tables: bool,

    /// Operation: list view names.
    #[arg(long)]
    #[serde(default)]
    pub list_views: bool,

    /// Operation: list the indexes of this table, or of every table when empty ("").
    #[arg(long, value_name = "TABLE")]
    pub list_indexes: Option<String>,

    /// Operation: describe every table and view of the schema in one call: all that `table` and
    /// `view` return, view definitions included. Large on a big schema: list the names first.
    #[arg(long)]
    #[serde(default)]
    pub describe_schema: bool,

    /// Operation: describe this table (columns, primary key, foreign keys, indexes, checks).
    #[arg(long)]
    pub table: Option<String>,

    /// Operation: describe this view (definition, columns).
    #[arg(long)]
    pub view: Option<String>,

    /// Operation: compare with this saved connection. "Added" means present there but not here;
    /// identical schemas give empty arrays.
    #[arg(long, value_name = "NAME")]
    pub diff_against: Option<String>,

    /// Project that holds the `diff_against` connection (default: this call's project).
    #[arg(long, value_name = "PATH")]
    pub diff_against_project_path: Option<String>,

    /// Connect to this database instead of the connection's own (postgres/mysql/clickhouse).
    #[arg(long)]
    pub target_database: Option<String>,

    /// Limit the operation to this schema (postgres/mysql/clickhouse). Default: the current schema.
    #[arg(long)]
    pub schema: Option<String>,

    /// Time limit of the whole call in milliseconds, connecting included, at least 1 (default:
    /// none).
    #[arg(long)]
    pub timeout_ms: Option<u64>,

    /// With `table`: include columns (default: true).
    #[arg(long)]
    pub columns: Option<bool>,

    /// With `table`: include the primary key (default: true).
    #[arg(long)]
    pub primary_key: Option<bool>,

    /// With `table`: include foreign keys (default: true).
    #[arg(long)]
    pub foreign_keys: Option<bool>,

    /// With `table`: include indexes (default: true).
    #[arg(long)]
    pub indexes: Option<bool>,

    /// With `table`: include check constraints (default: true).
    #[arg(long)]
    pub check_constraints: Option<bool>,
}

/// What `introspect` returns.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum IntrospectData {
    Schema(IntrospectResult),
    Diff { diff: SchemaDiff },
}

enum Operation {
    Schema(IntrospectOperation),
    Diff { against: String, project_path: Option<String> },
}

impl IntrospectInput {
    fn operation(&self) -> Result<Operation> {
        let selectors = [
            self.columns,
            self.primary_key,
            self.foreign_keys,
            self.indexes,
            self.check_constraints,
        ];
        if self.table.is_none() && selectors.iter().any(Option::is_some) {
            return Err(PlenumError::invalid_input(
                "'columns', 'primary_key', 'foreign_keys', 'indexes' and 'check_constraints' \
                 apply only with 'table'",
            ));
        }
        if self.diff_against.is_none() && self.diff_against_project_path.is_some() {
            return Err(PlenumError::invalid_input(
                "'diff_against_project_path' applies only with 'diff_against'",
            ));
        }
        let schema = [
            self.list_databases.then_some(IntrospectOperation::ListDatabases),
            self.list_schemas.then_some(IntrospectOperation::ListSchemas),
            self.list_tables.then_some(IntrospectOperation::ListTables),
            self.list_views.then_some(IntrospectOperation::ListViews),
            self.list_indexes.clone().map(|table| IntrospectOperation::ListIndexes {
                table: Some(table).filter(|table| !table.is_empty()),
            }),
            self.describe_schema.then_some(IntrospectOperation::DescribeSchema),
            self.table.clone().map(|name| IntrospectOperation::TableDetails {
                name,
                fields: TableFields {
                    columns: self.columns.unwrap_or(true),
                    primary_key: self.primary_key.unwrap_or(true),
                    foreign_keys: self.foreign_keys.unwrap_or(true),
                    indexes: self.indexes.unwrap_or(true),
                    check_constraints: self.check_constraints.unwrap_or(true),
                },
            }),
            self.view.clone().map(|name| IntrospectOperation::ViewDetails { name }),
        ];
        let diff = self.diff_against.clone().map(|against| Operation::Diff {
            against,
            project_path: self.diff_against_project_path.clone(),
        });
        let mut requested = schema.into_iter().flatten().map(Operation::Schema).chain(diff);
        match (requested.next(), requested.next()) {
            (Some(operation), None) => Ok(operation),
            (None, _) => Err(PlenumError::invalid_input(
                "No introspect operation specified. Give exactly one of list_databases, \
                 list_schemas, list_tables, list_views, list_indexes, describe_schema, table, view or \
                 diff_against",
            )),
            (Some(_), Some(_)) => Err(PlenumError::invalid_input(
                "Multiple introspect operations specified. Give exactly one",
            )),
        }
    }
}

/// Run the requested operation.
///
/// # Errors
/// The structured error, with the engine once the connection is known.
pub async fn run(
    mut input: IntrospectInput,
    binding: &Binding,
) -> std::result::Result<Reply<IntrospectData>, Failure> {
    let start = Instant::now();
    let deadline = start_deadline(input.timeout_ms)?;
    let operation = input.operation()?;
    let binding = binding.in_project(input.selection.project_path.take());
    let (selection, bound) = (std::mem::take(&mut input.selection), binding.clone());
    let config = find_connection(deadline, move || selection.resolve(&bound)).await?;
    let on_engine = failed_on(config.engine);
    let database = input.target_database.as_deref();
    let schema = input.schema.as_deref();
    let data = match operation {
        Operation::Schema(operation) => IntrospectData::Schema(
            engine::introspect(&config, &operation, database, schema, deadline)
                .await
                .map_err(&on_engine)?,
        ),
        Operation::Diff { against, project_path } => {
            let binding = binding.in_project(project_path);
            let target = find_connection(deadline, move || binding.named(&against))
                .await
                .map_err(&on_engine)?;
            let diff = diff::compute_schema_diff(&config, &target, database, schema, deadline)
                .await
                .map_err(&on_engine)?;
            IntrospectData::Diff { diff }
        }
    };
    Ok(Reply { engine: Some(config.engine), data, meta: Metadata::new(elapsed_ms(start)) })
}
