//! Structural diff of two schemas, computed from ordinary introspection of each side.

use std::collections::BTreeMap;

use crate::engine::{
    ColumnChange, ColumnInfo, ConnectionConfig, Deadline, DefinitionChange, IntrospectOperation,
    IntrospectResult, PrimaryKeyChange, SchemaDiff, TableDiff, TableInfo, ViewDiff, ViewInfo,
};
use crate::error::{PlenumError, Result};

async fn describe(
    config: &ConnectionConfig,
    database: Option<&str>,
    schema: Option<&str>,
    deadline: Deadline,
) -> Result<(Vec<TableInfo>, Vec<ViewInfo>)> {
    let operation = IntrospectOperation::DescribeSchema;
    match crate::engine::introspect(config, &operation, database, schema, deadline).await? {
        IntrospectResult::SchemaDetails { tables, views } => Ok((tables, views)),
        _ => Err(PlenumError::engine_error(
            config.engine.as_str(),
            "DescribeSchema returned unexpected result type",
        )),
    }
}

/// "Added" means present in `target` but not `base`. Every array is sorted by name.
pub(super) async fn compute_schema_diff(
    base: &ConnectionConfig,
    target: &ConnectionConfig,
    database: Option<&str>,
    schema: Option<&str>,
    deadline: Deadline,
) -> Result<SchemaDiff> {
    let (base_tables, base_views) = describe(base, database, schema, deadline).await?;
    let (target_tables, target_views) = describe(target, database, schema, deadline).await?;

    let (tables_added, tables_removed, tables_changed) = diff_tables(&base_tables, &target_tables);
    let (views_added, views_removed, views_changed) = diff_views(&base_views, &target_views);

    Ok(SchemaDiff {
        tables_added,
        tables_removed,
        tables_changed,
        views_added,
        views_removed,
        views_changed,
    })
}

fn diff_tables(
    base: &[TableInfo],
    target: &[TableInfo],
) -> (Vec<String>, Vec<String>, Vec<TableDiff>) {
    let base_map: BTreeMap<&str, &TableInfo> = base.iter().map(|t| (t.name.as_str(), t)).collect();
    let target_map: BTreeMap<&str, &TableInfo> =
        target.iter().map(|t| (t.name.as_str(), t)).collect();

    let mut added: Vec<String> = target_map
        .keys()
        .filter(|k| !base_map.contains_key(*k))
        .map(|k| (*k).to_string())
        .collect();

    let mut removed: Vec<String> = base_map
        .keys()
        .filter(|k| !target_map.contains_key(*k))
        .map(|k| (*k).to_string())
        .collect();

    let mut changed: Vec<TableDiff> = base_map
        .iter()
        .filter_map(|(name, base_t)| {
            target_map.get(name).and_then(|target_t| {
                let d = diff_single_table(base_t, target_t);
                if table_diff_is_nonempty(&d) {
                    Some(d)
                } else {
                    None
                }
            })
        })
        .collect();

    added.sort();
    removed.sort();
    changed.sort_by(|a, b| a.name.cmp(&b.name));

    (added, removed, changed)
}

fn table_diff_is_nonempty(d: &TableDiff) -> bool {
    !d.columns_added.is_empty()
        || !d.columns_removed.is_empty()
        || !d.columns_changed.is_empty()
        || d.primary_key_changed.is_some()
        || !d.indexes_added.is_empty()
        || !d.indexes_removed.is_empty()
        || !d.foreign_keys_added.is_empty()
        || !d.foreign_keys_removed.is_empty()
        || !d.check_constraints_added.is_empty()
        || !d.check_constraints_removed.is_empty()
        || d.incomplete
}

