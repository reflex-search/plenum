//! One-off connection URLs. The scheme names the engine. Errors never repeat any part of the URL.

use std::path::PathBuf;

use crate::engine::{ConnectionConfig, SslMode, TlsConfig};
use crate::error::{PlenumError, Result};

type Network = (String, String, String, u16, String);

/// Parse a DSN.
///
/// # Errors
/// `INVALID_INPUT` when the scheme is unknown or a component is missing.
pub(super) fn parse_dsn(dsn: &str) -> Result<ConnectionConfig> {
    if let Some(rest) =
        dsn.strip_prefix("postgres://").or_else(|| dsn.strip_prefix("postgresql://"))
    {
        let (rest, tls) = split_tls("PostgreSQL", rest)?;
        let (user, password, host, port, database) = network("PostgreSQL", rest, 5432)?;
        let config = ConnectionConfig::postgres(host, port, user, password, database);
        Ok(ConnectionConfig { tls, ..config })
    } else if let Some(rest) = dsn.strip_prefix("mysql://") {
        let (rest, tls) = split_tls("MySQL", rest)?;
        let (user, password, host, port, database) = network("MySQL", rest, 3306)?;
        let config = ConnectionConfig::mysql(host, port, user, password, database);
        Ok(ConnectionConfig { tls, ..config })
    } else if let Some(rest) = dsn.strip_prefix("clickhouse://") {
        if rest.contains('?') {
            return Err(PlenumError::invalid_input(
                "Invalid ClickHouse DSN: options after '?' are not supported. For TLS use \
                 --ssl-mode, --ssl-ca, --ssl-cert and --ssl-key, for a time limit --timeout-ms \
                 (over MCP ssl_mode, ssl_ca and so on), and write a '?' in the password as %3F",
            ));
        }
        let (user, password, host, port, database) = network("ClickHouse", rest, 8123)?;
        Ok(ConnectionConfig::clickhouse(host, port, user, password, database))
    } else if let Some(rest) = dsn.strip_prefix("sqlite:") {
        Ok(ConnectionConfig::sqlite(file_path("SQLite", rest)?))
    } else if let Some(rest) = dsn.strip_prefix("duckdb:") {
        Ok(ConnectionConfig::duckdb(file_path("DuckDB", rest)?))
    } else {
        Err(PlenumError::invalid_input(
            "Unrecognized DSN scheme. Use postgres://, postgresql://, mysql://, clickhouse://, \
             sqlite:, or duckdb:",
        ))
    }
}

/// Split off the options and apply `sslmode`. Any other option about TLS is refused, because the
/// connection would be less safe than it asks for. The rest are ignored.
fn split_tls<'a>(engine: &str, rest: &'a str) -> Result<(&'a str, Option<TlsConfig>)> {
    let (rest, options) = rest.split_once('?').unwrap_or((rest, ""));
    let mut tls = None;
    for option in options.split('&') {
        let (name, value) = option.split_once('=').unwrap_or((option, ""));
        let decode = |text| percent_decode(text).unwrap_or_default();
        let name = decode(name).to_ascii_lowercase();
        if !name.contains("ssl") && !name.contains("tls") {
            continue;
        }
        let sslmode = serde_json::from_value::<SslMode>(decode(value).into()).ok();
        match sslmode.filter(|_| name == "sslmode" && tls.is_none()) {
            Some(sslmode) => {
                let (ca_cert, client_cert, client_key) = (None, None, None);
                tls = Some(TlsConfig { sslmode, ca_cert, client_cert, client_key });
            }
            None => {
                return Err(PlenumError::invalid_input(format!(
                    "Invalid {engine} DSN: the only TLS option it can hold is one sslmode, which \
                     is disable, require, verify-ca or verify-full. For certificates use \
                     --ssl-mode with --ssl-ca, --ssl-cert and --ssl-key (over MCP ssl_mode, \
                     ssl_ca and so on)"
                )))
            }
        }
    }
    Ok((rest, tls))
}

