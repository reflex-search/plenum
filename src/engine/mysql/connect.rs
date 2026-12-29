//! Connection options, TLS and the connection's lifetime.

use std::time::Duration;

use mysql_async::prelude::Queryable;
use mysql_async::{ClientIdentity, Conn, OptsBuilder, SslOpts};

use super::error::{connection_error, engine_error};
use super::sql;
use crate::engine::{ConnectionConfig, Deadline, SslMode, TlsConfig};
use crate::error::{PlenumError, Result};

/// How long closing may take when the server is still busy with an abandoned query.
const CLOSE_LIMIT: Duration = Duration::from_secs(1);

/// How long the rest of a result may take to arrive before it is left unread.
const DRAIN_LIMIT: Duration = Duration::from_millis(50);

/// Open a connection whose session is read-only. Pass it to [`close`] on every path.
pub(super) async fn open(config: &ConnectionConfig, deadline: Deadline) -> Result<Conn> {
    let options = build_options(config)?;
    let login =
        async { Conn::new(options).await.map_err(|e| connection_error("connect to MySQL", &e)) };
    let mut conn = deadline.connect(login).await?;
    let read_only = async {
        conn.query_drop(sql::SET_SESSION_READ_ONLY)
            .await
            .map_err(|e| engine_error("enforce session read-only mode", &e))
    };
    match deadline.connect(read_only).await {
        Ok(()) => Ok(conn),
        Err(e) => close(conn, Err(e)).await,
    }
}

/// Close a connection that may still have rows to send, without reading them all.
///
/// The server stops when it next sends rows, because nobody receives them, or at its own time
/// limit. `KILL QUERY` would be faster, but behind a proxy it could stop another client's query.
pub(super) async fn abandon(conn: Conn) {
    let _ = tokio::time::timeout(DRAIN_LIMIT, conn.disconnect()).await;
}

/// Close the connection and return `result`. The operation's own error wins over a close error.
pub(super) async fn close<T>(conn: Conn, result: Result<T>) -> Result<T> {
    let closed = tokio::time::timeout(CLOSE_LIMIT, conn.disconnect()).await;
    let value = result?;
    match closed {
        Ok(Ok(())) => Ok(value),
        Ok(Err(e)) => Err(engine_error("disconnect", &e)),
        Err(_) => Err(PlenumError::engine_error("mysql", "Failed to disconnect: timed out")),
    }
}

/// `*` as the database name connects without selecting a database.
pub(super) fn build_options(config: &ConnectionConfig) -> Result<OptsBuilder> {
    let host = config
        .host
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("MySQL requires 'host' parameter"))?;
    let port =
        config.port.ok_or_else(|| PlenumError::invalid_input("MySQL requires 'port' parameter"))?;
    let user = config
        .user
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("MySQL requires 'user' parameter"))?;
    let password = config
        .password
        .as_ref()
        .ok_or_else(|| PlenumError::invalid_input("MySQL requires 'password' parameter"))?;
    let database = config.database.as_ref().ok_or_else(|| {
        PlenumError::invalid_input(
            "MySQL requires 'database' parameter (use \"*\" for no database)",
        )
    })?;

    let ssl = config.tls.as_ref().map(ssl_options).transpose()?.flatten();
    Ok(OptsBuilder::default()
        .ip_or_hostname(host)
        .tcp_port(port)
        .user(Some(user))
        .pass(Some(password))
        .db_name(Some(database).filter(|name| *name != "*"))
        .ssl_opts(ssl))
}

/// `None` when TLS is disabled. Errors never contain a certificate or key path.
fn ssl_options(tls: &TlsConfig) -> Result<Option<SslOpts>> {
    let mut options = match tls.sslmode {
        SslMode::Disable => return Ok(None),
        SslMode::Require => SslOpts::default()
            .with_danger_accept_invalid_certs(true)
            .with_danger_skip_domain_validation(true),
        SslMode::VerifyCa => verify_ca(tls, "verify-ca")?.with_danger_skip_domain_validation(true),
        SslMode::VerifyFull => verify_ca(tls, "verify-full")?,
    };
    if let (Some(cert), Some(key)) = (&tls.client_cert, &tls.client_key) {
        let identity = ClientIdentity::new(cert.clone().into(), key.clone().into());
        options = options.with_client_identity(Some(identity));
    }
    Ok(Some(options))
}

fn verify_ca(tls: &TlsConfig, mode: &str) -> Result<SslOpts> {
    let path = tls.ca_cert.as_ref().ok_or_else(|| {
        PlenumError::connection_failed(format!(
            "sslmode={mode} requires a CA certificate (--ssl-ca)"
        ))
    })?;
    Ok(SslOpts::default()
        .with_root_certs(vec![path.clone().into()])
        .with_disable_built_in_roots(true))
}
