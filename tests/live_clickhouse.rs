//! Live `ClickHouse` integration tests, driven through the compiled binary.
//!
//! Needs `PLENUM_TEST_CLICKHOUSE_DSN` and, for the same server's HTTPS port,
//! `PLENUM_TEST_CLICKHOUSE_TLS_DSN`; `scripts/test-live.sh` provides both.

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

use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DSN: &str = "PLENUM_TEST_CLICKHOUSE_DSN";
const TLS_DSN: &str = "PLENUM_TEST_CLICKHOUSE_TLS_DSN";
const PASSWORD: &str = "plenum_pw";

fn require_dsn(var: &str) -> String {
    match std::env::var(var) {
        Ok(dsn) if !dsn.trim().is_empty() => dsn,
        _ => panic!("{var} is not set. Start the live servers with scripts/test-live.sh"),
    }
}

/// The DSN with its `user:password` part replaced.
fn dsn_as(login: &str) -> String {
    let dsn = require_dsn(DSN);
    let (_, address) = dsn.split_once('@').expect("DSN with a login");
    format!("clickhouse://{login}@{address}")
}

fn unique(tag: &str) -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    format!("plenum_ch_{tag}_{}_{nanos}", std::process::id())
}

/// Run `plenum` without any saved configuration. The password must appear nowhere.
fn plenum(args: &[&str]) -> Value {
    let home = std::env::temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_plenum"))
        .args(args)
        .current_dir(&home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("plenum_ch_no_config"))
        .output()
        .expect("spawn plenum");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains(PASSWORD) && !stderr.contains(PASSWORD), "{stdout}{stderr}");
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {stdout:?}"))
}

fn query_with(dsn: &str, sql: &str, extra: &[&str]) -> Value {
    plenum(&[&["query", "--dsn", dsn, "--sql", sql], extra].concat())
}

fn rows(sql: &str, extra: &[&str]) -> Value {
    let envelope = query_with(&require_dsn(DSN), sql, extra);
    envelope.pointer("/data/rows").unwrap_or_else(|| panic!("{sql:?} failed: {envelope}")).clone()
}

fn introspect(extra: &[&str]) -> Value {
    plenum(&[&["introspect", "--dsn", &require_dsn(DSN)], extra].concat())
}

#[track_caller]
fn assert_error(envelope: &Value, code: &str, message: &str) {
    assert_eq!(envelope.pointer("/error/code"), Some(&json!(code)), "{envelope}");
    let text = envelope.pointer("/error/message").and_then(Value::as_str).unwrap_or_default();
    assert!(text.contains(message), "{message:?} is missing from {envelope}");
}

