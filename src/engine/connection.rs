//! How to reach a database, and what a successful connection reports.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// TLS/SSL mode for database connections
///
/// Embedded engines ignore this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SslMode {
    /// No TLS; plaintext connection only. Fails if server requires TLS.
    #[default]
    Disable,
    /// Require TLS but do not verify server certificate or hostname.
    Require,
    /// Require TLS and verify the server certificate against `ca_cert`.
    /// Hostname is not verified. Requires `ca_cert`.
    VerifyCa,
    /// Require TLS, verify certificate against `ca_cert`, and verify hostname.
    /// Requires `ca_cert`. This is the highest-security mode.
    VerifyFull,
}

/// TLS/SSL configuration for a database connection
///
/// A missing required input fails with `CONNECTION_FAILED` and never leaks a path or credential.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TlsConfig {
    /// SSL mode (disable / require / verify-ca / verify-full)
    pub sslmode: SslMode,

    /// Path to PEM CA certificate file.
    /// Required for `verify-ca` and `verify-full`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_cert: Option<PathBuf>,

    /// Path to PEM client certificate file (mTLS).
    /// Must be paired with `client_key`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_cert: Option<PathBuf>,

    /// Path to PEM client private key file (mTLS).
    /// Must be paired with `client_cert`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_key: Option<PathBuf>,
}

/// Supported database engine types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseType {
    /// `PostgreSQL` database
    Postgres,
    /// `MySQL` database (includes `MariaDB`)
    MySQL,
    /// `SQLite` database
    SQLite,
    /// `DuckDB` database
    DuckDB,
    /// `ClickHouse` database, over its HTTP interface
    ClickHouse,
}

impl DatabaseType {
    /// Get the engine name as a string
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::MySQL => "mysql",
            Self::SQLite => "sqlite",
            Self::DuckDB => "duckdb",
            Self::ClickHouse => "clickhouse",
        }
    }
}

impl std::fmt::Display for DatabaseType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Connection configuration for database engines
///
/// Which fields apply depends on the engine.
#[derive(Clone, Serialize, Deserialize)]
pub struct ConnectionConfig {
    /// Database engine type
    pub engine: DatabaseType,

    /// Hostname (for postgres/mysql/clickhouse)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,

    /// Port number (for postgres/mysql/clickhouse)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,

    /// Username (for postgres/mysql/clickhouse)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,

    /// Password (for postgres/mysql/clickhouse)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,

    /// Database name (for postgres/mysql/clickhouse)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,

    /// Database file path (for sqlite)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,

    /// TLS/SSL configuration (postgres, mysql and clickhouse only; ignored by sqlite and duckdb)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<TlsConfig>,
}

impl std::fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { engine, host, port, user, password, database, file, tls } = self;
        f.debug_struct("ConnectionConfig")
            .field("engine", engine)
            .field("host", host)
            .field("port", port)
            .field("user", user)
            .field("password", &password.as_ref().map(|_| "[redacted]"))
            .field("database", database)
            .field("file", file)
            .field("tls", tls)
            .finish()
    }
}

impl ConnectionConfig {
    /// Create a new `PostgreSQL` connection config
    #[must_use]
    pub fn postgres(
        host: String,
        port: u16,
        user: String,
        password: String,
        database: String,
    ) -> Self {
        Self {
            engine: DatabaseType::Postgres,
            host: Some(host),
            port: Some(port),
            user: Some(user),
            password: Some(password),
            database: Some(database),
            file: None,
            tls: None,
        }
    }

    /// Create a new `MySQL` connection config
    #[must_use]
    pub fn mysql(
        host: String,
        port: u16,
        user: String,
        password: String,
        database: String,
    ) -> Self {
        Self {
            engine: DatabaseType::MySQL,
            host: Some(host),
            port: Some(port),
            user: Some(user),
            password: Some(password),
            database: Some(database),
            file: None,
            tls: None,
        }
    }

    /// Create a new `ClickHouse` connection config
    #[must_use]
    pub fn clickhouse(
        host: String,
        port: u16,
        user: String,
        password: String,
        database: String,
    ) -> Self {
        Self {
            engine: DatabaseType::ClickHouse,
            host: Some(host),
            port: Some(port),
            user: Some(user),
            password: Some(password),
            database: Some(database),
            file: None,
            tls: None,
        }
    }

    /// Create a new `SQLite` connection config
    #[must_use]
    pub fn sqlite(file: PathBuf) -> Self {
        Self {
            engine: DatabaseType::SQLite,
            host: None,
            port: None,
            user: None,
            password: None,
            database: None,
            file: Some(file),
            tls: None,
        }
    }

    /// Create a new `DuckDB` connection config
    #[must_use]
    pub fn duckdb(file: PathBuf) -> Self {
        Self {
            engine: DatabaseType::DuckDB,
            host: None,
            port: None,
            user: None,
            password: None,
            database: None,
            file: Some(file),
            tls: None,
        }
    }
}

/// Connection information returned after successful connection validation
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConnectionInfo {
    /// Database server version string
    pub database_version: String,

    /// Server information (implementation-specific)
    pub server_info: String,

    /// Name of the connected database
    pub connected_database: String,

    /// Connected user name
    pub user: String,
}
