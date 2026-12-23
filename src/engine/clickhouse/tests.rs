//! Offline tests, some against a stand-in for the server's HTTP interface.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::values::{read_header, read_row, Fault, Type};
use super::{access, error, explain, params, ClickHouseEngine};
use crate::capability::{Placeholder, ReadOnlySql};
use crate::engine::{
    Capabilities, ConnectionConfig, DatabaseEngine, DatabaseType, ExplainFormat, QueryResult,
    Right, SslMode, TlsConfig,
};
use crate::error::Result;

fn row(line: &str, types: &[&str]) -> std::result::Result<Vec<Value>, Fault> {
    let types: Vec<Type> = types.iter().map(|name| Type::parse(name)).collect();
    read_row(line.as_bytes(), &types)
}

fn value(text: &str, data_type: &str) -> Value {
    let mut row = row(&format!("[{text}]"), &[data_type])
        .unwrap_or_else(|fault| panic!("{data_type} {text}: {fault:?}"));
    row.remove(0)
}

#[test]
fn integers_of_up_to_64_bits_are_numbers_and_wider_ones_text() {
    for (text, data_type, expected) in [
        ("-128", "Int8", json!(-128)),
        ("9223372036854775807", "Int64", json!(i64::MAX)),
        ("18446744073709551615", "UInt64", json!(u64::MAX)),
        ("\"18446744073709551615\"", "Nullable(UInt64)", json!(u64::MAX)),
        ("5", "LowCardinality(UInt8)", json!(5)),
        ("5", "SimpleAggregateFunction(sum, UInt64)", json!(5)),
        ("3", "IntervalDay", json!(3)),
        (
            "170141183460469231731687303715884105727",
            "Int128",
            json!("170141183460469231731687303715884105727"),
        ),
        ("\"1\"", "UInt256", json!("1")),
    ] {
        assert_eq!(value(text, data_type), expected, "{data_type}");
    }
}

#[test]
fn decimals_keep_every_digit() {
    assert_eq!(
        value("12345678901234567890.1200", "Decimal(38, 4)"),
        json!("12345678901234567890.1200")
    );
    assert_eq!(value("\"1.50\"", "Nullable(Decimal(9, 2))"), json!("1.50"));
}

#[test]
fn floats_are_numbers_and_nan_and_infinity_null() {
    assert_eq!(value("0.1", "Float64"), json!(0.1));
    assert_eq!(value("1e300", "Float64"), json!(1e300));
    assert_eq!(value("3", "Float32"), json!(3.0));
    for text in ["null", "\"nan\"", "\"inf\"", "\"-inf\""] {
        assert_eq!(value(text, "Float64"), Value::Null, "{text}");
    }
    assert_eq!(value("[1,2.5]", "Point"), json!([1.0, 2.5]));
}

