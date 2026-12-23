use super::{assert_accepted, assert_multi_statement, assert_rejected};
use crate::capability::{Placeholder, ReadOnlySql};
use crate::engine::DatabaseType::ClickHouse;

#[test]
fn reads_are_accepted() {
    assert_accepted(
        ClickHouse,
        &[
            "SELECT count() FROM events PREWHERE day = today() WHERE id IN (1, 2)",
            "SELECT * FROM events FINAL SAMPLE 1/10 OFFSET 1/2",
            "SELECT arrayMap(x -> x + 1, [1, 2]), map('a', 1)['a'], (1, 'a').1 FROM events",
            "SELECT id::String, {'a': 1}, ? FROM events",
            "SELECT quantile(0.9)(ms) OVER (PARTITION BY host) FROM events",
            "SELECT * EXCEPT (secret) REPLACE (id + 1 AS id) FROM events",
            "SELECT 1 UNION ALL SELECT 2 INTERSECT SELECT 3",
            "SELECT id FROM events LIMIT 1 BY host LIMIT 10 WITH TIES",
            "SELECT host, count() FROM events GROUP BY host WITH ROLLUP",
            "SELECT * FROM a ASOF LEFT JOIN b USING (id, time)",
            "SELECT * FROM a, b, system.tables WHERE a.id = b.id",
            "SELECT url, file FROM visits WHERE url = 'x' ORDER BY url",
            "SELECT dictGet('names', 'name', toUInt64(1))",
            "SELECT x'41', b'01', 0x1F, 1e5, 1_000, .5, 0b11",
            "SELECT * FROM 2024_sales",
            "SELECT replace(name, 'a', 'b'), update_time, `delete`, \"insert\" FROM users",
            "WITH 1 AS one SELECT one",
            "WITH (SELECT max(id) FROM t) AS top SELECT * FROM t WHERE id = top",
        ],
    );
}

#[test]
fn parenthesized_and_from_first_queries_are_rejected() {
    assert_rejected(ClickHouse, &["(SELECT 1)", "FROM events SELECT id"]);
}

#[test]
fn show_describe_and_exists_are_accepted() {
    assert_accepted(
        ClickHouse,
        &[
            "SHOW TABLES",
            "SHOW FULL TABLES FROM system LIKE '%s'",
            "SHOW CREATE TABLE app.users",
            "SHOW COLUMNS FROM users",
            "SHOW INDEX FROM users",
            "SHOW GRANTS",
            "SHOW PROCESSLIST",
            "SHOW SETTINGS LIKE 'max%'",
            "DESCRIBE TABLE app.users",
            "DESC users",
            "DESCRIBE (SELECT 1 AS a)",
            "EXISTS TABLE app.users",
            "EXISTS DICTIONARY names",
        ],
    );
    assert_rejected(ClickHouse, &["SHOW", "DESCRIBE", "EXISTS"]);
}

#[test]
fn explain_of_a_read_is_accepted() {
    assert_accepted(
        ClickHouse,
        &[
            "EXPLAIN SELECT 1",
            "EXPLAIN AST SELECT 1",
            "EXPLAIN SYNTAX SELECT 1",
            "EXPLAIN QUERY TREE run_passes = 0 SELECT 1",
            "EXPLAIN PIPELINE graph = 1, compact = 0 SELECT 1",
            "EXPLAIN PLAN json = 1, indexes = 1 SELECT * FROM t",
            "EXPLAIN indexes = 1 SELECT * FROM t",
            "EXPLAIN ESTIMATE WITH 1 AS a SELECT a",
        ],
    );
}

#[test]
fn explain_of_anything_else_is_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "EXPLAIN",
            "EXPLAIN PLAN",
            "EXPLAIN AST CREATE TABLE t (a Int8) ENGINE = Memory",
            "EXPLAIN SYNTAX DROP TABLE t",
            "EXPLAIN AST INSERT INTO t VALUES (1)",
            "EXPLAIN CURRENT TRANSACTION",
            "EXPLAIN TABLE OVERRIDE mysql('h', 'd', 't', 'u', 'p') COLUMNS (a Int8)",
            "EXPLAIN SHOW TABLES",
            "EXPLAIN EXPLAIN SELECT 1",
        ],
    );
}

