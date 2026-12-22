//! `EXPLAIN QUERY PLAN` normalized into [`ExplainPlanNode`].

use rusqlite::Connection;
use std::collections::BTreeMap;

use super::sql;
use crate::engine::ExplainPlanNode;
use crate::error::{PlenumError, Result};

type ChildrenByParent = BTreeMap<i64, Vec<(i64, String)>>;

const ROOT_ID: i64 = 0;

pub(super) fn structured_plan(conn: &Connection, statement: &str) -> Result<ExplainPlanNode> {
    let steps = read_steps(conn, &sql::explain_query_plan(statement)).map_err(|e| {
        PlenumError::query_failed(format!("Failed to execute EXPLAIN QUERY PLAN: {e}"))
    })?;
    Ok(build_node("QUERY PLAN".to_string(), ROOT_ID, &steps))
}

fn read_steps(conn: &Connection, explain: &str) -> rusqlite::Result<ChildrenByParent> {
    let mut stmt = conn.prepare(explain)?;
    let mut rows = stmt.query([])?;
    let mut steps = ChildrenByParent::new();
    while let Some(row) = rows.next()? {
        steps.entry(row.get(1)?).or_default().push((row.get(0)?, row.get(3)?));
    }
    Ok(steps)
}

fn build_node(node_type: String, id: i64, steps: &ChildrenByParent) -> ExplainPlanNode {
    let children = steps.get(&id).map_or(&[][..], Vec::as_slice);
    ExplainPlanNode {
        node_type,
        relation: None,
        estimated_rows: None,
        estimated_cost: None,
        children: children
            .iter()
            .map(|(child, detail)| build_node(detail.clone(), *child, steps))
            .collect(),
    }
}
