use super::{assert_accepted, assert_multi_statement, assert_reasons, assert_rejected};
use crate::engine::DatabaseType::Postgres;

#[test]
fn reads_are_accepted() {
    assert_accepted(
        Postgres,
        &[
            "SELECT * FROM users",
            "SELECT id, email FROM users",
            "SELECT * FROM users WHERE id IN (SELECT id FROM admins)",
            "SELECT 'data flowing into target' FROM events",
            "SELECT replace(name, 'a', 'b') FROM users",
            "SELECT data->>'k', tags @> ARRAY['x'], a[1:2], 1::text FROM t WHERE id = $1",
            "SELECT 1_000, 0x1F, 1.5e-3, .5, 10 % 3",
        ],
    );
}

#[test]
fn transaction_control_is_accepted() {
    assert_accepted(
        Postgres,
        &[
            "BEGIN",
            "BEGIN;",
            "BEGIN TRANSACTION",
            "START TRANSACTION",
            "START TRANSACTION ISOLATION LEVEL SERIALIZABLE, READ ONLY, DEFERRABLE",
            "COMMIT",
            "COMMIT AND NO CHAIN",
            "ROLLBACK",
            "ROLLBACK WORK",
            "ROLLBACK TO SAVEPOINT a",
            "ROLLBACK TO a",
            "SAVEPOINT a",
            "RELEASE a",
            "RELEASE SAVEPOINT \"a\"",
        ],
    );
}

#[test]
fn finishing_a_prepared_transaction_is_rejected() {
    assert_rejected(Postgres, &["COMMIT PREPARED 'x'", "ROLLBACK PREPARED 'x'"]);
}

#[test]
fn requesting_a_writable_transaction_is_rejected() {
    assert_rejected(Postgres, &["BEGIN READ WRITE", "START TRANSACTION READ WRITE"]);
}

#[test]
fn explain_of_a_read_is_accepted() {
    assert_accepted(
        Postgres,
        &[
            "EXPLAIN SELECT * FROM users",
            "EXPLAIN ANALYZE SELECT * FROM users",
            "EXPLAIN VERBOSE SELECT * FROM users",
            "EXPLAIN (FORMAT JSON) SELECT * FROM users",
            "EXPLAIN (FORMAT JSON, ANALYZE, VERBOSE) SELECT * FROM users",
            "EXPLAIN (ANALYZE true, BUFFERS off) SELECT * FROM users",
        ],
    );
}

#[test]
fn explain_of_a_write_is_rejected() {
    assert_rejected(
        Postgres,
        &[
            "EXPLAIN (FORMAT JSON) INSERT INTO users (name) VALUES ('x')",
            "EXPLAIN ANALYZE DELETE FROM users",
            "EXPLAIN ANALYZE CREATE TABLE t AS SELECT 1",
            "EXPLAIN ANALYZE EXECUTE prepared",
            "EXPLAIN (ANALYZE",
            "EXPLAIN",
        ],
    );
}

#[test]
fn select_into_a_new_table_is_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT * FROM users INTO backup",
            "SELECT id FROM users INTO TEMP backup",
            "SELECT id FROM users INTO TEMPORARY backup",
            "SELECT id FROM users INTO UNLOGGED backup",
            "SELECT * FROM users INTO TEMP TABLE temp_users",
            "SELECT id, email FROM users INTO email_dump",
            "WITH cte AS (SELECT * FROM users) SELECT * FROM cte INTO backup",
            "WITH cte AS (SELECT * FROM users) SELECT * INTO archive FROM cte",
            "SELECT 'a'INTO backup",
        ],
    );
}

#[test]
fn copy_is_rejected_everywhere() {
    assert_rejected(
        Postgres,
        &[
            "COPY users TO PROGRAM 'cat'",
            "COPY users FROM '/tmp/data.csv'",
            "WITH x AS (COPY users FROM '/tmp/data.csv') SELECT 1",
        ],
    );
}

#[test]
fn row_locking_reads_are_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT * FROM users FOR UPDATE",
            "SELECT * FROM users FOR NO KEY UPDATE",
            "SELECT * FROM users FOR SHARE",
            "SELECT * FROM users FOR KEY SHARE SKIP LOCKED",
        ],
    );
    assert_accepted(Postgres, &["SELECT share FROM portfolio"]);
}

