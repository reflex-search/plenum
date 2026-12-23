//! How a command finds its database: one source, chosen by validation, then resolved.

use std::path::PathBuf;

use schemars::gen::SchemaGenerator;
use schemars::schema::Schema;
use schemars::JsonSchema;
use serde::Deserialize;

use super::dsn::parse_dsn;
use super::{choice, choice_schema};
use crate::config::{self, KeychainEntry, StoredConnection};
use crate::engine::{ConnectionConfig, DatabaseType, SslMode, TlsConfig};
use crate::error::{PlenumError, Result};

const ENGINES: &[&str] = &["postgres", "mysql", "sqlite", "duckdb", "clickhouse"];
const SSL_MODES: &[&str] = &["disable", "require", "verify-ca", "verify-full"];

fn engine_schema(_: &mut SchemaGenerator) -> Schema {
    choice_schema(ENGINES)
}

fn ssl_mode_schema(_: &mut SchemaGenerator) -> Schema {
    choice_schema(SSL_MODES)
}

/// Connection fields shared by every command. Holds secrets, so it has no `Debug`.
#[derive(Clone, Default, PartialEq, Eq, clap::Args, Deserialize, JsonSchema)]
pub struct ConnectionFields {
    /// Database engine. Without a connection name, the remaining fields must describe the whole
    /// connection; prefer a saved connection for repeated use.
    #[arg(long, value_parser = choice::<DatabaseType>(ENGINES))]
    #[serde(default)]
    #[schemars(schema_with = "engine_schema")]
    pub engine: Option<DatabaseType>,

    /// Host (postgres/mysql/clickhouse).
    #[arg(long)]
    pub host: Option<String>,

    /// Port (postgres/mysql/clickhouse), for example 5432, 3306, or the HTTP port 8123. There is no
    /// default.
    #[arg(long)]
    pub port: Option<u16>,

    /// Username (postgres/mysql/clickhouse).
    #[arg(long)]
    pub user: Option<String>,

    /// Inline password (postgres/mysql/clickhouse). Prefer a reference (environment variable or
    /// keychain). Always rejected by the MCP connect tool.
    #[arg(long)]
    pub password: Option<String>,

    /// Name of the environment variable that holds the password.
    #[arg(long)]
    pub password_env: Option<String>,

    /// Shell command whose stdout is the password (run via `sh -c` at connection time).
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub password_command: Option<String>,

    /// OS keychain service that holds the password. Requires the keychain account.
    #[arg(long)]
    pub keychain_service: Option<String>,

    /// OS keychain account that holds the password. Requires the keychain service.
    #[arg(long)]
    pub keychain_account: Option<String>,

    /// Database name (postgres/mysql/clickhouse). "*" connects without choosing one, for listing
    /// databases.
    #[arg(long)]
    pub database: Option<String>,

    /// Database file (sqlite/duckdb).
    #[arg(long)]
    pub file: Option<PathBuf>,

    /// TLS mode (postgres/mysql/clickhouse).
    #[arg(long, value_parser = choice::<SslMode>(SSL_MODES))]
    #[serde(default)]
    #[schemars(schema_with = "ssl_mode_schema")]
    pub ssl_mode: Option<SslMode>,

    /// PEM CA certificates path. Required by verify-ca and verify-full, which trust no others.
    #[arg(long)]
    pub ssl_ca: Option<PathBuf>,

    /// PEM client certificate path for mTLS. Requires the client key.
    #[arg(long)]
    pub ssl_cert: Option<PathBuf>,

    /// PEM client private key path for mTLS. Requires the client certificate.
    #[arg(long)]
    pub ssl_key: Option<PathBuf>,
}

/// How introspect and query choose their connection.
#[derive(Default, clap::Args, Deserialize, JsonSchema)]
pub struct Selection {
    /// One-off connection URL: postgres://, postgresql://, mysql://, clickhouse://, sqlite: or
    /// duckdb:. Cannot be combined with a connection name or other connection fields, except TLS.
    #[arg(long)]
    pub dsn: Option<String>,

    /// Name of a saved connection. Other connection fields override its values; a new host or
    /// port also needs a password source. Without a name,
    /// engine or DSN, the project's default connection is used (recommended).
    #[arg(long = "name", value_name = "NAME")]
    pub connection: Option<String>,

