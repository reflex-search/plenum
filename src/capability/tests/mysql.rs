use super::{assert_accepted, assert_multi_statement, assert_reasons, assert_rejected};
use crate::engine::DatabaseType::MySQL;

#[test]
fn reads_are_accepted() {
    assert_accepted(
        MySQL,
        &[
            "SELECT * FROM users",
            "SELECT id FROM users",
            "SELECT * FROM outfile_log",
            "SELECT REPLACE(name, 'a', 'b'), INSERT('abc', 1, 1, 'x'), TRUNCATE(1.25, 1) FROM users",
            "SELECT `delete`, `update` FROM `audit`",
            "SELECT * FROM 2024_sales",
            "SELECT 5--1",
            "SELECT 1 # note",
            "SELECT @@session.transaction_read_only, @row := @row + 1",
            "SELECT /*Memo*/ /* !important */ 1 /*x!*/",
            "SELECT data->'$.a', 1 <=> NULL, N'x', _utf8mb4'x', x'41', 0x41, 1e5 FROM t",
            "SELECT LOAD_FILE('/tmp/x')",
        ],
    );
}

#[test]
fn cte_with_backtick_quoted_keywords_is_accepted() {
    assert_accepted(
        MySQL,
        &["WITH cte AS (SELECT `delete`, `update` FROM `audit`) SELECT * FROM cte"],
    );
}

#[test]
fn show_and_describe_are_accepted() {
    assert_accepted(
        MySQL,
        &[
            "SHOW TABLES",
            "SHOW CREATE TABLE users",
            "SHOW TABLES LIKE 'x%'",
            "SHOW INDEX FROM users",
            "DESCRIBE users",
            "DESC app.users",
            "DESCRIBE users 'na%'",
            "DESCRIBE SELECT 1",
        ],
    );
}

#[test]
fn describe_of_a_write_is_rejected() {
    assert_rejected(
        MySQL,
        &[
            "DESCRIBE DELETE FROM users",
            "DESC ANALYZE SELECT 1 INTO OUTFILE '/tmp/x'",
            "DESCRIBE FORMAT=TREE UPDATE users SET a = 1",
            "DESCRIBE",
        ],
    );
}

#[test]
fn transaction_control_is_accepted() {
    assert_accepted(
        MySQL,
        &[
            "BEGIN",
            "BEGIN WORK",
            "START TRANSACTION",
            "START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY",
            "COMMIT",
            "COMMIT AND NO CHAIN NO RELEASE",
            "ROLLBACK",
            "ROLLBACK TO SAVEPOINT a",
            "SAVEPOINT `a`",
            "RELEASE SAVEPOINT a",
        ],
    );
}

#[test]
fn requesting_a_writable_transaction_is_rejected() {
    assert_rejected(MySQL, &["START TRANSACTION READ WRITE"]);
}

#[test]
fn compound_begin_block_is_rejected() {
    assert_rejected(MySQL, &["BEGIN NOT ATOMIC CALL p", "BEGIN DELETE FROM users"]);
}

#[test]
fn explain_of_a_read_is_accepted() {
    assert_accepted(
        MySQL,
        &[
            "EXPLAIN SELECT id FROM courts",
            "EXPLAIN FORMAT=JSON SELECT id FROM courts",
            "EXPLAIN FORMAT=TREE SELECT id FROM courts",
            "EXPLAIN ANALYZE SELECT id FROM courts",
            "EXPLAIN EXTENDED SELECT id FROM courts",
        ],
    );
}

#[test]
fn explain_of_a_write_is_rejected() {
    assert_rejected(
        MySQL,
        &[
            "EXPLAIN FORMAT=JSON DELETE FROM courts",
            "EXPLAIN ANALYZE UPDATE courts SET x = 1",
            "EXPLAIN FORMAT=JSON WITH x AS (INSERT INTO t VALUES (1) RETURNING id) SELECT * FROM x",
            "EXPLAIN FORMAT=JSON INTO @plan SELECT 1",
        ],
    );
}

#[test]
fn select_into_a_file_or_variable_is_rejected() {
    assert_rejected(
        MySQL,
        &[
            "SELECT * FROM users INTO OUTFILE '/tmp/users_dump.csv'",
            "SELECT id, email FROM users\n  INTO OUTFILE '/var/lib/mysql-files/dump.csv'\n  \
             FIELDS TERMINATED BY ','",
            "SELECT col FROM t WHERE id = 1 INTO DUMPFILE '/tmp/blob.bin'",
            "SELECT COUNT(*) INTO @user_count FROM users",
            "select * from users into outfile '/tmp/x'",
            "WITH cte AS (SELECT * FROM users) SELECT * FROM cte INTO OUTFILE '/tmp/x'",
            "SELECT 1 INTO/**/OUTFILE '/tmp/x'",
            "SELECT 1 INTO # note\n OUTFILE '/tmp/x'",
            "SELECT 1 INTO # note\n DUMPFILE '/tmp/x'",
        ],
    );
}

