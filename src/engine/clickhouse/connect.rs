//! The HTTP client, TLS, and the read-only setting that every request carries.

use std::net::Ipv6Addr;
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use clickhouse::error::Error;
use clickhouse::{Client, Compression};
use hyper_tls::HttpsConnector;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;

use super::error::{connection_error, describe, is_read_only_refusal};
use super::rows::Rows;
use super::sql;
use crate::engine::{ConnectionConfig, SslMode, TlsConfig};
use crate::error::{PlenumError, Result};

const READ_ONLY: (&str, &str) = ("readonly", "1");

/// What a profile could set otherwise, and thereby change what is read or call a partial result a
/// success. Every overflow mode can end a query early. A direct `SELECT` from a queue table would
/// consume its messages.
const REQUIRED: &[(&str, &str)] = &[
    ("dialect", "clickhouse"),
    ("distinct_overflow_mode", "throw"),
    ("group_by_overflow_mode", "throw"),
    ("join_overflow_mode", "throw"),
    ("limit", "0"),
    ("offset", "0"),
    ("read_overflow_mode", "throw"),
    ("read_overflow_mode_leaf", "throw"),
    ("result_overflow_mode", "throw"),
    ("set_overflow_mode", "throw"),
    ("skip_unavailable_shards", "0"),
    ("sort_overflow_mode", "throw"),
    ("stream_like_engine_allow_direct_select", "0"),
    ("timeout_overflow_mode", "throw"),
    ("timeout_overflow_mode_leaf", "throw"),
    ("transfer_overflow_mode", "throw"),
    ("use_query_cache", "0"),
];

/// How a query ends and how its answer is written.
const SETTINGS: &[(&str, &str)] = &[
    ("cancel_http_readonly_queries_on_client_close", "1"),
    ("http_write_exception_in_output_format", "0"),
    ("output_format_decimal_trailing_zeros", "1"),
    ("output_format_json_quote_64bit_integers", "0"),
    ("output_format_json_validate_utf8", "0"),
];

/// A client whose requests the server runs in read-only mode.
pub(super) struct Session {
    client: Client,
    /// Whether the user's profile lets a request change settings.
    takes_settings: bool,
    pub(super) version: String,
    pub(super) database: String,
    pub(super) user: String,
}

impl Session {
    /// Connect and make the server confirm that it is in read-only mode.
    ///
    /// A server whose profile is already read-only refuses changes to its settings. `readonly = 1`
    /// then refuses all of them and `2` only `readonly` itself; both refuse every write. A profile
    /// that keeps Plenum from setting what is [`REQUIRED`] must have those values itself.
    pub(super) async fn open(config: &ConnectionConfig) -> Result<Self> {
        let bare = client(config)?;
        let tuned = with_settings(with_settings(bare.clone(), REQUIRED), SETTINGS);
        let read_only = with_settings(tuned.clone(), &[READ_ONLY]);
        let refusal = match server_info(&read_only).await {
            Ok((1, info)) => return Ok(Self::new(read_only, true, info)),
            Ok(_) => "the server did not apply it".to_string(),
            Err(e) if is_read_only_refusal(&e) => describe(&e),
            Err(e) => return Err(connection_error(&e)),
        };
        match server_info(&bare).await.map_err(|e| connection_error(&e))? {
            (1, info) => {
                require_settings(&bare).await?;
                Ok(Self::new(bare, false, info))
            }
            (2, info) => Ok(Self::new(tuned, true, info)),
            _ => Err(PlenumError::engine_error(
                "clickhouse",
                format!("Failed to enforce the readonly setting: {refusal}"),
            )),
        }
    }

    fn new(client: Client, takes_settings: bool, [version, database, user]: [String; 3]) -> Self {
        Self { client, takes_settings, version, database, user }
    }

    /// Start `sql`. A server that takes no settings has only the caller's own deadline.
    pub(super) async fn rows(
        &self,
        sql: &str,
        params: &[(String, String)],
        limit: Option<Duration>,
    ) -> std::result::Result<Rows, Error> {
        let mut query = self.client.query_raw(sql);
        for (name, value) in params {
            query = query.with_setting(format!("param_{name}"), value);
        }
        if let Some(limit) = limit.filter(|_| self.takes_settings) {
            query = query.with_setting("max_execution_time", limit.as_secs_f64().to_string());
        }
        Rows::open(query, !self.takes_settings).await
    }
}

