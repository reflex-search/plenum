use super::{assert_accepted, assert_multi_statement, assert_reasons, assert_rejected};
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
            "SELECT * FROM t WHERE not(x) GROUP BY abs(x), exp(x) ORDER BY abs(x), exp(x)",
            "SELECT a IS DISTINCT FROM lower(b), a IS NOT DISTINCT FROM upper(b) FROM t",
            "SELECT n FROM t ORDER BY n WITH FILL FROM toDate('2024-01-01') TO toDate('2025-01-01')",
            "SELECT abs(x) AS from, exp(y) FROM t",
        ],
    );
}

#[test]
fn a_function_that_reads_a_structure_or_sql_from_text_is_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT b FROM values($$x Int8, b UInt64 ALIAS generateSerialID('x')$$, 1)",
            "SELECT b FROM values({ s: String }, 1)",
            "SELECT b FROM cluster('default', values('x Int8, b UInt64 ALIAS sleep(1)', 1))",
            "SELECT b FROM generateRandom(concat('x Int8, b UInt8 ALIAS ', 'sleep(1)'))",
            "SELECT * FROM null('a Int8')",
            "SELECT * FROM viewIfPermitted(SELECT 1 ELSE null('a Int8'))",
            "SELECT * FROM fuzzJSON('{}')",
            "SELECT * FROM fuzzQuery('SELECT 1')",
            "SELECT * FROM format('JSONEachRow', 'x Int8, b UInt8 ALIAS sleep(1)', '{}')",
            "SELECT * FROM format({ f: String }, 'x Int8', '{}')",
            "SELECT format(concat('JSON', '{}'), 'x')",
            "SELECT structureToProtobufSchema('b UInt64 ALIAS generateSerialID(1)')",
            "SELECT structureToCapnProtoSchema('b UInt64 ALIAS generateSerialID(1)')",
            "SELECT arrayReduce('quantile(sleep(1))', [1])",
            "SELECT arrayReduce({ f: String }, [1])",
            "SELECT arrayReduce('sum' || '', [1])",
            r"SELECT arrayReduce('quantile\x28sleep(1)\x29', [1])",
            "SELECT arrayReduceInRanges('quantile(sleep(1))', [(1, 1)], [1])",
            "SELECT initializeAggregation('quantile(sleep(1))', 1)",
            "SELECT * APPLY arrayReduce FROM t",
            "SELECT * APPLY initializeAggregation('sum') FROM t",
        ],
    );
    assert_accepted(
        ClickHouse,
        &["SELECT arrayReduce('sumIf', [1], [1]), initializeAggregation('sumState', 1)"],
    );
}

#[test]
fn a_refusal_names_the_function_and_none_of_its_arguments() {
    let message = |sql: &str| {
        let error = ReadOnlySql::check(sql, ClickHouse).unwrap_err().to_string();
        error.split_once("Please").unwrap().0.to_string()
    };
    for (sql, name) in [
        ("SELECT abs(1), sleep(2)", "'sleep'"),
        ("SELECT * APPLY(File) FROM t", "'File'"),
        ("SELECT `my fn`('s3cret')", "'`my fn`'"),
        ("SELECT arrayReduce('s3cret(1)', [1])", "'arrayReduce'"),
    ] {
        let message = message(sql);
        assert!(message.contains(&format!("function {name}")), "{message}");
        assert!(!message.contains("s3cret"), "{message}");
    }
    for sql in ["INSERT INTO t (a) VALUES (1)", "SELECT f(1) FORMAT CSV", "SELECT 's3cret'(1)"] {
        assert!(!message(sql).contains("function '"), "{sql}");
        assert!(!message(sql).contains("s3cret"), "{sql}");
    }
}

