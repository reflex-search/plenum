//! The three commands. Each module owns its input type, its validation and its `run`.
//!
//! The CLI and the MCP server both parse into the same input struct and call the same `run`, so a
//! new field or rule reaches both.

pub mod connect;
pub mod connection;
mod dsn;
pub mod introspect;
pub mod query;

use std::time::Instant;

use clap::builder::{PossibleValuesParser, TypedValueParser};
use schemars::schema::{InstanceType, Schema, SchemaObject};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::engine::{ConnectionConfig, DatabaseType, Deadline};
use crate::error::{PlenumError, Result};
use crate::output::Metadata;

/// What a command returns.
#[derive(Debug)]
pub struct Reply<T> {
    pub engine: Option<DatabaseType>,
    pub data: T,
    pub meta: Metadata,
}

/// Why a command failed, and on which engine once that is known.
#[derive(Debug)]
pub struct Failure {
    pub engine: Option<DatabaseType>,
    pub error: PlenumError,
}

impl From<PlenumError> for Failure {
    fn from(error: PlenumError) -> Self {
        Self { engine: None, error }
    }
}

fn failed_on(engine: DatabaseType) -> impl Fn(PlenumError) -> Failure {
    move |error| Failure { engine: Some(engine), error }
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Start the clock of a call.
fn start_deadline(timeout_ms: Option<u64>) -> Result<Deadline> {
    if timeout_ms == Some(0) {
        return Err(PlenumError::invalid_input("'timeout_ms' must be at least 1"));
    }
    Ok(Deadline::after(timeout_ms))
}

/// Run `lookup` on a thread of its own, so that the deadline also ends the wait for a password
/// command or the keychain. What it waits for is left to end by itself.
async fn find_connection(
    deadline: Deadline,
    lookup: impl FnOnce() -> Result<ConnectionConfig> + Send + 'static,
) -> Result<ConnectionConfig> {
    let found = tokio::task::spawn_blocking(lookup);
    let found = async {
        found.await.unwrap_or_else(|panicked| std::panic::resume_unwind(panicked.into_panic()))
    };
    deadline.connect(found).await
}

/// Parse a CLI value into the same enum that serde parses from MCP arguments.
fn choice<T>(values: &'static [&'static str]) -> impl TypedValueParser<Value = T>
where
    T: DeserializeOwned + Clone + Send + Sync + 'static,
{
    PossibleValuesParser::new(values)
        .try_map(|value| serde_json::from_value::<T>(Value::String(value)))
}

fn choice_schema(values: &[&str]) -> Schema {
    SchemaObject {
        instance_type: Some(InstanceType::String.into()),
        enum_values: Some(values.iter().map(|value| Value::from(*value)).collect()),
        ..SchemaObject::default()
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_time_is_in_milliseconds() {
        let start = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!((20..20_000).contains(&elapsed_ms(start)));
    }
}