/// The `readonly` level in force, then version, database and user.
async fn server_info(client: &Client) -> std::result::Result<(u64, [String; 3]), Error> {
    let mut rows = Rows::open(client.query_raw(sql::SERVER_INFO), true).await?;
    match rows.next().await?.as_deref() {
        Some(
            [Value::String(version), Value::String(database), Value::String(user), Value::Number(level)],
        ) => {
            let info = [version.clone(), database.clone(), user.clone()];
            Ok((level.as_u64().unwrap_or(0), info))
        }
        _ => Err(Error::BadResponse(
            "the server did not answer with one row about itself; does the \
             user's profile set 'offset'?"
                .to_string(),
        )),
    }
}

/// For a profile whose settings cannot be changed. The server shows `limit` and `offset` as changed
/// but always as 0, so neither may be set at all.
async fn require_settings(client: &Client) -> Result<()> {
    let failed = |e: Error| connection_error(&e);
    let mut rows =
        Rows::open(client.query_raw(sql::CHANGED_SETTINGS), true).await.map_err(failed)?;
    let row = rows.next().await.map_err(failed)?;
    let Some([Value::Array(names), Value::Array(values)]) = row.as_deref() else {
        return Err(PlenumError::engine_error("clickhouse", "Failed to read the user's settings"));
    };
    let hides_rows = |(name, value): &(&Value, &Value)| {
        *name == "limit"
            || *name == "offset"
            || REQUIRED.iter().any(|(required, wanted)| name == required && value != wanted)
    };
    if let Some((name, _)) = names.iter().zip(values).find(hides_rows) {
        let name = name.as_str().unwrap_or_default();
        return Err(PlenumError::engine_error(
            "clickhouse",
            format!(
                "The user's profile sets '{name}' and forbids changing it, so a result could be \
                 wrong or incomplete without an error. Remove that setting from the profile"
            ),
        ));
    }
    Ok(())
}

fn with_settings(client: Client, settings: &[(&str, &str)]) -> Client {
    settings.iter().fold(client, |client, (name, value)| client.with_setting(*name, *value))
}

/// `*` as the database name leaves the user's default database selected.
///
/// The password travels only in the `Authorization` header, never in the URL.
fn client(config: &ConnectionConfig) -> Result<Client> {
    let missing =
        |field| PlenumError::invalid_input(format!("ClickHouse requires '{field}' parameter"));
    let host = config.host.as_deref().ok_or_else(|| missing("host"))?;
    let port = config.port.ok_or_else(|| missing("port"))?;
    let user = config.user.as_deref().ok_or_else(|| missing("user"))?;
    let password = config.password.as_deref().ok_or_else(|| missing("password"))?;
    let database = config.database.as_deref().ok_or_else(|| missing("database"))?;
    if host.is_empty() || host.contains(['/', '?', '#', '@', '\\']) {
        return Err(PlenumError::invalid_input("'host' must be a host name or an IP address"));
    }
    if user.contains(':') {
        return Err(PlenumError::invalid_input(
            "ClickHouse's HTTP interface cannot take a user name that contains ':'",
        ));
    }

    let connector = config.tls.as_ref().map(tls_connector).transpose()?.flatten();
    let scheme = if connector.is_some() { "https" } else { "http" };
    let host =
        if host.parse::<Ipv6Addr>().is_ok() { format!("[{host}]") } else { host.to_string() };
    let login = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    let client = http_client(connector)
        .with_url(format!("{scheme}://{host}:{port}"))
        .with_compression(Compression::None)
        .with_header("Authorization", format!("Basic {login}"));
    Ok(if database == "*" { client } else { client.with_database(database) })
}

fn http_client(tls: Option<native_tls::TlsConnector>) -> Client {
    let builder = hyper_util::client::legacy::Client::builder(TokioExecutor::new());
    let mut http = HttpConnector::new();
    match tls {
        None => Client::with_http_client(builder.build(http)),
        Some(tls) => {
            http.enforce_http(false);
            Client::with_http_client(builder.build(HttpsConnector::from((http, tls.into()))))
        }
    }
}

/// `None` when TLS is disabled. Errors never contain a certificate or key path.
fn tls_connector(tls: &TlsConfig) -> Result<Option<native_tls::TlsConnector>> {
    let mut builder = native_tls::TlsConnector::builder();
    match tls.sslmode {
        SslMode::Disable => return Ok(None),
        SslMode::Require => {
            builder.danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true);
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
        builder.identity(native_tls::Identity::from_pkcs8(&cert, &key).map_err(|_| {
            PlenumError::connection_failed("Failed to parse client certificate or key")
        })?);
    }
    builder
        .build()
        .map(Some)
        .map_err(|_| PlenumError::connection_failed("Failed to build TLS connector"))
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

fn read_file(path: &Path, what: &str) -> Result<Vec<u8>> {
    std::fs::read(path)
        .map_err(|_| PlenumError::connection_failed(format!("Failed to read {what}")))
}
