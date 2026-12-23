//! Structured `EXPLAIN`.

use std::time::Duration;

use serde_json::Value;

use super::connect::Session;
use super::error::query_error;
use super::sql;
use crate::engine::ExplainPlanNode;
use crate::error::{PlenumError, Result};

pub(super) async fn structured(
    session: &Session,
    statement: &str,
    params: &[(String, String)],
    limit: Option<Duration>,
) -> Result<ExplainPlanNode> {
    let mut rows = session
        .rows(&sql::explain_json(statement), params, limit)
        .await
        .map_err(|e| query_error(&e))?;
    let row = rows.next().await.map_err(|e| query_error(&e))?;
    let plan = match row.as_deref() {
        Some([Value::String(plan)]) => serde_json::from_str::<Value>(plan).ok(),
        _ => None,
    };
    plan.as_ref().and_then(|plan| plan.pointer("/0/Plan")).map(normalize).ok_or_else(|| {
        PlenumError::query_failed("Unexpected EXPLAIN json = 1 structure from ClickHouse")
    })
}

/// The server estimates neither rows nor cost for a plan. A step that reads names its table.
pub(super) fn normalize(node: &Value) -> ExplainPlanNode {
    let text = |key: &str| node.get(key).and_then(Value::as_str).map(String::from);
    let node_type = text("Node Type").unwrap_or_else(|| "unknown".to_string());
    ExplainPlanNode {
        relation: text("Description").filter(|_| node_type.starts_with("ReadFrom")),
        node_type,
        estimated_rows: None,
        estimated_cost: None,
        children: node
            .get("Plans")
            .and_then(Value::as_array)
            .map(|plans| plans.iter().map(normalize).collect())
            .unwrap_or_default(),
    }
}
