//! The CLI's JSON output contract, and the only code that writes it to stdout.

use std::collections::BTreeMap;
use std::io::Write;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::PlenumError;

/// The current output contract version. Bump this on any breaking change to the JSON envelope schema.
pub const CONTRACT_VERSION: &str = "1";

/// Write one envelope to stdout as a line of JSON.
///
/// # Errors
/// When stdout cannot be written.
pub fn emit(envelope: &impl Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(envelope)?;
    line.push(b'\n');
    std::io::stdout().lock().write_all(&line)
}

/// Success envelope for operation results
///
/// Generic over the data type to support different operation return values.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SuccessEnvelope<T> {
    /// Always true for success envelopes
    pub ok: bool,

    /// Database engine used for this operation (postgres, mysql, sqlite)
    pub engine: String,

    /// Command that was executed (connect, introspect, query)
    pub command: String,

    /// Operation-specific data
    pub data: T,

    /// Execution metadata
    pub meta: Metadata,
}

impl<T> SuccessEnvelope<T> {
    /// Create a new success envelope
    pub fn new(
        engine: impl Into<String>,
        command: impl Into<String>,
        data: T,
        meta: Metadata,
    ) -> Self {
        Self { ok: true, engine: engine.into(), command: command.into(), data, meta }
    }
}

/// Error envelope for operation failures
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ErrorEnvelope {
    /// Always false for error envelopes
    pub ok: bool,

    /// Database engine (if applicable, empty string if not engine-specific)
    pub engine: String,

    /// Command that was attempted (connect, introspect, query)
    pub command: String,

    /// Error information
    pub error: ErrorInfo,

    /// Envelope metadata (includes `contract_version` for agent compatibility checks)
    pub meta: Metadata,
}

impl ErrorEnvelope {
    /// Create a new error envelope
    pub fn new(engine: impl Into<String>, command: impl Into<String>, error: ErrorInfo) -> Self {
        Self {
            ok: false,
            engine: engine.into(),
            command: command.into(),
            error,
            meta: Metadata::new(0),
        }
    }

    /// Create error envelope from `PlenumError`
    pub fn from_error(
        engine: impl Into<String>,
        command: impl Into<String>,
        err: &PlenumError,
    ) -> Self {
        Self::new(
            engine,
            command,
            ErrorInfo { code: err.error_code().to_string(), message: err.message() },
        )
    }
}

/// A single MCP server entry within an [`McpStanza`].
///
/// Mirrors the shape MCP hosts expect under `mcpServers.<name>`: an executable
/// plus the exact argv used to launch Plenum's MCP server for the saved connection.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct McpServerConfig {
    /// Executable to launch (always `"plenum"`).
    pub command: String,

    /// Arguments passed to the executable. Reflects the W1 launch flags
    /// (`mcp --project-path <path> --name <name>`) for the connection just saved.
    pub args: Vec<String>,
}

/// Ready-to-paste `mcpServers` configuration block emitted after `plenum connect`
/// saves a connection.
///
/// The agent operator can copy this verbatim into an MCP host config (e.g.
/// `claude_desktop_config.json`) to wire up the Plenum MCP server for the saved
/// connection without consulting setup documentation.
///
/// Only the connection's project path and name are encoded — never a credential
/// or secret. Indirect credential sources remain resolved at connection time by
/// the stored connection reference.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct McpStanza {
    /// Map of MCP server name to launch config. Always contains a single
    /// `"plenum"` entry.
    #[serde(rename = "mcpServers")]
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
}

impl McpStanza {
    /// Build the stanza for a connection that was just saved under
    /// `project_path` with the given `name`.
    ///
    /// The MCP server binds resolution explicitly to `--project-path`/`--name`
    /// (never inferring from cwd), so the emitted argv reproduces exactly that
    /// binding.
    #[must_use]
    pub fn for_saved_connection(project_path: &str, name: &str) -> Self {
        let server = McpServerConfig {
            command: "plenum".to_string(),
            args: vec![
                "mcp".to_string(),
                "--project-path".to_string(),
                project_path.to_string(),
                "--name".to_string(),
                name.to_string(),
            ],
        };
        let mut mcp_servers = BTreeMap::new();
        mcp_servers.insert("plenum".to_string(), server);
        Self { mcp_servers }
    }
}

