//! Offline tests, some against a stand-in for the server's HTTP interface.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::params::Floats;
use super::values::{read_header, read_row, Fault, Type};
use super::{access, error, explain, params, ClickHouseEngine};
use crate::capability::{Placeholder, ReadOnlySql};
use crate::engine::{
    Capabilities, ConnectionConfig, DatabaseEngine, DatabaseType, Deadline, ExplainFormat,
    IntrospectOperation, QueryResult, Right, SslMode, TlsConfig,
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
        ("1.10", Value::Number("1.10".parse().unwrap())),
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
    params::bind(&[placeholder], &[value], &mut Floats::default())
        .map(|mut bound| bound.remove(0).1)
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
        ("DateTime", json!(1_000_000_000), "1000000000"),
        ("DateTime64(3, 'UTC')", json!("2024-02-29 01:02:03.123"), "2024-02-29 01:02:03.123"),
        (
            "UUID",
            json!("61f0c404-5cb3-11e7-907b-a6006ad3dba0"),
            "61f0c404-5cb3-11e7-907b-a6006ad3dba0",
        ),
        ("Enum8('a' = 1)", json!("a"), "a"),
        ("Identifier", json!("users"), "users"),
        ("INT", json!(2_147_483_647), "2147483647"),
        ("int  Unsigned", json!(4_294_967_295_u32), "4294967295"),
        ("numeric(5, 2)", json!("1.23"), "1.23"),
        ("VARCHAR(2)", json!("abc"), "abc"),
        ("Float32", json!("0.1"), "0.100000001490116119384765625"),
        ("Float64", json!("9.17955043087719e+20"), "917955043087719000000"),
        ("Float64", json!(-1.5e-7), "-0.00000014999999999999999321221677388293880284"),
        ("Decimal(9, 2)", json!("-.5"), "-.5"),
        ("Float64", json!("-inf"), "-inf"),
        ("IntervalDay", json!(3), "3"),
        ("Date", json!("2000-02-29"), "2000-02-29"),
        ("DateTime", json!("2024-02-29"), "2024-02-29"),
        ("DateTime('UTC')", json!("1970-01-01T00:00:00"), "1970-01-01T00:00:00"),
        ("DateTime(3)", json!("2024-02-29 23:59:59.123"), "2024-02-29 23:59:59.123"),
        ("Time", json!("-999:59:59"), "-999:59:59"),
        ("Time64(1)", json!("01:02:03.4"), "01:02:03.4"),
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
        ("Decimal(9, 2)", json!(".")),
        ("Decimal(9, 2)", json!("-")),
        ("Decimal(9, 2)", json!("")),
        ("DateTime('UTC')", json!("20240101")),
        ("DateTime('UTC')", json!(20_240_101)),
        ("DateTime", json!(999_999_999)),
        ("Float64", json!(9_007_199_254_740_993_u64)),
        ("Float32", json!(16_777_217)),
        ("Float32", json!(1e300)),
        ("String", Value::Null),
        ("UInt8", json!([1])),
        ("INT", json!(4_294_967_299_u64)),
        ("BIGINT", json!(9_223_372_036_854_775_809_u64)),
        ("TINYINT", json!(300)),
        ("tinyint  signed", json!(300)),
        ("YEAR", json!(70_000)),
        ("INT(11)", json!(1)),
        ("Array(INT)", json!([4_294_967_299_u64])),
        ("DEC(5, 2)", json!("1.239")),
        ("NUMERIC(5, 2)", json!("1.239")),
        ("decimal(5,2)", json!("1.239")),
        ("Decimal", json!("1.5")),
        ("Decimal(5, x)", json!("1")),
        ("FLOAT", json!(16_777_217)),
        ("FLOAT", json!("16777217")),
        ("Float64", json!("1e999")),
        ("Float64", json!("9007199254740993")),
        ("IntervalDay", json!("9223372036854775808")),
        ("Date", json!("2024-02-31")),
        ("Date", json!("2023-02-29")),
        ("Date", json!("2100-02-29")),
        ("Date", json!("2024-04-31")),
        ("Date", json!("2024-13-01")),
        ("Date", json!("2024-00-10")),
        ("Date", json!("2024-01-00")),
        ("Date", json!("2024-1-10x")),
        ("Date", json!("2024-01-01 00:00:00")),
        ("Date32", json!("2024-02-30")),
        ("TIMESTAMP", json!("1960-01-01 00:00:00")),
        ("DateTime", json!("1970-01-01 00:00:00")),
        ("DateTime", json!("2106-02-06 23:59:59")),
        ("DateTime", json!("2024-02-31 00:00:00")),
        ("DateTime", json!("2024-01-01 24:00:00")),
        ("DateTime", json!("2024-01-01 00:60:00")),
        ("DateTime", json!("2024-01-01 00:00:60")),
        ("DateTime", json!("2024-01-01 00:00")),
        ("DateTime", json!("2024-01-01x00:00:00")),
        ("DateTime", json!("2024-01-01 00:00:00.5")),
        ("DateTime(1)", json!("2024-01-01 00:00:00.55")),
        ("DateTime64(3)", json!("2024-13-45 25:61:00")),
        ("DateTime64(3)", json!("2299-12-31 23:59:59")),
        ("DateTime64(3)", json!("2024-01-01 00:00:00.")),
        ("Time", json!("10:11")),
        ("Time", json!("25:61:00")),
        ("Time", json!("1000:00:00")),
        ("Time64(3)", json!("10:11:12.1234")),
        ("int32", json!(1)),
        ("JSON", json!({"a": "2024-02-31"})),
        ("Dynamic", json!("1.10")),
        ("Variant(UInt8, String)", json!("300")),
        ("BFloat16", json!(1.1)),
        ("Point", json!("(1, 2)")),
        ("Nested(a INT)", json!([])),
    ] {
        let message = bind(data_type, value).unwrap_err().message();
        assert!(message.contains(&format!("{{p:{data_type}}}")), "{message}");
        assert!(message.contains("Parameter 1 cannot be bound"), "{message}");
    }
}

