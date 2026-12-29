//! Plenum: a read-only database CLI and MCP server for AI agents.
//!
//! Layers, each importing only from those before it: [`error`] and [`output`], [`capability`],
//! [`engine`], [`config`], [`commands`], then the CLI (`main.rs`) and [`mcp`].

#![cfg_attr(
    test,
    allow(
        clippy::as_conversions,
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::unreachable,
        reason = "test code"
    )
)]

pub mod capability;
pub mod commands;
pub mod config;
pub mod engine;
pub mod error;
pub mod mcp;
pub mod output;

pub use capability::ReadOnlySql;
pub use config::{
    list_connections_raw, resolve_connection_in_project, save_connection_in_project,
    ConfigLocation, ConnectionRegistry, KeychainEntry, StoredConnection,
};
pub use engine::{
    apply_byte_budget, Capabilities, CheckConstraintInfo, ColumnChange, ColumnInfo,
    ConnectionConfig, ConnectionInfo, DatabaseEngine, DatabaseType, Deadline, DefinitionChange,
    ExplainFormat, ExplainPlanNode, ForeignKeyInfo, IndexInfo, IndexSummary, IntrospectResult,
    PrimaryKeyChange, QueryResult, SchemaDiff, SchemaInfo, TableDiff, TableInfo, TimeOnlyResult,
    ViewDiff, ViewInfo, WriteAccess,
};
pub use error::{PlenumError, Result};
pub use output::{
    ConnectSaveResult, ErrorEnvelope, ErrorInfo, McpServerConfig, McpStanza, Metadata,
    SuccessEnvelope, CONTRACT_VERSION,
};
