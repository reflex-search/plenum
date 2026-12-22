//! Structured `EXPLAIN`.

use mysql_async::Conn;
use serde_json::Value;

use super::query::{run_text, Outcome};
use super::sql;
use super::values::column;
use crate::engine::ExplainPlanNode;
use crate::error::{PlenumError, Result};

pub(super) async fn structured(conn: &mut Conn, statement: &str) -> Result<ExplainPlanNode> {
    let outcome =
        run_text(conn, &sql::explain_json(statement), "execute EXPLAIN FORMAT=JSON").await?;
    let Outcome::Rows(rows) = outcome else {
        return Err(PlenumError::query_failed("EXPLAIN FORMAT=JSON returned no rows"));
    };
    let row = rows
        .first()
        .ok_or_else(|| PlenumError::query_failed("EXPLAIN FORMAT=JSON returned no rows"))?;
    let plan: Value =
        serde_json::from_str(&column::<String>(row, 0, "EXPLAIN plan")?).map_err(|e| {
            PlenumError::query_failed(format!("Failed to parse EXPLAIN JSON from MySQL: {e}"))
        })?;
    let query_block = plan.get("query_block").ok_or_else(|| {
        PlenumError::query_failed("Unexpected MySQL EXPLAIN JSON structure (missing query_block)")
    })?;
    Ok(normalize_query_block(query_block))
}

pub(super) fn normalize_query_block(block: &Value) -> ExplainPlanNode {
    ExplainPlanNode {
        node_type: "query_block".to_string(),
        relation: None,
        estimated_rows: None,
        estimated_cost: cost(block, "query_cost"),
        children: children(block),
    }
}

fn children(block: &Value) -> Vec<ExplainPlanNode> {
    let list = |key: &str| block.get(key).and_then(Value::as_array).into_iter().flatten();

    let mut children: Vec<_> = block.get("table").map(normalize_table).into_iter().collect();
    children.extend(list("nested_loop").filter_map(|item| item.get("table")).map(normalize_table));
    for key in ["select_list_subqueries", "attached_subqueries", "grouping_operation"] {
        children.extend(
            list(key).filter_map(|item| item.get("query_block")).map(normalize_query_block),
        );
    }
    children
}

pub(super) fn normalize_table(table: &Value) -> ExplainPlanNode {
    ExplainPlanNode {
        node_type: table
            .get("access_type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        relation: table.get("table_name").and_then(Value::as_str).map(String::from),
        estimated_rows: table.get("rows_examined_per_scan").and_then(Value::as_f64),
        estimated_cost: cost(table, "read_cost"),
        children: Vec::new(),
    }
}

/// The server writes costs as strings.
fn cost(node: &Value, key: &str) -> Option<f64> {
    node.get("cost_info")?.get(key)?.as_str()?.parse().ok()
}
