//! How to reach a database, and what a successful connection reports.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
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

    /// Keep SQL from opening any other file, database or URL (duckdb only). A locked MCP server
    /// sets it; a config file or a call cannot.
    #[serde(skip)]
    pub isolated: bool,
}

impl std::fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { engine, host, port, user, password, database, file, tls, isolated } = self;
        f.debug_struct("ConnectionConfig")
            .field("engine", engine)
            .field("host", host)
            .field("port", port)
            .field("user", user)
            .field("password", &password.as_ref().map(|_| "[redacted]"))
            .field("database", database)
            .field("file", file)
            .field("tls", tls)
            .field("isolated", isolated)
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
            isolated: false,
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
            isolated: false,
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
            isolated: false,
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
            isolated: false,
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
            isolated: false,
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

    /// Whether the connected user could write if Plenum were not in the way
    pub write_access: WriteAccess,
}

/// What the database user may do outside Plenum. A report only: Plenum never writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WriteAccess {
    /// `true`: holds a right to change data, schema or server. `false`: every right that was
    /// checked is absent. `null`: could not be determined.
    pub can_write: Option<bool>,

    /// The rights behind the answer, or why there is none. Sorted, one right each, at most 20;
    /// a last entry `and N more` counts what was left out.
    pub reasons: Vec<String>,
}

/// One fact behind a [`WriteAccess`]. The order decides which ones a long list keeps.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Right {
    /// Reaches beyond single objects, such as `superuser`.
    Server(String),
    /// Reaches one object, such as `INSERT on public.orders`.
    Object(String),
    /// May or may not allow writing, or could not be read.
    Unclear(String),
}

impl WriteAccess {
    const MAX_REASONS: usize = 20;

    pub(crate) fn from_rights(rights: BTreeSet<Right>) -> Self {
        let can_write = match rights.first() {
            None => Some(false),
            Some(Right::Unclear(_)) => None,
            Some(Right::Server(_) | Right::Object(_)) => Some(true),
        };
        let left_out = rights.len().saturating_sub(Self::MAX_REASONS);
        let mut reasons: Vec<String> = rights
            .into_iter()
            .take(Self::MAX_REASONS)
            .map(|(Right::Server(text) | Right::Object(text) | Right::Unclear(text))| text)
            .collect();
        reasons.sort();
        if left_out > 0 {
            reasons.push(format!("and {left_out} more"));
        }
        Self { can_write, reasons }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access(rights: impl IntoIterator<Item = Right>) -> WriteAccess {
        WriteAccess::from_rights(rights.into_iter().collect())
    }

    #[test]
    fn only_a_complete_answer_without_rights_is_false() {
        let object = || Right::Object("INSERT on a.b".to_string());
        let unclear = || Right::Unclear("could not read".to_string());
        assert_eq!(access([]).can_write, Some(false));
        assert_eq!(access([unclear()]).can_write, None);
        assert_eq!(access([unclear(), object()]).can_write, Some(true));
        assert_eq!(access([Right::Server("superuser".to_string())]).can_write, Some(true));
        assert_eq!(access([unclear(), object()]).reasons, ["INSERT on a.b", "could not read"]);
    }

    #[test]
    fn a_long_list_keeps_server_wide_rights_and_counts_the_rest() {
        let tables = (0..5000).map(|n| Right::Object(format!("INSERT on public.t{n:04}")));
        let superuser = Right::Server("superuser".to_string());
        let access = access(tables.chain([superuser]));
        assert_eq!(access.reasons.len(), 21);
        assert_eq!(access.reasons[0], "INSERT on public.t0000");
        assert_eq!(access.reasons[19], "superuser");
        assert_eq!(access.reasons[20], "and 4981 more");
    }

    #[test]
    fn a_list_at_the_limit_is_complete() {
        let access = access((0..20).map(|n| Right::Object(format!("INSERT on t{n:02}"))));
        assert_eq!(access.reasons.len(), 20);
        assert_eq!(access.reasons[19], "INSERT on t19");
    }
}
