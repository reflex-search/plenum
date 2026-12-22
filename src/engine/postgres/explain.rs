//! Structured `EXPLAIN`.

use serde_json::Value;
use tokio_postgres::Client;

use super::error::{describe, query_error};
use super::sql;
use crate::engine::ExplainPlanNode;
use crate::error::{PlenumError, Result};

pub(super) async fn structured(client: &Client, statement: &str) -> Result<ExplainPlanNode> {
    let rows = client
        .query(&sql::explain_json(statement), &[])
        .await
        .map_err(|e| query_error("execute EXPLAIN (FORMAT JSON)", &e))?;
    let row = rows
        .first()
        .ok_or_else(|| PlenumError::query_failed("EXPLAIN (FORMAT JSON) returned no rows"))?;
    let output: Value = row.try_get(0).map_err(|e| {
        PlenumError::query_failed(format!("Failed to read EXPLAIN JSON column: {}", describe(&e)))
    })?;
    let plan = output.pointer("/0/Plan").ok_or_else(|| {
        PlenumError::query_failed(
            "Unexpected EXPLAIN JSON structure from PostgreSQL (missing Plan key)",
        )
    })?;
    Ok(normalize_plan_node(plan))
}

pub(super) fn normalize_plan_node(node: &Value) -> ExplainPlanNode {
    ExplainPlanNode {
        node_type: node.get("Node Type").and_then(Value::as_str).unwrap_or("unknown").to_string(),
        relation: node.get("Relation Name").and_then(Value::as_str).map(String::from),
        estimated_rows: node.get("Plan Rows").and_then(Value::as_f64),
        estimated_cost: node.get("Total Cost").and_then(Value::as_f64),
        children: node
            .get("Plans")
            .and_then(Value::as_array)
            .map(|plans| plans.iter().map(normalize_plan_node).collect())
            .unwrap_or_default(),
    }
}
