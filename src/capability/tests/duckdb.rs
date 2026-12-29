use super::{assert_accepted, assert_reasons, assert_rejected};
use crate::engine::DatabaseType::DuckDB;

#[test]
fn reads_are_accepted() {
    assert_accepted(
        DuckDB,
        &[
            "SELECT * FROM users",
            "SELECT count(*) FROM range(10)",
            "WITH t AS (SELECT 1 AS x) SELECT x FROM t",
            "SELECT * REPLACE (id + 1 AS id) FROM users",
            "SELECT * FROM 'data.csv'",
            "SELECT query, checkpoint FROM runs",
            "SELECT 1_000, #1, [1, 2], {'a': 1}, x -> x + 1 FROM t",
        ],
    );
}

#[test]
fn show_describe_and_summarize_are_accepted() {
    assert_accepted(
        DuckDB,
        &["SHOW TABLES", "DESCRIBE users", "DESC users", "SUMMARIZE users", "SUMMARIZE SELECT 1"],
    );
}

#[test]
fn describe_and_summarize_of_a_write_are_rejected() {
    assert_rejected(
        DuckDB,
        &["DESCRIBE INSERT INTO t VALUES (1)", "SUMMARIZE SELECT nextval('s')", "SHOW"],
    );
}

#[test]
fn explain_of_a_read_is_accepted() {
    assert_accepted(
        DuckDB,
        &[
            "EXPLAIN SELECT * FROM users",
            "EXPLAIN ANALYZE SELECT * FROM users",
            "EXPLAIN (FORMAT JSON) SELECT * FROM users",
        ],
    );
}

#[test]
fn explain_of_a_write_is_rejected() {
    assert_rejected(
        DuckDB,
        &["EXPLAIN DELETE FROM users", "EXPLAIN (FORMAT JSON) INSERT INTO t VALUES (1)"],
    );
}

#[test]
fn transaction_control_is_accepted() {
    assert_accepted(DuckDB, &["BEGIN", "BEGIN TRANSACTION", "COMMIT", "ROLLBACK"]);
}

#[test]
fn writes_are_rejected() {
    assert_rejected(
        DuckDB,
        &[
            "INSERT INTO users VALUES (1)",
            "UPDATE users SET name = 'x'",
            "DELETE FROM users",
            "CREATE TABLE t (id INTEGER)",
            "DROP TABLE users",
            "ALTER TABLE users ADD COLUMN c INTEGER",
            "TRUNCATE users",
            "SELECT * INTO new_table FROM users",
            "WITH t AS (SELECT 1) INSERT INTO users SELECT * FROM t",
            "WITH t AS (SELECT 1) DELETE FROM users",
        ],
    );
}

#[test]
fn file_and_extension_statements_are_rejected() {
    assert_rejected(
        DuckDB,
        &[
            "COPY users TO 'out.csv'",
            "WITH x AS (COPY users TO 'out.csv') SELECT 1",
            "ATTACH 'other.duckdb' AS other",
            "DETACH other",
            "LOAD httpfs",
            "INSTALL httpfs",
            "EXPORT DATABASE 'dir'",
            "CHECKPOINT",
        ],
    );
}

#[test]
fn introspection_pragmas_are_accepted() {
    assert_accepted(
        DuckDB,
        &[
            "PRAGMA database_list",
            "PRAGMA show_tables",
            "PRAGMA version",
            "PRAGMA table_info('users')",
            "PRAGMA storage_info('users')",
            "PRAGMA database_size",
        ],
    );
}

#[test]
fn setter_and_action_pragmas_are_rejected() {
    assert_rejected(
        DuckDB,
        &[
            "PRAGMA memory_limit='1GB'",
            "PRAGMA threads=4",
            "PRAGMA enable_progress_bar",
            "PRAGMA enable_profiling",
            "PRAGMA disable_progress_bar",
            "PRAGMA force_checkpoint",
            "PRAGMA import_database('dir')",
            "PRAGMA table_info(a = 1)",
        ],
    );
}

#[test]
fn functions_with_side_effects_are_rejected() {
    assert_rejected(
        DuckDB,
        &[
            "SELECT nextval('s')",
            "SELECT 's'.nextval()",
            "SELECT * FROM checkpoint()",
            "SELECT * FROM \"force_checkpoint\"()",
            "SELECT * FROM query('SELECT nextval(''s'')')",
            "SELECT * FROM json_execute_serialized_sql('{}')",
            "SELECT * FROM postgres_execute('db', 'DELETE FROM t')",
            "SELECT * FROM enable_logging('QueryLog')",
            "SELECT write_log('x')",
            "SELECT * FROM arrow_scan(1, 2, 3)",
        ],
    );
}

#[test]
fn quotes_do_not_hide_a_write() {
    assert_rejected(
        DuckDB,
        &[
            r"WITH x AS (SELECT E'\'') DELETE FROM t --'",
            "WITH x AS (SELECT $$'$$) DELETE FROM t --'",
            "WITH x AS (SELECT 1 AS `'`) DELETE FROM t --'",
            "WITH x AS (SELECT 1)\u{a0}DELETE FROM t",
        ],
    );
}

#[test]
fn a_write_word_followed_by_a_parenthesis_is_still_a_write() {
    assert_rejected(DuckDB, &["WITH x AS (SELECT 1) COPY (SELECT * FROM x) TO 'f.csv'"]);
}

#[test]
fn a_refusal_says_what_caused_it() {
    assert_reasons(
        DuckDB,
        &[
            (
                "SELECT 1 AS copy",
                "it contains the word COPY, which is refused everywhere outside quotes; \
                 if it is meant as a name, quote it as \"copy\"",
            ),
            (
                "SELECT nextval('s')",
                "it calls the function nextval, which can have side effects or run SQL that this \
                 check cannot see",
            ),
            ("SHOW", "nothing follows SHOW"),
            ("PRAGMA", "nothing follows PRAGMA"),
            ("PRAGMA threads=4", "PRAGMA threads is not on the list of pragmas that only read"),
            (
                "PRAGMA storage_info",
                "this pragma is allowed only in the form PRAGMA storage_info(argument)",
            ),
            (
                "EXPLAIN COPY t TO 'x'",
                "the statement after EXPLAIN starts with COPY, which is not a known read \
                 statement here (allowed: SELECT, WITH, SHOW, DESCRIBE, DESC, SUMMARIZE, PRAGMA)",
            ),
            ("EXPLAIN (ANALYZE", "the options of EXPLAIN do not end"),
            ("COMMIT 1", "this form of COMMIT is not known to be read-only"),
        ],
    );
}