/// Success `data` payload emitted by `plenum connect --save` after a connection
/// is persisted.
///
/// Typing this envelope — rather than assembling it inline via
/// `serde_json::json!` at the call site — keeps the emitted shape, including the
/// nested [`McpStanza`], under `generate-schemas` + `tests/schema_drift.rs`
/// coverage so the stanza cannot drift without a failing test.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ConnectSaveResult {
    /// Name the connection was saved under.
    pub connection_name: String,

    /// Database engine of the saved connection (postgres, mysql, sqlite).
    pub engine: String,

    /// Where the connection was persisted: `"local"` or `"global"`.
    pub saved_to: String,

    /// Human-readable confirmation message.
    pub message: String,

    /// Ready-to-paste MCP server stanza for the saved connection.
    pub mcp_stanza: McpStanza,

    /// Always true. With `location` and `name`, the spelling the MCP connect tool has used.
    pub saved: bool,

    /// Same as `saved_to`.
    pub location: String,

    /// Same as `connection_name`.
    pub name: String,

    /// Project the connection was saved for.
    pub project_path: String,

    /// Where the password comes from: `password_env`, `password_command`, `keychain`, `password`
    /// (stored inline), or `none`.
    pub credential_source: String,

    /// Whether the password is stored as a reference rather than inline.
    pub has_reference: bool,
}

/// Error information structure
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ErrorInfo {
    /// Stable error code (e.g., "`CAPABILITY_VIOLATION`", "`CONNECTION_FAILED`")
    pub code: String,

    /// Human-readable error message (agent-appropriate, no sensitive data)
    pub message: String,
}

impl ErrorInfo {
    /// Create a new error info
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
}

/// Execution metadata included in all responses
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Metadata {
    /// Output contract version — agents use this to guard against silent breaking changes
    #[schemars(with = "String")]
    pub contract_version: &'static str,

    /// Execution time in milliseconds
    pub execution_ms: u64,

    /// Number of rows returned (for query results, None for other operations)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows_returned: Option<usize>,

    /// Whether the result set was capped by `max_rows` (query results only)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows_truncated: Option<bool>,

    /// Whether more rows are available beyond this page (query results only)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,

    /// Offset to pass as --offset for the next page (present only when `has_more` is true)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,

    /// Why the result was truncated: "bytes" when `max_bytes` triggered the cut;
    /// absent for row-count truncation or when rows are not truncated
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated_by: Option<String>,
}

impl Metadata {
    /// Create new metadata with just execution time
    #[must_use]
    pub const fn new(execution_ms: u64) -> Self {
        Self {
            contract_version: CONTRACT_VERSION,
            execution_ms,
            rows_returned: None,
            rows_truncated: None,
            has_more: None,
            next_offset: None,
            truncated_by: None,
        }
    }

    /// Create new metadata with execution time and row count (non-query operations)
    #[must_use]
    pub const fn with_rows(execution_ms: u64, rows_returned: usize) -> Self {
        Self {
            contract_version: CONTRACT_VERSION,
            execution_ms,
            rows_returned: Some(rows_returned),
            rows_truncated: None,
            has_more: None,
            next_offset: None,
            truncated_by: None,
        }
    }