    /// Project whose saved connections are used (default: the current directory).
    #[arg(long)]
    #[serde(skip)]
    #[schemars(skip)]
    pub project_path: Option<String>,

    #[command(flatten)]
    #[serde(flatten)]
    pub fields: ConnectionFields,
}

impl Selection {
    /// Resolve to a connectable configuration, with `binding` supplying what the call left out.
    ///
    /// # Errors
    /// `INVALID_INPUT` for contradictory or missing fields, `CONFIG_ERROR` when no saved connection
    /// matches.
    pub fn resolve(self, binding: &Binding) -> Result<ConnectionConfig> {
        let source = ConnectionSource::parse(self.dsn, self.connection, self.fields)?;
        Ok(ConnectionConfig { isolated: binding.locked, ..source.resolve(binding)? })
    }
}

/// The connection a surface falls back to when a call names none, or uses always when locked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Binding {
    source: Source,
    locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// Saved connections of `path` (default: the current directory), and the one to use there.
    Project { path: Option<String>, name: Option<String> },
    /// A DSN read from exactly this environment variable at connection time.
    DsnEnv(String),
}

impl Default for Source {
    fn default() -> Self {
        Self::Project { path: None, name: None }
    }
}

impl Binding {
    /// Build the binding that the `plenum mcp` flags describe.
    ///
    /// # Errors
    /// `INVALID_INPUT` when a DSN variable is combined with saved-connection selectors.
    pub fn new(
        project_path: Option<String>,
        name: Option<String>,
        dsn_env: Option<String>,
    ) -> Result<Self> {
        match dsn_env {
            None => Ok(Source::Project { path: project_path, name }.into()),
            Some(var) if project_path.is_none() && name.is_none() => Ok(Source::DsnEnv(var).into()),
            Some(_) => Err(PlenumError::invalid_input(
                "'--dsn-env' cannot be combined with '--project-path' or '--name': the DSN is \
                 already a complete connection",
            )),
        }
    }

    /// Lock to the bound connection, so that its engine keeps SQL from opening anything else.
    ///
    /// # Errors
    /// `INVALID_INPUT` when the flags do not name one connection.
    pub fn lock(self) -> Result<Self> {
        match self.source {
            Source::DsnEnv(_) | Source::Project { path: Some(_), name: Some(_) } => {
                Ok(Self { locked: true, ..self })
            }
            Source::Project { .. } => Err(PlenumError::invalid_input(
                "'--locked' needs the one connection to lock to: give '--project-path' with \
                 '--name', or '--dsn-env'",
            )),
        }
    }

    #[must_use]
    pub const fn is_locked(&self) -> bool {
        self.locked
    }

    /// The binding for a call that names its own project, or this one.
    #[must_use]
    pub fn in_project(&self, project_path: Option<String>) -> Self {
        let source = project_path.map_or_else(
            || self.source.clone(),
            |path| Source::Project { path: Some(path), name: None },
        );
        Self { source, locked: self.locked }
    }

    /// The project whose saved connections apply.
    ///
    /// # Errors
    /// `CONFIG_ERROR` when the current directory cannot be determined.
    pub fn project_path(&self) -> Result<String> {
        match &self.source {
            Source::Project { path: Some(path), .. } => Ok(path.clone()),
            Source::Project { path: None, .. } | Source::DsnEnv(_) => {
                config::get_current_project_path()
            }
        }
    }

    /// Whether the bound connection is to database "*", which leaves choosing one to each call.
    ///
    /// # Errors
    /// The structured error of a connection that cannot be found. No password is resolved.
    pub fn leaves_database_open(&self) -> Result<bool> {
        let database = match &self.source {
            Source::DsnEnv(_) => self.fallback()?.database,
            Source::Project { name, .. } => {
                config::find_connection_in_project(&self.project_path()?, name.as_deref())?
                    .config
                    .database
            }
        };
        Ok(database.as_deref() == Some("*"))
    }

    /// Resolve the saved connection called `name` in this project.
    ///
    /// # Errors
    /// `CONFIG_ERROR` when it does not exist.
    pub fn named(&self, name: &str) -> Result<ConnectionConfig> {
        config::resolve_connection_in_project(&self.project_path()?, Some(name))
    }

