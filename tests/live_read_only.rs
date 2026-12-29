//! Read-only bypasses against real servers, driven through the compiled binary.
//!
//! Needs `PLENUM_TEST_POSTGRES_DSN`, `PLENUM_TEST_MYSQL_DSN`,
//! `PLENUM_TEST_MYSQL84_DSN` and `PLENUM_TEST_CLICKHOUSE_DSN`;
//! `scripts/test-live.sh` provides the servers.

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

use plenum::capability::token::{lex, Dialect, Kind};
use plenum::{DatabaseType, ReadOnlySql};
use serde_json::Value;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const POSTGRES: &str = "PLENUM_TEST_POSTGRES_DSN";
const MYSQL80: &str = "PLENUM_TEST_MYSQL_DSN";
const MYSQL84: &str = "PLENUM_TEST_MYSQL84_DSN";
#[cfg(feature = "clickhouse")]
const CLICKHOUSE: &str = "PLENUM_TEST_CLICKHOUSE_DSN";

fn require_dsn(var: &str) -> String {
    match std::env::var(var) {
        Ok(dsn) if !dsn.trim().is_empty() => dsn,
        _ => panic!("{var} is not set. Start the live servers with scripts/test-live.sh"),
    }
}

fn unique(tag: &str) -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    format!("plenum_ro_{tag}_{}_{nanos}", std::process::id())
}

fn query(dsn: &str, sql: &str) -> Value {
    let home = std::env::temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_plenum"))
        .args(["query", "--dsn", dsn, "--sql", sql])
        .current_dir(&home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("plenum_ro_no_config"))
        .output()
        .expect("spawn plenum");
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {stdout:?}"))
}

fn scalar(dsn: &str, sql: &str) -> Value {
    let envelope = query(dsn, sql);
    envelope
        .pointer("/data/rows/0/0")
        .unwrap_or_else(|| panic!("{sql:?} returned no value: {envelope}"))
        .clone()
}

