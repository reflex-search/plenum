use super::{assert_accepted, assert_reasons, assert_rejected};
use crate::engine::DatabaseType::SQLite;

#[test]
fn reads_are_accepted() {
    assert_accepted(
        SQLite,
        &[
            "SELECT * FROM users",
            "SELECT * FROM items",
            "SELECT [select], `delete`, \"insert\" FROM [odd table]",
            "SELECT * FROM t WHERE a = ? AND b = ?2 AND c = :into AND d = @x AND e = $y",
            "SELECT load, copy FROM t",
            "SELECT replace(a, 'x', 'y'), x'41', 0x1F, 1.5e3 FROM t",
        ],
    );
}

#[test]
fn introspection_pragmas_are_accepted() {
    assert_accepted(
        SQLite,
        &[
            "PRAGMA table_info(users)",
            "PRAGMA table_info('users')",
            "PRAGMA table_info(\"users\");",
            "pragma table_info(users)",
            "PRAGMA\ttable_info(users)",
            "PRAGMA database_list",
            "PRAGMA table_list",
            "PRAGMA index_list(users)",
            "PRAGMA foreign_key_list(users)",
            "PRAGMA integrity_check",
            "PRAGMA integrity_check(5)",
            "PRAGMA compile_options",
        ],
    );
}

#[test]
fn settable_pragmas_are_accepted_only_when_read() {
    assert_accepted(
        SQLite,
        &["PRAGMA journal_mode", "PRAGMA user_version", "PRAGMA schema_version"],
    );
    assert_rejected(
        SQLite,
        &[
            "PRAGMA auto_vacuum = FULL",
            "PRAGMA page_size = 4096",
            "PRAGMA journal_mode = WAL",
            "PRAGMA journal_mode(WAL)",
            "PRAGMA user_version = 42",
            "PRAGMA journal_mode WAL",
        ],
    );
}

#[test]
fn writable_schema_pragma_is_rejected_in_every_form() {
    assert_rejected(
        SQLite,
        &[
            "PRAGMA writable_schema = 1",
            "PRAGMA writable_schema = ON",
            "PRAGMA writable_schema = 0",
            "PRAGMA writable_schema(1)",
            "PRAGMA writable_schema",
        ],
    );
}

#[test]
fn pragmas_that_modify_the_database_are_rejected() {
    assert_rejected(
        SQLite,
        &[
            "PRAGMA wal_checkpoint",
            "PRAGMA wal_checkpoint(FULL)",
            "PRAGMA wal_checkpoint(RESTART)",
            "PRAGMA wal_checkpoint(TRUNCATE)",
            "PRAGMA optimize",
            "PRAGMA incremental_vacuum",
        ],
    );
}

#[test]
fn unknown_or_malformed_pragmas_are_rejected() {
    assert_rejected(
        SQLite,
        &[
            "PRAGMA something_that_does_not_exist",
            "PRAGMA ",
            "PRAGMA table_info(a) = 1",
            "PRAGMA table_info(a",
            "PRAGMA table_info",
        ],
    );
}

#[test]
fn pragma_table_functions_that_only_read_are_accepted() {
    assert_accepted(
        SQLite,
        &[
            "SELECT * FROM pragma_table_info('users')",
            "SELECT * FROM main.pragma_index_list('users')",
            "SELECT * FROM pragma_database_list",
            "SELECT * FROM pragma_module_list WHERE name LIKE 'pragma_%'",
        ],
    );
}

#[test]
fn pragma_table_functions_that_can_write_are_rejected() {
    assert_rejected(
        SQLite,
        &[
            "SELECT * FROM pragma_user_version(42)",
            "SELECT * FROM \"pragma_user_version\"(42)",
            "SELECT * FROM 'pragma_user_version'(42)",
            "SELECT * FROM [pragma_user_version](42)",
            "SELECT * FROM pragma_user_version WHERE arg = 42",
            "SELECT * FROM pragma_optimize(65535)",
            "SELECT * FROM pragma_writable_schema(1)",
        ],
    );
}