    fn fallback(&self) -> Result<ConnectionConfig> {
        match &self.source {
            Source::DsnEnv(var) => {
                parse_dsn(&config::read_env(var)?).map_err(|error| match error {
                    PlenumError::InvalidInput(detail) => {
                        PlenumError::invalid_input(format!("{detail} (from --dsn-env {var})"))
                    }
                    other => other,
                })
            }
            Source::Project { name: Some(name), .. } => self.named(name),
            Source::Project { path, name: None } => {
                config::resolve_connection_in_project(&self.project_path()?, None).map_err(
                    |error| match error {
                        PlenumError::ConfigError(detail) if path.is_none() => {
                            PlenumError::config_error(format!(
                                "{detail} The call selected no connection, so the current \
                                 directory's default was tried. Select one in the call, or start \
                                 'plenum mcp' with '--project-path <path>', '--name <connection>' \
                                 or '--dsn-env <ENV_VAR>'."
                            ))
                        }
                        other => other,
                    },
                )
            }
        }
    }
}

impl From<Source> for Binding {
    fn from(source: Source) -> Self {
        Self { source, locked: false }
    }
}

/// Where a password comes from. Holds secrets, so it has no `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub enum Credential {
    Password(String),
    Env(String),
    Command(String),
    Keychain { service: String, account: String },
}

impl Credential {
    /// Obtain the password.
    ///
    /// # Errors
    /// The structured error of the source that did not yield one.
    pub fn resolve(&self) -> Result<String> {
        match self {
            Self::Password(password) => Ok(password.clone()),
            Self::Env(var) => config::read_env(var),
            Self::Command(command) => config::run_password_command(command),
            Self::Keychain { service, account } => {
                config::lookup_keychain_password(service, account)
            }
        }
    }
}

/// Validated connection fields, each meaning one thing.
struct Overrides {
    engine: Option<DatabaseType>,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    database: Option<String>,
    file: Option<PathBuf>,
    tls: Option<TlsConfig>,
    credential: Option<Credential>,
}

impl Overrides {
    fn is_empty_except_tls(&self) -> bool {
        self.engine.is_none()
            && self.host.is_none()
            && self.port.is_none()
            && self.user.is_none()
            && self.database.is_none()
            && self.file.is_none()
            && self.credential.is_none()
    }

    /// Refuses to send a saved password to a server it was not saved for.
    fn apply(self, mut config: ConnectionConfig) -> Result<ConnectionConfig> {
        let moved = self.host.is_some() && self.host != config.host
            || self.port.is_some() && self.port != config.port;
        if moved && config.password.is_some() && self.credential.is_none() {
            return Err(PlenumError::invalid_input(
                "'host' or 'port' points a saved connection at another server, so its saved \
                 password is not used. Give this call a password source, such as password_env, or \
                 save a connection for that server",
            ));
        }
        if let Some(engine) = self.engine {
            config.engine = engine;
        }
        if let Some(credential) = self.credential {
            config.password = Some(credential.resolve()?);
        }
        config.host = self.host.or(config.host);
        config.port = self.port.or(config.port);
        config.user = self.user.or(config.user);
        config.database = self.database.or(config.database);
        config.file = self.file.or(config.file);
        config.tls = self.tls.or(config.tls);
        Ok(config)
    }
}

impl TryFrom<ConnectionFields> for Overrides {
    type Error = PlenumError;

    fn try_from(fields: ConnectionFields) -> Result<Self> {
        let tls = match fields.ssl_mode {
            Some(sslmode) => Some(TlsConfig {
                sslmode,
                ca_cert: fields.ssl_ca,
                client_cert: fields.ssl_cert,
                client_key: fields.ssl_key,
            }),
            None if [&fields.ssl_ca, &fields.ssl_cert, &fields.ssl_key]
                .iter()
                .any(|path| path.is_some()) =>
            {
                return Err(PlenumError::invalid_input(
                    "'ssl_mode' is required with 'ssl_ca', 'ssl_cert' or 'ssl_key'",
                ));
            }
            None => None,
        };
        let keychain = match (fields.keychain_service, fields.keychain_account) {
            (Some(service), Some(account)) => Some(Credential::Keychain { service, account }),
            (None, None) => None,
            _ => {
                return Err(PlenumError::invalid_input(
                    "'keychain_service' and 'keychain_account' must be provided together",
                ));
            }
        };
        let mut credentials = [
            fields.password.map(Credential::Password),
            fields.password_env.map(Credential::Env),
            fields.password_command.map(Credential::Command),
            keychain,
        ]
        .into_iter()
        .flatten();
        let credential = credentials.next();
        if credentials.next().is_some() {
            return Err(PlenumError::invalid_input(
                "Password sources are mutually exclusive: give only one of password, password_env, \
                 password_command, or keychain_service with keychain_account",
            ));
        }
        Ok(Self {
            engine: fields.engine,
            host: fields.host,
            port: fields.port,
            user: fields.user,
            database: fields.database,
            file: fields.file,
            tls,
            credential,
        })
    }
}

