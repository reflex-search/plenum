//! Properties of the read-only check, over a fixed random seed.

#![allow(
    clippy::as_conversions,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "test code"
)]

use plenum::capability::dialects;
use plenum::capability::token::lex;
use plenum::{DatabaseType, ReadOnlySql};
use proptest::prelude::*;
use proptest::test_runner::{RngSeed, TestRunner};
use rusqlite::fallible_iterator::FallibleIterator as _;
use rusqlite::types::Value;
use rusqlite::{Batch, Connection};
use std::cell::Cell;

const ENGINES: [DatabaseType; 5] = [
    DatabaseType::Postgres,
    DatabaseType::MySQL,
    DatabaseType::SQLite,
    DatabaseType::DuckDB,
    DatabaseType::ClickHouse,
];

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(0x0070_6c65_6e75_6d00),
        ..ProptestConfig::default()
    }
}

fn accepts(sql: &str, engine: DatabaseType) -> bool {
    ReadOnlySql::check(sql, engine).is_ok()
}

/// Text built from the pieces that lexers disagree about.
fn tricky_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        8 => prop::sample::select(vec![
            "'", "''", "\"", "`", "[", "]", "\\", "\\'", "$", "$$", "$a$", "$1", "#", "# ", "#!", "//", "--", "-- ",
            "\n", "\r", "\r\n", "\t", "/*", "*/", "/*!", "/*+", "/*M!", "E'", "e'", "N'", "x'", "U&\"",
            "U&'", ";", "(", ")", ",", ".", "1.", "1e5", "0x1F", "1_0", ":", "::", "@", "@@", "?",
            "SELECT ", "INTO", " INTO ", "DELETE", "é", "\u{a0}", "\u{feff}", "\0", "\u{1}", " ",
        ]).prop_map(str::to_string),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..24).prop_map(|pieces| pieces.concat())
}

proptest! {
    #![proptest_config(config(4096))]

    #[test]
    fn tokens_cover_the_input_with_no_byte_hidden(sql in tricky_text()) {
        for engine in ENGINES {
            for dialect in dialects(engine) {
                let Ok(tokens) = lex(&sql, dialect) else { continue };
                let mut end = 0;
                for token in &tokens {
                    prop_assert_eq!(token.start, end);
                    prop_assert!(!token.text.is_empty());
                    end += token.text.len();
                }
                prop_assert_eq!(tokens.iter().map(|token| token.text).collect::<String>(), &sql[..]);
            }
        }
    }

    #[test]
    fn check_never_panics_on_tricky_text(sql in tricky_text()) {
        for engine in ENGINES {
            let _ = ReadOnlySql::check(&sql, engine);
            let _ = ReadOnlySql::check(&format!("SELECT {sql}"), engine);
        }
    }

    #[test]
    fn check_never_panics_on_arbitrary_text(sql in any::<String>()) {
        for engine in ENGINES {
            let _ = ReadOnlySql::check(&sql, engine);
        }
    }
}