fn network(engine: &str, rest: &str, default_port: u16) -> Result<Network> {
    parse_network_authority(rest, default_port)
        .map_err(|e| PlenumError::invalid_input(format!("Invalid {engine} DSN: {e}")))
}

/// `///abs`, `/abs`, `//as-given`, `relative` and `:memory:` are all accepted.
fn file_path(engine: &str, rest: &str) -> Result<PathBuf> {
    let path = rest.strip_prefix("//").unwrap_or(rest);
    if path.is_empty() {
        return Err(PlenumError::invalid_input(format!("{engine} DSN missing file path")));
    }
    Ok(PathBuf::from(path))
}

/// Parse `user[:password]@host[:port]/database`.
fn parse_network_authority(rest: &str, default_port: u16) -> std::result::Result<Network, String> {
    let (userinfo, hostinfo) = if let Some(at_pos) = rest.rfind('@') {
        (&rest[..at_pos], &rest[at_pos + 1..])
    } else {
        return Err(
            "missing credentials — expected user:password@host:port/database format".to_string()
        );
    };
    let (user, password) = if let Some(colon_pos) = userinfo.find(':') {
        (percent_decode(&userinfo[..colon_pos])?, percent_decode(&userinfo[colon_pos + 1..])?)
    } else {
        (percent_decode(userinfo)?, String::new())
    };

    if user.is_empty() {
        return Err("missing username".to_string());
    }
    let (host_and_port, database) = if let Some(slash_pos) = hostinfo.find('/') {
        (&hostinfo[..slash_pos], percent_decode(&hostinfo[slash_pos + 1..])?)
    } else {
        return Err("missing database name — add /database to the URL".to_string());
    };

    if database.is_empty() {
        return Err("database name is empty".to_string());
    }

    let (host, port) = parse_host_port(host_and_port, default_port)?;

    Ok((user, password, host, port, database))
}

/// Parse `host:port` or `[ipv6]:port`, returning `(host, port)`.
fn parse_host_port(s: &str, default_port: u16) -> std::result::Result<(String, u16), String> {
    if s.starts_with('[') {
        let close = s.rfind(']').ok_or("malformed IPv6 address (missing closing ']')")?;
        let host = s[1..close].to_string();
        let after_bracket = &s[close + 1..];
        let port = if let Some(port_str) = after_bracket.strip_prefix(':') {
            port_str.parse().map_err(|_| "invalid port".to_string())?
        } else {
            default_port
        };
        Ok((host, port))
    } else if let Some(colon_pos) = s.rfind(':') {
        let host = &s[..colon_pos];
        let port_str = &s[colon_pos + 1..];
        let port = port_str.parse().map_err(|_| "invalid port".to_string())?;
        Ok((host.to_string(), port))
    } else {
        if s.is_empty() {
            return Err("missing host".to_string());
        }
        Ok((s.to_string(), default_port))
    }
}