/// A connection described completely by its fields. Its password is not resolved yet.
pub struct ExplicitConnection {
    config: ConnectionConfig,
    credential: Option<Credential>,
}

impl ExplicitConnection {
    /// Check that `fields` describe a whole connection.
    ///
    /// # Errors
    /// `INVALID_INPUT` naming the missing or contradictory field.
    pub fn new(fields: ConnectionFields) -> Result<Self> {
        let fields = Overrides::try_from(fields)?;
        let engine = fields.engine.ok_or_else(|| {
            PlenumError::invalid_input("'engine' is required to describe a connection")
        })?;
        Self::with_engine(engine, fields)
    }

    fn with_engine(engine: DatabaseType, fields: Overrides) -> Result<Self> {
        let missing =
            |field: &str| PlenumError::invalid_input(format!("'{field}' is required for {engine}"));
        let mut config = ConnectionConfig {
            engine,
            host: None,
            port: None,
            user: None,
            password: None,
            database: None,
            file: None,
            tls: fields.tls,
            isolated: false,
        };
        match engine {
            DatabaseType::Postgres | DatabaseType::MySQL | DatabaseType::ClickHouse => {
                config.host = Some(fields.host.ok_or_else(|| missing("host"))?);
                config.port = Some(fields.port.ok_or_else(|| missing("port"))?);
                config.user = Some(fields.user.ok_or_else(|| missing("user"))?);
                config.database = Some(fields.database.ok_or_else(|| missing("database"))?);
                if fields.credential.is_none() {
                    return Err(PlenumError::invalid_input(format!(
                        "A password source is required for {engine}: password, password_env, or \
                         keychain_service with keychain_account"
                    )));
                }
            }
            DatabaseType::SQLite | DatabaseType::DuckDB => {
                config.file = Some(fields.file.ok_or_else(|| missing("file"))?);
                if fields.credential.is_some() {
                    return Err(PlenumError::invalid_input(format!(
                        "{engine} has no authentication, so it takes no password source"
                    )));
                }
            }
        }
        Ok(Self { config, credential: fields.credential })
    }

    /// Obtain the password and return a connectable configuration.
    ///
    /// # Errors
    /// The structured error of the password source.
    pub fn resolve(self) -> Result<ConnectionConfig> {
        let password = self.credential.map(|credential| credential.resolve()).transpose()?;
        Ok(ConnectionConfig { password, ..self.config })
    }

    /// Check that the password source yields a password now.
    ///
    /// # Errors
    /// The structured error of the password source.
    pub fn verify_credential(&self) -> Result<()> {
        self.credential.as_ref().map_or(Ok(()), |credential| credential.resolve().map(drop))
    }
}

impl From<ExplicitConnection> for StoredConnection {
    fn from(connection: ExplicitConnection) -> Self {
        let mut stored = Self {
            config: connection.config,
            password_env: None,
            password_command: None,
            keychain_entry: None,
        };
        match connection.credential {
            None => {}
            Some(Credential::Password(password)) => stored.config.password = Some(password),
            Some(Credential::Env(var)) => stored.password_env = Some(var),
            Some(Credential::Command(command)) => stored.password_command = Some(command),
            Some(Credential::Keychain { service, account }) => {
                stored.keychain_entry = Some(KeychainEntry { service, account });
            }
        }
        stored
    }
}

/// The one way a call chose its connection.
enum ConnectionSource {
    Dsn { dsn: String, tls: Option<TlsConfig> },
    Named { name: String, overrides: Overrides },
    Explicit(ExplicitConnection),
    Bound { overrides: Overrides },
}