#[test]
fn text_is_unescaped_and_other_bytes_become_base64() {
    assert_eq!(
        value(r#""a\"\\\/\b\f\n\r\t\u001Fé""#, "String"),
        json!("a\"\\/\u{8}\u{c}\n\r\t\u{1f}é")
    );
    let line = b"[\"\xff\x00a\"]";
    assert_eq!(read_row(line, &[Type::parse("FixedString(3)")]), Ok(vec![json!("/wBh")]));
}

#[test]
fn nested_values_follow_their_types() {
    for (text, data_type, expected) in [
        ("[1,null]", "Array(Nullable(UInt64))", json!([1, null])),
        ("[1.10,\"a\"]", "Tuple(Decimal(9, 2), String)", json!(["1.10", "a"])),
        (
            "{\"price\":1.10,\"n\":2}",
            "Tuple(price Decimal(9, 2), n UInt8)",
            json!({"price": "1.10", "n": 2}),
        ),
        ("{\"a\":1.10}", "Map(String, Decimal(9, 2))", json!({"a": "1.10"})),
        ("[[1,\"x\"]]", "Nested(a UInt8, b String)", json!([[1, "x"]])),
        ("[]", "Array(String)", json!([])),
        ("{}", "Map(String, UInt8)", json!({})),
    ] {
        assert_eq!(value(text, data_type), expected, "{data_type}");
    }
}

#[test]
fn a_value_of_a_dynamic_type_never_loses_digits() {
    for (text, expected) in [
        ("18446744073709551615", json!(u64::MAX)),
        ("1.5", json!(1.5)),
        ("100", json!(100)),
        ("1.10", json!(1.1)),
        ("0.12345678901234567890123", json!("0.12345678901234567890123")),
        (
            "170141183460469231731687303715884105727",
            json!("170141183460469231731687303715884105727"),
        ),
        ("{\"a\":[true,null]}", json!({"a": [true, null]})),
    ] {
        assert_eq!(value(text, "Dynamic"), expected, "{text}");
    }
}

#[test]
fn a_map_that_repeats_a_key_is_refused() {
    assert_eq!(row(r#"[{"a":1,"a":2}]"#, &["Map(String, UInt8)"]), Err(Fault::RepeatedKey));
}

#[test]
fn a_line_that_is_not_a_row_of_the_result_is_refused() {
    for line in [
        "",
        "[1",
        "[1]",
        "[1,2,3]",
        "[1,2]x",
        "[1,]",
        "[1 2]",
        "[1,\"a]",
        "[1,\"\\x\"]",
        "[1,\"\\ud800\"]",
        "[1,1.5.2]",
        "[1,nul]",
        "Code: 395. DB::Exception",
        "__exception__",
        "{\"a\":1}",
    ] {
        assert_eq!(row(line, &["UInt8", "Float64"]), Err(Fault::Malformed), "{line}");
    }
}

#[test]
fn a_header_is_a_list_of_names() {
    assert_eq!(read_header(br#"["a","b c"]"#), Ok(vec!["a".to_string(), "b c".to_string()]));
    assert_eq!(read_header(b"[1]"), Err(Fault::Malformed));
}

fn bind(data_type: &str, value: Value) -> Result<String> {
    let placeholder = Placeholder { name: "p".to_string(), data_type: data_type.to_string() };
    params::bind(&[placeholder], &[value]).map(|mut bound| bound.remove(0).1)
}

#[test]
fn parameters_are_written_as_the_server_reads_them() {
    for (data_type, value, expected) in [
        ("UInt8", json!(255), "255"),
        ("Int64", json!(i64::MIN), "-9223372036854775808"),
        (
            "UInt256",
            json!("115792089237316195423570985008687907853269984665640564039457584007913129639935"),
            "115792089237316195423570985008687907853269984665640564039457584007913129639935",
        ),
        ("Float64", json!(1.5), "1.5"),
        ("Float64", json!("nan"), "nan"),
        ("Bool", json!(true), "true"),
        ("String", json!("it's\ta\\b\n"), r"it\'s\ta\\b\n"),
        ("String", json!(5), "5"),
        ("String", json!({"a": 1}), r#"{"a":1}"#),
        ("Nullable(String)", Value::Null, r"\N"),
        ("Nullable(String)", json!("\\N"), r"\\N"),
        ("LowCardinality(Nullable(String))", Value::Null, r"\N"),
        ("Array(Nullable(String))", json!(["a'b", null]), r"['a\'b',NULL]"),
        ("Array(UInt8)", json!([]), "[]"),
        ("Tuple(a UInt8, b String)", json!([1, "x"]), "(1,'x')"),
        ("Map(String, Array(Int8))", json!({"k": [1, -1]}), "{'k':[1,-1]}"),
        ("Decimal(5, 2)", json!("123.40"), "123.40"),
        ("Decimal(5, 2)", json!("1.200"), "1.200"),
        ("Decimal64(2)", json!(1.25), "1.25"),
        ("Date", json!("2024-02-29"), "2024-02-29"),
        ("DateTime", json!("2024-02-29 01:02:03"), "2024-02-29 01:02:03"),
        ("DateTime", json!(1_700_000_000), "1700000000"),
        ("DateTime64(3, 'UTC')", json!("2024-02-29 01:02:03.123"), "2024-02-29 01:02:03.123"),
        (
            "UUID",
            json!("61f0c404-5cb3-11e7-907b-a6006ad3dba0"),
            "61f0c404-5cb3-11e7-907b-a6006ad3dba0",
        ),
        ("Enum8('a' = 1)", json!("a"), "a"),
        ("Identifier", json!("users"), "users"),
    ] {
        assert_eq!(bind(data_type, value).unwrap(), expected, "{data_type}");
    }
}

#[test]
fn a_value_that_the_server_would_change_to_make_it_fit_is_refused() {
    for (data_type, value) in [
        ("UInt8", json!(256)),
        ("UInt8", json!(-1)),
        ("Int8", json!(-129)),
        ("UInt8", json!("+5")),
        ("UInt8", json!("")),
        ("UInt8", json!(1.5)),
        ("UInt8", json!(true)),
        ("UInt64", json!("18446744073709551616")),
        ("Array(UInt8)", json!([300])),
        ("Map(UInt8, String)", json!({"300": "x"})),
        ("Tuple(UInt8, UInt8)", json!([1])),
        ("Array(UInt8)", json!("[1]")),
        ("Decimal(5, 2)", json!("1.234")),
        ("Decimal(5, 2)", json!("1e-3")),
        ("Decimal32(1)", json!(1.25)),
        ("Date", json!("2149-06-07")),
        ("Date", json!("1969-12-31")),
        ("Date", json!("tomorrow")),
        ("Date32", json!("1899-12-31")),
        ("DateTime", json!("2106-02-08 00:00:00")),
        ("DateTime", json!(4_294_967_296_u64)),
        ("DateTime64(3)", json!("2024-02-29 01:02:03.1234")),
        ("DateTime64(3)", json!("2300-01-01 00:00:00")),
        ("Float64", json!(9_007_199_254_740_993_u64)),
        ("Float32", json!(16_777_217)),
        ("Float32", json!(1e300)),
        ("String", Value::Null),
        ("UInt8", json!([1])),
    ] {
        let message = bind(data_type, value.clone()).unwrap_err().message();
        assert!(message.contains(&format!("{{p:{data_type}}}")), "{message}");
        assert!(message.contains("Parameter 1 cannot be bound"), "{message}");
    }
}

#[test]
fn the_number_of_parameters_must_match() {
    let error = params::bind(&[], &[json!(1)]).unwrap_err();
    assert_eq!(error.error_code(), "INVALID_INPUT");
    assert!(error.message().contains("expects 0 parameters, got 1"), "{error}");
}

#[test]
fn errors_get_the_code_that_says_what_to_do() {
    for (message, code) in [
        ("Code: 159. DB::Exception: Timeout exceeded: elapsed 1 s", "QUERY_TIMEOUT"),
        ("Code: 160. DB::Exception: Estimated query execution time is too long", "QUERY_TIMEOUT"),
        ("Code: 60. DB::Exception: Unknown table", "QUERY_FAILED"),
    ] {
        assert_eq!(error::failed_query(message).error_code(), code, "{message}");
    }
}

#[test]
fn a_value_that_the_server_refuses_is_not_repeated() {
    let error = error::failed_query(
        "Code: 457. DB::Exception: Value s3cret cannot be parsed as UUID for query parameter 'id' \
         because it isn't parsed completely",
    );
    assert_eq!(error.error_code(), "INVALID_INPUT");
    assert!(error.message().contains("{id}"), "{error}");
    assert!(!error.message().contains("s3cret"), "{error}");
}

#[test]
fn the_servers_error_is_found_in_an_answer_that_was_already_started() {
    for answer in [
        "Code: 1. DB::Exception: x",
        "[1]\n__exception__\nCode: 1. DB::Exception: x\n",
        "[]\n[]\n[\"Code: 1. DB::Exception: x\"]\n",
    ] {
        assert_eq!(error::server_message(answer), "Code: 1. DB::Exception: x");
    }
}

#[test]
fn a_plan_becomes_a_tree_with_the_tables_it_reads() {
    let plan = explain::normalize(&json!({
        "Node Type": "Expression",
        "Description": "Projection",
        "Plans": [{ "Node Type": "ReadFromMergeTree", "Description": "db.t" }]
    }));
    assert_eq!(plan.node_type, "Expression");
    assert_eq!(plan.relation, None);
    assert_eq!(plan.children[0].node_type, "ReadFromMergeTree");
    assert_eq!(plan.children[0].relation.as_deref(), Some("db.t"));
}

fn config(port: u16) -> ConnectionConfig {
    ConnectionConfig::clickhouse(
        "127.0.0.1".to_string(),
        port,
        "agent".to_string(),
        "s3cret-päss".to_string(),
        "db".to_string(),
    )
}

fn ok(body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
}

fn server_info(level: u8) -> String {
    ok(&format!("[\"v\",\"d\",\"u\",\"r\"]\n[\"String\",\"String\",\"String\",\"UInt8\"]\n[\"25.8\",\"db\",\"agent\",{level}]\n"))
}

fn refused(code: u32, name: &str) -> String {
    let body = format!("Code: {code}. DB::Exception: refused. ({name}) (version 25.8)");
    format!(
        "HTTP/1.1 500 Error\r\nX-ClickHouse-Exception-Code: {code}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// Stands for an answer that never comes.
const SILENCE: &str = "";

/// A server that gives one answer per connection, and the requests that it got.
async fn server(answers: Vec<String>) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    tokio::spawn(async move {
        for answer in answers {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 65536];
            let mut length = 0;
            while !String::from_utf8_lossy(&request[..length]).contains("SELECT") {
                match socket.read(&mut request[length..]).await.unwrap() {
                    0 => break,
                    count => length += count,
                }
            }
            seen.lock().unwrap().push(String::from_utf8_lossy(&request[..length]).into_owned());
            if answer == SILENCE {
                std::future::pending::<()>().await;
            }
            let answer = answer.replacen("\r\n\r\n", "\r\nConnection: close\r\n\r\n", 1);
            let _ = socket.write_all(answer.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    (port, requests)
}

async fn run(answers: Vec<String>, sql: &str, caps: Capabilities) -> Result<QueryResult> {
    let (port, _) = server(answers).await;
    let sql = ReadOnlySql::check(sql, DatabaseType::ClickHouse).unwrap();
    ClickHouseEngine::execute(&config(port), &sql, &[], &caps).await
}

fn chunked(chunks: &[&str], ended: bool) -> String {
    let mut answer = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_string();
    for chunk in chunks {
        write!(answer, "{:x}\r\n{chunk}\r\n", chunk.len()).unwrap();
    }
    if ended {
        answer.push_str("0\r\n\r\n");
    }
    answer
}

#[tokio::test]
async fn rows_split_across_chunks_are_read_whole() {
    let answer = chunked(&["[\"a\"]\n[\"UI", "nt8\"]\n[1]\n[", "2]\n[3]\n"], true);
    let result = run(vec![server_info(1), answer], "SELECT a FROM t", Capabilities::default());
    let result = result.await.unwrap();
    assert_eq!(result.columns, ["a"]);
    assert_eq!(result.rows, [[json!(1)], [json!(2)], [json!(3)]]);
}

#[tokio::test]
async fn an_error_after_the_first_rows_is_never_a_partial_success() {
    const HEAD: &str = "[\"a\"]\n[\"UInt8\"]\n[1]\n";
    const ERROR: &str = "Code: 395. DB::Exception: boom. (FUNCTION_THROW_IF_VALUE_IS_NON_ZERO)";
    for (chunks, ended, expected) in [
        (vec![HEAD, "__exception__\n", ERROR, "\n"], false, "boom"),
        (vec![HEAD, "__exception__\nCode: 395. DB::Exc", "eption: boom.\n"], false, "boom"),
        (
            vec![HEAD, "__exception__\r\ntag\r\n", ERROR, "\n40 tag\r\n__exception__\r\n"],
            true,
            "boom",
        ),
        (vec![HEAD, "[\"", ERROR, "\"]\n"], true, "boom"),
        (vec![HEAD, ERROR], true, "boom"),
        (vec![HEAD], false, ""),
        (vec![HEAD, "[2"], true, "ends early"),
        (vec!["[\"a\"]\n"], false, ""),
    ] {
        let answers = vec![server_info(1), chunked(&chunks, ended)];
        let error = run(answers, "SELECT a FROM t", Capabilities::default()).await.unwrap_err();
        assert_eq!(error.error_code(), "QUERY_FAILED", "{chunks:?}");
        assert!(error.message().contains(expected), "{chunks:?}: {error}");
    }
}

#[tokio::test]
async fn an_error_row_of_a_text_column_is_an_error_where_the_server_sends_them_so() {
    let body = "[\"a\"]\n[\"String\"]\n[\"x\"]\n[\"Code: 395. DB::Exception: boom.\"]\n";
    let answers = vec![refused(164, "READONLY"), server_info(1), ok(body)];
    let error = run(answers, "SELECT a FROM t", Capabilities::default()).await.unwrap_err();
    assert!(error.message().contains("boom"), "{error}");

    let result = run(vec![server_info(1), ok(body)], "SELECT a FROM t", Capabilities::default());
    assert_eq!(result.await.unwrap().rows.len(), 2);
}

#[tokio::test]
async fn no_more_than_max_rows_is_returned_and_truncation_is_reported() {
    let body = "[\"a\"]\n[\"UInt8\"]\n[1]\n[2]\n[3]\n";
    for (offset, max_rows, rows, truncated) in [
        (None, Some(2), vec![1, 2], true),
        (None, Some(3), vec![1, 2, 3], false),
        (Some(1), Some(1), vec![2], true),
        (Some(1), Some(2), vec![2, 3], false),
        (Some(5), None, vec![], false),
    ] {
        let caps = Capabilities { max_rows, offset, ..Capabilities::default() };
        let result = run(vec![server_info(1), ok(body)], "SELECT a FROM t", caps).await.unwrap();
        assert_eq!(result.rows, rows.iter().map(|n| vec![json!(n)]).collect::<Vec<_>>());
        assert_eq!(result.rows_truncated, truncated, "{offset:?} {max_rows:?}");
    }
}

#[tokio::test]
async fn every_request_is_read_only_and_keeps_the_password_out_of_the_url() {
    let body = "[\"a\"]\n[\"UInt8\"]\n";
    let (port, requests) = server(vec![server_info(1), ok(body)]).await;
    let sql = ReadOnlySql::check("SELECT { id: UInt8 }", DatabaseType::ClickHouse).unwrap();
    let caps = Capabilities { timeout_ms: Some(1500), ..Capabilities::default() };
    ClickHouseEngine::execute(&config(port), &sql, &[json!(7)], &caps).await.unwrap();

    let requests = requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        let (line, headers) = request.split_once("\r\n").unwrap();
        assert!(line.contains("readonly=1"), "{line}");
        assert!(line.contains("database=db"), "{line}");
        assert!(!line.contains("agent") && !request.contains("s3cret"), "{request}");
        assert!(headers.to_lowercase().contains("authorization: basic "), "{headers}");
    }
    assert!(requests[1].contains("max_execution_time=1.5"), "{}", requests[1]);
    assert!(requests[1].contains("SELECT { id: UInt8 }"), "{}", requests[1]);
}

#[tokio::test]
async fn a_server_that_is_read_only_by_its_profile_is_used_as_it_is() {
    let body = "[\"a\"]\n[\"UInt8\"]\n";
    for (level, sends_settings) in [(1, false), (2, true)] {
        let answers = vec![refused(164, "READONLY"), server_info(level), ok(body)];
        let (port, requests) = server(answers).await;
        let sql = ReadOnlySql::check("SELECT 1", DatabaseType::ClickHouse).unwrap();
        ClickHouseEngine::execute(&config(port), &sql, &[], &Capabilities::default())
            .await
            .unwrap();
        let last = requests.lock().unwrap()[2].clone();
        assert!(!last.contains("readonly=1"), "{last}");
        assert_eq!(last.contains("dialect=clickhouse"), sends_settings, "{last}");
    }
}

#[tokio::test]
async fn nothing_runs_when_the_server_does_not_confirm_read_only_mode() {
    for answers in
        [vec![server_info(0), server_info(0)], vec![refused(164, "READONLY"), server_info(0)]]
    {
        let error = run(answers, "SELECT 1", Capabilities::default()).await.unwrap_err();
        assert_eq!(error.error_code(), "ENGINE_ERROR");
        assert!(error.message().contains("readonly"), "{error}");
    }
}

#[tokio::test]
async fn a_refused_login_is_a_connection_error_without_the_password() {
    let error = ClickHouseEngine::validate_connection(&config(
        server(vec![refused(516, "AUTHENTICATION_FAILED")]).await.0,
    ))
    .await
    .unwrap_err();
    assert_eq!(error.error_code(), "CONNECTION_FAILED");
    assert!(error.message().contains("AUTHENTICATION_FAILED"), "{error}");
    assert!(!error.message().contains("s3cret"), "{error}");
}

#[tokio::test]
async fn a_query_that_outlasts_the_timeout_is_a_timeout() {
    let caps = Capabilities { timeout_ms: Some(200), ..Capabilities::default() };
    let (port, _) = server(vec![server_info(1), SILENCE.to_string()]).await;
    let sql = ReadOnlySql::check("SELECT 1", DatabaseType::ClickHouse).unwrap();
    let error = ClickHouseEngine::execute(&config(port), &sql, &[], &caps).await.unwrap_err();
    assert_eq!(error.error_code(), "QUERY_TIMEOUT");
    assert!(error.message().contains("200ms"), "{error}");
}

#[tokio::test]
async fn a_host_or_user_that_would_change_the_request_is_refused() {
    let with = |change: &dyn Fn(&mut ConnectionConfig)| {
        let mut config = config(8123);
        change(&mut config);
        config
    };
    for config in [
        with(&|config| config.host = Some("h/?readonly=0".to_string())),
        with(&|config| config.host = Some("a@b".to_string())),
        with(&|config| config.host = Some(String::new())),
        with(&|config| config.user = Some("a:b".to_string())),
        with(&|config| config.host = None),
        with(&|config| config.port = None),
        with(&|config| config.user = None),
        with(&|config| config.password = None),
        with(&|config| config.database = None),
        ConnectionConfig::sqlite("/tmp/x.db".into()),
    ] {
        let error = ClickHouseEngine::validate_connection(&config).await.unwrap_err();
        assert_eq!(error.error_code(), "INVALID_INPUT", "{error}");
    }
}

#[tokio::test]
async fn tls_errors_do_not_name_files() {
    let missing = || Some("/nonexistent/secret-name.pem".into());
    for (sslmode, ca_cert, client) in [
        (SslMode::VerifyCa, None, None),
        (SslMode::VerifyFull, missing(), None),
        (SslMode::Require, None, missing()),
    ] {
        let tls = TlsConfig { sslmode, ca_cert, client_cert: client.clone(), client_key: client };
        let config = ConnectionConfig { tls: Some(tls), ..config(1) };
        let error = ClickHouseEngine::validate_connection(&config).await.unwrap_err();
        assert_eq!(error.error_code(), "CONNECTION_FAILED");
        assert!(!error.message().contains("secret-name"), "{error}");
    }
}

#[tokio::test]
async fn requests_that_clickhouse_cannot_answer_fully_are_refused() {
    let structured =
        Capabilities { explain_format: Some(ExplainFormat::Structured), ..Capabilities::default() };
    for (sql, caps, expected) in [
        ("SELECT 1", structured, "requires an EXPLAIN statement"),
        ("SELECT count() FROM t WITH TOTALS", Capabilities::default(), "WITH ROLLUP"),
    ] {
        let error = run(vec![server_info(1)], sql, caps).await.unwrap_err();
        assert_eq!(error.error_code(), "INVALID_INPUT");
        assert!(error.message().contains(expected), "{error}");
    }
}

#[test]
fn a_grant_that_allows_no_write_gives_no_right() {
    for row in [
        "GRANT SELECT ON plenum_test.* TO agent",
        "GRANT SELECT(id, `insert`) ON plenum_test.customers TO agent",
        "GRANT SHOW DATABASES, SHOW TABLES, dictGet, CREATE TEMPORARY TABLE ON *.* TO agent",
        "GRANT READ ON URL TO agent",
        "GRANT USAGE ON *.* TO agent",
        "GRANT reader TO agent",
        "GRANT SELECT ON db.t TO option",
        "GRANT SELECT ON to.* TO agent",
        "REVOKE INSERT ON secret.* FROM agent",
    ] {
        assert_eq!(access::read_grant(row), Some(vec![]), "{row}");
    }
}

#[test]
fn every_other_grant_is_a_right_to_write() {
    let server = |text: &str| Right::Server(text.to_string());
    let object = |text: &str| Right::Object(text.to_string());
    for (row, expected) in [
        ("GRANT SELECT, INSERT ON *.* TO agent", vec![server("INSERT on *.*")]),
        (
            "GRANT ALTER UPDATE(a, b), SELECT ON db.t TO agent",
            vec![object("ALTER UPDATE on db.t(a, b)")],
        ),
        ("GRANT WRITE ON FILE TO agent", vec![object("WRITE on FILE")]),
        ("GRANT S3 ON *.* TO agent", vec![server("S3 on *.*")]),
        ("GRANT CREATE USER ON * TO agent", vec![server("CREATE USER on *")]),
        (
            "GRANT SELECT ON `we ird`.t TO agent WITH GRANT OPTION",
            vec![object("GRANT OPTION on `we ird`.t")],
        ),
        ("GRANT writer TO agent WITH ADMIN OPTION", vec![server("ADMIN OPTION on role writer")]),
        ("GRANT FUTURE POWER ON *.* TO agent", vec![server("FUTURE POWER on *.*")]),
    ] {
        assert_eq!(access::read_grant(row), Some(expected), "{row}");
    }
}

#[test]
fn a_grant_with_no_certain_reading_is_not_taken_for_harmless() {
    for row in ["", "ALLOW ALL", "GRANT SELECT ON db.t", "GRANT SELECT ON `a", "GRANT ON db.t TO u"]
    {
        assert_eq!(access::read_grant(row), None, "{row}");
    }
}
