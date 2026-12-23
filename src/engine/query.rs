//! What a query is limited to and what it returns.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// EXPLAIN output format for the `query` command
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExplainFormat {
    /// Return raw engine rows (default)
    #[default]
    Native,
    /// Return a normalized, engine-stable plan tree in `data.plan`
    Structured,
}

/// Normalized EXPLAIN plan node — engine-stable shape agents can reason about
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExplainPlanNode {
    /// Engine-specific operation label (e.g. "Seq Scan", "Hash Join", "SCAN TABLE")
    pub node_type: String,
    /// Table or relation name; `null` when the node does not reference one
    pub relation: Option<String>,
    /// Planner's estimated row count; `null` when the engine does not supply it
    pub estimated_rows: Option<f64>,
    /// Planner's estimated cost (engine-specific units); `null` when not available
    pub estimated_cost: Option<f64>,
    /// Child plan nodes (empty for leaf nodes)
    pub children: Vec<Self>,
}

/// Query execution capabilities
///
/// Limits on read queries; nothing here can permit a write.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Capabilities {
    /// Maximum number of rows to return (enforced by engine)
    /// None means no limit
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<usize>,

    /// Maximum serialized byte size of the rows array in the response.
    /// Truncation occurs at row boundaries; sets `truncated_by="bytes`" when triggered.
    /// None means no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,

    /// Query timeout in milliseconds
    /// None means no timeout
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,

    /// Number of rows to skip before collecting results (for pagination)
    /// None means start from the first row
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,

    /// EXPLAIN output format; `None` means `Native`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain_format: Option<ExplainFormat>,
}

impl Capabilities {
    /// Create new capabilities with optional constraints
    #[must_use]
    pub const fn new(max_rows: Option<usize>, timeout_ms: Option<u64>) -> Self {
        Self { max_rows, max_bytes: None, timeout_ms, offset: None, explain_format: None }
    }
}

/// Query execution result
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct QueryResult {
    /// Column names in result set
    pub columns: Vec<String>,

    /// Result rows (each row is an array of values in column order)
    pub rows: Vec<Vec<serde_json::Value>>,

    /// Number of rows affected (for INSERT/UPDATE/DELETE)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows_affected: Option<u64>,

    /// Query execution time in milliseconds
    pub execution_ms: u64,

    /// Whether the result was truncated (by `max_rows` or `max_bytes`); present in output when true
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rows_truncated: bool,

    /// Why the result was truncated: "rows" (`max_rows`) or "bytes" (`max_bytes`); absent when not truncated
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated_by: Option<String>,

    /// Normalized EXPLAIN plan; populated only when `--explain-format structured` is used
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<ExplainPlanNode>,
}

/// Drop trailing rows so the serialized rows fit in `max_bytes`, and mark the result truncated.
pub fn apply_byte_budget(result: &mut QueryResult, max_bytes: usize) {
    let mut used: usize = 0;
    let fitting = result
        .rows
        .iter()
        .take_while(|row| {
            let size = serde_json::to_string(row).map_or(usize::MAX, |json| json.len());
            used = used.saturating_add(size);
            used <= max_bytes
        })
        .count();
    if fitting < result.rows.len() {
        result.rows.truncate(fitting);
        result.rows_truncated = true;
        result.truncated_by = Some("bytes".to_string());
    }
}

/// Time-only query result (for benchmarking without token consumption)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeOnlyResult {
    /// Query execution time in milliseconds
    pub execution_ms: u64,

    /// Number of rows that matched the query, up to its limits
    pub rows_matched: usize,

    /// Whether a limit cut the rows, so more matched than were counted; present when true
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rows_truncated: bool,
}