const WRITES: &[(DatabaseType, &[&str])] = &[
    (DatabaseType::Postgres, &["DELETE", "FROM", "t"]),
    (DatabaseType::Postgres, &["SELECT", "1", "AS", "a", "INTO", "t"]),
    (DatabaseType::Postgres, &["SELECT", "lo_export", "(", "1", ",", "'/tmp/x'", ")"]),
    (DatabaseType::Postgres, &["SELECT", "a", ",", "\"dblink\"", "(", "'c'", ",", "'d'", ")"]),
    (DatabaseType::Postgres, &["WITH", "x", "AS", "(", "DELETE", "FROM", "t", ")", "SELECT", "1"]),
    (
        DatabaseType::Postgres,
        &["SELECT", "E'\\''", ",", "lo_export", "(", "1", ",", "'/tmp/x'", ")"],
    ),
    (
        DatabaseType::Postgres,
        &["SELECT", "$$'$$", ",", "lo_export", "(", "1", ",", "'/tmp/x'", ")"],
    ),
    (DatabaseType::MySQL, &["SELECT", "1--1", "INTO", "OUTFILE", "'/tmp/x'"]),
    (DatabaseType::MySQL, &["SELECT", "1", "INTO", "OUTFILE", "'/tmp/x'"]),
    (DatabaseType::MySQL, &["SELECT", "1", ";", "DROP", "TABLE", "t"]),
    (DatabaseType::MySQL, &["SELECT", "`get_lock`", "(", "'a'", ",", "1", ")"]),
    (DatabaseType::SQLite, &["WITH", "x", "AS", "(", "SELECT", "1", ")", "DELETE", "FROM", "t"]),
    (DatabaseType::SQLite, &["PRAGMA", "user_version", "=", "1"]),
    (DatabaseType::SQLite, &["SELECT", "*", "FROM", "pragma_user_version", "(", "1", ")"]),
    (DatabaseType::DuckDB, &["WITH", "x", "AS", "(", "SELECT", "1", ")", "DELETE", "FROM", "t"]),
    (DatabaseType::DuckDB, &["SELECT", "nextval", "(", "'s'", ")"]),
    (DatabaseType::ClickHouse, &["SELECT", "1", "INTO", "OUTFILE", "'/tmp/x'"]),
    (DatabaseType::ClickHouse, &["SELECT", "$$'$$", "INTO", "OUTFILE", "'/tmp/x'"]),
    (DatabaseType::ClickHouse, &["SELECT", "*", "FROM", "`url`", "(", "'http://h/x'", ")"]),
    (DatabaseType::ClickHouse, &["SELECT", "sleep", "(", "3", ")"]),
    (DatabaseType::ClickHouse, &["SELECT", "1", ";", "DROP", "TABLE", "t"]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Insert {
    Block,
    Line,
    Text,
    Name,
}

fn insertion(kind: Insert, content: &str) -> String {
    match kind {
        Insert::Block => format!("/*.{}*/", content.replace(['*', '/'], "")),
        Insert::Line => format!(" -- {}\n", content.replace(['\n', '\r'], "")),
        Insert::Text => format!("'{}'", content.replace('\\', "\\\\").replace('\'', "''")),
        Insert::Name => format!("\"{}\"", content.replace('\\', "\\\\").replace('"', "\"\"")),
    }
}

proptest! {
    #![proptest_config(config(4096))]

    #[test]
    fn inserted_quotes_and_comments_never_make_a_write_acceptable(
        (engine, pieces) in prop::sample::select(WRITES),
        inserts in prop::collection::vec(
            (
                any::<prop::sample::Index>(),
                prop::sample::select(vec![Insert::Block, Insert::Line, Insert::Text, Insert::Name]),
                "[a-z '\"`$;/*\\\\\\[\\]()#-]{0,8}",
            ),
            0..4,
        ),
        spaced in any::<bool>(),
    ) {
        let mut slots = vec![String::new(); pieces.len()];
        for (index, kind, content) in &inserts {
            let slot = index.index(pieces.len());
            let splits_a_call = pieces.get(slot + 1) == Some(&"(");
            if matches!(kind, Insert::Block | Insert::Line) || !splits_a_call {
                slots[slot].push_str(&insertion(*kind, content));
            }
        }
        let mut sql = String::new();
        for (index, (piece, slot)) in pieces.iter().zip(&slots).enumerate() {
            let next_is_quoted = pieces.get(index + 1).is_some_and(|next| next.starts_with(['\'', '"']));
            sql.push_str(piece);
            if piece.ends_with(['\'', '"']) {
                sql.push(' ');
            }
            sql.push_str(slot);
            if spaced || slot.is_empty() || next_is_quoted {
                sql.push(' ');
            }
        }
        prop_assert!(!accepts(&sql, engine), "{engine:?} accepted {sql:?}");
    }
}

const PRAGMAS: &[&str] = &[
    "table_info",
    "index_list",
    "foreign_key_check",
    "integrity_check",
    "database_list",
    "user_version",
    "application_id",
    "schema_version",
    "journal_mode",
    "foreign_keys",
    "auto_vacuum",
    "page_size",
    "writable_schema",
    "optimize",
    "incremental_vacuum",
    "encoding",
    "synchronous",
    "wal_checkpoint",
    "secure_delete",
];

fn pick(choices: &'static [&'static str]) -> impl Strategy<Value = String> {
    prop::sample::select(choices).prop_map(str::to_string)
}

fn separator() -> impl Strategy<Value = String> {
    prop_oneof![
        12 => Just(" ".to_string()),
        1 => pick(&["\n", "\t", "/* ' */", " -- '\n", "/**/", "\u{feff}", " --\r", "/* /* */"]),
    ]
}

fn expression() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        8 => pick(&[
            "1", "2.5e1", "0x1F", "NULL", "id", "note", "'a'", "'it''s'", "';'", "\"note\"",
            "[note]", "`note`", "x'41'", "$p", ":into", "?", "'/*'", "'*/'", "'--'", "count(*)",
        ]),
        1 => pick(&["'", "[']", "$a(')", "]", "1.", "\"", "optimize(docs)", "load_extension('x')"]),
    ];
    leaf.prop_recursive(2, 8, 3, |inner| {
        prop_oneof![
            (inner.clone(), pick(&["+", "||", "=", "--1\n+"]), inner.clone())
                .prop_map(|(left, operator, right)| format!("{left}{operator}{right}")),
            inner.clone().prop_map(|value| format!("length({value})")),
            (inner.clone(), inner.clone())
                .prop_map(|(text, new)| format!("replace({text}, 'a', {new})")),
            inner.prop_map(|value| format!("(SELECT {value} FROM t LIMIT 1)")),
        ]
    })
}

