//! `query`: one read-only statement on one connection.

use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Instant;

use schemars::gen::SchemaGenerator;
use schemars::schema::Schema;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::connection::{Binding, Selection};
use super::{
    choice, choice_schema, elapsed_ms, failed_on, find_connection, start_deadline, Failure, Reply,
};
use crate::capability::ReadOnlySql;
use crate::engine::{self, Capabilities, ExplainFormat, QueryResult, TimeOnlyResult};
use crate::error::{PlenumError, Result};
use crate::output::Metadata;

const EXPLAIN_FORMATS: &[&str] = &["native", "structured"];

fn explain_format_schema(_: &mut SchemaGenerator) -> Schema {
    choice_schema(EXPLAIN_FORMATS)
}

#[derive(Default, clap::Args, Deserialize, JsonSchema)]
pub struct QueryInput {
    #[command(flatten)]
    #[serde(flatten)]
    pub selection: Selection,

    /// One read-only SQL statement in the database's own dialect.
    #[arg(long)]
    #[schemars(required)]
    pub sql: Option<String>,

    /// File to read the SQL from, instead of `--sql`.
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub sql_file: Option<PathBuf>,

    /// Values bound to the statement's placeholders in order: $1, $2 for postgres, {name:Type} for
    /// clickhouse (one value per distinct name, by first appearance), ? for the other engines. On
    /// the command line repeat `--param`; each value is read as JSON (5, true, null, "text") and
    /// otherwise as text.
    #[arg(long = "param", value_name = "PARAM", value_parser = |raw: &str| Ok::<_, Infallible>(parse_param(raw)))]
    #[serde(default)]
    pub params: Vec<Value>,

    /// Most rows to return. Always set it for tables of unknown size.
    #[arg(long)]
    pub max_rows: Option<usize>,

    /// Most bytes of serialized rows to return. Cuts at a row boundary and marks the result
    /// `rows_truncated` with `truncated_by` "bytes".
    #[arg(long)]
    pub max_bytes: Option<usize>,

    /// Rows to skip before returning any, for paging with `max_rows` and ORDER BY.
    #[arg(long)]
    pub offset: Option<usize>,

    /// Time limit of the whole call in milliseconds, connecting included, at least 1 (default:
    /// none).
    #[arg(long)]
    pub timeout_ms: Option<u64>,

    /// Connect to this database instead of the connection's own (postgres/mysql/clickhouse).
    #[arg(long)]
    pub target_database: Option<String>,

    /// Run the query but return only its timing and row count.
    #[arg(long)]
    #[serde(default)]
    pub time_only: bool,

    /// Check that the SQL is allowed without opening a database connection.
    #[arg(long)]
    #[serde(default)]
    pub check_only: bool,

    /// EXPLAIN output: "native" returns the engine's own rows (default); "structured" returns
    /// `data.plan`, a plan tree with the same shape on every engine, and requires an EXPLAIN.
    #[arg(long, value_parser = choice::<ExplainFormat>(EXPLAIN_FORMATS))]
    #[serde(default)]
    #[schemars(schema_with = "explain_format_schema")]
    pub explain_format: Option<ExplainFormat>,
}

fn parse_param(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| Value::from(raw))
}

/// What `query` returns.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum QueryData {
    Checked { would_execute: bool, category: &'static str },
    Timing(TimeOnlyResult),
    Rows(QueryResult),
}

fn sql_text(sql: Option<String>, sql_file: Option<PathBuf>) -> Result<String> {
    match (sql, sql_file) {
        (Some(sql), None) => Ok(sql),
        (None, Some(path)) => std::fs::read_to_string(path)
            .map_err(|e| PlenumError::invalid_input(format!("Could not read SQL file: {e}"))),
        (Some(_), Some(_)) => {
            Err(PlenumError::invalid_input("'sql' and 'sql_file' are mutually exclusive"))
        }
        (None, None) => Err(PlenumError::invalid_input("'sql' is required")),
    }
}

/// Check the SQL, then run it unless only the check was asked for.
///
/// # Errors
/// `CAPABILITY_VIOLATION` when the SQL is not read-only, otherwise the structured error, with the
/// engine once the connection is known.
pub async fn run(
    mut input: QueryInput,
    binding: &Binding,
) -> std::result::Result<Reply<QueryData>, Failure> {
    let start = Instant::now();
    let deadline = start_deadline(input.timeout_ms)?;
    let sql = sql_text(input.sql, input.sql_file)?;
    let binding = binding.in_project(input.selection.project_path.take());
    let mut config = find_connection(deadline, move || input.selection.resolve(&binding)).await?;
    if input.target_database.is_some() {
        config.database = input.target_database;
    }
    let on_engine = failed_on(config.engine);
    let sql = ReadOnlySql::check(&sql, config.engine).map_err(&on_engine)?;
    if input.check_only {
        return Ok(Reply {
            engine: Some(config.engine),
            data: QueryData::Checked { would_execute: true, category: "read" },
            meta: Metadata::new(elapsed_ms(start)),
        });
    }

    let capabilities = Capabilities {
        max_rows: input.max_rows,
        max_bytes: input.max_bytes,
        deadline,
        offset: input.offset,
        explain_format: input.explain_format,
    };
    let result =
        engine::execute(&config, &sql, &input.params, &capabilities).await.map_err(&on_engine)?;

    let meta = Metadata::with_query(
        result.execution_ms,
        result.rows.len(),
        result.rows_truncated,
        input.offset.unwrap_or(0),
        result.truncated_by.clone(),
    );
    let data = if input.time_only {
        QueryData::Timing(TimeOnlyResult {
            execution_ms: result.execution_ms,
            rows_matched: result.rows.len(),
            rows_truncated: result.rows_truncated,
        })
    } else {
        QueryData::Rows(result)
    };
    Ok(Reply { engine: Some(config.engine), data, meta })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_command_line_param_is_json_when_it_parses_and_text_otherwise() {
        for (raw, value) in [
            ("5", json!(5)),
            ("true", json!(true)),
            ("null", json!(null)),
            ("\"5\"", json!("5")),
            ("a@x", json!("a@x")),
        ] {
            assert_eq!(parse_param(raw), value);
        }
    }
}