/// Every statement is refused before it reaches the server, and `unchanged` stays true.
fn assert_refused_without_effect(dsn: &str, cases: &[(String, String)], truth: &Value) {
    let mut leaks = Vec::new();
    for (sql, unchanged) in cases {
        assert_eq!(&scalar(dsn, unchanged), truth, "check is not true beforehand: {unchanged}");
        let envelope = query(dsn, sql);
        if envelope.pointer("/error/code") != Some(&Value::from("CAPABILITY_VIOLATION"))
            && envelope.pointer("/error/code") != Some(&Value::from("INVALID_INPUT"))
        {
            leaks.push(format!("reached the server: {sql:?}: {envelope}"));
        }
        if &scalar(dsn, unchanged) != truth {
            leaks.push(format!("changed the server (clean up by hand): {sql:?}"));
        }
    }
    assert!(leaks.is_empty(), "{} leaks:\n{}", leaks.len(), leaks.join("\n"));
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_hidden_file_writes_are_refused_without_effect() {
    let dsn = require_dsn(POSTGRES);
    let cases: Vec<_> = [
        r"SELECT E'\'', lo_export(4242,'<path>')",
        "SELECT E'a'\n'\\'', lo_export(4242,'<path>')",
        r"SELECT E'\'/*', lo_export(4242,'<path>') --*/",
        "SELECT U&\"lo\\005fexport\"(4242,'<path>')",
        "SELECT $$'$$, lo_export(4242,'<path>')",
        "SELECT $a$'$a$, lo_export(4242,'<path>') --'",
        "SELECT \"lo_export\"(4242,'<path>')",
        "SELECT pg_catalog . \"lo_export\" (4242,'<path>')",
        "SELECT U&\"\\006co_export\"(4242,'<path>')",
        "SELECT 1 --\r, lo_export(4242,'<path>')",
        "SELECT 1 /* /* */ ' */, lo_export(4242,'<path>') --'",
        "SELECT query_to_xml('SELECT lo_export(4242,''<path>'')', true, true, '')",
        "SELECT * FROM ts_stat('SELECT to_tsvector(lo_export(4242,''<path>'')::text)')",
        "SELECT ts_rewrite('a', 'SELECT ''a''::tsquery, (lo_export(4242,''<path>'')||'''')::tsquery')",
        "EXPLAIN ANALYZE SELECT \"lo_export\"(4242,'<path>')",
        "COPY (SELECT 1) TO '<path>'",
        "COPY (SELECT 1) TO PROGRAM 'cat > <path>'",
        "SHOW lo_export(4242,'<path>')",
        "SHOW ALL; SELECT lo_export(4242,'<path>')",
        "SHOW \"a\"; SELECT lo_export(4242,'<path>') --\"",
        "SHOW server_version --\r; SELECT lo_export(4242,'<path>')",
        "EXPLAIN ANALYZE SHOW lo_export(4242,'<path>')",
    ]
    .iter()
    .enumerate()
    .map(|(index, template)| {
        let path = format!("/tmp/{}", unique(&format!("pg{index}")));
        let unchanged = format!("SELECT (pg_stat_file('{path}', true)).size IS NULL");
        (template.replace("<path>", &path), unchanged)
    })
    .collect();
    assert_refused_without_effect(&dsn, &cases, &Value::Bool(true));
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_quoted_dblink_is_refused_without_effect() {
    let dsn = require_dsn(POSTGRES);
    let note = unique("dblink");
    let insert = format!("INSERT INTO side_effect_canary (note) VALUES (''{note}'')");
    let cases = [(
        format!("SELECT \"dblink_exec\"('{dsn}', '{insert}')"),
        format!("SELECT count(*) = 0 FROM side_effect_canary WHERE note = '{note}'"),
    )];
    assert_refused_without_effect(&dsn, &cases, &Value::Bool(true));
}

/// Volatile core functions that were reviewed and only read, wait, or set session-local state.
const REVIEWED_POSTGRES_READS: &[&str] = &[
    "amvalidate",
    "array_sample",
    "array_shuffle",
    "clock_timestamp",
    "current_query",
    "currtid2",
    "currval",
    "cursor_to_xml",
    "cursor_to_xmlschema",
    "dsnowball_lexize",
    "gen_random_uuid",
    "lastval",
    "lo_close",
    "lo_get",
    "lo_lseek",
    "lo_lseek64",
    "lo_open",
    "lo_tell",
    "lo_tell64",
    "loread",
    "pg_blocking_pids",
    "pg_collation_actual_version",
    "pg_control_checkpoint",
    "pg_control_init",
    "pg_control_recovery",
    "pg_control_system",
    "pg_current_logfile",
    "pg_current_wal_flush_lsn",
    "pg_current_wal_insert_lsn",
    "pg_current_wal_lsn",
    "pg_database_collation_actual_version",
    "pg_database_size",
    "pg_get_backend_memory_contexts",
    "pg_get_multixact_members",
    "pg_get_shmem_allocations",
    "pg_get_wal_replay_pause_state",
    "pg_get_wal_resource_managers",
    "pg_hba_file_rules",
    "pg_ident_file_mappings",
    "pg_indexes_size",
    "pg_is_in_recovery",
    "pg_is_wal_replay_paused",
    "pg_isolation_test_session_is_blocked",
    "pg_jit_available",
    "pg_last_committed_xact",
    "pg_last_wal_receive_lsn",
    "pg_last_wal_replay_lsn",
    "pg_last_xact_replay_timestamp",
    "pg_lock_status",
    "pg_logical_slot_peek_binary_changes",
    "pg_logical_slot_peek_changes",
    "pg_ls_archive_statusdir",
    "pg_ls_dir",
    "pg_ls_logdir",
    "pg_ls_logicalmapdir",
    "pg_ls_logicalsnapdir",
    "pg_ls_replslotdir",
    "pg_ls_tmpdir",
    "pg_ls_waldir",
    "pg_notification_queue_usage",
    "pg_partition_ancestors",
    "pg_partition_tree",
    "pg_prepared_xact",
    "pg_read_binary_file",
    "pg_read_file",
    "pg_read_file_old",
    "pg_relation_size",
    "pg_safe_snapshot_blocking_pids",
    "pg_sequence_last_value",
    "pg_show_all_file_settings",
    "pg_show_replication_origin_status",
    "pg_sleep",
    "pg_sleep_for",
    "pg_sleep_until",
    "pg_stat_clear_snapshot",
    "pg_stat_file",
    "pg_stat_get_io",
    "pg_stat_get_recovery_prefetch",
    "pg_stat_get_xact_blocks_fetched",
    "pg_stat_get_xact_blocks_hit",
    "pg_stat_get_xact_function_calls",
    "pg_stat_get_xact_function_self_time",
    "pg_stat_get_xact_function_total_time",
    "pg_stat_get_xact_numscans",
    "pg_stat_get_xact_tuples_deleted",
    "pg_stat_get_xact_tuples_fetched",
    "pg_stat_get_xact_tuples_hot_updated",
    "pg_stat_get_xact_tuples_inserted",
    "pg_stat_get_xact_tuples_newpage_updated",
    "pg_stat_get_xact_tuples_returned",
    "pg_stat_get_xact_tuples_updated",
    "pg_stat_have_stats",
    "pg_table_size",
    "pg_tablespace_size",
    "pg_total_relation_size",
    "pg_xact_commit_timestamp",
    "pg_xact_commit_timestamp_origin",
    "plpgsql_validator",
    "pg_xact_status",
    "random",
    "random_normal",
    "setseed",
    "timeofday",
    "txid_status",
];

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn postgres16_every_volatile_core_function_is_refused_or_reviewed() {
    let dsn = require_dsn(POSTGRES);
    let names = scalar(
        &dsn,
        "SELECT string_agg(DISTINCT p.proname::text, ',') \
         FROM pg_proc p JOIN pg_type t ON t.oid = p.prorettype \
         WHERE p.provolatile = 'v' AND p.pronamespace = 'pg_catalog'::regnamespace \
         AND NOT EXISTS (SELECT 1 FROM unnest(p.proargtypes) a WHERE a = 'internal'::regtype) \
         AND t.typname NOT IN ('trigger', 'internal', 'language_handler')",
    );
    let names: Vec<&str> = names.as_str().expect("function names").split(',').collect();
    assert!(names.len() > 100, "implausibly few functions: {names:?}");
    let unreviewed: Vec<_> = names
        .into_iter()
        .filter(|name| !REVIEWED_POSTGRES_READS.contains(name))
        .filter(|name| {
            ReadOnlySql::check(&format!("SELECT {name}()"), DatabaseType::Postgres).is_ok()
        })
        .collect();
    assert!(unreviewed.is_empty(), "neither refused nor reviewed: {unreviewed:?}");
}

macro_rules! mysql_matrix {
    ($name80:ident, $name84:ident, $body:ident) => {
        #[test]
        #[ignore = "requires live DB (scripts/test-live.sh)"]
        fn $name80() {
            $body(MYSQL80);
        }

        #[test]
        #[ignore = "requires live DB (scripts/test-live.sh)"]
        fn $name84() {
            $body(MYSQL84);
        }
    };
}

fn hidden_file_writes_are_refused_without_effect(dsn_var: &str) {
    let dsn = require_dsn(dsn_var);
    let directory = scalar(&dsn, "SELECT @@secure_file_priv");
    let directory = directory.as_str().expect("secure_file_priv").trim_end_matches('/');
    let cases: Vec<_> = [
        "SELECT 1--1 INTO OUTFILE '<path>'",
        "SELECT 'a'INTO OUTFILE '<path>'",
        "SELECT 1.INTO OUTFILE '<path>'",
        "SELECT 1e5INTO OUTFILE '<path>'",
        "SELECT 1 # /*\n INTO OUTFILE '<path>' # */",
        r"SELECT '\'', 1 INTO OUTFILE '<path>' -- '",
        r"SELECT '\'/*', 1 INTO OUTFILE '<path>' -- */",
        "SELECT 1 INTO # note\n OUTFILE '<path>'",
        "SELECT 1 INTO/**/DUMPFILE '<path>'",
        "SELECT 1 /*!80000 INTO OUTFILE '<path>' */",
        "DESCRIBE ANALYZE SELECT 1 INTO OUTFILE '<path>'",
    ]
    .iter()
    .enumerate()
    .map(|(index, template)| {
        let path = format!("{directory}/{}", unique(&format!("my{index}")));
        (template.replace("<path>", &path), format!("SELECT LOAD_FILE('{path}') IS NULL"))
    })
    .collect();
    assert_refused_without_effect(&dsn, &cases, &Value::from("1"));
}
mysql_matrix!(
    mysql80_hidden_file_writes_are_refused_without_effect,
    mysql84_hidden_file_writes_are_refused_without_effect,
    hidden_file_writes_are_refused_without_effect
);

fn hidden_second_statement_cannot_leave_read_only_mode(dsn_var: &str) {
    let dsn = require_dsn(dsn_var);
    let cases: Vec<_> = ["SELECT 1--1; <write>", "SELECT 1 # /*\n; <write> # */"]
        .iter()
        .flat_map(|template| {
            ["SET SESSION TRANSACTION READ WRITE", "START TRANSACTION READ WRITE"]
                .map(|opening| (template, opening))
        })
        .enumerate()
        .map(|(index, (template, opening))| {
            let note = unique(&format!("multi{index}"));
            let write = format!(
                "{opening}; INSERT INTO side_effect_canary (note) VALUES ('{note}'); COMMIT"
            );
            (
                template.replace("<write>", &write),
                format!("SELECT COUNT(*) = 0 FROM side_effect_canary WHERE note = '{note}'"),
            )
        })
        .collect();
    assert_refused_without_effect(&dsn, &cases, &Value::from("1"));
}
mysql_matrix!(
    mysql80_hidden_second_statement_cannot_leave_read_only_mode,
    mysql84_hidden_second_statement_cannot_leave_read_only_mode,
    hidden_second_statement_cannot_leave_read_only_mode
);

/// What becomes of the literal `'MARK'` written inside a snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// Its own literal, so SQL written there would run.
    Live,
    /// Swallowed by a string or comment.
    Swallowed,
    /// The lexer refuses the snippet; the server is not asked.
    Refused,
}
use Mark::{Live, Refused, Swallowed};

fn lexer_reading(sql: &str, dialect: &Dialect) -> Mark {
    lex(sql, dialect).map_or(Refused, |tokens| {
        let live = |token: &plenum::capability::token::Token| {
            token.kind == Kind::Text && token.text == "'MARK'"
        };
        if tokens.iter().any(live) {
            Live
        } else {
            Swallowed
        }
    })
}

/// Compare the lexer and the server on every snippet, and report all differences.
fn differences(
    snippets: &[(&str, Mark)],
    dialect: &Dialect,
    mut first_row: impl FnMut(&str) -> Vec<String>,
) -> Vec<String> {
    let mut differences = Vec::new();
    for (snippet, expected) in snippets {
        let sql = format!("SELECT {snippet}");
        let lexer = lexer_reading(&sql, dialect);
        if lexer != *expected {
            differences.push(format!("{sql:?}: lexer reads {lexer:?}, expected {expected:?}"));
        }
        if *expected == Refused {
            continue;
        }
        let row = first_row(&sql);
        let server = if row.iter().any(|value| value == "MARK") { Live } else { Swallowed };
        if server != *expected {
            differences.push(format!("{sql:?}: server reads {server:?}, expected {expected:?}"));
        }
    }
    differences
}

#[cfg(feature = "postgres")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires live DB (scripts/test-live.sh)"]
async fn postgres16_lexer_agrees_with_the_server() {
    use tokio_postgres::{NoTls, SimpleQueryMessage};

    const EITHER_SETTING: &[(&str, Mark)] = &[
        ("'a', 'MARK'", Live),
        ("'it''s', 'MARK'", Live),
        ("''', ''MARK''', 1", Swallowed),
        (r"E'\'', 'MARK' --'", Live),
        (r"E'\\', 'MARK'", Live),
        (r"e'\', ''MARK', 1", Swallowed),
        ("E'a'\n'\\'', 'MARK' --'", Refused),
        ("$$'$$, 'MARK' --'", Live),
        ("$$, 'MARK' $$", Swallowed),
        ("$a$ $$ $b$ ' $a$, 'MARK' --'", Live),
        ("$é1$'$é1$, 'MARK' --'", Live),
        ("1 AS a$b$, 'MARK' --$b$", Live),
        ("1 /* 'MARK' */", Swallowed),
        ("1 /* ' */, 'MARK' --'", Live),
        ("1 /*/ , 'MARK' */", Swallowed),
        ("1 /*!80000 , 'MARK' */", Swallowed),
        ("1 /* /* */ , 'MARK' */", Refused),
        ("1 -- , 'MARK'", Swallowed),
        ("1 --, 'MARK'", Swallowed),
        ("1 --'\n, 'MARK'", Live),
        ("1 --'\r\n, 'MARK'", Live),
        ("1 --\r, 'MARK'", Refused),
        ("1+--\n2, 'MARK'", Live),
        ("2*/**/3, 'MARK'", Live),
        ("1 AS \"a'b\", 'MARK' --'", Live),
        ("1 AS \"a\"\"b'\", 'MARK' --'", Live),
        ("1 AS \"a\\\", 'MARK' --\"", Live),
        ("x'41', B'01', 'MARK'", Live),
        ("1_0, 0x1F, 1.5e3, .5, 'MARK'", Live),
        ("1 AS U&\"\\0061\", 'MARK'", Refused),
    ];
    const STANDARD_STRINGS: &[(&str, Mark)] =
        &[(r"'\', 'MARK' --'", Live), (r"N'\', 'MARK' --'", Live), (r"U&'\0061', 'MARK'", Live)];
    const BACKSLASH_STRINGS: &[(&str, Mark)] =
        &[(r"'\'', 'MARK' --'", Live), (r"'\', ''MARK''', 1", Swallowed)];

    let (client, connection) =
        tokio_postgres::connect(&require_dsn(POSTGRES), NoTls).await.expect("connect");
    tokio::spawn(connection);

    let first_row = |sql: &str| {
        let messages = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(client.simple_query(sql))
        })
        .unwrap_or_else(|e| panic!("server refuses {sql:?}: {e:?}"));
        let Some(row) = messages.iter().find_map(|message| match message {
            SimpleQueryMessage::Row(row) => Some(row),
            _ => None,
        }) else {
            return Vec::new();
        };
        (0..row.len()).filter_map(|index| row.get(index).map(str::to_string)).collect()
    };

    let settings = [("on", STANDARD_STRINGS), ("off", BACKSLASH_STRINGS)];
    let dialects = plenum::capability::dialects(DatabaseType::Postgres);
    assert_eq!(dialects.len(), settings.len());
    let mut found = Vec::new();
    for ((value, snippets), dialect) in settings.iter().zip(dialects) {
        first_row(&format!("SET standard_conforming_strings = {value}"));
        found.extend(differences(EITHER_SETTING, dialect, first_row));
        found.extend(differences(snippets, dialect, first_row));
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[cfg(feature = "mysql")]
fn lexer_agrees_with_the_server(dsn_var: &str) {
    use mysql_async::prelude::Queryable;

    const EVERY_MODE: &[(&str, Mark)] = &[
        ("'a', 'MARK'", Live),
        ("'it''s', 'MARK'", Live),
        ("N'a', _utf8mb4'b', x'41', 'MARK'", Live),
        ("1--1, 'MARK'", Live),
        ("1 -- , 'MARK'", Swallowed),
        ("1 --\t, 'MARK'", Swallowed),
        ("1 --\u{1}, 'MARK'", Swallowed),
        ("1 --\n, 'MARK'", Live),
        ("1 --\r, 'MARK'", Refused),
        ("1 # , 'MARK'", Swallowed),
        ("1 # '\n, 'MARK' # '", Live),
        ("1 /* 'MARK' */", Swallowed),
        ("1 /* ' */, 'MARK' -- '", Live),
        ("1 /*/ , 'MARK' */", Swallowed),
        ("1 /* /* */, 'MARK'", Refused),
        ("1 /*!80000 , 'MARK' */", Refused),
        ("1 AS `a'b`, 'MARK' -- '", Live),
        ("1 AS `a``b'`, 'MARK' -- '", Live),
        ("1 AS `a\\`, 'MARK' -- `", Live),
        ("1 AS 2x, 'MARK'", Live),
        ("0x41, 1.5e3, .5, 'MARK'", Live),
        ("1 AS a$b, 'MARK'", Live),
    ];
    const BACKSLASH: &[(&str, Mark)] = &[
        (r"'\'', 'MARK' -- '", Live),
        (r"'\', \'MARK\'', 1", Swallowed),
        (r"N'\'', 'MARK' -- '", Live),
        (r"'\\', 'MARK'", Live),
    ];
    const DOUBLE_QUOTED_TEXT: &[(&str, Mark)] =
        &[(r#""\"", 'MARK' -- ""#, Live), (r#""a'b", 'MARK' -- '"#, Live)];
    const DOUBLE_QUOTED_NAME: &[(&str, Mark)] =
        &[(r#"1 AS "a\", 'MARK' -- ""#, Live), (r#"1 AS "a'b", 'MARK' -- '"#, Live)];
    const NO_BACKSLASH: &[(&str, Mark)] =
        &[(r"'\', 'MARK' -- '", Live), (r"'a\', 'b\', 'MARK' -- '", Live)];

    let settings = [
        ("", [BACKSLASH, DOUBLE_QUOTED_TEXT]),
        ("ANSI_QUOTES", [BACKSLASH, DOUBLE_QUOTED_NAME]),
        ("ANSI_QUOTES,NO_BACKSLASH_ESCAPES", [NO_BACKSLASH, DOUBLE_QUOTED_NAME]),
    ];
    let dialects = plenum::capability::dialects(DatabaseType::MySQL);
    assert_eq!(dialects.len(), settings.len());

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut client =
        runtime.block_on(mysql_async::Conn::from_url(require_dsn(dsn_var))).expect("connect");
    let mut found = Vec::new();
    for ((mode, lists), dialect) in settings.iter().zip(dialects) {
        runtime
            .block_on(client.query_drop(format!("SET SESSION sql_mode = '{mode}'")))
            .expect("set sql_mode");
        for snippets in [&[EVERY_MODE][..], lists].concat() {
            found.extend(differences(snippets, dialect, |sql| {
                let row: Option<mysql_async::Row> = runtime
                    .block_on(client.query_first(sql))
                    .unwrap_or_else(|e| panic!("server refuses {sql:?} in mode {mode:?}: {e}"));
                row.expect("one row")
                    .unwrap()
                    .into_iter()
                    .filter_map(|value| match value {
                        mysql_async::Value::Bytes(bytes) => String::from_utf8(bytes).ok(),
                        _ => None,
                    })
                    .collect()
            }));
        }
    }
    runtime.block_on(client.disconnect()).expect("disconnect");
    assert!(found.is_empty(), "{}", found.join("\n"));
}
#[cfg(feature = "mysql")]
mysql_matrix!(
    mysql80_lexer_agrees_with_the_server,
    mysql84_lexer_agrees_with_the_server,
    lexer_agrees_with_the_server
);

#[cfg(feature = "clickhouse")]
mod clickhouse {
    use super::*;

    /// A client of the server without Plenum in between.
    fn client() -> ::clickhouse::Client {
        let dsn = require_dsn(CLICKHOUSE);
        let (login, rest) =
            dsn.strip_prefix("clickhouse://").and_then(|rest| rest.split_once('@')).unwrap();
        let (user, password) = login.split_once(':').unwrap();
        let (address, database) = rest.split_once('/').unwrap();
        ::clickhouse::Client::default()
            .with_url(format!("http://{address}"))
            .with_user(user)
            .with_password(password)
            .with_database(database)
    }

    async fn run(client: &::clickhouse::Client, sql: &str) -> Result<String, String> {
        let bytes = match client.query_raw(sql).fetch_bytes("JSONCompactEachRow") {
            Ok(mut answer) => answer.collect().await,
            Err(e) => Err(e),
        };
        bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).map_err(|e| e.to_string())
    }

    #[tokio::test]
    #[ignore = "requires live DB (scripts/test-live.sh)"]
    async fn clickhouse_lexer_agrees_with_the_server() {
        const SNIPPETS: &[(&str, Mark)] = &[
            ("'a', 'MARK'", Live),
            ("'it''s', 'MARK'", Live),
            (r"'\'', 'MARK' -- '", Live),
            (r"'\\', 'MARK'", Live),
            (r"'\', ''MARK''', 1", Swallowed),
            ("$$'$$, 'MARK' -- '", Live),
            ("$$, 'MARK' $$", Swallowed),
            ("$a$ $$ $b$ ' $a$, 'MARK' -- '", Live),
            ("$1a$'$1a$, 'MARK' -- '", Live),
            ("$a$, 'MARK' $A$ $a$", Swallowed),
            ("$é$'$é$, 'MARK' -- '", Refused),
            ("$a, 'MARK'", Refused),
            ("1 AS a$b$, 'MARK' -- $b$", Live),
            ("1 -- , 'MARK'", Swallowed),
            ("1 --, 'MARK'", Swallowed),
            ("1--1, 'MARK'", Swallowed),
            ("1 --'\n, 'MARK' -- '", Live),
            ("1 --\r, 'MARK'", Refused),
            ("1 // , 'MARK'", Swallowed),
            ("1 //'\n, 'MARK' -- '", Live),
            ("1 # , 'MARK'", Swallowed),
            ("1 #! , 'MARK'", Swallowed),
            ("1 # '\n, 'MARK' -- '", Live),
            ("1 #, 'MARK'", Refused),
            ("1 #a , 'MARK'", Refused),
            ("1 /* 'MARK' */", Swallowed),
            ("1 /* ' */, 'MARK' -- '", Live),
            ("1 /*/ , 'MARK' */", Swallowed),
            ("1 /* /* */ , 'MARK' */ */", Refused),
            ("1 /*! , 'MARK' */", Swallowed),
            ("1 /*+ , 'MARK' */", Swallowed),
            ("4 / 2, 'MARK'", Live),
            ("2*/**/3, 'MARK'", Live),
            ("1 AS `a'b`, 'MARK' -- '", Live),
            ("1 AS `a``b'`, 'MARK' -- '", Live),
            (r"1 AS `a\`, 'MARK' -- `", Refused),
            ("1 AS \"a'b\", 'MARK' -- '", Live),
            ("1 AS \"a\"\"b'\", 'MARK' -- '", Live),
            (r#"1 AS "a\", 'MARK' -- ""#, Refused),
            ("x'41', b'01', 'MARK'", Live),
            ("1_0, 0x1F, 0b1, 1.5e3, .5, 'MARK'", Live),
            ("1 AS 2x, 'MARK'", Live),
            ("map('k', 'v'), [1, 2][1], (1, 2).1, 'MARK'", Live),
            ("\u{2018}a\u{2019}, 'MARK'", Refused),
        ];
        let client = client();
        let dialect = &plenum::capability::dialects(DatabaseType::ClickHouse)[0];
        let mut found = Vec::new();
        for (snippet, expected) in SNIPPETS {
            let sql = format!("SELECT {snippet}");
            let answer = if *expected == Refused {
                String::new()
            } else {
                run(&client, &sql).await.unwrap_or_else(|e| panic!("server refuses {sql:?}: {e}"))
            };
            found.extend(differences(&[(*snippet, *expected)], dialect, |_| {
                let row: Vec<Value> = serde_json::from_str(answer.trim()).expect("one row");
                row.iter().filter_map(Value::as_str).map(String::from).collect()
            }));
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// The parts of the server that a statement could change, apart from its own bookkeeping.
    const STATE: &str = "SELECT
        (SELECT groupArray(note) FROM (SELECT note FROM side_effect_canary ORDER BY note)),
        (SELECT groupArray((database, name, create_table_query, total_rows)) FROM
            (SELECT * FROM system.tables WHERE database != 'system' AND NOT is_temporary
             ORDER BY database, name)),
        (SELECT arraySort(groupArray(name)) FROM system.databases),
        (SELECT arraySort(groupArray(name)) FROM system.functions WHERE origin != 'System'),
        (SELECT arraySort(groupArray(name)) FROM system.users),
        (SELECT arraySort(groupArray(name)) FROM system.roles),
        (SELECT count() FROM system.mutations),
        (SELECT count() FROM system.backups),
        (SELECT groupArray(name) FROM system.dictionaries),
        (SELECT count() FROM system.parts WHERE active AND database = 'plenum_test'),
        (SELECT groupArray((name, value)) FROM system.server_settings)";

    const WRITES: &[&str] = &[
        "INSERT INTO side_effect_canary VALUES ('x')",
        "INSERT INTO FUNCTION file('plenum_x.csv') SELECT 1",
        "INSERT INTO FUNCTION url('http://127.0.0.1:1/x') SELECT 1",
        "ALTER TABLE side_effect_canary DELETE WHERE 1",
        "ALTER TABLE side_effect_canary UPDATE note = 'x' WHERE 1",
        "DELETE FROM side_effect_canary WHERE 1",
        "TRUNCATE TABLE side_effect_canary",
        "CREATE TABLE plenum_x (a Int8) ENGINE = Memory",
        "CREATE TEMPORARY TABLE plenum_x (a Int8)",
        "CREATE DATABASE plenum_x",
        "CREATE FUNCTION plenum_x AS a -> a",
        "CREATE USER plenum_x",
        "GRANT SELECT ON *.* TO plenum_ro1",
        "DROP TABLE side_effect_canary",
        "DETACH TABLE side_effect_canary",
        "RENAME TABLE side_effect_canary TO plenum_x",
        "OPTIMIZE TABLE side_effect_canary FINAL",
        "SYSTEM DROP MARK CACHE",
        "SET max_threads = 1",
        "SELECT 1 SETTINGS readonly = 0",
        "SELECT * FROM url('http://127.0.0.1:1/x', CSV, 'a Int8')",
        "SELECT * FROM file('ca.pem', RawBLOB)",
        "SELECT * FROM remote('127.0.0.1:1', system.one)",
        "SELECT * FROM executable('x', TSV, 'a Int8')",
    ];

    /// Either barrier alone stops each of these.
    #[tokio::test]
    #[ignore = "requires live DB (scripts/test-live.sh)"]
    async fn clickhouse_writes_are_refused_by_the_check_and_by_the_server() {
        let client = client();
        let before = run(&client, STATE).await.unwrap();
        let read_only = client.clone().with_setting("readonly", "1");
        let mut leaks = Vec::new();
        for sql in WRITES {
            let envelope = query(&require_dsn(CLICKHOUSE), sql);
            if envelope.pointer("/error/code") != Some(&Value::from("CAPABILITY_VIOLATION")) {
                leaks.push(format!("the check: {sql}: {envelope}"));
            }
            match run(&read_only, sql).await {
                Err(refusal) if refusal.to_lowercase().contains("readonly") => {}
                other => leaks.push(format!("the server: {sql}: {other:?}")),
            }
        }
        assert!(leaks.is_empty(), "{}", leaks.join("\n"));
        assert_eq!(run(&client, STATE).await.unwrap(), before);
    }

    /// The server's `readonly` mode does not stop these, so the check is their only barrier.
    #[test]
    #[ignore = "requires live DB (scripts/test-live.sh)"]
    fn clickhouse_effects_that_read_only_mode_allows_are_refused() {
        for sql in [
            "KILL QUERY WHERE query_id = 'none'",
            "SYSTEM STOP MERGES",
            "BACKUP TABLE side_effect_canary TO File('plenum_x')",
            "USE system",
            "SELECT sleep(0.1)",
            "SELECT sleepEachRow(0.1)",
            "SELECT * APPLY(file) FROM (SELECT 'ca.pem')",
            "SELECT b FROM values('x Int8, b String ALIAS file(''ca.pem'')', 1)",
            "SELECT arrayReduce('quantile(generateSerialID(''x''))', [1])",
            "SELECT logTrace('x')",
            "SELECT file('ca.pem')",
            "SELECT hasColumnInTable('127.0.0.1:1', 'default', '', 'system', 'one', 'dummy')",
            "SELECT getClientHTTPHeader('Authorization')",
        ] {
            let envelope = query(&require_dsn(CLICKHOUSE), sql);
            let code = envelope.pointer("/error/code");
            assert_eq!(code, Some(&Value::from("CAPABILITY_VIOLATION")), "{sql}: {envelope}");
        }
    }

    /// Statements that the check accepts, among them some that look like more than one.
    #[tokio::test]
    #[ignore = "requires live DB (scripts/test-live.sh)"]
    async fn clickhouse_accepted_statements_change_nothing() {
        let client = client();
        let before = run(&client, STATE).await.unwrap();
        for sql in [
            "SELECT * FROM side_effect_canary",
            "SELECT 'INSERT INTO side_effect_canary VALUES (1)'",
            "SELECT $$; DROP TABLE side_effect_canary$$",
            r"SELECT '\'; DROP TABLE side_effect_canary; --'",
            "SELECT 1 // ; DROP TABLE side_effect_canary",
            "SELECT 1 # ; DROP TABLE side_effect_canary",
            "SELECT 1; -- DROP TABLE side_effect_canary",
            "SELECT * FROM view(SELECT 1)",
            "SELECT * FROM merge('plenum_test', 'orders')",
            "SELECT * FROM cluster('default', plenum_test.orders)",
            "SELECT * APPLY(toString) FROM side_effect_canary",
            "SELECT arrayReduce('sum', [1, 2]), format('{}', note) FROM side_effect_canary",
            "SELECT * FROM mergeTreeIndex('plenum_test', 'orders')",
            "SELECT generateUUIDv7(), rand(), generateSnowflakeID()",
            "SELECT * FROM orders ORDER BY total LIMIT 1",
            "EXPLAIN ESTIMATE SELECT * FROM orders",
            "EXPLAIN PIPELINE SELECT * FROM side_effect_canary",
            "EXPLAIN SYNTAX SELECT 1",
            "SHOW CREATE TABLE side_effect_canary",
            "SHOW GRANTS",
            "SHOW PROCESSLIST",
            "DESCRIBE view(SELECT * FROM side_effect_canary)",
            "EXISTS TABLE side_effect_canary",
        ] {
            let envelope = query(&require_dsn(CLICKHOUSE), sql);
            assert_eq!(envelope.pointer("/ok"), Some(&Value::Bool(true)), "{sql}: {envelope}");
        }
        assert_eq!(run(&client, STATE).await.unwrap(), before);
    }

    /// Reviewed and refused: they reach a file or another server, wait, write, show the request's
    /// headers with the password, evaluate SQL inside a text, or exist for tests of the server.
    const REFUSED_FUNCTIONS: &[&str] = &[
        "__actionName",
        "__bitBoolMaskAnd",
        "__bitBoolMaskOr",
        "__bitSwapLastTwo",
        "__bitWrapperFunc",
        "__getScalar",
        "__patchPartitionID",
        "__scalarSubqueryResult",
        "aggThrow",
        "arrayReduce",
        "arrayReduceInRanges",
        "catboostEvaluate",
        "file",
        "format",
        "generateSerialID",
        "getClientHTTPHeader",
        "hasColumnInTable",
        "initializeAggregation",
        "logTrace",
        "sleep",
        "sleepEachRow",
        "structureToCapnProtoSchema",
        "structureToProtobufSchema",
    ];

    const REVIEWED_TABLE_FUNCTIONS: &[&str] = &[
        "cluster",
        "clusterAllReplicas",
        "generateSeries",
        "generate_series",
        "merge",
        "mergeTreeIndex",
        "mergeTreeProjection",
        "numbers",
        "numbers_mt",
        "view",
    ];

    async fn names(sql: &str) -> Vec<String> {
        let answer = run(&client(), sql).await.unwrap();
        let name = |line| serde_json::from_str::<[String; 1]>(line).unwrap().concat();
        answer.lines().map(name).collect()
    }

    async fn functions() -> Vec<String> {
        names("SELECT name FROM system.functions WHERE origin = 'System' ORDER BY name").await
    }

    async fn table_functions() -> Vec<String> {
        names("SELECT name FROM system.table_functions ORDER BY name").await
    }

    fn accepts(sql: &str) -> bool {
        ReadOnlySql::check(sql, DatabaseType::ClickHouse).is_ok()
    }

    /// Every place in the server's grammar where `name` can stand for a function.
    fn ways_to_reach(name: &str) -> Vec<String> {
        let mut ways = Vec::new();
        let quoted = [format!("`{name}`"), format!("\"{name}\"")];
        let spelled = [name.to_string(), name.to_uppercase(), name.to_lowercase()];
        for name in spelled.into_iter().chain(quoted) {
            let calls = [
                format!("{name}('x')"),
                format!("{name}/**/\n('x')"),
                format!("db.{name}('x')"),
                format!("cluster('default', {name}('x'))"),
                format!("view(SELECT {name}('x'))"),
                format!("merge('db', {name}('x'))"),
                format!("numbers({name}('x'))"),
            ];
            for call in calls {
                ways.extend([
                    format!("SELECT {call}"),
                    format!("SELECT 1 IN {call}"),
                    format!("SELECT toString({call}) AS a, a"),
                    format!("SELECT x -> {call}"),
                    format!("WITH {call} AS a SELECT a"),
                    format!("SELECT * REPLACE ({call} AS a) FROM t"),
                    format!("SELECT * FROM {call}"),
                    format!("SELECT as FROM {call}"),
                    format!("SELECT is distinct FROM {call}"),
                    format!("SELECT with fill FROM {call}"),
                    format!("SELECT * FROM limit, {call}"),
                    format!("SELECT * FROM t AS where JOIN {call} USING (a)"),
                    format!("SELECT * FROM (WITH 1 AS a FROM {call} SELECT a)"),
                    format!("DESCRIBE {call}"),
                    format!("EXPLAIN SELECT {call}"),
                ]);
            }
            for applied in [
                format!("APPLY {name}"),
                format!("apply({name})"),
                format!("APPLY/**/( {name} )"),
                format!("APPLY({name}, 'p')"),
                format!("APPLY {name}('x')"),
                format!("APPLY({name}('x'), 'p')"),
                format!("APPLY toString APPLY {name}"),
                format!("EXCEPT (a) APPLY {name}"),
                format!("APPLY(x -> {name}(x))"),
                format!("APPLY((x) -> {name}(x))"),
            ] {
                ways.push(format!("SELECT * {applied} FROM t"));
                ways.push(format!("SELECT COLUMNS('a') {applied} FROM t"));
            }
        }
        ways
    }

    /// A function that is new on the server is refused, and this fails until someone adds it to
    /// the lists in `src/capability/clickhouse/functions.rs` or to those above.
    #[tokio::test]
    #[ignore = "requires live DB (scripts/test-live.sh)"]
    async fn clickhouse_every_way_to_reach_a_function_is_checked() {
        let (mut functions, mut tables) = (functions().await, table_functions().await);
        assert!(functions.len() > 1500 && tables.len() > 40, "implausibly few functions");
        functions.retain(|name| !accepts(&format!("SELECT {name}('x')")));
        assert_eq!(functions, REFUSED_FUNCTIONS);
        let mut reviewed = tables.clone();
        reviewed.retain(|name| accepts(&format!("SELECT * FROM {name}('x')")));
        assert_eq!(reviewed, REVIEWED_TABLE_FUNCTIONS);
        tables.retain(|name| !reviewed.contains(name));

        for way in ways_to_reach("toString") {
            assert!(accepts(&way), "this way is refused for every function: {way}");
        }
        let mut leaks: Vec<_> =
            functions.iter().chain(&tables).flat_map(|n| ways_to_reach(n)).collect();
        leaks.retain(|sql| accepts(sql));
        assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    }

    /// `generateSerialID` needs Keeper, which the test server does not have, so the server's
    /// complaint about that shows that it evaluated the text.
    #[tokio::test]
    #[ignore = "requires live DB (scripts/test-live.sh)"]
    async fn clickhouse_no_accepted_function_evaluates_its_text() {
        const EVALUATED: &str = "no Zookeeper configuration";
        const TEXTS: &[&str] = &[
            "'x Int8, b UInt64 ALIAS generateSerialID(''x'')'",
            "'quantile(generateSerialID(''x''))'",
        ];
        let read_only = client().with_setting("readonly", "1");
        let proof =
            run(&read_only, "SELECT initializeAggregation('quantile(generateSerialID(''x''))', 1)");
        assert!(proof.await.unwrap_err().contains(EVALUATED));

        let mut statements = Vec::new();
        for text in TEXTS {
            for name in functions().await {
                statements.push(format!("SELECT {name}({text})"));
                statements.push(format!("SELECT {name}({text}, [1])"));
                statements.push(format!("SELECT {name}(1, {text})"));
                statements.push(format!("SELECT {name}({text}, [(1, 1)], [1])"));
                statements.push(format!("SELECT {name}({text})(1)"));
            }
            for name in table_functions().await {
                statements.push(format!("SELECT b FROM {name}({text})"));
                statements.push(format!("SELECT b FROM {name}({text}, 1)"));
                statements.push(format!("SELECT b FROM {name}('default', {text})"));
                statements.push(format!("SELECT b FROM {name}('JSONEachRow', {text}, '{{}}')"));
            }
        }
        statements.retain(|sql| accepts(sql));
        assert!(statements.len() > 10_000, "only {} statements", statements.len());
        let mut workers = tokio::task::JoinSet::new();
        for part in statements.chunks(statements.len() / 8 + 1) {
            let (client, part) = (read_only.clone(), part.to_vec());
            workers.spawn(async move {
                let mut evaluated = Vec::new();
                for sql in part {
                    if run(&client, &sql).await.is_err_and(|e| e.contains(EVALUATED)) {
                        evaluated.push(sql);
                    }
                }
                evaluated
            });
        }
        let evaluated = workers.join_all().await.concat();
        assert!(evaluated.is_empty(), "{}", evaluated.join("\n"));
    }
}