/// Whether a query that contains `marker` still runs, after a moment to notice that it should not.
fn still_runs(marker: &str) -> bool {
    let sql = format!(
        "SELECT count() FROM system.processes WHERE position(query, '{marker}') > 0 \
         AND query NOT LIKE '%system.processes%'"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if rows(&sql, &[]) == json!([[0]]) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_connect_reports_the_server() {
    let dsn = require_dsn(DSN);
    let (host, port) = dsn
        .split_once('@')
        .and_then(|(_, address)| address.split_once('/'))
        .and_then(|(address, _)| address.split_once(':'))
        .expect("DSN with host and port");
    let connect = |password: &str, database: &str| {
        plenum(&[
            "connect",
            "--engine",
            "clickhouse",
            "--host",
            host,
            "--port",
            port,
            "--user",
            "plenum",
            "--password",
            password,
            "--database",
            database,
            "--test",
        ])
    };
    let envelope = connect(PASSWORD, "plenum_test");
    let data = &envelope["data"];
    assert_eq!(data["connected_database"], "plenum_test", "{envelope}");
    assert_eq!(data["user"], "plenum");
    assert!(data["database_version"].as_str().unwrap().starts_with("25.8."), "{envelope}");
    assert!(data["server_info"].as_str().unwrap().starts_with("ClickHouse 25.8."), "{envelope}");

    assert_eq!(connect(PASSWORD, "*")["ok"], true);
    let refused = connect("wrong-secret", "plenum_test");
    assert_error(&refused, "CONNECTION_FAILED", "AUTHENTICATION_FAILED");
    assert!(!refused.to_string().contains("wrong-secret"), "{refused}");
    assert_error(&connect(PASSWORD, "no_such_db"), "CONNECTION_FAILED", "UNKNOWN_DATABASE");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_server_that_does_not_answer_is_a_connection_error() {
    let envelope = query_with("clickhouse://plenum:plenum_pw@127.0.0.1:1/x", "SELECT 1", &[]);
    assert_error(&envelope, "CONNECTION_FAILED", "Failed to connect to ClickHouse");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_values_are_exact() {
    let sql = "SELECT * EXCEPT (id) FROM type_matrix ORDER BY id";
    let expected = json!([
        [
            255,
            i64::MIN,
            u64::MAX,
            "-170141183460469231731687303715884105728",
            "115792089237316195423570985008687907853269984665640564039457584007913129639935",
            "12345678.9000",
            "12345678901234567890.12345678901234567890",
            0.5,
            0.1,
            true,
            "héllo \"wörld\"\n",
            "abc",
            "2024-02-29",
            "1900-01-01",
            "2024-02-29 01:02:03",
            "2024-02-29 01:02:03.123456",
            "61f0c404-5cb3-11e7-907b-a6006ad3dba0",
            "red",
            "127.0.0.1",
            "::1",
            [1, null, u64::MAX],
            { "a": "1.10" },
            [7, "x"],
            { "price": "9.90", "label": "y" },
            ["s1", "s2"],
            [1, 2],
            "low",
            -5
        ],
        [
            0,
            0,
            0,
            "0",
            "0",
            "0.0000",
            "0.00000000000000000000",
            null,
            null,
            false,
            "/wA=",
            "/wBh",
            "1970-01-01",
            "2299-12-31",
            "1970-01-01 00:00:00",
            "1970-01-01 00:00:00.000000",
            "00000000-0000-0000-0000-000000000000",
            "green",
            "0.0.0.0",
            "::",
            [],
            {},
            [0, ""],
            { "price": "0.00", "label": "" },
            [],
            [],
            null,
            null
        ]
    ]);
    assert_eq!(rows(sql, &[]), expected);
}

fn exact(number: &str) -> Value {
    Value::Number(number.parse().unwrap())
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_values_of_types_that_need_no_table_are_exact() {
    for (expression, expected) in [
        ("NULL", json!(null)),
        ("toFloat64('-inf')", json!(null)),
        ("toIntervalDay(3)", json!(3)),
        ("toUInt64(18446744073709551615)::Dynamic", json!(u64::MAX)),
        ("toFloat64(1.5)::Dynamic", json!(1.5)),
        ("'a'::Variant(UInt8, String)", json!("a")),
        ("'{\"a\": {\"b\": 1}, \"c\": [1, 2]}'::JSON", json!({"a": {"b": 1}, "c": [1, 2]})),
        ("(1.5, 2)::Point", json!([1.5, 2.0])),
        ("[(1, 'a')]::Array(Tuple(n UInt8, s String))", json!([{"n": 1, "s": "a"}])),
        ("map(1, map('a', toDecimal32(1, 1)))", json!({"1": {"a": "1.0"}})),
        ("tuple()", json!([])),
        ("'1.10'::Decimal(5, 2)::Dynamic", exact("1.10")),
        ("'1.10'::Decimal(5, 2)::Variant(Decimal(5, 2), String)", exact("1.10")),
        ("'{\"a\": 1.10}'::JSON(a Decimal(5, 2))", json!({ "a": exact("1.10") })),
        ("sumState(toUInt8(1))::String = ''", json!(0)),
        ("'__exception__'", json!("__exception__")),
    ] {
        assert_eq!(rows(&format!("SELECT {expression}"), &[]), json!([[expected]]), "{expression}");
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_map_that_repeats_a_key_is_an_error_and_not_a_lost_value() {
    let envelope = query_with(&require_dsn(DSN), "SELECT map('a', 1, 'a', 2)", &[]);
    assert_error(&envelope, "QUERY_FAILED", "mapKeys()");
}

/// Every value is one that the server compares with a literal of the same type.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_parameters_arrive_unchanged() {
    for (data_type, param, literal) in [
        ("UInt64", "18446744073709551615", "18446744073709551615"),
        ("Int256", "\"-1\"", "toInt256(-1)"),
        ("Float64", "0.1", "0.1"),
        ("Map(String, Array(Float32))", "{\"a\": [0.1, 2]}", "map('a', [toFloat32(0.1), 2])"),
        ("Bool", "true", "true"),
        (
            "String",
            "\"it's\\ta\\\\b\\n \\u0000 { x: Int8 } '; DROP\"",
            "'it\\'s\\ta\\\\b\\n \\0 { x: Int8 } \\'; DROP'",
        ),
        ("String", "\"\"", "''"),
        ("String", "\"\\\\N\"", "'\\\\N'"),
        ("Nullable(String)", "\"\\\\N\"", "'\\\\N'"),
        ("Array(String)", "[\"a'b\", \"c\\\\d\", \"e\\nf\"]", "['a\\'b', 'c\\\\d', 'e\\nf']"),
        ("Array(Array(UInt8))", "[[1], [], [2, 3]]", "[[1], [], [2, 3]]"),
        ("Tuple(UInt8, String)", "[1, \"x\"]", "(1, 'x')"),
        ("Decimal(9, 2)", "\"1.20\"", "toDecimal32('1.20', 2)"),
        ("Date", "\"2024-02-29\"", "toDate('2024-02-29')"),
        ("Date", "\"2149-06-06\"", "toDate('2149-06-06')"),
        ("Date32", "\"2299-12-31\"", "toDate32('2299-12-31')"),
        ("DateTime('UTC')", "\"2106-02-06 00:00:00\"", "toDateTime('2106-02-06 00:00:00', 'UTC')"),
        ("DateTime('UTC')", "1700000000", "toDateTime(1700000000, 'UTC')"),
        (
            "DateTime64(3, 'UTC')",
            "\"2024-02-29 01:02:03.123\"",
            "toDateTime64('2024-02-29 01:02:03.123', 3, 'UTC')",
        ),
        (
            "UUID",
            "\"61f0c404-5cb3-11e7-907b-a6006ad3dba0\"",
            "toUUID('61f0c404-5cb3-11e7-907b-a6006ad3dba0')",
        ),
        ("IPv4", "\"127.0.0.1\"", "toIPv4('127.0.0.1')"),
        ("Enum8('a' = 1, 'b' = 2)", "\"b\"", "'b'"),
        ("LowCardinality(String)", "\"x\"", "'x'"),
    ] {
        let sql = format!("SELECT toUInt8({{p:{data_type}}} = {literal})");
        assert_eq!(rows(&sql, &["--param", param]), json!([[1]]), "{data_type} {param}");
    }
    let map = rows("SELECT {p:Map(String, UInt8)}['k']", &["--param", "{\"k\": 7}"]);
    assert_eq!(map, json!([[7]]));
    assert_eq!(rows("SELECT {p:Nullable(Int8)} IS NULL", &["--param", "null"]), json!([[1]]));
}

/// For every type of the server under every name: a parameter is refused or arrives unchanged.
#[tokio::test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
async fn clickhouse_no_parameter_silently_changes_its_value() {
    const VALUES: &[&str] = &[
        "-129",
        "300",
        "1.10",
        ".",
        "-",
        "20240101",
        "20240101000000",
        "1.239",
        "-0.707",
        "3.14159265358979",
        "0.1",
        "70000",
        "16777217",
        "4294967299",
        "9007199254740993",
        "9223372036854775809",
        "18446744073709551616",
        "1e999",
        "true",
        "abc",
        "10:11",
        "01:02:03",
        "25:61:00",
        "2024-02-29",
        "2024-02-31",
        "2149-06-07",
        "1960-01-01 00:00:00",
        "1970-01-01 00:00:00",
        "2024-01-01 24:00:00",
        "2024-01-01 00:00:60",
        "2024-13-45 25:61:00",
        "2106-02-07 07:00:00",
        "2299-12-31 23:59:59",
    ];
    let address = require_dsn(DSN).split_once('@').unwrap().1.to_string();
    let (host, port) = address.split_once('/').unwrap().0.split_once(':').unwrap();
    let config = plenum::ConnectionConfig::clickhouse(
        host.to_string(),
        port.parse().unwrap(),
        "plenum".to_string(),
        PASSWORD.to_string(),
        "plenum_test".to_string(),
    );
    let families = rows("SELECT name FROM system.data_type_families ORDER BY name", &[]);
    let (mut accepted, mut changed) = (Vec::new(), Vec::new());
    for family in families.as_array().unwrap().iter().map(|row| row[0].as_str().unwrap()) {
        for arguments in ["", "(3)", "(5, 2)", "('UTC')", "(3, 'Europe/Berlin')"] {
            let data_type = format!("{family}{arguments}");
            let sql = format!("SELECT toString({{p:{data_type}}})");
            for value in VALUES {
                let caps = plenum::Capabilities::default();
                let params = [Value::from(*value)];
                let answer = plenum::engine::execute_sql(&config, &sql, &params, &caps).await;
                let Ok(answer) = answer else { continue };
                accepted.push(family.to_string());
                let arrived = answer.rows[0][0].as_str().unwrap().to_string();
                let is_epoch = value.len() == 10 && arrived.contains(':');
                let digits = value.trim_end_matches('0');
                if !is_epoch && !arrived.starts_with(digits) {
                    changed.push(format!("{data_type}: {value} arrived as {arrived}"));
                }
            }
        }
    }
    assert!(changed.is_empty(), "{}", changed.join("\n"));
    accepted.dedup();
    assert!(accepted.len() > 60, "{accepted:?}");
}

/// Those the server cannot read in any spelling are refused, and the way around that the refusal
/// names must then give the exact number to every user.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_floats_arrive_exactly_or_not_at_all() {
    let sql = "SELECT { p: Array(Float64) }";
    let mut numbers = vec![2.629_497, 1.239, 9.179_550_430_877_19e20, 4.5e-7, -1.7e200];
    let mut bits = 0x9E37_79B9_7F4A_7C15_u64;
    for _ in 0..5 {
        let mut some = Vec::new();
        for _ in 0..200 {
            bits = bits.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963);
            // An exponent of 10 from -60 to 60, where nearly all numbers can be spelled.
            let float = f64::from_bits((bits >> 12) | (0x3FF_u64 << 52));
            some.push(float * 10_f64.powi(i32::try_from(bits % 121).unwrap() - 60));
        }
        numbers.extend(some);
    }
    let mut refused = 0;
    for number in numbers {
        let answer = query_with(&require_dsn(DSN), sql, &["--param", &format!("[{number:e}]")]);
        if answer["ok"] == true {
            assert_eq!(answer["data"]["rows"][0][0][0].as_f64(), Some(number), "{number:e}");
        } else {
            assert_error(&answer, "INVALID_INPUT", "JSONExtractFloat");
            refused += 1;
        }
    }
    assert!(refused < 30, "{refused} of 1005 numbers refused");
    let sql = "SELECT JSONExtractFloat({ p: String })";
    for number in ["5e-324", "1.7976931348623157e308", "2.629497", "1.239", "1e-310"] {
        for login in ["plenum:plenum_pw", "plenum_ro1:plenum_pw"] {
            let answer = query_with(&dsn_as(login), sql, &["--param", &format!("\"{number}\"")]);
            let read = answer["data"]["rows"][0][0].as_f64();
            assert_eq!(read, number.parse().ok(), "{number}: {answer}");
        }
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_parameters_are_positional_by_first_appearance() {
    let sql = "SELECT { b: UInt8 }, { a: String }, { b: UInt8 }";
    let arguments = ["--param", "5", "--param", "\"x\""];
    assert_eq!(rows(sql, &arguments), json!([[5, "x", 5]]));
    let envelope = query_with(&require_dsn(DSN), sql, &arguments[..2]);
    assert_error(&envelope, "INVALID_INPUT", "expects 2 parameters, got 1");
    let table = "SELECT count() FROM { t: Identifier }";
    assert_eq!(rows(table, &["--param", "\"customers\""]), json!([[2]]));
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_parameter_that_does_not_fit_is_refused_without_repeating_it() {
    for (data_type, param) in [
        ("UInt8", "300"),
        ("UUID", "\"s3cret\""),
        ("Decimal(5, 2)", "\"1.234\""),
        ("IPv4", "\"s3cret\""),
    ] {
        let sql = format!("SELECT {{p:{data_type}}}");
        let envelope = query_with(&require_dsn(DSN), &sql, &["--param", param]);
        assert_error(&envelope, "INVALID_INPUT", "{p");
        assert!(!envelope.to_string().contains("s3cret"), "{envelope}");
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_truncation_ends_the_query_on_the_server() {
    let marker = unique("rows");
    let sql = format!("SELECT number, '{marker}' FROM system.numbers");
    let start = Instant::now();
    let envelope = query_with(&require_dsn(DSN), &sql, &["--max-rows", "2", "--offset", "3"]);
    assert_eq!(envelope["data"]["rows"], json!([[3, marker], [4, marker]]), "{envelope}");
    assert_eq!(envelope["meta"]["rows_truncated"], true);
    assert!(start.elapsed() < Duration::from_secs(20), "the endless query was read on");
    assert!(!still_runs(&marker));

    let marker = unique("bytes");
    let sql = format!("SELECT number FROM system.numbers WHERE '{marker}' != ''");
    let envelope = query_with(&require_dsn(DSN), &sql, &["--max-bytes", "10"]);
    assert_eq!(envelope["data"]["rows"], json!([[0], [1], [2]]), "{envelope}");
    assert_eq!(envelope["meta"]["truncated_by"], "bytes", "{envelope}");
    assert!(!still_runs(&marker));

    let exact = query_with(&require_dsn(DSN), "SELECT * FROM numbers(2)", &["--max-rows", "2"]);
    assert_eq!(exact["meta"]["rows_truncated"], false, "{exact}");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_timeout_ends_the_query_on_the_server() {
    let marker = unique("timeout");
    // `plenum_ro1` cannot ask the server to notice a closed connection, so its query is one that
    // ends by itself.
    for (login, rows, ends_early) in [
        ("plenum:plenum_pw", 1_000_000_000_000_000_u64, true),
        ("plenum_ro2:plenum_pw", 1_000_000_000_000_000, true),
        ("plenum_ro1:plenum_pw", 3_000_000_000, false),
    ] {
        let sql =
            format!("SELECT count() FROM numbers({rows}) WHERE toString(number) = '{marker}'");
        let start = Instant::now();
        let envelope = query_with(&dsn_as(login), &sql, &["--timeout-ms", "500"]);
        assert_error(&envelope, "QUERY_TIMEOUT", "");
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(!ends_early || !still_runs(&marker), "{login}");
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_an_error_after_the_first_rows_is_an_error() {
    for login in ["plenum:plenum_pw", "plenum_ro1:plenum_pw", "plenum_ro2:plenum_pw"] {
        for columns in [
            "number, throwIf(number = 2000000)",
            "concat(toString(number), toString(throwIf(number = 2000000)))",
        ] {
            let sql = format!("SELECT {columns} FROM numbers(4000000)");
            let envelope = query_with(&dsn_as(login), &sql, &[]);
            assert_error(&envelope, "QUERY_FAILED", "FUNCTION_THROW_IF_VALUE_IS_NON_ZERO");
        }
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_wrong_statement_is_an_error() {
    let envelope = query_with(&require_dsn(DSN), "SELECT nope FROM customers", &[]);
    assert_error(&envelope, "QUERY_FAILED", "UNKNOWN_IDENTIFIER");
    let envelope = query_with(&require_dsn(DSN), "SELECT count() FROM customers WITH TOTALS", &[]);
    assert_error(&envelope, "INVALID_INPUT", "WITH ROLLUP");
}

/// `system.settings` names every overflow mode the server knows, and the seed's profile sets each to
/// `break`, so a mode that is new on the server fails here until Plenum sets it too.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_profile_cannot_make_a_result_incomplete() {
    let modes = "FROM system.settings WHERE name LIKE '%overflow_mode%' ORDER BY name";
    let known = rows(&format!("SELECT name {modes}"), &[]);
    let in_the_seed = rows(
        "SELECT setting_name FROM system.settings_profile_elements \
         WHERE profile_name = 'plenum_partial' AND value LIKE '%break%' ORDER BY setting_name",
        &[],
    );
    assert_eq!(known, in_the_seed, "a mode is missing in tests/live/seed/clickhouse/03_users.sql");

    let run = |user: &str, sql: &str| query_with(&dsn_as(&format!("{user}:{PASSWORD}")), sql, &[]);
    let not_forced = run("plenum_partial", &modes.replace("FROM", "SELECT name, value FROM"));
    for row in not_forced["data"]["rows"].as_array().unwrap() {
        assert_eq!(row[1], "throw", "{row}");
    }
    let sql = "SELECT count() FROM (SELECT DISTINCT number FROM numbers(500000))";
    assert_error(&run("plenum_partial", sql), "QUERY_FAILED", "Limit for DISTINCT");
    let fixed = run("plenum_partial_fixed", sql);
    assert_error(&fixed, "ENGINE_ERROR", "'distinct_overflow_mode'");
    let sql = "SELECT number FROM numbers(7)";
    assert_error(&run("plenum_limit_fixed", sql), "ENGINE_ERROR", "'limit'");
    assert_error(&run("plenum_offset_fixed", sql), "CONNECTION_FAILED", "'offset'");
    assert_eq!(run("plenum_cached", sql)["data"]["rows"].as_array().unwrap().len(), 7);
    let all = run("plenum_first_rows", "SELECT number FROM numbers(3)");
    assert_eq!(all["data"]["rows"], json!([[0], [1], [2]]), "{all}");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_the_text_of_an_error_does_not_choose_its_code() {
    for sql in [
        "SELECT throwIf(1, 'Code: 159. zzz')",
        "SELECT throwIf(1, 'Code: 159. (TIMEOUT_EXCEEDED) (version 25.8)')",
        "SELECT number, throwIf(number = 2000000, 'Code: 159. zzz') FROM numbers(4000000)",
        "SELECT throwIf(1, 'value a cannot be parsed as X for query parameter ''zz''.')",
    ] {
        for login in ["plenum:plenum_pw", "plenum_ro1:plenum_pw"] {
            let envelope = query_with(&dsn_as(login), sql, &[]);
            assert_error(&envelope, "QUERY_FAILED", "FUNCTION_THROW_IF_VALUE_IS_NON_ZERO");
        }
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_the_server_enforces_read_only_mode_for_every_user() {
    let sql = "SELECT toUInt8(getSetting('readonly')), \
               getSetting('max_execution_time') BETWEEN 30 AND 60";
    for (login, expected) in [
        ("plenum:plenum_pw", json!([[1, 1]])),
        ("plenum_ro1:plenum_pw", json!([[1, 0]])),
        ("plenum_ro2:plenum_pw", json!([[2, 1]])),
    ] {
        let envelope = query_with(&dsn_as(login), sql, &["--timeout-ms", "60000"]);
        assert_eq!(envelope["data"]["rows"], expected, "{login}: {envelope}");
        let count = query_with(&dsn_as(login), "SELECT count() FROM customers", &[]);
        assert_eq!(count["data"]["rows"], json!([[2]]), "{login}: {count}");
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_reading_statements_run() {
    for sql in [
        "SHOW TABLES",
        "SHOW CREATE TABLE customers",
        "SHOW COLUMNS FROM customers",
        "SHOW SETTINGS LIKE 'max_threads'",
        "DESCRIBE customers",
        "DESCRIBE TABLE customers",
        "EXISTS TABLE customers",
        "EXPLAIN SELECT 1",
        "EXPLAIN AST SELECT 1",
        "EXPLAIN QUERY TREE run_passes = 1 SELECT 1",
        "EXPLAIN indexes = 1 SELECT * FROM customers",
        "WITH RECURSIVE t AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM t WHERE n < 3) SELECT n FROM t",
        "SELECT * FROM numbers(1) AS a, view(SELECT 1) AS c",
        "SELECT 1; -- done",
        "SELECT customer_id, sum(total) FROM orders GROUP BY customer_id WITH ROLLUP",
    ] {
        let envelope = query_with(&require_dsn(DSN), sql, &[]);
        assert!(envelope["meta"]["rows_returned"].as_u64() > Some(0), "{sql}: {envelope}");
    }
    let empty = query_with(&require_dsn(DSN), "SELECT id, name FROM customers WHERE 0", &[]);
    assert_eq!(empty["data"]["columns"], json!(["id", "name"]));
    assert_eq!(empty["data"]["rows"], json!([]));
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_structured_explain_is_a_tree() {
    let sql = "EXPLAIN SELECT total FROM orders WHERE customer_id = { id: UInt32 }";
    let envelope =
        query_with(&require_dsn(DSN), sql, &["--explain-format", "structured", "--param", "1"]);
    let mut node = &envelope["data"]["plan"];
    while let Some(child) = node.pointer("/children/0") {
        node = child;
    }
    assert_eq!(node["node_type"], "ReadFromMergeTree", "{envelope}");
    assert_eq!(node["relation"], "plenum_test.orders");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_introspection_lists() {
    let databases = introspect(&["--list-databases"]);
    assert!(databases["data"]["databases"].as_array().unwrap().contains(&json!("plenum_test")));
    assert_eq!(
        introspect(&["--list-tables"])["data"]["tables"],
        json!(["customers", "orders", "side_effect_canary", "type_matrix"])
    );
    assert_eq!(
        introspect(&["--list-views"])["data"]["views"],
        json!(["mv_order_counts", "v_order_totals"])
    );
    let customers = json!({ "name": "idx_customers_email", "table": "customers", "unique": false, "columns": ["email"] });
    let orders = json!({ "name": "idx_orders_total", "table": "orders", "unique": false, "columns": ["total"] });
    assert_eq!(introspect(&["--list-indexes", ""])["data"]["indexes"], json!([customers, orders]));
    assert_eq!(introspect(&["--list-indexes", "orders"])["data"]["indexes"], json!([orders]));
    assert_error(&introspect(&["--list-schemas"]), "INVALID_INPUT", "--list-databases");
    let system = introspect(&["--list-tables", "--schema", "system"]);
    assert!(system["data"]["tables"].as_array().unwrap().contains(&json!("numbers")), "{system}");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_introspection_describes_tables() {
    assert_eq!(
        introspect(&["--table", "customers"])["data"]["table"],
        json!({
            "name": "customers",
            "schema": "plenum_test",
            "columns": [
                { "name": "id", "data_type": "UInt32", "nullable": false, "comment": null },
                {
                    "name": "name", "data_type": "String", "nullable": false,
                    "default": "'anonymous'", "comment": null
                },
                {
                    "name": "email", "data_type": "Nullable(String)", "nullable": true,
                    "comment": "where invoices go"
                },
                {
                    "name": "name_len", "data_type": "UInt64", "nullable": false,
                    "generated": "length(name)", "comment": null
                },
                {
                    "name": "initial", "data_type": "String", "nullable": false,
                    "generated": "substring(name, 1, 1)", "comment": null
                }
            ],
            "primary_key": ["id"],
            "indexes": [{ "name": "idx_customers_email", "columns": ["email"], "unique": false }],
            "check_constraints": [
                { "name": "customers_have_a_name", "expression": "(name != '') AND (id > 0)" }
            ],
            "comment": "people who buy",
            "row_estimate": 2
        })
    );
    let orders = introspect(&["--table", "orders"]);
    let types = introspect(&["--table", "type_matrix"]);
    let columns = types["data"]["table"]["columns"].as_array().unwrap();
    let with_values: Vec<_> = columns.iter().filter(|c| c.get("enum_values").is_some()).collect();
    assert_eq!(with_values.len(), 1, "{with_values:?}");
    assert_eq!(with_values[0]["enum_values"], json!(["red", "green"]));
    assert_eq!(orders["data"]["table"]["primary_key"], json!(["customer_id", "toDate(placed_at)"]));
    assert_error(&introspect(&["--table", "nope"]), "INVALID_INPUT", "'nope' not found");
    assert_error(&introspect(&["--table", "it's\\"]), "INVALID_INPUT", "not found");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_introspection_describes_views() {
    let view = introspect(&["--view", "v_order_totals"]);
    let definition = view["data"]["view"]["definition"].as_str().expect("definition");
    assert!(definition.starts_with("SELECT customer_id"), "{definition}");
    assert_eq!(view["data"]["view"]["columns"][0]["name"], "customer_id");
    let materialized = introspect(&["--view", "mv_order_counts"]);
    assert_eq!(materialized["data"]["view"]["columns"][1]["name"], "orders");
    assert_eq!(materialized["data"]["view"]["materialized"], true);
    assert_ne!(view["data"]["view"]["materialized"], true);
    assert_error(&introspect(&["--view", "customers"]), "INVALID_INPUT", "not found");
}

/// The server lists only the columns that the user may read.
#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_hidden_columns_are_reported() {
    let dsn = dsn_as("plenum_columns:plenum_pw");
    let run = |extra: &[&str]| plenum(&[&["introspect", "--dsn", &dsn], extra].concat());
    let answer = run(&["--table", "customers"]);
    let table = &answer["data"]["table"];
    assert_eq!(table["incomplete"], true, "{answer}");
    assert_eq!(table["columns"].as_array().unwrap().len(), 2, "{answer}");
    assert_eq!(table["primary_key"], json!(["id"]));
    assert_eq!(table["indexes"][0]["columns"], json!(["email"]), "{answer}");
    assert_eq!(table["check_constraints"].as_array().unwrap().len(), 1, "{answer}");
    let without_columns = run(&["--table", "customers", "--columns", "false"]);
    assert_eq!(without_columns["data"]["table"]["incomplete"], true, "{without_columns}");
    let view = run(&["--view", "v_order_totals"]);
    assert_eq!(view["data"]["view"]["incomplete"], true, "{view}");
    assert_eq!(run(&["--table", "orders"])["data"]["table"].get("incomplete"), None);
    for database in ["plenum_test", "system", "information_schema"] {
        let whole = introspect(&["--describe-schema", "--schema", database]);
        assert_eq!(whole["ok"], true, "{whole}");
        assert!(!whole.to_string().contains("\"incomplete\""), "{whole}");
    }
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_whole_database_is_described_like_its_parts() {
    let login = "plenum_ro1:plenum_pw";
    let run = |extra: &[&str]| plenum(&[&["introspect", "--dsn", &dsn_as(login)], extra].concat());
    let whole = run(&["--describe-schema"]);
    let parts = |list: &str, operation: &str| {
        let names = run(&[&format!("--list-{list}s")])["data"][format!("{list}s")].clone();
        let one = |name: &Value| run(&[operation, name.as_str().unwrap()])["data"][list].clone();
        names.as_array().expect("names").iter().map(one).collect::<Vec<_>>()
    };
    assert_eq!(whole["data"]["tables"], json!(parts("table", "--table")), "{whole}");
    assert_eq!(whole["data"]["views"], json!(parts("view", "--view")), "{whole}");
    assert!(whole.to_string().contains("customers_have_a_name"), "{whole}");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_the_connection_test_reports_rights_to_write() {
    let access = |login: &str| {
        let dsn = dsn_as(login);
        let (_, address) = dsn.split_once('@').unwrap();
        let (host, port) = address.split_once('/').unwrap().0.split_once(':').unwrap();
        let envelope = plenum(&[
            "connect",
            "--engine",
            "clickhouse",
            "--host",
            host,
            "--port",
            port,
            "--user",
            login.split_once(':').unwrap().0,
            "--password",
            PASSWORD,
            "--database",
            "plenum_test",
            "--test",
        ]);
        envelope["data"]["write_access"].clone()
    };
    for login in ["plenum_ro1:plenum_pw", "plenum_ro2:plenum_pw"] {
        assert_eq!(access(login), json!({ "can_write": false, "reasons": [] }), "{login}");
    }
    assert_eq!(
        access("plenum_by_role:plenum_pw"),
        json!({ "can_write": true, "reasons": ["INSERT on plenum_test.orders"] })
    );
    let owner = access("plenum:plenum_pw");
    assert_eq!(owner["can_write"], true);
    assert!(owner["reasons"].to_string().contains("BACKUP on *.*"), "{owner}");
}

#[test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
fn clickhouse_a_wildcard_database_needs_one_named_per_call() {
    let dsn = require_dsn(DSN).replace("/plenum_test", "/*");
    let run = |extra: &[&str]| plenum(&[&["introspect", "--dsn", &dsn], extra].concat());
    assert_eq!(run(&["--list-databases"])["ok"], true);
    assert_error(&run(&["--list-tables"]), "INVALID_INPUT", "No database selected");
    for flag in ["--schema", "--target-database"] {
        let tables = run(&["--list-tables", flag, "plenum_test"]);
        assert!(
            tables["data"]["tables"].as_array().unwrap().contains(&json!("orders")),
            "{tables}"
        );
    }
}

/// Files that the seed put where the server's `file` function can read them.
struct Certificates {
    directory: PathBuf,
}

impl Certificates {
    async fn fetch() -> Self {
        let directory = std::env::temp_dir().join(unique("tls"));
        std::fs::create_dir_all(&directory).unwrap();
        let dsn = require_dsn(DSN);
        let address = dsn.split_once('@').and_then(|(_, rest)| rest.split_once('/')).unwrap().0;
        let client = clickhouse::Client::default()
            .with_url(format!("http://{address}"))
            .with_user("plenum")
            .with_password(PASSWORD);
        for name in ["ca", "other_ca", "agent", "stranger"] {
            for extension in ["pem", "key"] {
                if name.contains("ca") && extension == "key" {
                    continue;
                }
                let file = format!("{name}.{extension}");
                let content: String =
                    client.query("SELECT file(?)").bind(&file).fetch_one().await.unwrap();
                std::fs::write(directory.join(file), content).unwrap();
            }
        }
        Self { directory }
    }

    fn path(&self, file: &str) -> String {
        self.directory.join(file).to_str().unwrap().to_string()
    }
}

impl Drop for Certificates {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

#[tokio::test]
#[ignore = "requires live DB (scripts/test-live.sh)"]
async fn clickhouse_tls_modes_check_what_they_promise() {
    let by_name = require_dsn(TLS_DSN);
    let by_address = by_name.replace("localhost", "127.0.0.1");
    assert_ne!(by_name, by_address, "the server's certificate names only localhost");
    let files = Certificates::fetch().await;
    let (ca, other_ca) = (files.path("ca.pem"), files.path("other_ca.pem"));
    let bundle = files.path("bundle.pem");
    let both = [&other_ca, &ca].map(|file| std::fs::read_to_string(file).unwrap()).concat();
    std::fs::write(&bundle, both).unwrap();
    let run = |dsn: &str, tls: &[&str]| query_with(dsn, "SELECT 1", tls);

    for (dsn, mode, authority, accepted) in [
        (&by_address, "require", None, true),
        (&by_address, "verify-ca", Some(&ca), true),
        (&by_address, "verify-ca", Some(&bundle), true),
        (&by_name, "verify-ca", Some(&other_ca), false),
        (&by_name, "verify-full", Some(&ca), true),
        (&by_name, "verify-full", Some(&bundle), true),
        (&by_address, "verify-full", Some(&ca), false),
        (&by_name, "verify-full", Some(&other_ca), false),
        (&by_name, "disable", None, false),
    ] {
        let mut arguments = vec!["--ssl-mode", mode];
        if let Some(authority) = authority {
            arguments.extend(["--ssl-ca", authority]);
        }
        let envelope = run(dsn, &arguments);
        assert_eq!(envelope["ok"], accepted, "{mode} {dsn}: {envelope}");
        if !accepted {
            assert_error(&envelope, "CONNECTION_FAILED", "");
        }
    }
    for (name, accepted) in [("agent", true), ("stranger", false)] {
        let (cert, key) = (files.path(&format!("{name}.pem")), files.path(&format!("{name}.key")));
        let tls = ["--ssl-mode", "require", "--ssl-cert", &cert, "--ssl-key", &key];
        assert_eq!(run(&by_name, &tls)["ok"], accepted, "client certificate {name}");
    }
    assert_eq!(run(&require_dsn(DSN), &["--ssl-mode", "require"])["ok"], false);
}