#[test]
fn other_statements_are_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "INSERT INTO t VALUES (1)",
            "INSERT INTO FUNCTION file('x.csv') SELECT 1",
            "ALTER TABLE t DELETE WHERE 1",
            "CREATE TEMPORARY TABLE t (a Int8)",
            "CREATE FUNCTION f AS x -> x",
            "DROP TABLE t",
            "DETACH TABLE t",
            "ATTACH TABLE t",
            "RENAME TABLE a TO b",
            "EXCHANGE TABLES a AND b",
            "UNDROP TABLE t",
            "OPTIMIZE TABLE t FINAL",
            "CHECK TABLE t",
            "SYSTEM SHUTDOWN",
            "SYSTEM STOP MERGES",
            "KILL QUERY WHERE 1",
            "KILL MUTATION WHERE 1",
            "SET readonly = 0",
            "SET ROLE admin",
            "SET param_a = 1",
            "USE system",
            "BACKUP TABLE t TO Disk('b', 'x')",
            "RESTORE TABLE t FROM Disk('b', 'x')",
            "BEGIN TRANSACTION",
            "COMMIT",
            "ROLLBACK",
            "SAVEPOINT a",
            "WATCH v",
            "MOVE USER u TO d",
            "EXECUTE AS admin SELECT 1",
            "GRANT ALL ON *.* TO plenum",
            "REVOKE ALL ON *.* FROM plenum",
            "TRUNCATE ALL TABLES FROM db",
            "VALUES (1)",
            "CALL p()",
        ],
    );
}

#[test]
fn clauses_that_write_or_change_settings_or_the_output_are_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT 1 INTO OUTFILE 'x'",
            "SELECT 1 INTO/**/OUTFILE 'x' TRUNCATE FORMAT CSV",
            "SELECT 1 FORMAT JSON",
            "SELECT 1 FORMAT `JSON`",
            "SELECT 1 FORMAT Null;",
            "SHOW TABLES FORMAT CSV",
            "SELECT 1 SETTINGS readonly = 0",
            "SELECT 1 settings\nmax_threads = 1",
            "SELECT 1 SETTINGS `readonly` = 0",
            "SELECT 1 SETTINGS # x\n readonly = 0",
            "SELECT 1 SETTINGS limit = 0",
            "SELECT 1 SETTINGS readonly = DEFAULT",
            "SELECT * FROM (SELECT 1 SETTINGS max_execution_time = 0)",
            "SHOW TABLES SETTINGS readonly = 0",
            "DESCRIBE t SETTINGS describe_include_subcolumns = 1",
            "EXPLAIN SELECT 1 SETTINGS readonly = 0",
            "SELECT 1 PARALLEL WITH SELECT 2",
            "SELECT 1 PARALLEL WITH DROP TABLE t",
        ],
    );
}

#[test]
fn columns_and_tables_called_settings_or_format_are_accepted() {
    assert_accepted(
        ClickHouse,
        &[
            "SELECT settings FROM t",
            "SELECT Settings, format FROM system.query_log",
            "SELECT Settings['max_threads'] FROM system.query_log",
            "SELECT * FROM system.settings",
            "SELECT * FROM system.settings WHERE name = 'readonly'",
            "SELECT format AS f FROM t ORDER BY format DESC",
            "SELECT format('{} {}', a, b) FROM t",
            "SELECT 1 FROM t WHERE format = 'x' AND settings IN ('a')",
        ],
    );
}

#[test]
fn a_format_name_that_is_also_a_keyword_changes_nothing() {
    assert_rejected(ClickHouse, &["SELECT 1 FORMAT Values", "SELECT 1 FORMAT Template"]);
}

