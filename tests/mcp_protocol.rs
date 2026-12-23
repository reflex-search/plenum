//! The JSON-RPC messages of `plenum mcp`, for clients of both protocol eras.
//!
//! Clients up to revision 2025-11-25 open with `initialize`. Clients of 2026-07-28 name the version
//! in `_meta` of every request. Every emitted line must be a Response to a request: Claude Code
//! once dropped the connection because `notifications/initialized` got a reply.

#![allow(
    clippy::as_conversions,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code"
)]

use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

const SUPPORTED: [&str; 5] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Send the lines to a fresh server, close its stdin and return every line it answered.
fn exchange_lines(lines: &[String]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plenum"))
        .args(["mcp", "--dsn-env", "PLENUM_PROTOCOL_TEST_UNSET"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn plenum mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    for line in lines {
        writeln!(stdin, "{line}").expect("send");
    }
    drop(stdin);
    let output = child.wait_with_output().expect("responses");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON document per line"))
        .collect()
}

fn exchange(messages: &[Value]) -> Vec<Value> {
    exchange_lines(&messages.iter().map(ToString::to_string).collect::<Vec<_>>())
}

fn request(id: u32, method: &str, params: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn result(id: u32, result: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: u32, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn initialize(id: u32, version: &str) -> Value {
    request(
        id,
        "initialize",
        &json!({
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": { "name": "plenum-test", "version": "0" }
        }),
    )
}

/// A request of revision `version` in the stateless style.
fn stateless(id: u32, method: &str, version: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": version,
        "io.modelcontextprotocol/clientInfo": { "name": "plenum-test", "version": "0" },
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    request(id, method, &params)
}

fn server_info() -> Value {
    json!({ "name": "plenum", "version": env!("CARGO_PKG_VERSION") })
}

fn tool_names(response: &Value) -> Vec<&str> {
    let tools = response["result"]["tools"].as_array().expect("tools");
    tools.iter().map(|tool| tool["name"].as_str().expect("name")).collect()
}

const REFUSED_WRITE: &str = "Capability violation: ";

fn assert_refused_write(result: &Value) {
    assert_eq!(result["isError"], json!(true));
    assert_eq!(result["content"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["content"][0]["type"], json!("text"));
    let text = result["content"][0]["text"].as_str().expect("text");
    let error: Value = serde_json::from_str(text).expect("the text is JSON");
    assert_eq!(error["code"], json!("CAPABILITY_VIOLATION"));
    assert!(error["message"].as_str().expect("message").starts_with(REFUSED_WRITE), "{error}");
    assert_eq!(error.as_object().map(serde_json::Map::len), Some(2), "{error}");
}

fn write_attempt() -> Value {
    json!({
        "name": "query",
        "arguments": { "engine": "sqlite", "file": "x.db", "sql": "DROP TABLE users" }
    })
}

#[test]
fn a_handshake_client_is_served_as_before() {
    let responses = exchange(&[
        initialize(1, "2025-06-18"),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        request(2, "ping", &json!({})),
        request(3, "tools/list", &json!({ "_meta": { "progressToken": 1 } })),
        request(4, "resources/list", &json!({})),
        request(5, "prompts/list", &json!({})),
        request(6, "tools/call", &write_attempt()),
        request(7, "server/discover", &json!({})),
    ]);
    assert_eq!(responses.len(), 7, "{responses:#?}");
    assert_eq!(
        responses[0],
        result(
            1,
            &json!({
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {} },
                "serverInfo": server_info()
            })
        )
    );
    assert_eq!(responses[1], result(2, &json!({})));
    assert_eq!(tool_names(&responses[2]), ["introspect", "query", "connect"]);
    let keys: Vec<_> = responses[2]["result"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["tools"], "no fields of later revisions");
    assert_eq!(responses[3], result(4, &json!({ "resources": [] })));
    assert_eq!(responses[4], result(5, &json!({ "prompts": [] })));
    assert_refused_write(&responses[5]["result"]);
    assert!(responses[5]["result"].get("resultType").is_none());
    assert_eq!(responses[6], error(7, -32601, "Unknown method: server/discover"));
}

#[test]
fn initialize_agrees_to_a_known_version_and_offers_the_latest_for_others() {
    for (asked, agreed) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-11-25", "2025-11-25"),
        ("2026-07-28", "2025-11-25"),
        ("1900-01-01", "2025-11-25"),
    ] {
        let responses = exchange(&[initialize(1, asked)]);
        assert_eq!(responses[0]["result"]["protocolVersion"], json!(agreed), "{asked}");
    }
    let without_version = exchange(&[request(1, "initialize", &json!({}))]);
    assert_eq!(without_version[0]["result"]["protocolVersion"], json!("2025-11-25"));
}

#[test]
fn a_stateless_client_needs_no_handshake() {
    let latest = "2026-07-28";
    let responses = exchange(&[
        stateless(1, "server/discover", latest, json!({})),
        stateless(2, "tools/list", latest, json!({})),
        stateless(3, "tools/call", latest, write_attempt()),
        stateless(4, "ping", latest, json!({})),
        stateless(5, "initialize", latest, json!({})),
        stateless(6, "prompts/list", latest, json!({})),
    ]);
    assert_eq!(responses.len(), 6, "{responses:#?}");
    let meta = json!({ "io.modelcontextprotocol/serverInfo": server_info() });
    assert_eq!(
        responses[0],
        result(
            1,
            &json!({
                "resultType": "complete",
                "supportedVersions": SUPPORTED,
                "capabilities": { "tools": {} },
                "ttlMs": 300_000,
                "cacheScope": "private",
                "_meta": meta
            })
        )
    );

    assert_eq!(tool_names(&responses[1]), ["introspect", "query", "connect"]);
    let mut listed = responses[1]["result"].clone();
    listed.as_object_mut().unwrap().remove("tools");
    assert_eq!(
        listed,
        json!({
            "resultType": "complete", "ttlMs": 300_000, "cacheScope": "private", "_meta": meta
        })
    );

    let mut called = responses[2]["result"].clone();
    assert_refused_write(&called);
    called.as_object_mut().unwrap().remove("content");
    assert_eq!(called, json!({ "resultType": "complete", "isError": true, "_meta": meta }));

    for (response, method) in responses[3..].iter().zip(["ping", "initialize", "prompts/list"]) {
        assert_eq!(response["error"]["code"], json!(-32601), "{method} is gone or undeclared");
    }
}

#[test]
fn an_unsupported_version_is_answered_with_the_supported_ones() {
    let responses = exchange(&[stateless(1, "tools/list", "1900-01-01", json!({}))]);
    assert_eq!(
        responses,
        [json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32022,
                "message": "Unsupported protocol version",
                "data": { "supported": SUPPORTED, "requested": "1900-01-01" }
            }
        })]
    );
}

