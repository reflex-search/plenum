//! Verdicts of the read-only check, one file per engine.

mod clickhouse;
mod duckdb;
mod mysql;
mod postgres;
mod sqlite;

use super::ReadOnlySql;
use crate::engine::DatabaseType;

const ENGINES: [DatabaseType; 5] = [
    DatabaseType::Postgres,
    DatabaseType::MySQL,
    DatabaseType::SQLite,
    DatabaseType::DuckDB,
    DatabaseType::ClickHouse,
];

fn assert_accepted(engine: DatabaseType, statements: &[&str]) {
    for sql in statements {
        if let Err(error) = ReadOnlySql::check(sql, engine) {
            panic!("{engine:?} must accept {sql:?}, got: {}", error.message());
        }
    }
}

fn assert_refused(engine: DatabaseType, statements: &[&str], code: &str, message: &str) {
    for sql in statements {
        match ReadOnlySql::check(sql, engine) {
            Ok(_) => panic!("{engine:?} must reject {sql:?}"),
            Err(error) => {
                assert_eq!(error.error_code(), code, "{engine:?} {sql:?}");
                assert!(error.message().contains(message), "{sql:?}: {}", error.message());
            }
        }
    }
}

fn assert_rejected(engine: DatabaseType, statements: &[&str]) {
    assert_refused(engine, statements, "CAPABILITY_VIOLATION", "Plenum is read-only");
    for sql in statements {
        assert!(reason(engine, sql).len() > 10, "{engine:?} {sql:?}: no reason");
    }
}

/// What the refusal says between its fixed first words and the request to run the SQL by hand.
fn reason(engine: DatabaseType, sql: &str) -> String {
    let message = ReadOnlySql::check(sql, engine).unwrap_err().message();
    let reason = message
        .strip_prefix("Capability violation: Plenum is read-only and cannot execute this query: ")
        .and_then(|rest| rest.strip_suffix(&format!(". Please run this query manually:\n\n{sql}")));
    reason.unwrap_or_else(|| panic!("{engine:?}: {message}")).to_string()
}

#[track_caller]
fn assert_reasons(engine: DatabaseType, cases: &[(&str, &str)]) {
    for (sql, expected) in cases {
        assert_eq!(reason(engine, sql), *expected, "{sql:?}");
    }
}

fn assert_multi_statement(engine: DatabaseType, statements: &[&str]) {
    assert_refused(
        engine,
        statements,
        "INVALID_INPUT",
        "Multi-statement queries are not supported",
    );
}

#[test]
fn empty_input_is_invalid() {
    for engine in ENGINES {
        assert_refused(engine, &["", "  \n\t "], "INVALID_INPUT", "Query cannot be empty");
    }
}

#[test]
fn input_without_a_statement_is_rejected() {
    for engine in ENGINES {
        assert_rejected(
            engine,
            &[";", "-- only a comment", "/* only a comment */", "SELECT", "WITH;"],
        );
    }
}

#[test]
fn rejection_repeats_the_statement_for_a_person_to_run() {
    for engine in ENGINES {
        for sql in ["DELETE FROM users", "SELECT 'unterminated"] {
            let message = ReadOnlySql::check(sql, engine).unwrap_err().message();
            assert!(message.contains("Please run this query manually"), "{message}");
            assert!(message.ends_with(sql), "{message}");
        }
    }
}

#[test]
fn accepted_statement_text_is_kept_verbatim() {
    for engine in ENGINES {
        let sql = "  select id -- note\n from users ; ";
        assert_eq!(ReadOnlySql::check(sql, engine).unwrap().as_str(), sql);
    }
}

#[test]
fn a_second_statement_is_rejected() {
    for engine in ENGINES {
        assert_multi_statement(
            engine,
            &[
                "SELECT 1; SELECT 2",
                "SELECT * FROM users; DROP TABLE users",
                "SELECT * FROM users; DROP TABLE users;",
                "SELECT 1; DROP TABLE users",
                "SELECT ';'; DROP TABLE users",
            ],
        );
    }
}

