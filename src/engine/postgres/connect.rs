//! Connection options, TLS and the session's lifetime.

use std::path::PathBuf;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio_postgres::config::SslMode as DriverSslMode;
use tokio_postgres::{Client, Config, NoTls};

use super::error::{connection_error, describe, engine_error};
use super::sql;
use crate::engine::{ConnectionConfig, Deadline, SslMode, TlsConfig};
use crate::error::{PlenumError, Result};

/// How long closing may take before the connection task is aborted.
const CLOSE_LIMIT: Duration = Duration::from_secs(1);

/// An open connection whose session is read-only.
pub(super) struct Session {
    client: Client,
    connection: JoinHandle<std::result::Result<(), tokio_postgres::Error>>,
}

impl Session {
    pub(super) async fn open(config: &ConnectionConfig, deadline: Deadline) -> Result<Self> {
        let options = build_config(config)?;
        let session = deadline.connect(Self::connect(&options, config.tls.as_ref())).await?;
        let read_only = async {
            let set = session.client.execute(sql::SET_SESSION_READ_ONLY, &[]).await;
            set.map_err(|e| engine_error("enforce session read-only mode", &e))
        };
        match deadline.connect(read_only).await {
            Ok(_) => Ok(session),
            Err(e) => session.close(Err(e)).await,
        }
    }

    pub(super) async fn connect(options: &Config, tls: Option<&TlsConfig>) -> Result<Self> {
        let failed = |e| connection_error("connect to PostgreSQL", &e);
        let connector = tls.map(tls_connector).transpose()?.flatten();
        let (client, connection) = if let Some(connector) = connector {
            let tls = postgres_native_tls::MakeTlsConnector::new(connector);
            let (client, connection) = options.connect(tls).await.map_err(failed)?;
            (client, tokio::spawn(connection))
        } else {
            let (client, connection) = options.connect(NoTls).await.map_err(failed)?;
            (client, tokio::spawn(connection))
        };
        Ok(Self { client, connection })
    }

    pub(super) const fn client(&self) -> &Client {
        &self.client
    }

    pub(super) const fn client_mut(&mut self) -> &mut Client {
        &mut self.client
    }

    /// Close the connection and return `result`, with the reason the connection broke if it did.
    pub(super) async fn close<T>(self, result: Result<T>) -> Result<T> {
        let Self { client, mut connection } = self;
        drop(client);
        let Ok(closed) = tokio::time::timeout(CLOSE_LIMIT, &mut connection).await else {
            connection.abort();
            return result;
        };
        let broken = match closed {
            Ok(Ok(())) => return result,
            Ok(Err(e)) => describe(&e),
            Err(e) => e.to_string(),
        };
        result.map_err(|e| with_cause(e, &broken))
    }
}

fn with_cause(error: PlenumError, cause: &str) -> PlenumError {
    let add = |message: String| {
        if message.contains(cause) {
            message
        } else {
            format!("{message} ({cause})")
        }
    };
    match error {
        PlenumError::ConnectionFailed(message) => PlenumError::ConnectionFailed(add(message)),
        PlenumError::QueryFailed(message) => PlenumError::QueryFailed(add(message)),
        PlenumError::EngineError { engine, detail } => {
            PlenumError::EngineError { engine, detail: add(detail) }
        }
        other => other,
    }
}

/// `*` as the database name selects the default `postgres` database. The driver is told the TLS
/// mode, because by itself it falls back to plaintext when the server says it has no TLS.
pub(super) fn build_config(config: &ConnectionConfig) -> Result<Config> {
    let host = config
        .host
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("PostgreSQL requires 'host' parameter"))?;
    let port = config
        .port
        .ok_or_else(|| PlenumError::invalid_input("PostgreSQL requires 'port' parameter"))?;
    let user = config
        .user
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("PostgreSQL requires 'user' parameter"))?;
    let password = config
        .password
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("PostgreSQL requires 'password' parameter"))?;
    let database = match config.database.as_deref() {
        Some("*") => "postgres",
        Some(name) => name,
        None => {
            return Err(PlenumError::invalid_input(
                "PostgreSQL requires 'database' parameter (use \"*\" for default database)",
            ))
        }
    };

    let mut options = Config::new();
    options.host(host).port(port).user(user).password(password).dbname(database);
    options.ssl_mode(match config.tls.as_ref().map(|tls| &tls.sslmode) {
        None | Some(SslMode::Disable) => DriverSslMode::Disable,
        Some(SslMode::Require | SslMode::VerifyCa | SslMode::VerifyFull) => DriverSslMode::Require,
    });
    Ok(options)
}

/// `None` when TLS is disabled. Errors never contain a certificate or key path.
pub(super) fn tls_connector(tls: &TlsConfig) -> Result<Option<native_tls::TlsConnector>> {
    let mut builder = native_tls::TlsConnector::builder();

    match tls.sslmode {
        SslMode::Disable => return Ok(None),
        SslMode::Require => {
            builder.danger_accept_invalid_certs(true);
            builder.danger_accept_invalid_hostnames(true);
        }
        SslMode::VerifyCa => {
            trust_only(&mut builder, ca_certificates(tls, "verify-ca")?);
            builder.danger_accept_invalid_hostnames(true);
        }
        SslMode::VerifyFull => trust_only(&mut builder, ca_certificates(tls, "verify-full")?),
    }

    if let (Some(cert), Some(key)) = (&tls.client_cert, &tls.client_key) {
        let cert = read_file(cert, "client certificate")?;
        let key = read_file(key, "client key")?;
        let identity = native_tls::Identity::from_pkcs8(&cert, &key).map_err(|_| {
            PlenumError::connection_failed("Failed to parse client certificate or key")
        })?;
        builder.identity(identity);
    }

    let connector = builder
        .build()
        .map_err(|_| PlenumError::connection_failed("Failed to build TLS connector"))?;
    Ok(Some(connector))
}

/// Trust these certificates and not the ones that the system trusts.
fn trust_only(
    builder: &mut native_tls::TlsConnectorBuilder,
    certificates: Vec<native_tls::Certificate>,
) {
    builder.disable_built_in_roots(true);
    for certificate in certificates {
        builder.add_root_certificate(certificate);
    }
}

/// Every certificate in the CA file.
fn ca_certificates(tls: &TlsConfig, mode: &str) -> Result<Vec<native_tls::Certificate>> {
    let path = tls.ca_cert.as_ref().ok_or_else(|| {
        PlenumError::connection_failed(format!(
            "sslmode={mode} requires a CA certificate (--ssl-ca)"
        ))
    })?;
    native_tls::Certificate::stack_from_pem(&read_file(path, "CA certificate")?)
        .ok()
        .filter(|certificates| !certificates.is_empty())
        .ok_or_else(|| PlenumError::connection_failed("Failed to parse CA certificate"))
}

fn read_file(path: &PathBuf, what: &str) -> Result<Vec<u8>> {
    std::fs::read(path)
        .map_err(|_| PlenumError::connection_failed(format!("Failed to read {what}")))
}