#[test]
fn escape_string_quote_does_not_hide_a_call() {
    assert_rejected(
        Postgres,
        &[
            r"SELECT E'\'', lo_export(4242,'/tmp/x')",
            r"SELECT e'\'', lo_export(4242,'/tmp/x')",
            r"SELECT E'\'/*', lo_export(4242,'/tmp/x') --*/",
            r"SELECT E'\\\'', lo_export(4242,'/tmp/x')",
        ],
    );
    assert_accepted(
        Postgres,
        &[r"SELECT E'it\'s', E'a\nb'", r"SELECT E'\', lo_export(1)' AS note"],
    );
}

#[test]
fn escape_string_continued_on_the_next_line_does_not_hide_a_call() {
    assert_rejected(
        Postgres,
        &[
            "SELECT E'a'\n'\\'', lo_export(4242,'/tmp/x')",
            "SELECT E'a'\n'\\'/*', '\\', lo_export(4242, chr(120)) -- ' */",
            "SELECT E'a' -- note\n '\\'', lo_export(4242,'/tmp/x')",
        ],
    );
}

#[test]
fn quote_whose_meaning_depends_on_standard_conforming_strings_is_rejected() {
    assert_rejected(
        Postgres,
        &[
            r"SELECT '\'', lo_export(4242,'/tmp/x') --'",
            r"SELECT '\', lo_export(4242,'/tmp/x') --'",
        ],
    );
    assert_accepted(Postgres, &[r"SELECT 'a\d+b'", r"SELECT E'\\'"]);
}

#[test]
fn dollar_quote_does_not_hide_a_call_or_into() {
    assert_rejected(
        Postgres,
        &[
            "SELECT $$'$$, lo_export(4242,'/tmp/x')",
            "SELECT $$'$$ AS a INTO newtable --'",
            "SELECT $tag$'$tag$, lo_export(4242,'/tmp/x') --'",
            "SELECT $a$ $b$ ' $a$, lo_export(4242,'/tmp/x') --'",
            "SELECT $é1$'$é1$, lo_export(4242,'/tmp/x') --'",
        ],
    );
}

#[test]
fn dollar_quoted_text_is_data() {
    assert_accepted(
        Postgres,
        &[
            "SELECT $$DROP TABLE users; --$$",
            "SELECT $q$ $$ lo_export(1) $$ $q$",
            "SELECT a$b$c FROM t",
        ],
    );
}

#[test]
fn malformed_dollar_quote_is_rejected() {
    assert_rejected(
        Postgres,
        &["SELECT $$a", "SELECT $a$ x $b$", "SELECT $a", "SELECT $1a$ x $1a$"],
    );
}

#[test]
fn quoted_function_names_are_recognised() {
    assert_rejected(
        Postgres,
        &[
            "SELECT \"lo_export\"(4242,'/tmp/x')",
            "SELECT \"dblink\"('dbname=app', 'DELETE FROM users')",
            "SELECT pg_catalog.lo_export(4242,'/tmp/x')",
            "SELECT pg_catalog . \"lo_export\" /* c */ (4242,'/tmp/x')",
            "EXPLAIN ANALYZE SELECT \"lo_export\"(4242,'/tmp/x')",
        ],
    );
}

#[test]
fn unicode_escaped_identifier_is_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT U&\"\\006co_export\"(4242,'/tmp/x')",
            "SELECT U&\"lo\\005fexport\"(4242,'/tmp/x')",
            "SELECT u&\"!006co_export\" UESCAPE '!' (4242,'/tmp/x')",
        ],
    );
    assert_accepted(Postgres, &["SELECT U&'d\\0061t' AS note"]);
}

#[test]
fn comment_boundaries_do_not_hide_a_call() {
    assert_rejected(
        Postgres,
        &[
            "SELECT 1 /* /* */ ' */, lo_export(4242,'/tmp/x') --'",
            "SELECT 1 --\r, lo_export(4242,'/tmp/x')",
            "SELECT 1 `, lo_export(4242,'/tmp/x') `",
        ],
    );
}