/// Every version that `server/discover` lists can be named in `_meta`.
#[test]
fn a_request_that_names_an_older_version_is_answered_in_that_version() {
    let responses = exchange(&[
        stateless(1, "ping", "2025-11-25", json!({})),
        stateless(2, "tools/list", "2025-11-25", json!({})),
    ]);
    assert_eq!(responses[0], result(1, &json!({})));
    assert!(responses[1]["result"].get("resultType").is_none());
}

#[test]
fn a_request_without_handshake_or_metadata_is_invalid() {
    let no_capabilities =
        json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } });
    let odd_version = json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": 20_260_728 } });
    let responses = exchange(&[
        request(1, "tools/list", &json!({})),
        request(2, "server/discover", &json!({})),
        request(3, "tools/list", &no_capabilities),
        request(4, "tools/list", &odd_version),
        request(5, "ping", &json!({})),
    ]);
    for (response, missing) in responses.iter().zip([
        "protocolVersion",
        "protocolVersion",
        "clientCapabilities",
        "protocolVersion",
    ]) {
        assert_eq!(response["error"]["code"], json!(-32602), "{response}");
        let message = response["error"]["message"].as_str().unwrap();
        assert!(message.contains(missing), "{message}");
    }
    assert_eq!(responses[4], result(5, &json!({})), "a ping may come before the handshake");
}

#[test]
fn both_eras_share_one_process() {
    let responses = exchange(&[
        stateless(1, "server/discover", "2026-07-28", json!({})),
        initialize(2, "2025-11-25"),
        request(3, "tools/list", &json!({})),
        stateless(4, "tools/list", "2026-07-28", json!({})),
    ]);
    assert!(responses[2]["result"].get("resultType").is_none());
    assert_eq!(responses[3]["result"]["resultType"], json!("complete"));
    assert_eq!(responses[2]["result"]["tools"], responses[3]["result"]["tools"]);
}

#[test]
fn malformed_tool_calls_are_protocol_errors() {
    let responses = exchange(&[
        initialize(1, "2025-11-25"),
        request(2, "tools/call", &json!({ "name": "drop_everything" })),
        request(3, "tools/call", &json!({ "arguments": {} })),
        request(4, "tools/call", &json!({ "name": "query", "arguments": "SELECT 1" })),
        request(5, "tools/call", &json!(["query"])),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call" }),
        request(7, "does/not/exist", &json!({})),
        request(8, "tools/call", &json!({ "name": "query", "arguments": null })),
    ]);
    assert_eq!(responses[1], error(2, -32602, "Unknown tool: drop_everything"));
    for response in &responses[2..6] {
        assert_eq!(response["error"]["code"], json!(-32602), "{response}");
    }
    assert_eq!(responses[6], error(7, -32601, "Unknown method: does/not/exist"));
    assert_eq!(responses[7]["result"]["isError"], json!(true), "a missing 'sql' is for the model");
}

/// Revision 2025-03-26 requires it; later ones never send a batch.
#[test]
fn a_batch_gets_one_line_with_a_response_for_each_request() {
    let responses = exchange(&[
        initialize(1, "2025-03-26"),
        json!([
            request(2, "ping", &json!({})),
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            request(3, "resources/list", &json!({})),
        ]),
        json!([{ "jsonrpc": "2.0", "method": "notifications/initialized" }]),
    ]);
    assert_eq!(responses.len(), 2, "{responses:#?}");
    assert_eq!(
        responses[1],
        json!([result(2, &json!({})), result(3, &json!({ "resources": [] }))])
    );
}

#[test]
fn input_without_a_usable_id_gets_no_response() {
    let responses = exchange_lines(&[
        "this is not json".to_string(),
        String::new(),
        json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }).to_string(),
        json!({ "jsonrpc": "2.0", "method": "notifications/cancelled" }).to_string(),
        json!({ "jsonrpc": "2.0", "id": "last", "method": "ping" }).to_string(),
    ]);
    assert_eq!(responses, [json!({ "jsonrpc": "2.0", "id": "last", "result": {} })]);
}