#[test]
fn a_function_named_after_apply_is_called() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT * APPLY(file) FROM (SELECT 'agent.key')",
            "SELECT * apply sleep FROM t",
            "SELECT * APPLY(`file`) FROM t",
            "SELECT * APPLY \"file\" FROM t",
            "SELECT * APPLY toString APPLY file FROM t",
            "SELECT * APPLY(logTrace, 'p') FROM t",
            "SELECT * APPLY/**/(/**/file) FROM t",
            "SELECT COLUMNS('a') APPLY file FROM t",
            "SELECT * EXCEPT (a) APPLY(file) FROM t",
            "SELECT * APPLY(x -> file(x)) FROM t",
            "SELECT * APPLY((x) -> file(x)) FROM t",
            "SELECT * APPLY((file)) FROM t",
            "SELECT * APPLY 'file' FROM t",
            "SELECT * APPLY { f: Identifier } FROM t",
            "SELECT * APPLY unknownFunction FROM t",
            "SELECT * APPLY file - 1 FROM t",
            "SELECT * APPLY file, -1 > 0 FROM t",
        ],
    );
    assert_accepted(
        ClickHouse,
        &[
            "SELECT * APPLY toString APPLY(length) FROM t",
            "SELECT * APPLY(quantile(0.5), 'p_') FROM t",
            "SELECT COLUMNS('a') APPLY(x -> lower(x)) APPLY((x) -> upper(x)) FROM t",
            "SELECT apply, `apply` FROM (SELECT 1 AS apply)",
        ],
    );
}

#[test]
fn a_name_that_is_also_a_keyword_cannot_hide_a_function() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT as FROM loop(system.one)",
            "SELECT is distinct FROM loop(system.one)",
            "SELECT with fill FROM loop(system.one)",
            "SELECT * FROM limit, loop(system.one)",
            "SELECT * FROM t AS where, loop(system.one)",
            "SELECT * FROM (WITH 1 AS a FROM loop(system.one) SELECT a)",
            "SELECT * FROM ((SELECT 1) UNION ALL FROM loop(system.one) SELECT 1)",
            "SELECT 1 IN loop(system.one)",
        ],
    );
}

#[test]
fn a_function_nobody_reviewed_is_rejected() {
    assert_rejected(
        ClickHouse,
        &[
            "SELECT my_function(1)",
            "SELECT { f: Identifier }('x')",
            "SELECT * FROM { f: Identifier }('x')",
            "SELECT 'file'('x')",
            "SELECT sleepIf(1, 1)",
            "SELECT toStringIf(1, 1)",
            "SELECT * FROM pv(i = 1)",
            "SELECT * FROM db.pv(i = 1)",
            "SELECT * FROM db.file('x')",
        ],
    );
    assert_accepted(
        ClickHouse,
        &[
            "SELECT sumIf(a, b), uniqStateIf(a, b), avgOrNullIf(a, b), sumSimpleState(a) FROM t",
            "SELECT CAST(a AS Decimal(9, 2)), a::Array(Nullable(String)), b::double precision FROM t",
            "SELECT DATE_ADD(DAY, 1, d), grouping(a), exists(SELECT 1), COUNT(*) FROM t GROUP BY a",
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
            "SELECT 1$a$",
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

#[test]
fn a_refusal_says_what_caused_it() {
    assert_reasons(
        ClickHouse,
        &[
            (
                "SELECT Update FROM t",
                "it contains the word UPDATE, which is refused everywhere outside quotes; \
                 if it is meant as a name, quote it as \"Update\"",
            ),
            (
                "SELECT 1 FORMAT JSON",
                "it has a FORMAT clause, which could lift limits or change the output; leave it \
                 out, or if it is meant as a name, quote it as \"FORMAT\"",
            ),
            ("SELECT 1 PARALLEL WITH SELECT 2", "PARALLEL WITH adds a second statement"),
            (
                "SELECT sleep(3)",
                "the function 'sleep' is not on the list of functions that only read, or not with \
                 this first argument",
            ),
            ("SELECT 'file'('x')", "it calls something that is not a plain function name"),
            ("EXISTS", "nothing follows EXISTS"),
            (
                "EXPLAIN SHOW TABLES",
                "the statement after EXPLAIN starts with SHOW, which is not a known read \
                 statement here (allowed: SELECT, WITH)",
            ),
        ],
    );
}
