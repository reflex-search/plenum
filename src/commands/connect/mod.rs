//! `connect`: test a connection, or save one by reference.

mod cli;

pub use cli::run as run_cli;

use std::time::Instant;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::connection::{Binding, ConnectionFields, ExplicitConnection, Selection};
use super::{elapsed_ms, failed_on, find_connection, start_deadline, Failure, Reply};
use crate::config::{self, ConfigLocation, StoredConnection};
use crate::engine::{self, ConnectionInfo, DatabaseType, Deadline};
use crate::error::{PlenumError, Result};
use crate::output::{ConnectSaveResult, McpStanza, Metadata};

#[derive(Default, clap::Args, Deserialize, JsonSchema)]
pub struct ConnectInput {
    /// List the project's saved connections, without secrets.
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub list: bool,

    /// Saved connection to test (default: the project's default connection). Other connection
    /// fields override its values.
    #[arg(skip)]
    pub connection: Option<String>,

    /// Name to save the connection under (default: "default"), or the saved connection to test.
    #[arg(long)]
    pub name: Option<String>,

    /// Project the connection belongs to (default: the bound project, or the current directory).
    #[arg(long)]
    pub project_path: Option<String>,

    #[command(flatten)]
    #[serde(flatten)]
    pub fields: ConnectionFields,

    /// Save the connection: "local" writes .plenum/config.json in the project (team-shareable),
    /// "global" writes the per-user registry. Describe the whole connection, starting with the
    /// engine; password references are stored, never what they resolve to.
    #[arg(long, value_enum)]
    pub save: Option<SaveLocation>,

    /// Test the connection and return server details without saving it.
    #[arg(long, conflicts_with = "save")]
    #[serde(skip)]
    #[schemars(skip)]
    pub test: bool,

    /// Time limit of a test in milliseconds, at least 1 (default: none).
    #[arg(long)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SaveLocation {
    Local,
    Global,
}

impl SaveLocation {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Global => "global",
        }
    }
}

impl From<SaveLocation> for ConfigLocation {
    fn from(location: SaveLocation) -> Self {
        match location {
            SaveLocation::Local => Self::Local,
            SaveLocation::Global => Self::Global,
        }
    }
}

/// What `connect` returns.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ConnectData {
    Tested(ConnectionInfo),
    Saved(ConnectSaveResult),
    Listed { connections: Vec<ListedConnection>, default: Option<String> },
}

/// A saved connection as `--list` shows it: where its password comes from, never the password.
#[derive(Debug, Serialize)]
pub struct ListedConnection {
    name: String,
    engine: DatabaseType,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    database: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<std::path::PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password_env: Option<String>,
    /// Only that a command is set: its text may hold secrets.
    #[serde(skip_serializing_if = "Option::is_none")]
    password_command: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keychain_service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keychain_account: Option<String>,
}

type Outcome = std::result::Result<Reply<ConnectData>, Failure>;

/// Save when `save` is given, without connecting; otherwise test.
///
/// # Errors
/// The structured error, with the engine once a test knows it.
pub async fn run(input: ConnectInput, binding: &Binding) -> Outcome {
    let binding = binding.in_project(input.project_path);
    let Some(location) = input.save else {
        let deadline = start_deadline(input.timeout_ms)?;
        return test(input.connection, input.name, input.fields, binding, deadline).await;
    };
    if input.timeout_ms.is_some() {
        return Err(limits_only_a_test().into());
    }
    if input.connection.is_some() {
        return Err(PlenumError::invalid_input(
            "'connection' selects a saved connection to test. To save one, call it 'name' and \
             describe it, starting with 'engine'",
        )
        .into());
    }
    let start = Instant::now();
    let connection = ExplicitConnection::new(input.fields)?;
    Ok(save(start, input.name, &binding, connection.into(), location)?)
}

fn limits_only_a_test() -> PlenumError {
    PlenumError::invalid_input("'timeout_ms' limits only a test of the connection. Leave it out")
}

async fn test(
    connection: Option<String>,
    name: Option<String>,
    fields: ConnectionFields,
    binding: Binding,
    deadline: Deadline,
) -> Outcome {
    let start = Instant::now();
    if connection.is_some() && name.is_some() {
        return Err(PlenumError::invalid_input(
            "'connection' and 'name' are mutually exclusive when testing: both select it",
        )
        .into());
    }
    let selection = Selection { connection: connection.or(name), fields, ..Selection::default() };
    let config = find_connection(deadline, move || selection.resolve(&binding)).await?;
    let info =
        engine::validate_connection(&config, deadline).await.map_err(failed_on(config.engine))?;
    Ok(Reply {
        engine: Some(config.engine),
        data: ConnectData::Tested(info),
        meta: Metadata::new(elapsed_ms(start)),
    })
}

fn save(
    start: Instant,
    name: Option<String>,
    binding: &Binding,
    connection: StoredConnection,
    location: SaveLocation,
) -> Result<Reply<ConnectData>> {
    let name = name.unwrap_or_else(|| "default".to_string());
    let project_path = binding.project_path()?;
    let engine = connection.config.engine;
    let credential_source = credential_source(&connection);
    config::save_connection_in_project(
        &project_path,
        Some(name.clone()),
        connection,
        location.into(),
    )?;
    let data = ConnectSaveResult {
        message: format!("Connection '{name}' saved successfully"),
        engine: engine.to_string(),
        saved_to: location.as_str().to_string(),
        mcp_stanza: McpStanza::for_saved_connection(&project_path, &name),
        saved: true,
        location: location.as_str().to_string(),
        name: name.clone(),
        connection_name: name,
        project_path,
        credential_source: credential_source.to_string(),
        has_reference: !matches!(credential_source, "none" | "password"),
    };
    Ok(Reply {
        engine: Some(engine),
        data: ConnectData::Saved(data),
        meta: Metadata::new(elapsed_ms(start)),
    })
}

const fn credential_source(connection: &StoredConnection) -> &'static str {
    if connection.password_env.is_some() {
        "password_env"
    } else if connection.password_command.is_some() {
        "password_command"
    } else if connection.keychain_entry.is_some() {
        "keychain"
    } else if connection.config.password.is_some() {
        "password"
    } else {
        "none"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_a_picked_connection_again_keeps_its_reference_and_stores_no_password() {
        let project = std::env::temp_dir().join(format!("plenum-resave-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        let picked: StoredConnection = serde_json::from_value(serde_json::json!({
            "engine": "postgres", "host": "h", "port": 5432, "user": "u", "database": "d",
            "password_env": "PATH"
        }))
        .unwrap();
        let binding = Binding::default().in_project(Some(project.display().to_string()));

        let reply = save(Instant::now(), None, &binding, picked, SaveLocation::Local).unwrap();
        let written = std::fs::read_to_string(project.join(".plenum/config.json")).unwrap();
        std::fs::remove_dir_all(&project).unwrap();

        assert!(written.contains("\"password_env\": \"PATH\""), "{written}");
        assert!(!written.contains("\"password\""), "{written}");
        let ConnectData::Saved(saved) = reply.data else { panic!("not a save") };
        assert_eq!(saved.credential_source, "password_env");
        assert!(saved.has_reference);
    }
}