#[test]
fn a_semicolon_inside_quotes_or_comments_is_data() {
    for engine in ENGINES {
        assert_accepted(
            engine,
            &[
                "SELECT 'a;b'",
                "SELECT 1 AS \"a;b\"",
                "SELECT 1 /* a;b */",
                "SELECT 1 -- a;b",
                "SELECT * FROM users;",
                "SELECT 1; -- done",
            ],
        );
    }
}

#[test]
fn case_whitespace_and_comments_do_not_change_the_verdict() {
    for engine in ENGINES {
        assert_accepted(
            engine,
            &[
                "  SELECT * FROM users  ",
                "select * from users",
                "SELECT * FROM users -- this is a comment\nWHERE id = 1",
                "SELECT * /* block comment */ FROM users",
                "-- Query users\nSeLeCt * FrOm UsErS -- get all",
                "SELECT\t1",
                "SELECT\n1",
                "SELECT\r\n1",
                "SELECT/**/1",
                "SELECT(1)",
                "SELECT*FROM users",
                "SELECT'a'",
                "WITH\nt AS (SELECT 1) SELECT * FROM t",
            ],
        );
        assert_rejected(engine, &["DELETE\nFROM users", "/* SELECT */ DELETE FROM users"]);
    }
}

#[test]
fn a_word_that_only_starts_like_a_permitted_statement_is_rejected() {
    for engine in ENGINES {
        assert_rejected(engine, &["SELECTED 1", "BEGINNING", "COMMITTED", "RELEASED x", "WITHOUT"]);
    }
}

#[test]
fn writes_are_rejected() {
    for engine in ENGINES {
        assert_rejected(
            engine,
            &[
                "INSERT INTO users (name) VALUES ('test')",
                "UPDATE users SET name = 'test' WHERE id = 1",
                "DELETE FROM users WHERE id = 1",
                "CREATE TABLE test (id INT)",
                "DROP TABLE users",
                "ALTER TABLE items ADD COLUMN x TEXT",
                "TRUNCATE users",
                "REPLACE INTO users (id, name) VALUES (1, 'test')",
                "LOCK TABLES users WRITE",
                "VACUUM",
                "SET x = 1",
                "CALL p()",
                "GRANT SELECT ON users TO bob",
            ],
        );
    }
}

#[test]
fn common_table_expressions_that_only_read_are_accepted() {
    for engine in ENGINES {
        assert_accepted(
            engine,
            &[
                "WITH cte AS (SELECT * FROM users) SELECT * FROM cte",
                "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers \
                 WHERE n < 10) SELECT n FROM numbers",
                "WITH cte AS (SELECT * FROM users WHERE note = 'INSERT INTO denied') SELECT * FROM cte",
                "WITH cte AS (SELECT delete_at, updated_count FROM audit) SELECT * FROM cte",
                "WITH cte AS (SELECT replace(name, 'a', 'b') FROM users) SELECT * FROM cte",
                "EXPLAIN WITH cte AS (SELECT * FROM users) SELECT * FROM cte",
            ],
        );
    }
}

#[test]
fn common_table_expressions_that_write_are_rejected() {
    for engine in ENGINES {
        assert_rejected(
            engine,
            &[
                "WITH x AS (INSERT INTO users (name) VALUES ('hacked') RETURNING id) SELECT * FROM x",
                "WITH x AS (UPDATE users SET name = 'hacked' WHERE id = 1 RETURNING *) SELECT * FROM x",
                "WITH x AS (DELETE FROM users WHERE id = 1 RETURNING *) SELECT * FROM x",
                "WITH cte AS (SELECT id FROM users WHERE active = 1) INSERT INTO archive \
                 SELECT * FROM cte",
                "WITH cte AS (SELECT id FROM users WHERE active = 1) UPDATE users SET flagged = 1 \
                 WHERE id IN (SELECT id FROM cte)",
                "WITH cte AS (SELECT id FROM users LIMIT 10) DELETE FROM users \
                 WHERE id IN (SELECT id FROM cte)",
                "EXPLAIN WITH x AS (INSERT INTO users (name) VALUES ('hacked') RETURNING id) \
                 SELECT * FROM x",
            ],
        );
    }
}

