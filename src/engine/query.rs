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

/// Collects rows until a limit is reached, so an engine knows when to stop reading.
#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "duckdb",
    feature = "clickhouse"
))]
pub struct Page {
    pub rows: Vec<Vec<serde_json::Value>>,
    max_rows: Option<usize>,
    budget: ByteBudget,
    truncated: bool,
}

#[cfg(any(
    feature = "sqlite",
    feature = "postgres",
    feature = "mysql",
    feature = "duckdb",
    feature = "clickhouse"
))]
impl Page {
    pub const fn new(caps: &Capabilities) -> Self {
        let budget = ByteBudget::new(caps.max_bytes);
        Self { rows: Vec::new(), max_rows: caps.max_rows, budget, truncated: false }
    }

    /// `false` once no more rows are needed. The row that breaks the byte budget is kept for
    /// [`apply_byte_budget`] to find; one past `max_rows` is not.
    pub fn push(&mut self, row: Vec<serde_json::Value>) -> bool {
        if self.max_rows.is_some_and(|max| self.rows.len() >= max) {
            self.truncated = true;
            return false;
        }
        self.truncated = !self.budget.spend(&row);
        self.rows.push(row);
        !self.truncated
    }

    /// How many rows to read next when a byte budget decides where to stop: as many as still fit
    /// if they are the size of the rows so far, and at most four times as many as those. The
    /// first row is read alone, because nothing is known about its size.
    pub fn next_batch(&self) -> Option<usize> {
        let left = self.budget.max?.saturating_sub(self.budget.spent);
        let rows = self.rows.len();
        let fitting = left.saturating_mul(rows).checked_div(self.budget.spent).unwrap_or(0);
        Some(fitting.min(rows.saturating_mul(4)).max(1))
    }

    pub fn into_result(self, columns: Vec<String>) -> QueryResult {
        let Self { rows, truncated: rows_truncated, .. } = self;
        QueryResult { columns, rows, rows_truncated, ..QueryResult::default() }
    }
}

/// The serialized bytes that rows take, and how many they may take.
struct ByteBudget {
    max: Option<usize>,
    spent: usize,
}

impl ByteBudget {
    const fn new(max: Option<usize>) -> Self {
        Self { max, spent: 0 }
    }

    /// `false` when `row` no longer fits.
    fn spend(&mut self, row: &[serde_json::Value]) -> bool {
        let Some(max) = self.max else { return true };
        let size = serde_json::to_string(row).map_or(usize::MAX, |json| json.len());
        self.spent = self.spent.saturating_add(size);
        self.spent <= max
    }
}

/// Drop trailing rows so the serialized rows fit in `max_bytes`, and mark the result truncated.
pub fn apply_byte_budget(result: &mut QueryResult, max_bytes: usize) {
    let mut budget = ByteBudget::new(Some(max_bytes));
    let fitting = result.rows.iter().take_while(|row| budget.spend(row)).count();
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

#[cfg(all(
    test,
    any(
        feature = "sqlite",
        feature = "postgres",
        feature = "mysql",
        feature = "duckdb",
        feature = "clickhouse"
    )
))]
mod tests {
    use super::*;
    use serde_json::json;

    /// Push `[0]`, `[1]`, ... (3 bytes each) until the page has enough.
    fn read(max_rows: Option<usize>, max_bytes: Option<usize>, available: i32) -> (Page, i32) {
        let mut page = Page::new(&Capabilities { max_rows, max_bytes, ..Capabilities::default() });
        let mut read = 0;
        while read < available {
            read += 1;
            if !page.push(vec![json!(read - 1)]) {
                break;
            }
        }
        (page, read)
    }

    /// Each row takes 3 bytes.
    #[test]
    fn a_batch_follows_the_size_of_the_rows_and_the_budget_left() {
        for (max_bytes, rows_read, batch) in [
            (None, 9, None),
            (Some(0), 0, Some(1)),
            (Some(3000), 0, Some(1)),
            (Some(3000), 1, Some(4)),
            (Some(3000), 5, Some(20)),
            (Some(36), 5, Some(7)),
            (Some(17), 5, Some(1)),
            (Some(usize::MAX), 5, Some(20)),
        ] {
            let (page, _) = read(None, max_bytes, rows_read);
            assert_eq!(page.next_batch(), batch, "{max_bytes:?} after {rows_read} rows");
        }
    }

    #[test]
    fn a_page_stops_reading_one_row_past_a_limit() {
        for (max_rows, max_bytes, rows, read_rows, truncated, by_bytes) in [
            (None, None, 9, 9, false, false),
            (Some(9), None, 9, 9, false, false),
            (Some(2), None, 2, 3, true, false),
            (Some(0), None, 0, 1, true, false),
            (None, Some(6), 2, 3, true, true),
            (None, Some(8), 2, 3, true, true),
            (None, Some(0), 0, 1, true, true),
            (None, Some(27), 9, 9, false, false),
            (Some(2), Some(6), 2, 3, true, false),
            (Some(3), Some(6), 2, 3, true, true),
        ] {
            let case = format!("max_rows {max_rows:?}, max_bytes {max_bytes:?}");
            let (page, read) = read(max_rows, max_bytes, 9);
            let mut result = page.into_result(vec!["n".to_string()]);
            if let Some(max_bytes) = max_bytes {
                apply_byte_budget(&mut result, max_bytes);
            }
            assert_eq!(result.rows.len(), rows, "{case}");
            assert_eq!(read, read_rows, "{case}");
            assert_eq!(result.rows_truncated, truncated, "{case}");
            assert_eq!(result.truncated_by.is_some(), by_bytes, "{case}");
        }
    }
}