#[test]
fn into_touching_the_previous_token_is_rejected() {
    assert_rejected(
        MySQL,
        &[
            "SELECT 'a'INTO OUTFILE '/var/lib/mysql-files/x'",
            "SELECT (1)INTO OUTFILE '/var/lib/mysql-files/x'",
            "SELECT 1.INTO OUTFILE '/var/lib/mysql-files/x'",
            "SELECT .5INTO OUTFILE '/var/lib/mysql-files/x'",
            "SELECT 1e5INTO OUTFILE '/var/lib/mysql-files/x'",
            "SELECT 1e+5INTO OUTFILE '/var/lib/mysql-files/x'",
        ],
    );
}

#[test]
fn double_dash_without_whitespace_is_not_a_comment() {
    assert_rejected(MySQL, &["SELECT 1--1 INTO OUTFILE '/var/lib/mysql-files/x'"]);
    assert_multi_statement(MySQL, &["SELECT 1--1; SET SESSION TRANSACTION READ WRITE"]);
    assert_accepted(MySQL, &["SELECT 1 -- INTO OUTFILE 'x'", "SELECT 1 --", "SELECT 1 --\tINTO x"]);
}

#[test]
fn hidden_writable_transaction_is_rejected() {
    const WRITE: &str = "; START TRANSACTION READ WRITE; INSERT INTO t VALUES (1); COMMIT";
    let hidden = |start: &str, end: &str| format!("{start}{WRITE}{end}");
    let statements = [
        hidden("SELECT 1--1", ""),
        hidden("SELECT 1 # /*\n", " # */"),
        hidden("SELECT '/*'", "; SELECT '*/'"),
        hidden("SELECT `'`", " -- '"),
        hidden(r"SELECT '\'/*'", " -- */"),
    ];
    for sql in &statements {
        assert_multi_statement(MySQL, &[sql]);
    }
}

#[test]
fn hash_comment_does_not_hide_what_follows_it() {
    assert_rejected(MySQL, &["SELECT 1 # /*\n INTO OUTFILE '/var/lib/mysql-files/x' # */"]);
    assert_multi_statement(MySQL, &["SELECT 1 # /*\n; DELETE FROM users # */"]);
    assert_accepted(MySQL, &["SELECT 1 # INTO OUTFILE ' ;", "SELECT 1 # it's\n + 1"]);
}

#[test]
fn comment_marker_inside_a_string_does_not_hide_into() {
    assert_rejected(
        MySQL,
        &["SELECT '/*', 1 INTO OUTFILE '/var/lib/mysql-files/x' FROM DUAL WHERE '*/' <> ''"],
    );
}

#[test]
fn executable_comments_and_hints_are_rejected() {
    assert_rejected(
        MySQL,
        &[
            "SELECT 1 /*!80000 INTO OUTFILE '/var/lib/mysql-files/x' */",
            "SELECT 1 /*!80000 UNION SELECT 2 */",
            "SELECT 1 /*M!100100 UNION SELECT 2 */",
            "SELECT /*+ MAX_EXECUTION_TIME(1) */ 1",
        ],
    );
    assert_accepted(MySQL, &["SELECT '/*!80000 nope */' AS literal"]);
}

#[test]
fn quote_whose_meaning_depends_on_the_server_sql_mode_is_rejected() {
    assert_rejected(
        MySQL,
        &[
            r"SELECT '\'', 1 INTO OUTFILE '/var/lib/mysql-files/x' -- '",
            r"SELECT '\'/*', 1 INTO OUTFILE '/var/lib/mysql-files/x' -- */",
            r"SELECT '\' INTO OUTFILE '/var/lib/mysql-files/x' -- '",
            r#"SELECT "\" INTO OUTFILE '/var/lib/mysql-files/x' -- ""#,
            r#"SELECT "\"", 1 INTO OUTFILE '/var/lib/mysql-files/x' -- ""#,
            r"SELECT 'it\'s'",
        ],
    );
    assert_accepted(
        MySQL,
        &[r"SELECT '100\%', 'a\nb', '\\'", "SELECT 'it''s', \"say \"\"hi\"\"\"", "SELECT \"it's\""],
    );
}