#[test]
fn text_that_cannot_be_read_with_certainty_is_rejected() {
    for engine in ENGINES {
        assert_rejected(
            engine,
            &[
                "SELECT 'unterminated",
                "SELECT \"unterminated",
                "SELECT 1 /* unterminated",
                "SELECT 1 /* outer /* inner */",
                "SELECT 'a\0b'",
                "SELECT 1 \u{1} ",
                "SELECT \\N",
                "SELECT 1.x",
                "SELECT 1.5INTO x",
                "SELECT 1e5INTO x",
                "SELECT 1 -- hidden\rINTO x",
                "SELECT 1\u{a0}INTO x",
                "SELECT 1 \u{feff}INTO x",
            ],
        );
    }
}

#[test]
fn a_line_comment_ends_only_at_a_certain_line_break() {
    for engine in ENGINES {
        assert_accepted(engine, &["SELECT 1 -- note\r\nFROM t", "SELECT 1 -- note\nFROM t"]);
        assert_rejected(engine, &["SELECT 1 -- note\rFROM t"]);
    }
}

#[test]
fn text_after_a_word_that_starts_with_e_is_not_a_continued_escape_string() {
    for engine in ENGINES {
        assert_accepted(engine, &["SELECT CASE WHEN a THEN 'x' ELSE 'y' END FROM t"]);
    }
}

#[test]
fn dots_and_digits_in_names_and_numbers_are_accepted() {
    for engine in ENGINES {
        assert_accepted(engine, &["SELECT t1.id, a1 + .5, 1.5 FROM t1"]);
    }
}

#[test]
fn a_savepoint_needs_a_name() {
    for engine in ENGINES.into_iter().filter(|engine| *engine != DatabaseType::ClickHouse) {
        assert_accepted(engine, &["SAVEPOINT a", "RELEASE SAVEPOINT a"]);
        assert_rejected(engine, &["SAVEPOINT 5", "SAVEPOINT (", "RELEASE SAVEPOINT 'a' 'b'"]);
    }
}

#[test]
fn malformed_numbers_are_rejected_unless_the_engine_reads_them_as_names() {
    let numbers = ["SELECT 1_ FROM t", "SELECT 0x FROM t", "SELECT 0x1Fz FROM t"];
    for engine in [DatabaseType::Postgres, DatabaseType::SQLite, DatabaseType::DuckDB] {
        assert_rejected(engine, &numbers);
    }
    assert_accepted(DatabaseType::MySQL, &numbers);
    assert_accepted(DatabaseType::ClickHouse, &numbers);
    for engine in ENGINES {
        assert_rejected(engine, &["SELECT 1._5 FROM t"]);
    }
}

#[test]
fn unquoted_non_ascii_names_are_accepted() {
    for engine in ENGINES {
        assert_accepted(engine, &["SELECT größe FROM straße", "SELECT '\u{a0}' AS 名前"]);
    }
}

#[test]
fn explained_statement_is_the_text_after_the_explain_options() {
    for (engine, sql, inner) in [
        (DatabaseType::Postgres, "EXPLAIN SELECT 1", "SELECT 1"),
        (DatabaseType::Postgres, "explain (format json, analyze) select 1;", "select 1;"),
        (DatabaseType::Postgres, "EXPLAIN ANALYZE VERBOSE SELECT ')'", "SELECT ')'"),
        (DatabaseType::Postgres, "-- why\nEXPLAIN SELECT 1", "SELECT 1"),
        (DatabaseType::MySQL, "EXPLAIN FORMAT=JSON SELECT 1", "SELECT 1"),
        (DatabaseType::MySQL, "EXPLAIN ANALYZE FORMAT = TREE SELECT 1", "SELECT 1"),
        (DatabaseType::SQLite, "EXPLAIN QUERY PLAN SELECT 1", "SELECT 1"),
        (DatabaseType::DuckDB, "EXPLAIN (FORMAT JSON) SELECT 1", "SELECT 1"),
        (DatabaseType::ClickHouse, "EXPLAIN PLAN actions = 1, json=0 SELECT 1", "SELECT 1"),
    ] {
        let checked = ReadOnlySql::check(sql, engine).unwrap();
        assert_eq!(checked.explained_statement().as_deref(), Some(inner), "{sql}");
    }
}