fn diff_single_table(base: &TableInfo, target: &TableInfo) -> TableDiff {
    let (columns_added, columns_removed, columns_changed) =
        diff_columns(&base.columns, &target.columns);
    let primary_key_changed =
        diff_primary_key(base.primary_key.as_deref(), target.primary_key.as_deref());
    let (indexes_added, indexes_removed) =
        added_and_removed(&base.indexes, &target.indexes, |index| &index.name);
    let (foreign_keys_added, foreign_keys_removed) =
        added_and_removed(&base.foreign_keys, &target.foreign_keys, |key| &key.name);
    let (check_constraints_added, check_constraints_removed) =
        added_and_removed(&base.check_constraints, &target.check_constraints, |check| &check.name);

    TableDiff {
        name: base.name.clone(),
        columns_added,
        columns_removed,
        columns_changed,
        primary_key_changed,
        indexes_added,
        indexes_removed,
        foreign_keys_added,
        foreign_keys_removed,
        check_constraints_added,
        check_constraints_removed,
        incomplete: base.incomplete || target.incomplete,
    }
}

fn diff_columns(
    base: &[ColumnInfo],
    target: &[ColumnInfo],
) -> (Vec<ColumnInfo>, Vec<ColumnInfo>, Vec<ColumnChange>) {
    let base_map: BTreeMap<&str, &ColumnInfo> = base.iter().map(|c| (c.name.as_str(), c)).collect();
    let target_map: BTreeMap<&str, &ColumnInfo> =
        target.iter().map(|c| (c.name.as_str(), c)).collect();

    let mut added: Vec<ColumnInfo> = target_map
        .values()
        .filter(|c| !base_map.contains_key(c.name.as_str()))
        .map(|c| (*c).clone())
        .collect();

    let mut removed: Vec<ColumnInfo> = base_map
        .values()
        .filter(|c| !target_map.contains_key(c.name.as_str()))
        .map(|c| (*c).clone())
        .collect();

    let mut changed: Vec<ColumnChange> = base_map
        .iter()
        .filter_map(|(name, base_c)| {
            target_map.get(name).and_then(|target_c| {
                (base_c != target_c).then(|| ColumnChange {
                    name: (*name).to_string(),
                    from: (*base_c).clone(),
                    to: (*target_c).clone(),
                })
            })
        })
        .collect();

    added.sort_by(|a, b| a.name.cmp(&b.name));
    removed.sort_by(|a, b| a.name.cmp(&b.name));
    changed.sort_by(|a, b| a.name.cmp(&b.name));

    (added, removed, changed)
}

fn diff_primary_key(
    base: Option<&[String]>,
    target: Option<&[String]>,
) -> Option<PrimaryKeyChange> {
    if base == target {
        return None;
    }
    Some(PrimaryKeyChange {
        from: base.map(<[String]>::to_vec),
        to: target.map(<[String]>::to_vec),
    })
}

/// Items that only `target` has, and items that only `base` has. A changed item is in both.
fn added_and_removed<T: Clone + PartialEq>(
    base: &[T],
    target: &[T],
    name: fn(&T) -> &str,
) -> (Vec<T>, Vec<T>) {
    let missing_from = |other: &[T], items: &[T]| {
        let mut missing: Vec<T> =
            items.iter().filter(|item| !other.contains(item)).cloned().collect();
        missing.sort_by(|a, b| name(a).cmp(name(b)));
        missing
    };
    (missing_from(base, target), missing_from(target, base))
}

fn diff_views(base: &[ViewInfo], target: &[ViewInfo]) -> (Vec<String>, Vec<String>, Vec<ViewDiff>) {
    let base_map: BTreeMap<&str, &ViewInfo> = base.iter().map(|v| (v.name.as_str(), v)).collect();
    let target_map: BTreeMap<&str, &ViewInfo> =
        target.iter().map(|v| (v.name.as_str(), v)).collect();

    let mut added: Vec<String> = target_map
        .keys()
        .filter(|k| !base_map.contains_key(*k))
        .map(|k| (*k).to_string())
        .collect();

    let mut removed: Vec<String> = base_map
        .keys()
        .filter(|k| !target_map.contains_key(*k))
        .map(|k| (*k).to_string())
        .collect();

    let mut changed: Vec<ViewDiff> = base_map
        .iter()
        .filter_map(|(name, base_v)| {
            target_map.get(name).and_then(|target_v| {
                let d = diff_single_view(base_v, target_v);
                if view_diff_is_nonempty(&d) {
                    Some(d)
                } else {
                    None
                }
            })
        })
        .collect();

    added.sort();
    removed.sort();
    changed.sort_by(|a, b| a.name.cmp(&b.name));

    (added, removed, changed)
}