#[test]
fn functions_that_reach_outside_the_server_are_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT * FROM url('http://h/x', CSV)",
            "SELECT * FROM URL ('http://h/x')",
            "SELECT * FROM `url`('http://h/x')",
            "SELECT * FROM \"url\"('http://h/x')",
            "SELECT * FROM url /* x */ ('http://h/x')",
            "SELECT * FROM url-- x\n('http://h/x')",
            "SELECT * FROM url// x\n('http://h/x')",
            "SELECT * FROM t, url('http://h/x')",
            "SELECT * FROM t AS a, url('http://h/x')",
            "SELECT * FROM t AS a JOIN url('http://h/x') AS b USING (id)",
            "SELECT * FROM (SELECT 1), url('http://h/x')",
            "SELECT * FROM t WHERE id IN (SELECT id FROM url('http://h/x'))",
            "SELECT (SELECT 1 FROM url('http://h/x'))",
            "SELECT * FROM view(SELECT * FROM url('http://h/x'))",
            "SELECT * FROM cluster('c', url('http://h/x'))",
            "SELECT * FROM cluster('c', view(SELECT * FROM s3('http://h/x')))",
            "WITH x AS (SELECT * FROM remote('h', 'd', 't')) SELECT * FROM x",
            "DESCRIBE url('http://h/x')",
            "DESC TABLE s3('http://h/x')",
            "EXPLAIN SELECT * FROM postgresql('h', 'd', 't', 'u', 'p')",
            "SELECT * FROM executable('x.sh', TSV, 'a Int8')",
            "SELECT * FROM input('a Int8')",
            "SELECT * FROM azureBlobStorageCluster('c', 'x')",
            "SELECT * FROM icebergLocal('/x')",
            "SELECT * FROM deltaLakeCluster('c', 'x')",
            "SELECT file('/etc/passwd')",
            "SELECT hasColumnInTable('h', 'u', 'p', 'd', 't', 'c')",
            "SELECT aiGenerate('c', 'x')",
            "SELECT catboostEvaluate('/m', 1)",
        ],
    );
}

#[test]
fn an_unknown_table_function_is_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT * FROM someNewSource('x')",
            "SELECT * FROM t, someNewSource('x')",
            "SELECT * FROM t CROSS JOIN someNewSource('x')",
            "SELECT * FROM t GLOBAL ANY LEFT JOIN someNewSource('x') USING (a)",
            "SELECT * FROM t ARRAY JOIN a JOIN someNewSource('x') USING (a)",
            "SELECT * FROM t AS ARRAY JOIN someNewSource('x') USING (a)",
            "SELECT * FROM a JOIN b ON (a.x = b.x), someNewSource('x')",
            "SELECT 1 FROM t WHERE a IN (FROM someNewSource('x') SELECT a)",
            "SELECT * FROM (FROM someNewSource('x') SELECT *)",
            "SELECT * FROM viewExplain('EXPLAIN', '', (SELECT 1))",
            "SELECT * FROM loop('d', 't')",
            "SELECT * FROM dictionary('d')",
            "SHOW COLUMNS FROM someNewSource('x')",
            "DESCRIBE someNewSource('x')",
            "DESCRIBE TABLE someNewSource('x')",
            "EXISTS TABLE someNewSource('x')",
        ],
    );
}

#[test]
fn table_functions_that_only_read_are_accepted() {
    assert_accepted(
        ClickHouse,
        &[
            "SELECT * FROM numbers(10)",
            "SELECT * FROM Numbers(10) AS a, generate_series(1, 5) AS b",
            "SELECT * FROM merge('db', '^events')",
            "SELECT * FROM generateRandom('a Int8') LIMIT 1",
            "SELECT * FROM values('a Int8', 1, 2)",
            "SELECT * FROM cluster('c', db.t)",
            "SELECT * FROM view(SELECT 1)",
            "DESCRIBE numbers(1)",
        ],
    );
}

#[test]
fn ordinary_functions_near_tables_are_accepted() {
    assert_accepted(
        ClickHouse,
        &[
            "SELECT trim(BOTH ' ' FROM lower(name)) FROM users",
            "SELECT extract(YEAR FROM toDate(time)), substring(a FROM length(b)) FROM t",
            "SELECT * FROM t ARRAY JOIN arrayMap(x -> x, a) AS b, arrayMap(x -> x, c) AS d",
            "SELECT * FROM a JOIN b ON lower(a.x) = lower(b.x), c",
            "SELECT * FROM t WHERE f(x) GROUP BY g(x), h(x) ORDER BY i(x), j(x)",
            "SELECT a IS DISTINCT FROM lower(b), a IS NOT DISTINCT FROM upper(b) FROM t",
            "SELECT n FROM t ORDER BY n WITH FILL FROM toDate('2024-01-01') TO toDate('2025-01-01')",
            "SELECT f(x) AS from, g(y) FROM t",
        ],
    );
}