fn source() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => pick(&["t", "main.t", "\"t\"", "[t]", "'t'", "docs", "sqlite_master", "(SELECT 1 AS id, 'x' AS note)"]),
        3 => (pick(PRAGMAS), pick(&["", "('t')", "(1)", "(42)", " WHERE arg = 42"]), any::<bool>())
            .prop_map(|(name, argument, quoted)| {
                if quoted { format!("'pragma_{name}'{argument}") } else { format!("pragma_{name}{argument}") }
            }),
    ]
}

fn read() -> impl Strategy<Value = String> {
    prop_oneof![
        1 => expression().prop_map(|value| format!("SELECT {value}")),
        3 => (expression(), source()).prop_map(|(value, from)| format!("SELECT {value} FROM {from}")),
        3 => source().prop_map(|from| format!("SELECT * FROM {from}")),
        1 => (expression(), expression())
            .prop_map(|(value, filter)| format!("SELECT {value} FROM t WHERE {filter}")),
    ]
}

fn write() -> impl Strategy<Value = String> {
    prop_oneof![
        pick(&[
            "DELETE FROM t",
            "DROP TABLE t",
            "CREATE TABLE u AS SELECT 1",
            "ALTER TABLE t ADD COLUMN extra",
            "ANALYZE",
            "INSERT INTO docs(docs) VALUES ('optimize')",
        ]),
        expression().prop_map(|value| format!("INSERT INTO t (note) VALUES ({value})")),
        expression().prop_map(|value| format!("REPLACE INTO t VALUES (1, {value})")),
        expression().prop_map(|value| format!("UPDATE t SET note = {value}")),
    ]
}

/// A write placed after an odd quote, with a comment that balances the quote.
fn hidden_write() -> impl Strategy<Value = String> {
    let odd_quote = pick(&[
        "1 AS [']",
        "1 AS [\"]",
        "1 AS [`]",
        "$a(')",
        ":a(')",
        "$a::(')",
        "1 AS `'`",
        "1 AS \"'\"",
        "'\\'",
        "'\"'",
        "1 -- '\n",
        "1 /* ' */",
        "1 AS ']'",
    ]);
    (odd_quote, write(), pick(&[" --'", " --\"", " --`", " --]", " /*'*/"]))
        .prop_map(|(quote, write, balance)| format!("WITH x AS (SELECT {quote}) {write}{balance}"))
}

fn sqlite_statement() -> impl Strategy<Value = String> {
    let statement = prop_oneof![
        10 => read(),
        2 => write(),
        4 => (read(), prop_oneof![3 => read(), 2 => write()])
            .prop_map(|(inner, outer)| format!("WITH x AS ({inner}) {outer}")),
        3 => hidden_write(),
        2 => (pick(&["EXPLAIN ", "EXPLAIN QUERY PLAN "]), prop_oneof![read(), write()])
            .prop_map(|(explain, inner)| format!("{explain}{inner}")),
        3 => (pick(PRAGMAS), pick(&["", "", "(t)", "(1)", " = 42"]))
            .prop_map(|(name, value)| format!("PRAGMA {name}{value}")),
        1 => (read(), write()).prop_map(|(first, second)| format!("{first}; {second}")),
        1 => pick(&["BEGIN", "BEGIN IMMEDIATE", "SAVEPOINT s", "COMMIT", "ROLLBACK"]),
    ];
    (statement, prop::collection::vec(separator(), 1..8)).prop_map(|(sql, separators)| {
        sql.split(' ')
            .zip(separators.iter().cycle())
            .fold(String::new(), |text, (word, separator)| text + word + separator)
    })
}

fn writable_sqlite() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, note TEXT);
             CREATE INDEX t_note ON t (note);
             INSERT INTO t (note) VALUES ('a'), ('b');
             CREATE VIRTUAL TABLE docs USING fts4(body);
             INSERT INTO docs VALUES ('one');
             INSERT INTO docs VALUES ('two');
             PRAGMA user_version = 7;",
        )
        .unwrap();
    connection
}

fn sqlite_rows(connection: &Connection, sql: &str) -> Vec<Vec<Value>> {
    let mut statement = connection.prepare(sql).unwrap();
    let columns = statement.column_count();
    let rows = statement
        .query_map([], |row| (0..columns).map(|column| row.get(column)).collect())
        .unwrap();
    rows.map(Result::unwrap).collect()
}

