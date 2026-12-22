//! `EXPLAIN (FORMAT JSON)` normalized into [`ExplainPlanNode`].

use duckdb::Connection;
use serde_json::Value as Json;

use super::query::query_error;
use super::sql;
use crate::engine::ExplainPlanNode;
use crate::error::{PlenumError, Result};

pub(super) fn structured_plan(conn: &Connection, statement: &str) -> Result<ExplainPlanNode> {
    let text: String = conn
        .query_row(&sql::explain_json(statement), [], |row| row.get(1))
        .map_err(query_error("execute EXPLAIN (FORMAT JSON)"))?;
    let plan: Json = serde_json::from_str(&text).map_err(|e| {
        PlenumError::query_failed(format!("Failed to parse DuckDB EXPLAIN JSON: {e}"))
    })?;
    let roots = plan.as_array().map_or(std::slice::from_ref(&plan), Vec::as_slice);

    Ok(ExplainPlanNode {
        node_type: "QUERY PLAN".to_string(),
        relation: None,
        estimated_rows: None,
        estimated_cost: None,
        children: roots.iter().map(build_node).collect(),
    })
}

fn build_node(node: &Json) -> ExplainPlanNode {
    let info = &node["extra_info"];
    let cardinality = &info["Estimated Cardinality"];
    ExplainPlanNode {
        node_type: node["name"].as_str().unwrap_or("UNKNOWN").trim().to_string(),
        relation: info["Table"].as_str().map(|table| table.trim().to_string()),
        estimated_rows: cardinality
            .as_str()
            .map_or_else(|| cardinality.as_f64(), |text| text.trim().parse().ok()),
        estimated_cost: None,
        children: node["children"]
            .as_array()
            .map(|children| children.iter().map(build_node).collect())
            .unwrap_or_default(),
    }
}