#[test]
fn functions_that_wait_write_or_reveal_the_request_are_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT sleep(3)",
            "SELECT SLEEP(3)",
            "SELECT sleepEachRow(1) FROM numbers(3)",
            "SELECT `sleep`(3)",
            "SELECT \"sleep\" (3)",
            "SELECT logTrace('x')",
            "SELECT generateSerialID('x')",
            "SELECT getClientHTTPHeader('Authorization')",
        ],
    );
}

#[test]
fn quotes_and_comments_cannot_hide_a_clause() {
    assert_rejected(
        ClickHouse,
        &[
            r"SELECT '\'', 1 INTO OUTFILE 'x' -- '",
            r"SELECT 1 AS `\`` INTO OUTFILE 'x'",
            r#"SELECT 1 AS "\"" INTO OUTFILE 'x'"#,
            r"SELECT * FROM `\x75rl`('http://h/x')",
            r"SELECT * FROM `a\\`",
            "SELECT $$'$$ INTO OUTFILE 'x' -- '",
            "SELECT $a$ $$ ' $a$ INTO OUTFILE 'x' -- '",
            "SELECT 1 // '\n INTO OUTFILE 'x' -- '",
            "SELECT 1 # '\n INTO OUTFILE 'x' -- '",
            "SELECT 1 #! '\n INTO OUTFILE 'x' -- '",
            "SELECT 1 --'\n INTO OUTFILE 'x' -- '",
            "SELECT 1 /* /* */ ' */ INTO OUTFILE 'x' -- '",
            "SELECT 1 #x\n INTO OUTFILE 'x'",
        ],
    );
}

#[test]
fn quoted_and_commented_keywords_are_data() {
    assert_accepted(
        ClickHouse,
        &[
            r"SELECT 'it\'s INTO', 'it''s INTO'",
            "SELECT $$ INTO OUTFILE 'x' $$, $a$ ; $$ $a$",
            "SELECT 1 // INTO OUTFILE 'x'",
            "SELECT 1 # INTO OUTFILE 'x'",
            "SELECT 1 #! INTO OUTFILE 'x'",
            "SELECT 1 --INTO OUTFILE 'x'",
            "SELECT 1 /*! INTO */ /*+ INTO */",
            "SELECT 1 AS `a``b`, 2 AS \"a\"\"b\"",
        ],
    );
    assert_multi_statement(
        ClickHouse,
        &["SELECT $$;$$; DROP TABLE t", "SELECT 1 // x\n; SELECT 2"],
    );
}

#[test]
fn text_with_no_certain_reading_is_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT $a",
            "SELECT $",
            "SELECT $a$ x",
            "SELECT $é$ x $é$",
            "SELECT #x",
            "SELECT 1 #",
            "SELECT 1$a$ ' $a$",
            "SELECT `a",
            "SELECT \u{2018}a\u{2019}",
            "SELECT 1\u{2003}FROM t",
        ],
    );
}

fn placeholders(sql: &str) -> Vec<Placeholder> {
    ReadOnlySql::check(sql, ClickHouse).unwrap().clickhouse_placeholders()
}

fn placeholder(name: &str, data_type: &str) -> Placeholder {
    Placeholder { name: name.to_string(), data_type: data_type.to_string() }
}

#[test]
fn placeholders_are_distinct_and_in_order_of_first_appearance() {
    assert_eq!(
        placeholders(
            "SELECT { b: UInt8 }, { a : Array(Nullable(String)) }, { b: UInt8 }, {c /* x */ : Decimal(9, 2)}"
        ),
        [
            placeholder("b", "UInt8"),
            placeholder("a", "Array(Nullable(String))"),
            placeholder("c", "Decimal(9, 2)"),
        ]
    );
}

#[test]
fn placeholders_in_text_comments_and_map_literals_are_not_placeholders() {
    assert_eq!(placeholders("SELECT '{ a: UInt8 }', {'k': 1}, `{ b: Int8 }` -- {c:Int8}"), []);
}

#[test]
fn totals_are_noticed_outside_text_only() {
    let asks =
        |sql: &str| ReadOnlySql::check(sql, ClickHouse).unwrap().asks_for_clickhouse_totals();
    assert!(asks("SELECT a, count() FROM t GROUP BY a with /* x */ totals"));
    assert!(!asks("SELECT 'WITH TOTALS', totals FROM t"));
}