    /// Create metadata for query results with truncation signalling and pagination info.
    ///
    /// Pass `truncated_by: Some("bytes".to_string())` when `max_bytes` triggered the cut;
    /// pass `None` for row-count truncation or no truncation.
    #[must_use]
    pub fn with_query(
        execution_ms: u64,
        rows_returned: usize,
        truncated: bool,
        offset: usize,
        truncated_by: Option<String>,
    ) -> Self {
        let next_offset = if truncated { Some(offset + rows_returned) } else { None };
        Self {
            contract_version: CONTRACT_VERSION,
            execution_ms,
            rows_returned: Some(rows_returned),
            rows_truncated: Some(truncated),
            has_more: Some(truncated),
            next_offset,
            truncated_by: if truncated { truncated_by } else { None },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json;

    #[test]
    fn test_success_envelope_serialization() {
        let envelope = SuccessEnvelope::new(
            "postgres",
            "query",
            serde_json::json!({"result": "test"}),
            Metadata::with_rows(42, 10),
        );

        let json = serde_json::to_string(&envelope).unwrap();
        assert!(json.contains(r#""ok":true"#));
        assert!(json.contains(r#""engine":"postgres"#));
        assert!(json.contains(r#""command":"query"#));
        assert!(json.contains(r#""execution_ms":42"#));
        assert!(json.contains(r#""rows_returned":10"#));
        assert!(json.contains(r#""contract_version":"1""#));
    }

    #[test]
    fn test_error_envelope_serialization() {
        let envelope = ErrorEnvelope::new(
            "mysql",
            "connect",
            ErrorInfo::new("CONNECTION_FAILED", "Could not connect to database"),
        );

        let json = serde_json::to_string(&envelope).unwrap();
        assert!(json.contains(r#""ok":false"#));
        assert!(json.contains(r#""engine":"mysql"#));
        assert!(json.contains(r#""command":"connect"#));
        assert!(json.contains(r#""code":"CONNECTION_FAILED"#));
        assert!(json.contains(r#""message":"Could not connect to database"#));
        assert!(json.contains(r#""contract_version":"1""#));
    }

    #[test]
    fn test_error_envelope_from_plenum_error() {
        let err = PlenumError::capability_violation("DDL operations not allowed");
        let envelope = ErrorEnvelope::from_error("sqlite", "query", &err);

        assert!(!envelope.ok);
        assert_eq!(envelope.engine, "sqlite");
        assert_eq!(envelope.command, "query");
        assert_eq!(envelope.error.code, "CAPABILITY_VIOLATION");
        assert!(envelope.error.message.contains("DDL operations not allowed"));
        assert_eq!(envelope.meta.contract_version, "1");
    }

    #[test]
    fn test_metadata_without_rows() {
        let meta = Metadata::new(100);
        let json = serde_json::to_string(&meta).unwrap();

        assert!(json.contains(r#""execution_ms":100"#));
        assert!(json.contains(r#""contract_version":"1""#));
        assert!(!json.contains("rows_returned"));
    }

    #[test]
    fn test_metadata_with_rows() {
        let meta = Metadata::with_rows(100, 50);
        let json = serde_json::to_string(&meta).unwrap();

        assert!(json.contains(r#""execution_ms":100"#));
        assert!(json.contains(r#""rows_returned":50"#));
    }

    #[test]
    fn test_success_envelope_ok_always_true() {
        let envelope = SuccessEnvelope::new(
            "postgres",
            "introspect",
            serde_json::json!({}),
            Metadata::new(10),
        );
        assert!(envelope.ok);
    }

    #[test]
    fn test_error_envelope_ok_always_false() {
        let envelope =
            ErrorEnvelope::new("mysql", "query", ErrorInfo::new("QUERY_FAILED", "Syntax error"));
        assert!(!envelope.ok);
    }

    #[test]
    fn test_mcp_stanza_shape_reflects_project_path_and_name() {
        let stanza = McpStanza::for_saved_connection("/home/user/project1", "staging");
        let json = serde_json::to_value(&stanza).unwrap();
        let server = &json["mcpServers"]["plenum"];
        assert_eq!(server["command"], "plenum");
        assert_eq!(
            server["args"],
            serde_json::json!([
                "mcp",
                "--project-path",
                "/home/user/project1",
                "--name",
                "staging"
            ])
        );
    }

    #[test]
    fn test_mcp_stanza_encodes_only_path_and_name_no_secret() {
        let stanza = McpStanza::for_saved_connection("/tmp/proj", "prod");
        let json = serde_json::to_string(&stanza).unwrap();
        assert!(!json.contains("password"));
        assert!(!json.contains("dsn"));
        assert_eq!(stanza.mcp_servers.len(), 1);
        assert!(stanza.mcp_servers.contains_key("plenum"));
    }

    #[test]
    fn test_connect_save_result_shape() {
        let data = ConnectSaveResult {
            connection_name: "staging".to_string(),
            engine: "postgres".to_string(),
            saved_to: "local".to_string(),
            message: "Connection 'staging' saved successfully".to_string(),
            mcp_stanza: McpStanza::for_saved_connection("/home/user/project1", "staging"),
            saved: true,
            location: "local".to_string(),
            name: "staging".to_string(),
            project_path: "/home/user/project1".to_string(),
            credential_source: "keychain".to_string(),
            has_reference: true,
        };
        let json = serde_json::to_value(&data).unwrap();

        assert_eq!(json["connection_name"], "staging");
        assert_eq!(json["engine"], "postgres");
        assert_eq!(json["saved_to"], "local");
        assert_eq!(json["message"], "Connection 'staging' saved successfully");
        assert_eq!(json["mcp_stanza"]["mcpServers"]["plenum"]["command"], "plenum");
        assert!(!json.to_string().contains("password"));
    }

    #[test]
    fn test_contract_version_constant() {
        assert_eq!(CONTRACT_VERSION, "1");
        let meta = Metadata::new(0);
        assert_eq!(meta.contract_version, CONTRACT_VERSION);
    }
}