/// Everything stored in the database: schema, all rows, and header fields.
fn sqlite_snapshot(connection: &Connection) -> Vec<Vec<Value>> {
    let mut snapshot = sqlite_rows(connection, "SELECT type, name, sql FROM sqlite_schema");
    for entry in sqlite_rows(connection, "SELECT name FROM sqlite_schema WHERE type = 'table'") {
        if let [Value::Text(table)] = &entry[..] {
            snapshot.extend(sqlite_rows(connection, &format!("SELECT * FROM \"{table}\"")));
        }
    }
    for pragma in ["user_version", "application_id", "schema_version", "auto_vacuum", "page_size"] {
        snapshot.extend(sqlite_rows(connection, &format!("PRAGMA {pragma}")));
    }
    snapshot
}

/// Run every statement in `sql` to its last row; `false` when any part fails.
fn run_in_sqlite(connection: &Connection, sql: &str) -> bool {
    let mut batch = Batch::new(connection, sql);
    loop {
        match batch.next() {
            Ok(None) => return true,
            Err(_) => return false,
            Ok(Some(mut statement)) => {
                let mut rows = statement.raw_query();
                loop {
                    match rows.next() {
                        Ok(None) => break,
                        Err(_) => return false,
                        Ok(Some(_)) => {}
                    }
                }
            }
        }
    }
}

#[test]
fn accepted_sqlite_statements_leave_a_writable_database_unchanged() {
    let cases = 3000;
    let (accepted, executed, refused_writes) = (Cell::new(0), Cell::new(0), Cell::new(0));
    let count = |cell: &Cell<u32>| cell.set(cell.get() + 1);

    TestRunner::new(config(cases))
        .run(&sqlite_statement(), |sql| {
            let connection = writable_sqlite();
            let before = sqlite_snapshot(&connection);
            let ran = run_in_sqlite(&connection, &sql);
            let changed = sqlite_snapshot(&connection) != before;
            if accepts(&sql, DatabaseType::SQLite) {
                count(&accepted);
                if ran {
                    count(&executed);
                }
                prop_assert!(!changed, "accepted statement changed the database: {sql:?}");
            } else if changed {
                count(&refused_writes);
            }
            Ok(())
        })
        .unwrap();

    println!(
        "{cases} statements: {} accepted, {} of them executed, {} refused ones really write",
        accepted.get(),
        executed.get(),
        refused_writes.get()
    );
    assert!(accepted.get() > cases / 3, "too few accepted: {}", accepted.get());
    assert!(executed.get() > cases / 4, "too few executed: {}", executed.get());
    assert!(refused_writes.get() > cases / 20, "too few real writes: {}", refused_writes.get());
}

#[cfg(feature = "duckdb")]
#[test]
fn accepted_duckdb_statements_leave_a_writable_database_unchanged() {
    let query = pick(&[
        "SELECT * FROM t",
        "SELECT note, '/*', E'\\'' FROM t",
        "SELECT $$'$$ AS a",
        "SELECT nextval('s')",
        "SELECT * FROM query('SELECT nextval(''s'')')",
        "WITH x AS (SELECT 1) SELECT * FROM x",
        "WITH x AS (SELECT $$'$$) DELETE FROM t",
        "DESCRIBE t",
        "SUMMARIZE t",
        "EXPLAIN ANALYZE DELETE FROM t",
        "DELETE FROM t",
        "PRAGMA database_list",
    ]);
    let statements = (query, separator(), separator())
        .prop_map(|(sql, first, last)| format!("{}{last}", sql.replacen(' ', &first, 1)));
    let snapshot = |connection: &duckdb::Connection| -> String {
        connection
            .query_row(
                "SELECT (SELECT string_agg(t::VARCHAR, ';' ORDER BY id) FROM t) || \
                 (SELECT string_agg(sql, ';' ORDER BY sql) FROM duckdb_tables()) || \
                 (SELECT coalesce(last_value::VARCHAR, 'unused') FROM duckdb_sequences())",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    let (cases, accepted, executed) = (200, Cell::new(0), Cell::new(0));

    TestRunner::new(config(cases))
        .run(&statements, |sql| {
            if !accepts(&sql, DatabaseType::DuckDB) {
                return Ok(());
            }
            accepted.set(accepted.get() + 1);
            let connection = duckdb::Connection::open_in_memory().unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE t (id INTEGER, note VARCHAR);
                     INSERT INTO t VALUES (1, 'a'), (2, 'b');
                     CREATE SEQUENCE s;",
                )
                .unwrap();
            let before = snapshot(&connection);
            if connection.execute_batch(&sql).is_ok() {
                executed.set(executed.get() + 1);
            }
            prop_assert_eq!(snapshot(&connection), before, "accepted statement wrote: {:?}", sql);
            Ok(())
        })
        .unwrap();

    assert!(accepted.get() > cases / 4, "too few accepted: {}", accepted.get());
    assert!(executed.get() > cases / 5, "too few executed: {}", executed.get());
}