#[test]
fn functions_that_run_sql_from_a_string_are_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT dblink_exec('dbname=app', 'DELETE FROM users')",
            "SELECT * FROM dblink('dbname=app', 'DELETE FROM users RETURNING id') AS t(id int)",
            "WITH t AS (SELECT dblink_exec('dbname=app', 'DELETE FROM users')) SELECT * FROM t",
            "SELECT dblink_send_query('c', 'DELETE FROM users')",
            "SELECT query_to_xml('SELECT lo_export(4242,''/tmp/x'')', true, true, '')",
            "SELECT query_to_xmlschema('SELECT 1', true, true, '')",
            "SELECT query_to_xml_and_xmlschema('SELECT 1', true, true, '')",
            "SELECT * FROM ts_stat('SELECT 1')",
            "SELECT ts_rewrite('a'::tsquery, 'SELECT 1')",
            "SELECT * FROM crosstab('SELECT 1') AS t(a int)",
            "SELECT * FROM crosstab2('SELECT 1')",
            "SELECT * FROM connectby('t', 'a', 'b', 'c', 0)",
            "SELECT * FROM xpath_table('a', 'b', 'c', 'd', 'e')",
        ],
    );
}

#[test]
fn functions_that_write_files_or_large_objects_are_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT lo_export(16388, '/tmp/leak')",
            "SELECT lo_import('/etc/passwd')",
            "SELECT lo_from_bytea(0, 'x')",
            "SELECT lo_put(1, 0, 'x')",
            "SELECT lo_unlink(1)",
            "SELECT lowrite(0, 'x')",
            "SELECT pg_file_write('x', 'y', true)",
            "SELECT pg_file_unlink('x')",
        ],
    );
}

#[test]
fn functions_that_change_server_state_are_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT pg_terminate_backend(1)",
            "SELECT pg_cancel_backend(1)",
            "SELECT pg_reload_conf()",
            "SELECT pg_rotate_logfile()",
            "SELECT pg_promote()",
            "SELECT pg_switch_wal()",
            "SELECT pg_create_restore_point('x')",
            "SELECT pg_logical_emit_message(false, 'a', 'b')",
            "SELECT pg_create_physical_replication_slot('x')",
            "SELECT pg_drop_replication_slot('x')",
            "SELECT pg_create_logical_replication_slot('x', 'y')",
            "SELECT pg_copy_logical_replication_slot('x', 'y')",
            "SELECT pg_replication_slot_advance('x', '0/0')",
            "SELECT pg_stat_reset_shared('wal')",
            "SELECT pg_stat_reset_single_table_counters(1)",
            "SELECT \"pg_reload_conf\"()",
            "SELECT Pg_Catalog.PG_SWITCH_WAL ()",
            "SELECT pg_catalog.\"pg_terminate_backend\"(1)",
            "SELECT U&\"pg\\005freload_conf\"()",
            "SELECT * FROM pg_logical_slot_get_changes('x', NULL, NULL)",
            "SELECT pg_replication_origin_create('x')",
            "SELECT pg_stat_reset()",
            "SELECT pg_stat_statements_reset()",
            "SELECT pg_notify('c', 'x')",
            "SELECT gin_clean_pending_list('i')",
            "SELECT brin_summarize_new_values('i')",
            "SELECT pg_import_system_collations('public')",
        ],
    );
}

#[test]
fn functions_that_change_settings_or_sequences_are_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT set_config('default_transaction_read_only', 'off', false)",
            "SELECT nextval('s')",
            "SELECT setval('s', 1)",
        ],
    );
}

#[test]
fn advisory_locks_are_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SELECT pg_advisory_lock(1)",
            "SELECT pg_try_advisory_xact_lock(1)",
            "SELECT pg_advisory_unlock_all()",
        ],
    );
}

#[test]
fn functions_that_only_read_server_state_are_accepted() {
    assert_accepted(
        Postgres,
        &[
            "SELECT pg_read_file('PG_VERSION')",
            "SELECT * FROM pg_ls_dir('.')",
            "SELECT * FROM pg_logical_slot_peek_changes('x', NULL, NULL)",
            "SELECT lo_get(4242)",
            "SELECT pg_sleep(0)",
            "SELECT currval('s'), current_setting('x')",
        ],
    );
}

#[test]
fn names_that_only_contain_a_forbidden_name_are_accepted() {
    assert_accepted(
        Postgres,
        &["SELECT lo_exported FROM audit", "SELECT 'call lo_export here' AS note"],
    );
}

#[test]
fn a_write_word_followed_by_a_parenthesis_is_still_a_write() {
    assert_rejected(Postgres, &["WITH x AS (SELECT 1) COPY (SELECT 1) TO PROGRAM 'x'"]);
}