#[tokio::test]
async fn a_float_that_the_server_reads_as_another_number_is_refused() {
    let check = |read: &'static str| async move {
        let floats = "[\"single\",\"double\"]\n[\"Array(Float32)\",\"Array(Float64)\"]\n";
        let answers = vec![
            server_info(1),
            ok(&format!("{floats}{read}\n")),
            ok("[\"a\"]\n[\"UInt8\"]\n[1]\n"),
        ];
        let sql = "SELECT { a: Array(Float64) }, { b: Float32 }, { c: Float64 }";
        let sql = ReadOnlySql::check(sql, DatabaseType::ClickHouse).unwrap();
        let values = [json!([1.239, 2]), json!(0.1), json!("nan")];
        let port = server(answers).await.0;
        ClickHouseEngine::execute(&config(port), &sql, &values, &Capabilities::default()).await
    };
    assert_eq!(check("[[0.1],[1.239]]").await.unwrap().rows.len(), 1);
    for changed in ["[[0.1],[1.2389999999999999]]", "[[0.2],[1.239]]", "[[0.1],[]]"] {
        let error = check(changed).await.unwrap_err();
        assert_eq!(error.error_code(), "INVALID_INPUT");
        assert!(error.message().contains("JSONExtractFloat") && !error.message().contains("1.2"));
    }
}

#[test]
fn a_placeholder_has_one_type() {
    let sql = "SELECT { x: String }, { x: UInt8 }, { y: UInt8 }";
    let sql = ReadOnlySql::check(sql, DatabaseType::ClickHouse).unwrap();
    let placeholders = sql.clickhouse_placeholders();
    let values = [json!("300"), json!(1)];
    let error = params::bind(&placeholders, &values, &mut Floats::default()).unwrap_err();
    assert_eq!(error.error_code(), "INVALID_INPUT");
    assert!(error.message().contains("{x}"), "{error}");
}