#[test]
fn dollar_led_word_is_rejected_because_newer_servers_read_it_as_a_quote() {
    assert_rejected(MySQL, &["SELECT $$'$$ INTO OUTFILE '/var/lib/mysql-files/x' -- '"]);
    assert_accepted(MySQL, &["SELECT a$b FROM t"]);
}

#[test]
fn row_locking_reads_are_rejected() {
    assert_rejected(
        MySQL,
        &[
            "SELECT * FROM users FOR UPDATE",
            "SELECT * FROM users FOR SHARE",
            "SELECT * FROM users LOCK IN SHARE MODE",
        ],
    );
}

#[test]
fn functions_that_lock_or_change_server_state_are_rejected() {
    assert_rejected(
        MySQL,
        &[
            "SELECT GET_LOCK('x', 1)",
            "SELECT `get_lock` ('x', 1)",
            "SELECT \"get_lock\"('x', 1)",
            "SELECT RELEASE_ALL_LOCKS()",
            "SELECT service_get_write_locks('a', 'b', 1)",
            "SELECT group_replication_set_as_primary('x')",
            "SELECT asynchronous_connection_failover_add_source('a', 'b', 1, '', 1)",
            "SELECT keyring_key_remove('x')",
            "SELECT audit_log_filter_remove_user('x')",
            "SELECT version_tokens_set('x')",
            "SELECT sys_exec('id')",
            "SHOW TABLES WHERE GET_LOCK('x', 1)",
        ],
    );
}

#[test]
fn call_with_a_non_ascii_name_is_rejected_because_mysql_folds_it() {
    assert_rejected(MySQL, &["SELECT GET_LOC\u{212a}('x', 1)", "SELECT sys_éxec('id')"]);
}

#[test]
fn every_quoting_mode_is_needed_to_see_a_hidden_write() {
    assert_rejected(
        MySQL,
        &[
            r#"SELECT "a\", 'b\'' INTO OUTFILE '/x' -- " -- '"#,
            r#"SELECT "a\", 'b\' INTO OUTFILE 'x' -- " -- '"#,
        ],
    );
}

#[test]
fn only_real_explain_options_are_skipped() {
    assert_rejected(MySQL, &["EXPLAIN x = y SELECT 1", "EXPLAIN FORMAT JSON y SELECT 1"]);
}

#[test]
fn a_write_word_followed_by_a_parenthesis_is_still_a_write() {
    assert_rejected(MySQL, &["WITH x AS (SELECT 1) UPDATE (t) SET a = 1"]);
}

#[test]
fn describe_of_a_name_that_looks_like_a_query_stays_accepted() {
    assert_accepted(MySQL, &["DESCRIBE SELECT a FOR SHARE", "DESC analyze", "DESC a.b 'c'"]);
}

#[test]
fn a_refusal_says_what_caused_it() {
    assert_reasons(
        MySQL,
        &[
            (
                "SELECT Update FROM t",
                "it contains the word UPDATE, which is refused everywhere outside quotes; \
                 if it is meant as a name, quote it as `Update`",
            ),
            (
                "SHOW TABLES INTO x",
                "it contains the word INTO, which is refused everywhere outside quotes; \
                 if it is meant as a name, quote it as `INTO`",
            ),
            (
                "DESC load",
                "it contains the word LOAD, which is refused everywhere outside quotes; \
                 if it is meant as a name, quote it as `load`",
            ),
            (
                "SELECT GET_LOCK('x', 1)",
                "it calls the function get_lock, which can have side effects or run SQL that this \
                 check cannot see",
            ),
            (
                "SELECT sys_\u{e9}xec('id')",
                "it calls the function sys_\u{e9}xec, whose name MySQL may read as another one \
                 because it is not plain ASCII",
            ),
            ("SELECT * FROM t FOR UPDATE", "it locks rows with FOR UPDATE; leave that clause out"),
            ("SELECT * FROM t FOR SHARE", "it locks rows with FOR SHARE; leave that clause out"),
            (
                "SELECT * FROM t LOCK IN SHARE MODE",
                "it locks rows with LOCK IN SHARE MODE; leave that clause out",
            ),
            ("SHOW", "nothing follows SHOW"),
            ("DESC", "nothing follows DESC"),
            (
                "DESCRIBE users (a)",
                "what follows DESCRIBE is not just a name, and it starts with users, which is not \
                 a known read statement here (allowed: SELECT, WITH)",
            ),
            (
                "EXPLAIN DELETE FROM t",
                "the statement after EXPLAIN starts with DELETE, which is not a known read \
                 statement here (allowed: SELECT, WITH)",
            ),
            ("START TRANSACTION READ WRITE", "this form of START is not known to be read-only"),
        ],
    );
}