impl ConnectionSource {
    fn parse(dsn: Option<String>, name: Option<String>, fields: ConnectionFields) -> Result<Self> {
        let fields = Overrides::try_from(fields)?;
        match (dsn, name) {
            (Some(dsn), None) if fields.is_empty_except_tls() => {
                Ok(Self::Dsn { dsn, tls: fields.tls })
            }
            (Some(_), _) => Err(PlenumError::invalid_input(
                "'dsn' is a complete connection: it is mutually exclusive with a connection name \
                 and every other connection field except TLS",
            )),
            (None, Some(name)) => Ok(Self::Named { name, overrides: fields }),
            (None, None) => match fields.engine {
                Some(engine) => ExplicitConnection::with_engine(engine, fields).map(Self::Explicit),
                None => Ok(Self::Bound { overrides: fields }),
            },
        }
    }

    fn resolve(self, binding: &Binding) -> Result<ConnectionConfig> {
        match self {
            Self::Dsn { dsn, tls } => {
                let mut config = parse_dsn(&dsn)?;
                let modes = config.tls.as_ref().zip(tls.as_ref());
                if modes.is_some_and(|(in_dsn, given)| in_dsn.sslmode != given.sslmode) {
                    return Err(PlenumError::invalid_input(
                        "'ssl_mode' contradicts the sslmode in the DSN",
                    ));
                }
                config.tls = tls.or(config.tls);
                Ok(config)
            }
            Self::Named { name, overrides } => overrides.apply(binding.named(&name)?),
            Self::Explicit(connection) => connection.resolve(),
            Self::Bound { overrides } => overrides.apply(binding.fallback()?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn selection(arguments: Value) -> Selection {
        serde_json::from_value(arguments).unwrap()
    }

    fn fields(arguments: Value) -> ConnectionFields {
        serde_json::from_value(arguments).unwrap()
    }

    fn postgres(credential: &Value) -> ConnectionFields {
        let mut arguments = json!({
            "engine": "postgres", "host": "db.example.com", "port": 5432, "user": "agent",
            "database": "app"
        });
        for (name, value) in credential.as_object().unwrap() {
            arguments[name] = value.clone();
        }
        fields(arguments)
    }

    fn dsn_env(var: &str) -> Binding {
        Binding::new(None, None, Some(var.to_string())).unwrap()
    }

    #[test]
    fn every_engine_and_ssl_mode_spelling_is_accepted() {
        for engine in ENGINES {
            assert_eq!(fields(json!({ "engine": engine })).engine.unwrap().as_str(), *engine);
        }
        for mode in SSL_MODES {
            assert!(fields(json!({ "ssl_mode": mode })).ssl_mode.is_some());
        }
    }

    #[test]
    fn binding_rejects_dsn_env_with_project_path_or_name() {
        let var = || Some("PLENUM_DSN".to_string());
        let other = || Some("x".to_string());
        for binding in [Binding::new(other(), None, var()), Binding::new(None, other(), var())] {
            let error = binding.unwrap_err();
            assert_eq!(error.error_code(), "INVALID_INPUT");
            for flag in ["--dsn-env", "--project-path", "--name"] {
                assert!(error.message().contains(flag), "{error}");
            }
        }
    }

    #[test]
    fn binding_allows_project_path_and_name_together() {
        let binding = Binding::new(Some("/p".to_string()), Some("prod".to_string()), None).unwrap();
        let expected =
            Source::Project { path: Some("/p".to_string()), name: Some("prod".to_string()) };
        assert_eq!(binding, expected.into());
    }

    /// The engine learns of the lock from the resolved connection, whichever way it was chosen.
    #[test]
    fn a_locked_binding_isolates_every_connection() {
        let bound = dsn_env("PLENUM_TEST_DSN_ENV_NOT_READ");
        let locked = bound.clone().lock().unwrap();
        for (binding, isolated) in
            [(&bound, false), (&locked, true), (&locked.in_project(Some("/q".to_string())), true)]
        {
            let config = selection(json!({ "dsn": "duckdb:/x" })).resolve(binding).unwrap();
            assert_eq!(config.isolated, isolated);
        }
    }

    #[test]
    fn a_call_that_names_its_project_does_not_inherit_the_bound_name() {
        let bound = Binding::new(Some("/p".to_string()), Some("prod".to_string()), None).unwrap();
        assert_eq!(bound.in_project(None), bound);
        let expected = Source::Project { path: Some("/q".to_string()), name: None };
        assert_eq!(bound.in_project(Some("/q".to_string())), expected.into());
    }

    #[test]
    fn dsn_env_reads_only_the_named_variable() {
        std::env::set_var("PLENUM_TEST_DSN_ENV_OK", "sqlite::memory:");
        let config = Selection::default().resolve(&dsn_env("PLENUM_TEST_DSN_ENV_OK")).unwrap();
        std::env::remove_var("PLENUM_TEST_DSN_ENV_OK");
        assert_eq!(config.engine, DatabaseType::SQLite);
    }

    #[test]
    fn dsn_env_never_falls_back_to_ambient_credentials() {
        std::env::set_var("PLENUM_TEST_AMBIENT_DSN", "postgres://u:p@ambient-host:5432/db");
        std::env::remove_var("PLENUM_TEST_DSN_ENV_UNSET");
        let error =
            Selection::default().resolve(&dsn_env("PLENUM_TEST_DSN_ENV_UNSET")).unwrap_err();
        std::env::remove_var("PLENUM_TEST_AMBIENT_DSN");
        let message = error.message();
        assert!(message.contains("PLENUM_TEST_DSN_ENV_UNSET"), "{message}");
        assert!(!message.contains("PLENUM_TEST_AMBIENT_DSN"), "{message}");
        assert!(!message.contains("ambient-host"), "{message}");
    }

    #[test]
    fn dsn_env_with_invalid_dsn_names_the_variable() {
        std::env::set_var("PLENUM_TEST_DSN_ENV_BAD", "not-a-valid-dsn");
        let error = Selection::default().resolve(&dsn_env("PLENUM_TEST_DSN_ENV_BAD")).unwrap_err();
        std::env::remove_var("PLENUM_TEST_DSN_ENV_BAD");
        assert!(error.message().contains("PLENUM_TEST_DSN_ENV_BAD"), "{error}");
    }

    #[test]
    fn per_call_dsn_overrides_binding_and_is_used_directly() {
        let call = selection(json!({ "dsn": "sqlite:/tmp/explicit.db" }));
        let config = call.resolve(&dsn_env("PLENUM_TEST_DSN_ENV_NOT_READ")).unwrap();
        assert_eq!(config.file, Some(PathBuf::from("/tmp/explicit.db")));
    }

    #[test]
    fn per_call_dsn_and_connection_are_mutually_exclusive() {
        let call = selection(json!({ "dsn": "sqlite::memory:", "connection": "prod" }));
        let error = call.resolve(&Binding::default()).unwrap_err();
        assert!(error.message().contains("mutually exclusive"), "{error}");
    }

    #[test]
    fn tls_fields_apply_to_a_dsn() {
        let call = selection(json!({ "dsn": "mysql://u:p@h/d", "ssl_mode": "require" }));
        let config = call.resolve(&Binding::default()).unwrap();
        assert_eq!(config.tls.unwrap().sslmode, SslMode::Require);
    }

    #[test]
    fn tls_fields_add_to_the_sslmode_of_a_dsn_but_do_not_contradict_it() {
        let resolve = |fields: Value| {
            let mut call = json!({ "dsn": "postgres://u:p@h/d?sslmode=verify-ca" });
            call.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
            selection(call).resolve(&Binding::default())
        };
        assert_eq!(resolve(json!({})).unwrap().tls.unwrap().sslmode, SslMode::VerifyCa);
        let tls = resolve(json!({ "ssl_mode": "verify-ca", "ssl_ca": "ca.pem" })).unwrap().tls;
        assert_eq!(tls.unwrap().ca_cert, Some(PathBuf::from("ca.pem")));
        let error = resolve(json!({ "ssl_mode": "disable" })).unwrap_err();
        assert_eq!(error.error_code(), "INVALID_INPUT");
    }

    #[test]
    fn a_saved_password_is_never_sent_to_another_server() {
        let apply = |arguments: Value| {
            let saved = parse_dsn("postgres://u:saved-secret@db:5432/app").unwrap();
            Overrides::try_from(fields(arguments)).unwrap().apply(saved)
        };
        for moved in [json!({ "host": "other" }), json!({ "port": 5433 })] {
            let error = apply(moved.clone()).unwrap_err();
            assert_eq!(error.error_code(), "INVALID_INPUT", "{moved}");
            assert!(error.message().contains("password_env"), "{error}");
            assert!(!error.message().contains("saved-secret"), "{error}");

            let mut own_password = moved;
            own_password["password"] = json!("own");
            assert_eq!(apply(own_password).unwrap().password.as_deref(), Some("own"));
        }
        for same_server in [
            json!({ "database": "tenant" }),
            json!({ "user": "v" }),
            json!({ "host": "db", "port": 5432 }),
        ] {
            let config = apply(same_server).unwrap();
            assert_eq!(config.password.as_deref(), Some("saved-secret"));
        }
    }

    #[test]
    fn credential_fields_none_when_absent() {
        assert!(Overrides::try_from(ConnectionFields::default()).unwrap().credential.is_none());
    }

    #[test]
    fn keychain_reference_requires_both_fields() {
        let error =
            Overrides::try_from(fields(json!({ "keychain_service": "svc" }))).err().unwrap();
        let message = error.message();
        assert!(message.contains("keychain_service"), "{message}");
        assert!(message.contains("keychain_account"), "{message}");
    }

    #[test]
    fn only_one_password_source_is_allowed() {
        let two = json!({
            "password_env": "A", "keychain_service": "svc", "keychain_account": "acct"
        });
        let error = Overrides::try_from(fields(two)).err().unwrap();
        assert!(error.message().contains("only one"), "{error}");
    }

    #[test]
    fn one_off_explicit_resolves_password_from_env_reference() {
        std::env::set_var("PLENUM_TEST_ONEOFF_PWD", "s3cret-from-env");
        let connection =
            ExplicitConnection::new(postgres(&json!({ "password_env": "PLENUM_TEST_ONEOFF_PWD" })));
        let config = connection.and_then(ExplicitConnection::resolve).unwrap();
        std::env::remove_var("PLENUM_TEST_ONEOFF_PWD");
        assert_eq!(config.engine, DatabaseType::Postgres);
        assert_eq!(config.password.as_deref(), Some("s3cret-from-env"));
    }

    #[test]
    fn an_environment_reference_must_be_set_and_not_empty() {
        std::env::remove_var("PLENUM_TEST_CREDENTIAL_UNSET");
        std::env::set_var("PLENUM_TEST_CREDENTIAL_EMPTY", "");
        for (var, reason) in
            [("PLENUM_TEST_CREDENTIAL_UNSET", "not set"), ("PLENUM_TEST_CREDENTIAL_EMPTY", "empty")]
        {
            let message = Credential::Env(var.to_string()).resolve().unwrap_err().message();
            assert!(message.contains(var) && message.contains(reason), "{message}");
        }
        std::env::remove_var("PLENUM_TEST_CREDENTIAL_EMPTY");
    }

    #[test]
    fn a_stored_connection_holds_the_reference_and_no_password() {
        let stored = |credential| {
            StoredConnection::from(ExplicitConnection::new(postgres(&credential)).ok().unwrap())
        };
        let env = stored(json!({ "password_env": "PGPASSWORD" }));
        assert_eq!(env.password_env.as_deref(), Some("PGPASSWORD"));
        assert!(env.config.password.is_none());

        let keychain =
            stored(json!({ "keychain_service": "plenum-db", "keychain_account": "app" }));
        let entry = keychain.keychain_entry.unwrap();
        assert_eq!((entry.service.as_str(), entry.account.as_str()), ("plenum-db", "app"));
        assert!(keychain.config.password.is_none());

        let mut command = postgres(&json!({}));
        command.password_command = Some("op read secret".to_string());
        let command = StoredConnection::from(ExplicitConnection::new(command).ok().unwrap());
        assert_eq!(command.password_command.as_deref(), Some("op read secret"));
        assert!(command.config.password.is_none());

        let inline = stored(json!({ "password": "hunter2" }));
        assert_eq!(inline.config.password.as_deref(), Some("hunter2"));
        assert!(inline.password_env.is_none() && inline.password_command.is_none());
    }

    #[test]
    fn an_incomplete_connection_names_the_missing_field() {
        for (arguments, missing) in [
            (json!({}), "engine"),
            (json!({ "engine": "mysql" }), "host"),
            (json!({ "engine": "mysql", "host": "h" }), "port"),
            (json!({ "engine": "sqlite" }), "file"),
        ] {
            let error = ExplicitConnection::new(fields(arguments)).err().unwrap();
            assert!(error.message().contains(missing), "{error}");
        }
    }
}