#[test]
fn the_number_of_parameters_must_match() {
    let error = params::bind(&[], &[json!(1)], &mut Floats::default()).unwrap_err();
    assert_eq!(error.error_code(), "INVALID_INPUT");
    assert!(error.message().contains("expects 0 parameters, got 1"), "{error}");
}

#[test]
fn errors_get_the_code_that_says_what_to_do() {
    for (message, code) in [
        ("Code: 159. DB::Exception: Timeout exceeded: elapsed 1 s", "QUERY_TIMEOUT"),
        ("Code: 160. DB::Exception: Estimated query execution time is too long", "QUERY_TIMEOUT"),
        ("Code: 60. DB::Exception: Unknown table", "QUERY_FAILED"),
        ("Code: 15. DB::Exception: x", "QUERY_FAILED"),
        ("Code: 1590. DB::Exception: x", "QUERY_FAILED"),
        (
            "Code: 159. DB::Exception: Timeout. (TIMEOUT_EXCEEDED) (version 25.8.1.1 (official))",
            "QUERY_TIMEOUT",
        ),
        (
            "Code: 159. zzz (TIMEOUT_EXCEEDED) (version 1): while executing. \
             (FUNCTION_THROW_IF_VALUE_IS_NON_ZERO) (version 25.8.1.1 (official))",
            "QUERY_FAILED",
        ),
    ] {
        assert_eq!(error::failed_query(message).error_code(), code, "{message}");
    }
}

#[test]
fn a_value_that_the_server_refuses_is_not_repeated() {
    for message in [
        "Code: 457. DB::Exception: Value s3cret cannot be parsed as UUID for query parameter 'id' \
         because it isn't parsed completely: only 2 of 6 bytes was parsed: s3. \
         (BAD_QUERY_PARAMETER) (version 25.8.1.1 (official build))",
        "Code: 675. DB::Exception: Cannot parse IPv4 s3cret: value s3cret cannot be parsed as IPv4 \
         for query parameter 'id'. (CANNOT_PARSE_IPV4) (version 25.8.1.1 (official build))",
    ] {
        let error = error::failed_query(message);
        assert_eq!(error.error_code(), "INVALID_INPUT");
        assert!(error.message().contains("{id}"), "{error}");
        assert!(!error.message().contains("s3"), "{error}");
    }
}

#[test]
fn an_error_that_only_quotes_a_refused_parameter_is_a_failed_query() {
    for text in [
        "value a cannot be parsed as X for query parameter 'zz'. (A) (version 1): while executing \
         'FUNCTION throwIf(1 :: 0)'. (FUNCTION_THROW_IF_VALUE_IS_NON_ZERO)",
        "Unknown identifier `value a cannot be parsed as X for query parameter 'zz'`. (UNKNOWN)",
        "Missing columns: 'value a cannot be parsed as X for query parameter 'zz''. (UNKNOWN)",
    ] {
        let message = format!("Code: 395. DB::Exception: {text} (version 25.8.1.1 (official))");
        assert_eq!(error::failed_query(&message).error_code(), "QUERY_FAILED", "{message}");
    }
}

