//! Every SQL text the `SQLite` engine writes itself. Names are bound, never interpolated.

pub(super) const VERSION: &str = "SELECT sqlite_version()";

pub(super) const TABLES: &str = r"SELECT name FROM sqlite_master
     WHERE type = 'table' AND name NOT LIKE 'sqlite\_%' ESCAPE '\'
     ORDER BY name";

pub(super) const VIEWS: &str = "SELECT name FROM sqlite_master WHERE type = 'view' ORDER BY name";

pub(super) const INDEXES: &str = r#"SELECT m.name, m.tbl_name, l."unique", l.partial
     FROM sqlite_master AS m
     JOIN pragma_index_list(m.tbl_name) AS l ON l.name = m.name
     WHERE m.type = 'index' AND l.origin = 'c' AND (?1 IS NULL OR m.tbl_name = ?1)
     ORDER BY m.name"#;

pub(super) const TABLE_EXISTS: &str =
    "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)";

pub(super) const VIEW_DEFINITION: &str =
    "SELECT sql FROM sqlite_master WHERE type = 'view' AND name = ?1";

/// `hidden` is 1 for a virtual table's hidden column, and 2 or 3 for a generated one.
pub(super) const COLUMNS: &str = r#"SELECT name, type, "notnull", dflt_value, pk, hidden IN (2, 3)
     FROM pragma_table_xinfo(?1) WHERE hidden != 1 ORDER BY cid"#;

/// Not for a virtual table, whose text holds the arguments of its module.
pub(super) const TABLE_DEFINITION: &str = "SELECT sql FROM sqlite_master
     WHERE type = 'table' AND name = ?1 AND sql NOT LIKE 'CREATE VIRTUAL %'";

pub(super) const FOREIGN_KEYS: &str = r#"SELECT f.id, f."table", f."from",
            COALESCE(f."to", (SELECT p.name FROM pragma_table_info(f."table") AS p
                              WHERE p.pk = f.seq + 1))
     FROM pragma_foreign_key_list(?1) AS f ORDER BY f.id, f.seq"#;

pub(super) const TABLE_INDEXES: &str = r#"SELECT name, "unique", partial
     FROM pragma_index_list(?1) WHERE origin = 'c' ORDER BY seq"#;

/// The name is `NULL` for an expression.
pub(super) const INDEX_COLUMNS: &str = "SELECT name FROM pragma_index_info(?1) ORDER BY seqno";

pub(super) const INDEX_DEFINITION: &str =
    "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1";

pub(super) const ROW_ESTIMATE: &str =
    "SELECT stat FROM sqlite_stat1 WHERE tbl = ?1 AND idx IS NULL LIMIT 1";

pub(super) fn explain_query_plan(statement: &str) -> String {
    format!("EXPLAIN QUERY PLAN {statement}")
}