fn view_diff_is_nonempty(d: &ViewDiff) -> bool {
    d.definition_changed.is_some()
        || d.materialized_changed.is_some()
        || d.incomplete
        || !d.columns_added.is_empty()
        || !d.columns_removed.is_empty()
        || !d.columns_changed.is_empty()
}

fn diff_single_view(base: &ViewInfo, target: &ViewInfo) -> ViewDiff {
    let definition_changed = if base.definition == target.definition {
        None
    } else {
        Some(DefinitionChange { from: base.definition.clone(), to: target.definition.clone() })
    };

    let (columns_added, columns_removed, columns_changed) =
        diff_columns(&base.columns, &target.columns);

    ViewDiff {
        name: base.name.clone(),
        definition_changed,
        materialized_changed: (base.materialized != target.materialized)
            .then_some(target.materialized),
        columns_added,
        columns_removed,
        columns_changed,
        incomplete: base.incomplete || target.incomplete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{CheckConstraintInfo, ForeignKeyInfo, IndexInfo};

    fn make_col(name: &str, data_type: &str, nullable: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.to_string(),
            data_type: data_type.to_string(),
            enum_values: None,
            nullable,
            default: None,
            generated: None,
            comment: None,
        }
    }

    fn make_table(name: &str, cols: Vec<ColumnInfo>) -> TableInfo {
        TableInfo {
            name: name.to_string(),
            schema: None,
            columns: cols,
            primary_key: None,
            foreign_keys: vec![],
            indexes: vec![],
            check_constraints: vec![],
            comment: None,
            row_estimate: None,
            incomplete: false,
        }
    }

    fn make_view(name: &str, definition: Option<&str>, cols: Vec<ColumnInfo>) -> ViewInfo {
        ViewInfo {
            name: name.to_string(),
            schema: None,
            definition: definition.map(str::to_string),
            materialized: false,
            columns: cols,
            incomplete: false,
        }
    }

    #[test]
    fn test_identical_tables_produce_empty_diff() {
        let tables = vec![make_table("users", vec![make_col("id", "int", false)])];
        let (added, removed, changed) = diff_tables(&tables, &tables);
        assert_eq!(added, Vec::<String>::new());
        assert_eq!(removed, Vec::<String>::new());
        assert!(changed.is_empty());
    }

    #[test]
    fn test_table_added_in_target() {
        let base = vec![make_table("users", vec![make_col("id", "int", false)])];
        let target = vec![
            make_table("users", vec![make_col("id", "int", false)]),
            make_table("orders", vec![make_col("id", "int", false)]),
        ];
        let (added, removed, _) = diff_tables(&base, &target);
        assert_eq!(added, vec!["orders"]);
        assert_eq!(removed, Vec::<String>::new());
    }

    #[test]
    fn test_table_removed_from_target() {
        let base = vec![
            make_table("users", vec![make_col("id", "int", false)]),
            make_table("orders", vec![make_col("id", "int", false)]),
        ];
        let target = vec![make_table("users", vec![make_col("id", "int", false)])];
        let (added, removed, _) = diff_tables(&base, &target);
        assert_eq!(added, Vec::<String>::new());
        assert_eq!(removed, vec!["orders"]);
    }

    #[test]
    fn test_column_type_change() {
        let base = vec![make_table("users", vec![make_col("id", "int", false)])];
        let target = vec![make_table("users", vec![make_col("id", "bigint", false)])];
        let (_, _, changed) = diff_tables(&base, &target);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].name, "users");
        assert_eq!(changed[0].columns_changed.len(), 1);
        assert_eq!(changed[0].columns_changed[0].from.data_type, "int");
        assert_eq!(changed[0].columns_changed[0].to.data_type, "bigint");
    }

    #[test]
    fn test_column_nullability_change() {
        let base = vec![make_table("t", vec![make_col("name", "text", false)])];
        let target = vec![make_table("t", vec![make_col("name", "text", true)])];
        let (_, _, changed) = diff_tables(&base, &target);
        assert!(!changed[0].columns_changed[0].from.nullable);
        assert!(changed[0].columns_changed[0].to.nullable);
    }

    #[test]
    fn test_column_added() {
        let base = vec![make_table("users", vec![make_col("id", "int", false)])];
        let target = vec![make_table(
            "users",
            vec![make_col("id", "int", false), make_col("email", "varchar(255)", true)],
        )];
        let (_, _, changed) = diff_tables(&base, &target);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].columns_added.len(), 1);
        assert_eq!(changed[0].columns_added[0].name, "email");
        assert_eq!(changed[0].columns_removed.len(), 0);
    }

    #[test]
    fn test_column_removed() {
        let base = vec![make_table(
            "users",
            vec![make_col("id", "int", false), make_col("email", "varchar(255)", true)],
        )];
        let target = vec![make_table("users", vec![make_col("id", "int", false)])];
        let (_, _, changed) = diff_tables(&base, &target);
        assert_eq!(changed[0].columns_removed.len(), 1);
        assert_eq!(changed[0].columns_removed[0].name, "email");
    }

    #[test]
    fn test_primary_key_change() {
        let mut base_t = make_table("users", vec![make_col("id", "int", false)]);
        base_t.primary_key = Some(vec!["id".to_string()]);
        let mut target_t = make_table("users", vec![make_col("id", "int", false)]);
        target_t.primary_key = Some(vec!["id".to_string(), "tenant_id".to_string()]);

        let d = diff_single_table(&base_t, &target_t);
        assert!(d.primary_key_changed.is_some());
        let pk = d.primary_key_changed.unwrap();
        assert_eq!(pk.from, Some(vec!["id".to_string()]));
        assert_eq!(pk.to, Some(vec!["id".to_string(), "tenant_id".to_string()]));
    }

    #[test]
    fn test_primary_key_unchanged_produces_no_change() {
        let mut base_t = make_table("users", vec![make_col("id", "int", false)]);
        base_t.primary_key = Some(vec!["id".to_string()]);
        let mut target_t = make_table("users", vec![make_col("id", "int", false)]);
        target_t.primary_key = Some(vec!["id".to_string()]);

        let d = diff_single_table(&base_t, &target_t);
        assert!(d.primary_key_changed.is_none());
        assert!(!table_diff_is_nonempty(&d));
    }

    #[test]
    fn test_index_added() {
        let idx = IndexInfo {
            name: "idx_email".to_string(),
            columns: vec!["email".to_string()],
            unique: true,
            partial: false,
            invalid: false,
        };
        let base = vec![make_table("users", vec![make_col("id", "int", false)])];
        let mut target_t = make_table("users", vec![make_col("id", "int", false)]);
        target_t.indexes = vec![idx];
        let target = vec![target_t];

        let (_, _, changed) = diff_tables(&base, &target);
        assert_eq!(changed[0].indexes_added.len(), 1);
        assert_eq!(changed[0].indexes_added[0].name, "idx_email");
    }

    #[test]
    fn test_foreign_key_removed() {
        let fk = ForeignKeyInfo {
            name: "fk_user".to_string(),
            columns: vec!["user_id".to_string()],
            referenced_schema: None,
            referenced_table: "users".to_string(),
            referenced_columns: vec!["id".to_string()],
        };
        let mut base_t = make_table("orders", vec![make_col("id", "int", false)]);
        base_t.foreign_keys = vec![fk];
        let target = vec![make_table("orders", vec![make_col("id", "int", false)])];
        let base = vec![base_t];

        let (_, _, changed) = diff_tables(&base, &target);
        assert_eq!(changed[0].foreign_keys_removed.len(), 1);
        assert_eq!(changed[0].foreign_keys_removed[0].name, "fk_user");
    }

    #[test]
    fn test_identical_views_produce_empty_diff() {
        let views =
            vec![make_view("v_active", Some("SELECT 1"), vec![make_col("id", "int", false)])];
        let (added, removed, changed) = diff_views(&views, &views);
        assert_eq!(added, Vec::<String>::new());
        assert_eq!(removed, Vec::<String>::new());
        assert!(changed.is_empty());
    }

    #[test]
    fn test_view_definition_change() {
        let base = vec![make_view(
            "v_users",
            Some("SELECT id FROM users"),
            vec![make_col("id", "int", false)],
        )];
        let target = vec![make_view(
            "v_users",
            Some("SELECT id, name FROM users"),
            vec![make_col("id", "int", false)],
        )];
        let (_, _, changed) = diff_views(&base, &target);
        assert_eq!(changed.len(), 1);
        let dc = changed[0].definition_changed.as_ref().unwrap();
        assert_eq!(dc.from.as_deref(), Some("SELECT id FROM users"));
        assert_eq!(dc.to.as_deref(), Some("SELECT id, name FROM users"));
    }

    #[test]
    fn test_stable_ordering_alphabetical() {
        let base_tables = vec![
            make_table("zebra", vec![make_col("id", "int", false)]),
            make_table("apple", vec![make_col("id", "int", false)]),
        ];
        let target_tables = vec![
            make_table("mango", vec![make_col("id", "int", false)]),
            make_table("apple", vec![make_col("id", "int", false)]),
        ];
        let (added, removed, _) = diff_tables(&base_tables, &target_tables);
        assert_eq!(added, vec!["mango"]);
        assert_eq!(removed, vec!["zebra"]);
    }

    #[test]
    fn test_schema_diff_empty_arrays_always_serialized() {
        let diff = SchemaDiff {
            tables_added: vec![],
            tables_removed: vec![],
            tables_changed: vec![],
            views_added: vec![],
            views_removed: vec![],
            views_changed: vec![],
        };
        let json = serde_json::to_string(&diff).unwrap();
        assert!(json.contains("\"tables_added\":[]"));
        assert!(json.contains("\"tables_removed\":[]"));
        assert!(json.contains("\"tables_changed\":[]"));
        assert!(json.contains("\"views_added\":[]"));
        assert!(json.contains("\"views_removed\":[]"));
        assert!(json.contains("\"views_changed\":[]"));
    }

    fn index(columns: &[&str], unique: bool) -> IndexInfo {
        let columns = columns.iter().map(ToString::to_string).collect();
        IndexInfo { name: "i".to_string(), columns, unique, partial: false, invalid: false }
    }

    fn foreign_key(referenced_table: &str) -> ForeignKeyInfo {
        ForeignKeyInfo {
            name: "f".to_string(),
            columns: vec!["a".to_string()],
            referenced_schema: None,
            referenced_table: referenced_table.to_string(),
            referenced_columns: vec!["id".to_string()],
        }
    }

    fn check(expression: &str) -> CheckConstraintInfo {
        CheckConstraintInfo { name: "c".to_string(), expression: expression.to_string() }
    }

    #[test]
    fn every_single_difference_marks_a_table_as_changed() {
        let base = TableInfo {
            primary_key: Some(vec!["a".to_string()]),
            foreign_keys: vec![foreign_key("x")],
            indexes: vec![index(&["a"], false)],
            check_constraints: vec![check("a > 0")],
            ..make_table("t", vec![make_col("a", "int", false)])
        };
        let column = |change: fn(&mut ColumnInfo)| {
            let mut columns = base.columns.clone();
            columns.iter_mut().for_each(change);
            TableInfo { columns, ..base.clone() }
        };
        let other_columns = vec![make_col("a", "int", false), make_col("b", "int", false)];
        for target in [
            TableInfo { columns: other_columns, ..base.clone() },
            TableInfo { columns: vec![], ..base.clone() },
            column(|a| a.data_type = "text".to_string()),
            column(|a| a.nullable = true),
            column(|a| a.default = Some("0".to_string())),
            column(|a| a.comment = Some("note".to_string())),
            column(|a| a.enum_values = Some(vec!["x".to_string()])),
            column(|a| a.generated = Some("1".to_string())),
            TableInfo { primary_key: None, ..base.clone() },
            TableInfo { indexes: vec![], ..base.clone() },
            TableInfo { indexes: vec![index(&["b"], false)], ..base.clone() },
            TableInfo { indexes: vec![index(&["a"], true)], ..base.clone() },
            TableInfo {
                indexes: vec![IndexInfo { partial: true, ..index(&["a"], false) }],
                ..base.clone()
            },
            TableInfo {
                indexes: vec![IndexInfo { invalid: true, ..index(&["a"], false) }],
                ..base.clone()
            },
            TableInfo { incomplete: true, ..base.clone() },
            TableInfo { check_constraints: vec![], ..base.clone() },
            TableInfo { check_constraints: vec![check("a > 1")], ..base.clone() },
            TableInfo { foreign_keys: vec![], ..base.clone() },
            TableInfo { foreign_keys: vec![foreign_key("y")], ..base.clone() },
        ] {
            for (from, to) in [(&base, &target), (&target, &base)] {
                let (_, _, changed) =
                    diff_tables(std::slice::from_ref(from), std::slice::from_ref(to));
                assert_eq!(changed.len(), 1, "{from:?} -> {to:?}");
                assert_eq!(changed[0].incomplete, from.incomplete || to.incomplete);
            }
        }
    }

    #[test]
    fn a_redefined_index_is_both_removed_and_added() {
        let table = |index| TableInfo { indexes: vec![index], ..make_table("t", vec![]) };
        let diff =
            diff_single_table(&table(index(&["a"], false)), &table(index(&["a", "b"], false)));
        assert_eq!(diff.indexes_removed, [index(&["a"], false)]);
        assert_eq!(diff.indexes_added, [index(&["a", "b"], false)]);
    }

    #[test]
    fn a_view_that_becomes_materialized_says_so() {
        let plain = make_view("v", None, vec![]);
        let stored = ViewInfo { materialized: true, ..plain.clone() };
        assert_eq!(diff_single_view(&plain, &stored).materialized_changed, Some(true));
        assert_eq!(diff_single_view(&stored, &plain).materialized_changed, Some(false));
    }

    #[test]
    fn every_single_difference_marks_a_view_as_changed() {
        let a = make_col("a", "int", false);
        let base = make_view("v", Some("SELECT 1"), vec![a.clone()]);
        for target in [
            make_view("v", Some("SELECT 2"), vec![a.clone()]),
            make_view("v", Some("SELECT 1"), vec![a, make_col("b", "int", false)]),
            make_view("v", Some("SELECT 1"), vec![]),
            ViewInfo { materialized: true, ..base.clone() },
            ViewInfo { incomplete: true, ..base.clone() },
            make_view("v", Some("SELECT 1"), vec![make_col("a", "text", false)]),
        ] {
            for (from, to) in [(&base, &target), (&target, &base)] {
                let (_, _, changed) =
                    diff_views(std::slice::from_ref(from), std::slice::from_ref(to));
                assert_eq!(changed.len(), 1, "{from:?} -> {to:?}");
                assert_eq!(changed[0].incomplete, from.incomplete || to.incomplete);
            }
        }
    }
}