#[test]
fn explained_statement_is_none_without_explain() {
    for engine in ENGINES {
        let checked = ReadOnlySql::check("SELECT 'EXPLAIN SELECT 1'", engine).unwrap();
        assert_eq!(checked.explained_statement(), None);
    }
    let described = ReadOnlySql::check("DESCRIBE SELECT 1", DatabaseType::MySQL).unwrap();
    assert_eq!(described.explained_statement(), None);
}

#[test]
fn a_statement_with_an_unknown_start_is_refused_with_the_allowed_ones() {
    for (engine, allowed) in [
        (
            DatabaseType::Postgres,
            "SELECT, WITH, EXPLAIN, SHOW, BEGIN, START, COMMIT, ROLLBACK, SAVEPOINT, RELEASE",
        ),
        (
            DatabaseType::MySQL,
            "SELECT, WITH, EXPLAIN, SHOW, DESCRIBE, DESC, BEGIN, START, COMMIT, ROLLBACK, \
             SAVEPOINT, RELEASE",
        ),
        (
            DatabaseType::SQLite,
            "SELECT, WITH, EXPLAIN, PRAGMA, BEGIN, COMMIT, ROLLBACK, SAVEPOINT, RELEASE",
        ),
        (
            DatabaseType::DuckDB,
            "SELECT, WITH, SHOW, DESCRIBE, DESC, SUMMARIZE, PRAGMA, EXPLAIN, BEGIN, COMMIT, \
             ROLLBACK, SAVEPOINT, RELEASE",
        ),
        (DatabaseType::ClickHouse, "SELECT, WITH, EXPLAIN, SHOW, DESCRIBE, DESC, EXISTS"),
    ] {
        let expected = |start: &str, advice: &str| {
            format!(
                "the statement starts with {start}, which is not a known read statement here \
                 (allowed: {allowed}){advice}"
            )
        };
        for (sql, expected) in [
            ("SELEC 1", expected("SELEC", "")),
            ("DELETE FROM t", expected("DELETE", "")),
            ("'text' 1", expected("something other than a word", "")),
            (
                "TABLE x",
                expected("TABLE", "; write SELECT * FROM and the name of the table instead"),
            ),
            (
                "VALUES (1)",
                expected(
                    "VALUES",
                    "; write SELECT and the values instead, and join several rows with UNION ALL",
                ),
            ),
            (
                "(SELECT 1) UNION (SELECT 2)",
                expected(
                    "a parenthesis",
                    "; remove the parentheses around SELECT, or put the whole statement into \
                     SELECT * FROM (...) AS t",
                ),
            ),
            (";", "the statement is missing".to_string()),
            ("SELECT", "nothing follows SELECT".to_string()),
        ] {
            assert_eq!(reason(engine, sql), expected, "{engine:?}");
        }
        assert_accepted(
            engine,
            &[
                "SELECT * FROM x",
                "SELECT 1, 'a' UNION ALL SELECT 2, 'b'",
                "SELECT 1 UNION SELECT 2",
                "SELECT * FROM ((SELECT 1) UNION (SELECT 2)) AS t",
            ],
        );
    }
}

#[test]
fn the_advice_to_quote_a_word_is_accepted_when_followed() {
    const WORDS: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "COPY", "TRUNCATE", "DROP", "ALTER",
        "CREATE", "GRANT", "REVOKE", "RENAME", "ATTACH", "DETACH", "LOAD", "VACUUM", "REINDEX",
        "LOCK", "UNLOCK", "CALL", "INTO", "FORMAT", "SETTINGS",
    ];
    for (engine, refused_words) in ENGINES.into_iter().zip([22, 15, 7, 22, 6]) {
        let mut advised = 0;
        for word in WORDS {
            for sql in ["SELECT ? FROM t", "SELECT 1 AS ?", "SELECT ? x, a.? FROM ? WHERE ? = 1"] {
                let query = |name: &str| sql.replace('?', name);
                if ReadOnlySql::check(&query(word), engine).is_ok() {
                    continue;
                }
                let why = reason(engine, &query(word));
                let (_, quoted) = why.split_once("quote it as ").expect(&why);
                assert_accepted(engine, &[&query(quoted)]);
                advised += usize::from(sql.starts_with("SELECT ? x"));
            }
        }
        assert_eq!(advised, refused_words, "{engine:?}");
    }
}