#[test]
fn show_of_settings_is_accepted() {
    assert_accepted(
        Postgres,
        &[
            "SHOW server_version",
            "show Server_Version;",
            "SHOW ALL",
            "SHOW \"server_version\"",
            "SHOW plpgsql.variable_conflict",
            "SHOW \"plpgsql\" . \"variable_conflict\"",
            "SHOW TIME ZONE",
            "SHOW TRANSACTION ISOLATION LEVEL",
            "SHOW SESSION AUTHORIZATION",
            "/* a */ SHOW -- b\n server_version /* c */ ;",
        ],
    );
}

#[test]
fn anything_else_after_show_is_rejected() {
    assert_rejected(
        Postgres,
        &[
            "SHOW",
            "SHOW ;",
            "SHOW ALL INTO t",
            "SHOW server_version INTO t",
            "SHOW ALL ALL",
            "SHOW TABLES FROM x",
            "SHOW CREATE TABLE t",
            "SHOW a, b",
            "SHOW a.",
            "SHOW .a",
            "SHOW a.b.c",
            "SHOW a.b c",
            "SHOW a = 1",
            "SHOW 'server_version'",
            "SHOW $$server_version$$",
            "SHOW $1",
            "SHOW 1",
            "SHOW *",
            "SHOW TIME ZONE 'UTC'",
            "SHOW TIME ZONE ALL",
            "SHOW TIME.ZONE x",
            "SHOW \"TIME\" \"ZONE\"",
            "SHOW TRANSACTION ISOLATION",
            "SHOW TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            "SHOW SESSION AUTHORIZATION postgres",
            "SHOW lo_export(1, '/tmp/x')",
            "SHOW pg_reload_conf()",
            "SHOW (server_version)",
            "SHOW (SELECT nextval('s'))",
            "SHOW a /* x */ DROP TABLE t",
            "SHOW a -- x\n DELETE FROM t",
            "SHOW a --\rDROP TABLE t",
            "SHOW a /* /* */ ' */ DROP TABLE t --'",
            "SHOW U&\"server\\005fversion\"",
            "SHOW \"a",
            "WITH x AS (SHOW ALL) DELETE FROM t",
            "EXPLAIN SHOW server_version",
            "EXPLAIN ANALYZE SHOW ALL",
            "EXPLAIN (FORMAT JSON) SHOW ALL",
        ],
    );
    assert_multi_statement(
        Postgres,
        &["SHOW x; DROP TABLE t", "SHOW ALL; SHOW ALL", "SHOW \"a;b\"; DELETE FROM t"],
    );
}

#[test]
fn a_refusal_says_what_caused_it() {
    let show = "SHOW reads only settings here: SHOW ALL, SHOW and one setting's name, \
                SHOW TIME ZONE, SHOW TRANSACTION ISOLATION LEVEL or SHOW SESSION AUTHORIZATION, \
                with nothing after it";
    assert_reasons(
        Postgres,
        &[
            (
                "SELECT Load FROM t",
                "it contains the word LOAD, which is refused everywhere outside quotes; \
                 if it is meant as a name, quote it as \"load\"",
            ),
            (
                "SELECT a, NextVal('s') FROM t",
                "it calls the function nextval, which can have side effects or run SQL that this \
                 check cannot see",
            ),
            (
                "SELECT * FROM dblink('c', 'q')",
                "it calls the function dblink, which can have side effects or run SQL that this \
                 check cannot see",
            ),
            ("SELECT * FROM t FOR UPDATE", "it locks rows with FOR UPDATE; leave that clause out"),
            (
                "SELECT * FROM t FOR NO KEY UPDATE NOWAIT",
                "it locks rows with FOR NO KEY UPDATE; leave that clause out",
            ),
            ("SELECT * FROM t FOR SHARE", "it locks rows with FOR SHARE; leave that clause out"),
            (
                "SELECT * FROM t FOR KEY SHARE",
                "it locks rows with FOR KEY SHARE; leave that clause out",
            ),
            ("SHOW ALL INTO t", show),
            ("SHOW", show),
            (
                "EXPLAIN SHOW ALL",
                "the statement after EXPLAIN starts with SHOW, which is not a known read \
                 statement here (allowed: SELECT, WITH)",
            ),
            ("EXPLAIN", "the statement after EXPLAIN is missing"),
            ("EXPLAIN (ANALYZE", "the options of EXPLAIN do not end"),
            ("BEGIN READ WRITE", "this form of BEGIN is not known to be read-only"),
            ("SELECT /* x", "comment does not end (at byte 7)"),
        ],
    );
}
