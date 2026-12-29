//! What only the command line offers: `--list`, `--test`, and the interactive picker and wizard.
//!
//! The wizard asks for credential references and stores what was typed. It never searches the
//! environment, the keychain or the file system for candidates.

use std::path::PathBuf;
use std::time::Instant;

use dialoguer::{Input, Password, Select};

use super::{
    limits_only_a_test, save, test, ConnectData, ConnectInput, ConnectionFields, ListedConnection,
    Outcome, SaveLocation,
};
use crate::commands::connection::{Binding, Credential, ExplicitConnection};
use crate::commands::{elapsed_ms, start_deadline, Reply};
use crate::config::{self, StoredConnection};
use crate::engine::DatabaseType;
use crate::error::{PlenumError, Result};
use crate::output::Metadata;

/// Choose what `plenum connect` does: list, test, save, or ask interactively when no connection
/// field was given.
///
/// # Errors
/// As [`super::run`]. A connection whose password source does not work now is not saved.
pub async fn run(input: ConnectInput) -> Outcome {
    let start = Instant::now();
    let binding = Binding::default().in_project(input.project_path);
    if input.timeout_ms.is_some() && !input.test {
        return Err(limits_only_a_test().into());
    }
    let described = input.fields != ConnectionFields::default() || input.save.is_some();
    if input.list {
        if described || input.test || input.name.is_some() {
            return Err(PlenumError::invalid_input(
                "'--list' can only be combined with '--project-path'",
            )
            .into());
        }
        return Ok(list(start, &binding)?);
    }
    if input.test {
        let deadline = start_deadline(input.timeout_ms)?;
        return test(None, input.name, input.fields, binding, deadline).await;
    }
    let (name, connection, location) = if described {
        let connection = ExplicitConnection::new(input.fields)?;
        connection.verify_credential()?;
        (input.name, connection.into(), input.save.unwrap_or(SaveLocation::Local))
    } else {
        ask(input.name, &binding)?
    };
    Ok(save(start, name, &binding, connection, location)?)
}

fn list(start: Instant, binding: &Binding) -> Result<Reply<ConnectData>> {
    let (connections, default) = config::list_connections_raw(&binding.project_path()?)?;
    let connections = connections
        .into_iter()
        .map(|(name, stored)| {
            let (keychain_service, keychain_account) =
                stored.keychain_entry.map(|entry| (entry.service, entry.account)).unzip();
            ListedConnection {
                name,
                engine: stored.config.engine,
                host: stored.config.host,
                port: stored.config.port,
                user: stored.config.user,
                database: stored.config.database,
                file: stored.config.file,
                password_env: stored.password_env,
                password_command: stored.password_command.map(|_| true),
                keychain_service,
                keychain_account,
            }
        })
        .collect();
    Ok(Reply {
        engine: None,
        data: ConnectData::Listed { connections, default },
        meta: Metadata::new(elapsed_ms(start)),
    })
}

type Answers = (Option<String>, StoredConnection, SaveLocation);

fn ask(name: Option<String>, binding: &Binding) -> Result<Answers> {
    let (mut connections, _) = config::list_connections_raw(&binding.project_path()?)?;
    if connections.is_empty() {
        tell_user("No existing connections found. Let's create one.");
        return wizard(name);
    }
    let mut items: Vec<String> =
        connections.iter().map(|(name, stored)| format!("{name} - {}", address(stored))).collect();
    items.push("--- Create New Connection ---".to_string());
    let choice = select("Select a connection", &items)?;
    if choice >= connections.len() {
        return wizard(name);
    }
    let (name, stored) = connections.swap_remove(choice);
    tell_user(&format!("Connection '{name}' already exists and will be saved again unchanged."));
    Ok((Some(name), stored, ask_save_location()?))
}

fn address(stored: &StoredConnection) -> String {
    let config = &stored.config;
    let unknown = || "?".to_string();
    match config.engine {
        DatabaseType::Postgres | DatabaseType::MySQL | DatabaseType::ClickHouse => format!(
            "{}://{}@{}:{}",
            config.engine,
            config.user.clone().unwrap_or_else(unknown),
            config.host.clone().unwrap_or_else(unknown),
            config.port.unwrap_or(0)
        ),
        DatabaseType::SQLite | DatabaseType::DuckDB => {
            let file = config.file.as_ref().map_or_else(unknown, |f| f.display().to_string());
            format!("{}://{file}", config.engine)
        }
    }
}