#[test]
fn transaction_control_is_accepted() {
    assert_accepted(
        SQLite,
        &[
            "BEGIN",
            "BEGIN DEFERRED TRANSACTION",
            "COMMIT",
            "COMMIT TRANSACTION",
            "ROLLBACK",
            "ROLLBACK TO a",
            "ROLLBACK TRANSACTION TO SAVEPOINT a",
            "SAVEPOINT parity_sp",
            "RELEASE a",
        ],
    );
}

#[test]
fn transactions_that_take_the_write_lock_are_rejected() {
    assert_rejected(SQLite, &["BEGIN IMMEDIATE", "BEGIN EXCLUSIVE TRANSACTION"]);
}

#[test]
fn explain_of_a_read_is_accepted() {
    assert_accepted(
        SQLite,
        &["EXPLAIN SELECT * FROM items", "EXPLAIN QUERY PLAN SELECT * FROM items"],
    );
}

#[test]
fn explain_of_a_write_is_rejected() {
    assert_rejected(SQLite, &["EXPLAIN QUERY PLAN DELETE FROM items"]);
}

#[test]
fn bracketed_name_does_not_hide_a_write() {
    assert_rejected(
        SQLite,
        &[
            "WITH x AS (SELECT 1 AS [']) DELETE FROM t --'",
            "WITH x AS (SELECT 1 AS [a]]) DELETE FROM t --]",
        ],
    );
}

#[test]
fn dollar_sign_without_a_name_is_rejected() {
    assert_rejected(SQLite, &["SELECT $ FROM t"]);
}

#[test]
fn parenthesised_variable_name_does_not_hide_a_write() {
    assert_rejected(
        SQLite,
        &[
            "WITH x AS (SELECT $a(')) DELETE FROM t --'",
            "WITH x AS (SELECT :a(')) DELETE FROM t --'",
            "WITH x AS (SELECT $a::(')) DELETE FROM t --'",
        ],
    );
}

#[test]
fn functions_with_side_effects_are_rejected() {
    assert_rejected(
        SQLite,
        &[
            "SELECT load_extension('x')",
            "SELECT \"load_extension\"('x')",
            "SELECT [load_extension]('x')",
            "SELECT 'load_extension'('x')",
            "SELECT fts3_tokenizer('x', x'00')",
            "SELECT optimize(docs) FROM docs",
        ],
    );
}

#[test]
fn a_refusal_says_what_caused_it() {
    assert_reasons(
        SQLite,
        &[
            (
                "SELECT Update FROM t",
                "it contains the word UPDATE, which is refused everywhere outside quotes; \
                 if it is meant as a name, quote it as \"Update\"",
            ),
            (
                "SELECT load_extension('x')",
                "it calls the function load_extension, which can have side effects or run SQL \
                 that this check cannot see",
            ),
            (
                "SELECT * FROM [pragma_user_version](42)",
                "pragma_user_version is not on the list of pragma tables that only read",
            ),
            ("PRAGMA", "nothing follows PRAGMA"),
            (
                "PRAGMA journal_mode = WAL",
                "this pragma is allowed only in the form PRAGMA journal_mode",
            ),
            (
                "PRAGMA table_info",
                "this pragma is allowed only in the form PRAGMA table_info(argument)",
            ),
            (
                "PRAGMA quick_check = 1",
                "this pragma is allowed only in the form PRAGMA quick_check or \
                 PRAGMA quick_check(argument)",
            ),
            ("PRAGMA optimize", "PRAGMA optimize is not on the list of pragmas that only read"),
            ("PRAGMA main.table_info(t)", "PRAGMA takes no schema name here; leave it out"),
            (
                "EXPLAIN DELETE FROM t",
                "the statement after EXPLAIN starts with DELETE, which is not a known read \
                 statement here (allowed: SELECT, WITH, PRAGMA)",
            ),
            ("BEGIN IMMEDIATE", "this form of BEGIN is not known to be read-only"),
        ],
    );
}