#[test]
fn the_servers_error_is_found_in_an_answer_that_was_already_started() {
    for answer in [
        "Code: 1. DB::Exception: x",
        "[1]\n__exception__\nCode: 1. DB::Exception: x\n",
        "[]\n[]\n[\"Code: 1. DB::Exception: x\"]\n",
        "[1,\"a\\nCode: 2. y\"]\nCode: 1. DB::Exception: x\n",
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
    let answers =
        vec![refused(164, "READONLY"), server_info(1), changed_settings("[[],[]]"), ok(body)];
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
    let caps = Capabilities { deadline: Deadline::after(Some(60_000)), ..Capabilities::default() };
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
    let (_, limit) = requests[1].split_once("max_execution_time=").unwrap();
    let seconds: f64 = limit.split([' ', '&']).next().unwrap().parse().unwrap();
    assert!((30.0..60.0).contains(&seconds), "the time left, in seconds: {seconds}");
    assert!(requests[1].contains("SELECT { id: UInt8 }"), "{}", requests[1]);
}

fn changed_settings(rows: &str) -> String {
    ok(&format!("[\"n\",\"v\"]\n[\"Array(String)\",\"Array(String)\"]\n{rows}\n"))
}

#[tokio::test]
async fn a_profile_that_fixes_a_setting_that_hides_rows_is_refused() {
    for (name, value) in [("distinct_overflow_mode", "break"), ("limit", "0"), ("offset", "0")] {
        let rows = format!("[[\"readonly\",\"{name}\"],[\"1\",\"{value}\"]]");
        let answers = vec![refused(164, "READONLY"), server_info(1), changed_settings(&rows)];
        let error = run(answers, "SELECT 1", Capabilities::default()).await.unwrap_err();
        assert_eq!(error.error_code(), "ENGINE_ERROR");
        assert!(error.message().contains(&format!("'{name}'")), "{error}");
    }
}

#[tokio::test]
async fn a_server_that_is_read_only_by_its_profile_is_used_as_it_is() {
    let body = "[\"a\"]\n[\"UInt8\"]\n";
    for (level, sends_settings) in [(1, false), (2, true)] {
        let mut answers = vec![refused(164, "READONLY"), server_info(level), ok(body)];
        if !sends_settings {
            answers.insert(2, changed_settings("[[\"join_overflow_mode\"],[\"throw\"]]"));
        }
        let (port, requests) = server(answers).await;
        let sql = ReadOnlySql::check("SELECT 1", DatabaseType::ClickHouse).unwrap();
        ClickHouseEngine::execute(&config(port), &sql, &[], &Capabilities::default())
            .await
            .unwrap();
        let last = requests.lock().unwrap().last().unwrap().clone();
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
    let error = ClickHouseEngine::validate_connection(
        &config(server(vec![refused(516, "AUTHENTICATION_FAILED")]).await.0),
        Deadline::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.error_code(), "CONNECTION_FAILED");
    assert!(error.message().contains("AUTHENTICATION_FAILED"), "{error}");
    assert!(!error.message().contains("s3cret"), "{error}");
}

#[tokio::test]
async fn a_query_that_outlasts_the_timeout_is_a_timeout() {
    let caps = Capabilities { deadline: Deadline::after(Some(200)), ..Capabilities::default() };
    let (port, _) = server(vec![server_info(1), SILENCE.to_string()]).await;
    let sql = ReadOnlySql::check("SELECT 1", DatabaseType::ClickHouse).unwrap();
    let error = ClickHouseEngine::execute(&config(port), &sql, &[], &caps).await.unwrap_err();
    assert_eq!(error.error_code(), "QUERY_TIMEOUT");
    assert!(error.message().contains("200ms"), "{error}");
}

#[tokio::test]
async fn the_time_limit_covers_connecting_and_introspecting() {
    let tables = IntrospectOperation::ListTables;
    for (answers, code) in [
        (vec![SILENCE.to_string()], "CONNECTION_FAILED"),
        (vec![server_info(1), SILENCE.to_string()], "QUERY_TIMEOUT"),
    ] {
        let (port, _) = server(answers).await;
        let (config, deadline) = (config(port), Deadline::after(Some(200)));
        let found = ClickHouseEngine::introspect(&config, &tables, None, None, deadline).await;
        let error = found.unwrap_err();
        assert_eq!(error.error_code(), code, "{error}");
        assert!(error.message().contains("200ms"), "{error}");
    }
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
        let error =
            ClickHouseEngine::validate_connection(&config, Deadline::default()).await.unwrap_err();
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
        let error =
            ClickHouseEngine::validate_connection(&config, Deadline::default()).await.unwrap_err();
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