/// Decode `%XX`. A percent sign that starts no such sequence stands for itself.
fn percent_decode(s: &str) -> std::result::Result<String, String> {
    let mut decoded = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let [first, tail @ ..] = rest {
        let escape = match rest {
            [b'%', high, low, after @ ..] => {
                hex_val(*high).zip(hex_val(*low)).map(|(high, low)| (high * 16 + low, after))
            }
            _ => None,
        };
        let (byte, after) = escape.unwrap_or((*first, tail));
        decoded.push(byte);
        rest = after;
    }
    String::from_utf8(decoded).map_err(|_| "percent-encoded text is not UTF-8".to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DatabaseType;

    #[test]
    fn postgres_full_url() {
        let cfg = parse_dsn("postgres://alice:secret@db.example.com:5432/mydb").unwrap();
        assert_eq!(cfg.engine, DatabaseType::Postgres);
        assert_eq!(cfg.host.as_deref(), Some("db.example.com"));
        assert_eq!(cfg.port, Some(5432));
        assert_eq!(cfg.user.as_deref(), Some("alice"));
        assert_eq!(cfg.password.as_deref(), Some("secret"));
        assert_eq!(cfg.database.as_deref(), Some("mydb"));
        assert!(cfg.file.is_none());
    }

    #[test]
    fn postgresql_scheme_alias() {
        let cfg = parse_dsn("postgresql://alice:secret@localhost:5432/mydb").unwrap();
        assert_eq!(cfg.engine, DatabaseType::Postgres);
        assert_eq!(cfg.host.as_deref(), Some("localhost"));
    }

    #[test]
    fn postgres_default_port() {
        let cfg = parse_dsn("postgres://alice:secret@localhost/mydb").unwrap();
        assert_eq!(cfg.port, Some(5432));
    }

    #[test]
    fn sslmode_is_applied_and_options_without_tls_are_ignored() {
        for (options, sslmode) in [
            ("", None),
            ("?", None),
            ("?application_name=x&connect_timeout=5", None),
            ("?sslmode=disable", Some(SslMode::Disable)),
            ("?sslmode=require&channel_binding=prefer", Some(SslMode::Require)),
            ("?application_name=x&sslmode=verify-ca", Some(SslMode::VerifyCa)),
            ("?SSLMODE=verify%2Dfull", Some(SslMode::VerifyFull)),
        ] {
            for scheme in ["postgres", "postgresql", "mysql"] {
                let config = parse_dsn(&format!("{scheme}://u:p@h/app{options}")).unwrap();
                assert_eq!(config.tls.map(|tls| tls.sslmode), sslmode, "{scheme} {options}");
                assert_eq!(config.database.as_deref(), Some("app"), "{scheme} {options}");
            }
        }
    }

    #[test]
    fn a_tls_option_that_cannot_be_applied_is_refused_without_repeating_it() {
        for options in [
            "sslmode=prefer",
            "sslmode=s3cret",
            "sslmode",
            "sslmode=require&sslmode=disable",
            "sslmode=require&sslrootcert=s3cret",
            "ssl-mode=REQUIRED",
            "s%73lmode=s3cret",
            "tls=s3cret",
            "useSSL=true",
        ] {
            for (scheme, engine) in [("postgres", "PostgreSQL"), ("mysql", "MySQL")] {
                let error = parse_dsn(&format!("{scheme}://u:hunter2@h/d?{options}")).unwrap_err();
                assert_eq!(error.error_code(), "INVALID_INPUT", "{options}");
                let message = error.message();
                assert!(message.contains(engine) && message.contains("--ssl-mode"), "{message}");
                assert!(!message.contains("s3cret") && !message.contains("hunter2"), "{message}");
            }
        }
    }

    #[test]
    fn postgres_percent_encoded_password() {
        let cfg = parse_dsn("postgres://alice:p%40ssword@localhost/db").unwrap();
        assert_eq!(cfg.password.as_deref(), Some("p@ssword"));
    }

    #[test]
    fn postgres_empty_password_allowed() {
        let cfg = parse_dsn("postgres://alice:@localhost/db").unwrap();
        assert_eq!(cfg.password.as_deref(), Some(""));
    }

    #[test]
    fn postgres_missing_database_fails() {
        let err = parse_dsn("postgres://alice:secret@localhost:5432").unwrap_err();
        assert!(err.message().contains("Invalid PostgreSQL DSN"), "got: {}", err.message());
    }

    #[test]
    fn postgres_missing_credentials_fails() {
        let err = parse_dsn("postgres://localhost:5432/mydb").unwrap_err();
        assert!(err.message().contains("Invalid PostgreSQL DSN"));
    }

    #[test]
    fn postgres_invalid_port_fails() {
        let err = parse_dsn("postgres://alice:secret@localhost:notaport/mydb").unwrap_err();
        assert!(err.message().contains("Invalid PostgreSQL DSN"));
    }

    #[test]
    fn postgres_empty_database_fails() {
        let err = parse_dsn("postgres://alice:secret@localhost:5432/").unwrap_err();
        assert!(err.message().contains("Invalid PostgreSQL DSN"));
    }

    #[test]
    fn mysql_full_url() {
        let cfg = parse_dsn("mysql://root:hunter2@127.0.0.1:3306/appdb").unwrap();
        assert_eq!(cfg.engine, DatabaseType::MySQL);
        assert_eq!(cfg.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(cfg.port, Some(3306));
        assert_eq!(cfg.user.as_deref(), Some("root"));
        assert_eq!(cfg.password.as_deref(), Some("hunter2"));
        assert_eq!(cfg.database.as_deref(), Some("appdb"));
    }

    #[test]
    fn mysql_default_port() {
        let cfg = parse_dsn("mysql://root:hunter2@localhost/appdb").unwrap();
        assert_eq!(cfg.port, Some(3306));
    }

    #[test]
    fn mysql_missing_database_fails() {
        let err = parse_dsn("mysql://root:hunter2@localhost").unwrap_err();
        assert!(err.message().contains("Invalid MySQL DSN"));
    }

    #[test]
    fn clickhouse_full_url_and_default_port() {
        let cfg = parse_dsn("clickhouse://agent:hunter2@ch.example.com:18123/logs").unwrap();
        assert_eq!(cfg.engine, DatabaseType::ClickHouse);
        assert_eq!(cfg.host.as_deref(), Some("ch.example.com"));
        assert_eq!(cfg.port, Some(18123));
        assert_eq!(cfg.user.as_deref(), Some("agent"));
        assert_eq!(cfg.password.as_deref(), Some("hunter2"));
        assert_eq!(cfg.database.as_deref(), Some("logs"));
        assert_eq!(parse_dsn("clickhouse://agent:hunter2@h/logs").unwrap().port, Some(8123));
    }

    #[test]
    fn clickhouse_options_are_refused_and_not_dropped() {
        for options in ["?sslmode=require", "?secure=s3cret", "?s3cret", "?"] {
            let err = parse_dsn(&format!("clickhouse://agent:hunter2@h/logs{options}"));
            let message = err.unwrap_err().message();
            assert!(message.contains("--ssl-mode"), "got: {message}");
            assert!(!message.contains("s3cret") && !message.contains("hunter2"), "got: {message}");
        }
    }

    #[test]
    fn clickhouse_missing_database_fails() {
        let err = parse_dsn("clickhouse://agent:hunter2@localhost").unwrap_err();
        assert!(err.message().contains("Invalid ClickHouse DSN"));
        assert!(!err.message().contains("hunter2"));
    }

    #[test]
    fn sqlite_triple_slash_absolute() {
        let cfg = parse_dsn("sqlite:///tmp/test.db").unwrap();
        assert_eq!(cfg.engine, DatabaseType::SQLite);
        assert_eq!(cfg.file, Some(PathBuf::from("/tmp/test.db")));
    }

    #[test]
    fn sqlite_single_slash_absolute() {
        let cfg = parse_dsn("sqlite:/tmp/test.db").unwrap();
        assert_eq!(cfg.file, Some(PathBuf::from("/tmp/test.db")));
    }

    #[test]
    fn sqlite_relative_path() {
        let cfg = parse_dsn("sqlite:relative/path.db").unwrap();
        assert_eq!(cfg.file, Some(PathBuf::from("relative/path.db")));
    }

    #[test]
    fn sqlite_double_slash_path() {
        let cfg = parse_dsn("sqlite://./local.db").unwrap();
        assert_eq!(cfg.file, Some(PathBuf::from("./local.db")));
    }

    #[test]
    fn sqlite_memory() {
        let cfg = parse_dsn("sqlite::memory:").unwrap();
        assert_eq!(cfg.file, Some(PathBuf::from(":memory:")));
    }

    #[test]
    fn sqlite_empty_path_fails() {
        let err = parse_dsn("sqlite:").unwrap_err();
        assert!(err.message().contains("missing file path"), "got: {}", err.message());
    }

    #[test]
    fn duckdb_triple_slash_absolute() {
        let cfg = parse_dsn("duckdb:///tmp/test.duckdb").unwrap();
        assert_eq!(cfg.engine, DatabaseType::DuckDB);
        assert_eq!(cfg.file, Some(PathBuf::from("/tmp/test.duckdb")));
    }

    #[test]
    fn duckdb_single_slash_absolute() {
        let cfg = parse_dsn("duckdb:/tmp/test.duckdb").unwrap();
        assert_eq!(cfg.file, Some(PathBuf::from("/tmp/test.duckdb")));
    }

    #[test]
    fn duckdb_relative_path() {
        let cfg = parse_dsn("duckdb:relative/path.duckdb").unwrap();
        assert_eq!(cfg.file, Some(PathBuf::from("relative/path.duckdb")));
    }

    #[test]
    fn duckdb_double_slash_path() {
        let cfg = parse_dsn("duckdb://./local.duckdb").unwrap();
        assert_eq!(cfg.file, Some(PathBuf::from("./local.duckdb")));
    }

    #[test]
    fn duckdb_memory() {
        let cfg = parse_dsn("duckdb::memory:").unwrap();
        assert_eq!(cfg.engine, DatabaseType::DuckDB);
        assert_eq!(cfg.file, Some(PathBuf::from(":memory:")));
    }

    #[test]
    fn duckdb_empty_path_fails() {
        let err = parse_dsn("duckdb:").unwrap_err();
        assert!(err.message().contains("missing file path"), "got: {}", err.message());
    }

    #[test]
    fn unknown_scheme_fails() {
        let err = parse_dsn("mongodb://user:pass@localhost/db").unwrap_err();
        assert!(err.message().contains("Unrecognized DSN scheme"));
    }

    #[test]
    fn empty_dsn_fails() {
        let err = parse_dsn("").unwrap_err();
        assert!(err.message().contains("Unrecognized DSN scheme"));
    }

    #[test]
    fn no_scheme_fails() {
        let err = parse_dsn("localhost:5432/mydb").unwrap_err();
        assert!(err.message().contains("Unrecognized DSN scheme"));
    }

    fn password_of(dsn: &str) -> Option<String> {
        parse_dsn(dsn).unwrap().password
    }

    #[test]
    fn percent_encoding_is_decoded_as_utf8_in_either_case() {
        for (written, meant) in [
            ("p%C3%A9ss", "p\u{e9}ss"),
            ("p%c3%a9ss", "p\u{e9}ss"),
            ("p\u{e9}ss", "p\u{e9}ss"),
            ("%6A%4f%2F", "jO/"),
            ("a%4", "a%4"),
            ("%zz%", "%zz%"),
        ] {
            let password = password_of(&format!("postgres://u:{written}@h/d"));
            assert_eq!(password.as_deref(), Some(meant), "{written}");
        }
    }

    #[test]
    fn percent_encoding_that_is_not_utf8_is_refused_without_repeating_it() {
        let message = parse_dsn("postgres://u:secret%FF@h/d").unwrap_err().message();
        assert!(message.contains("UTF-8") && !message.contains("secret"), "{message}");
    }

    #[test]
    fn an_ipv6_host_keeps_its_port() {
        let config = parse_dsn("postgres://u:p@[::1]:6543/d").unwrap();
        assert_eq!((config.host.as_deref(), config.port), (Some("::1"), Some(6543)));
        assert_eq!(parse_dsn("postgres://u:p@[::1]/d").unwrap().port, Some(5432));
    }
}