fn wizard(name: Option<String>) -> Result<Answers> {
    tell_user("\n=== Create New Database Connection ===\n");
    let engines = [
        DatabaseType::Postgres,
        DatabaseType::MySQL,
        DatabaseType::SQLite,
        DatabaseType::DuckDB,
        DatabaseType::ClickHouse,
    ];
    let engine = engines[select("Select database engine", &engines)?];
    let mut fields = ConnectionFields::default();
    match engine {
        DatabaseType::Postgres | DatabaseType::MySQL | DatabaseType::ClickHouse => {
            let default_port = match engine {
                DatabaseType::Postgres => 5432,
                DatabaseType::MySQL => 3306,
                _ => 8123,
            };
            fields.host = Some(text(input("Host").default("localhost".to_string()))?);
            fields.port = Some(text(input("Port").default(default_port))?);
            fields.user = Some(text(input("Username"))?);
            set_credential(&mut fields, ask_credential()?);
            fields.database = Some(text(input("Database name"))?);
        }
        DatabaseType::SQLite | DatabaseType::DuckDB => {
            fields.file = Some(PathBuf::from(text::<String>(input("Database file path"))?));
        }
    }
    fields.engine = Some(engine);
    let connection = ExplicitConnection::new(fields)?;
    let name = name.unwrap_or_else(|| "default".to_string());
    let name = text(input("Connection name").default(name))?;
    Ok((Some(name), connection.into(), ask_save_location()?))
}

/// Ask where the password comes from, and check that the source works before going on.
fn ask_credential() -> Result<Credential> {
    let sources = [
        "Enter password directly",
        "Environment variable (you type the name)",
        "Shell command (you type the command)",
        "OS keychain (you type service + account)",
    ];
    let credential = match select("How should the password be provided?", &sources)? {
        0 => Credential::Password(
            Password::new().with_prompt("Password").interact().map_err(|e| prompt_failed(&e))?,
        ),
        1 => Credential::Env(text(input("Environment variable name (e.g. PGPASSWORD)"))?),
        2 => Credential::Command(text(input("Shell command to produce the password"))?),
        _ => Credential::Keychain {
            service: text(input("Keychain service name"))?,
            account: text(input("Keychain account name"))?,
        },
    };
    credential.resolve()?;
    Ok(credential)
}

fn set_credential(fields: &mut ConnectionFields, credential: Credential) {
    match credential {
        Credential::Password(password) => fields.password = Some(password),
        Credential::Env(var) => fields.password_env = Some(var),
        Credential::Command(command) => fields.password_command = Some(command),
        Credential::Keychain { service, account } => {
            fields.keychain_service = Some(service);
            fields.keychain_account = Some(account);
        }
    }
}

#[expect(clippy::print_stderr, reason = "the interactive setup talks on stderr")]
fn tell_user(message: &str) {
    eprintln!("{message}");
}

fn ask_save_location() -> Result<SaveLocation> {
    let places = ["local (.plenum/config.json)", "global (~/.config/plenum/connections.json)"];
    Ok(match select("Save location", &places)? {
        0 => SaveLocation::Local,
        _ => SaveLocation::Global,
    })
}

fn select(prompt: &str, items: &[impl ToString]) -> Result<usize> {
    Select::new()
        .with_prompt(prompt)
        .items(items)
        .default(0)
        .interact()
        .map_err(|e| prompt_failed(&e))
}

fn input<'a, T: Clone + ToString + std::str::FromStr>(prompt: &str) -> Input<'a, T> {
    Input::new().with_prompt(prompt)
}

fn text<T>(input: Input<'_, T>) -> Result<T>
where
    T: Clone + ToString + std::str::FromStr,
    T::Err: ToString,
{
    input.interact_text().map_err(|e| prompt_failed(&e))
}

fn prompt_failed(error: &dialoguer::Error) -> PlenumError {
    PlenumError::invalid_input(format!(
        "Interactive setup failed: {error}. Without a terminal, give the connection as flags, \
         starting with --engine"
    ))
}
