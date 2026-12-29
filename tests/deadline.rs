//! `timeout_ms` covers the whole call: a server or a password command that never answers ends in an
//! error, and the MCP server goes on to the next request.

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
#![cfg(all(feature = "postgres", feature = "mysql", feature = "clickhouse"))]

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ENGINES: [&str; 3] = ["postgres", "mysql", "clickhouse"];

/// Far above any limit that these tests set, and far below a wait that never ends.
const HUNG: Duration = Duration::from_secs(40);

/// A server that accepts every connection, reads nothing and never answers.
fn silent_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("address").port();
    std::thread::spawn(move || {
        let _held: Vec<_> = listener.incoming().collect();
    });
    port.to_string()
}

fn plenum(args: &[&str]) -> Child {
    let home = std::env::temp_dir().join("plenum-deadline-no-config");
    Command::new(env!("CARGO_BIN_EXE_plenum"))
        .args(args)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn plenum")
}

/// What the process prints until it exits, which it must do by itself.
fn output(mut child: Child) -> String {
    let started = Instant::now();
    while child.try_wait().expect("wait").is_none() {
        if started.elapsed() > HUNG {
            let _ = child.kill();
            panic!("plenum hangs");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut text = String::new();
    child.stdout.take().expect("stdout").read_to_string(&mut text).expect("read stdout");
    text
}

fn assert_not_connected(child: Child, what: &str) {
    let envelope: Value = serde_json::from_str(&output(child)).expect("one JSON envelope");
    assert_eq!(envelope["error"]["code"], json!("CONNECTION_FAILED"), "{what}: {envelope}");
    let message = envelope["error"]["message"].as_str().unwrap();
    assert!(message.contains("within 300ms"), "{what}: {message}");
}

fn address<'a>(engine: &'a str, port: &'a str) -> Vec<&'a str> {
    let server = ["--engine", engine, "--host", "127.0.0.1", "--port", port];
    [&server[..], &["--user", "u", "--database", "d", "--timeout-ms", "300"]].concat()
}

#[test]
fn a_server_that_never_answers_is_given_up_on_every_engine_and_command() {
    let port = silent_server();
    let mut calls = Vec::new();
    for engine in ENGINES {
        for ssl_mode in ["disable", "require"] {
            for command in [
                &["query", "--sql", "SELECT 1"][..],
                &["introspect", "--list-tables"],
                &["connect", "--test"],
            ] {
                let login = ["--password", "p", "--ssl-mode", ssl_mode];
                let args = [command, &address(engine, &port), &login].concat();
                calls.push((plenum(&args), args.join(" ")));
            }
        }
    }
    for (child, what) in calls {
        assert_not_connected(child, &what);
    }
}

/// The command outlives the call, so the process must exit without waiting for it.
#[cfg(unix)]
#[test]
fn a_password_command_that_never_answers_is_given_up() {
    let address = address("postgres", "1");
    let args = ["query", "--sql", "SELECT 1", "--password-command", "sleep 60"];
    assert_not_connected(plenum(&[&args[..], &address].concat()), "password_command");
}

#[test]
fn a_hung_tool_call_under_the_ceiling_does_not_stop_the_mcp_server() {
    let port = silent_server();
    for engine in ENGINES {
        for locked in [&[][..], &["--locked"]] {
            let mut requests: Vec<Value> = [
                ("query", json!({ "sql": "SELECT 1" })),
                ("introspect", json!({ "list_tables": true })),
                ("connect", json!({})),
            ]
            .into_iter()
            .map(|(name, arguments)| {
                json!({ "jsonrpc": "2.0", "id": name, "method": "tools/call",
                        "params": { "name": name, "arguments": arguments } })
            })
            .collect();
            requests.insert(0, json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize" }));
            requests.push(json!({ "jsonrpc": "2.0", "id": "last", "method": "ping" }));

            let flags = ["mcp", "--dsn-env", "PLENUM_DEADLINE_DSN", "--timeout-ms", "300"];
            let mut child = Command::new(env!("CARGO_BIN_EXE_plenum"))
                .args(flags)
                .args(locked)
                .env("PLENUM_DEADLINE_DSN", format!("{engine}://u:p@127.0.0.1:{port}/d"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("spawn plenum mcp");
            let mut stdin = child.stdin.take().expect("stdin");
            for request in &requests {
                writeln!(stdin, "{request}").expect("send request");
            }
            drop(stdin);

            let text = output(child);
            let answers: Vec<Value> =
                text.lines().map(|line| serde_json::from_str(line).expect("JSON")).collect();
            assert_eq!(answers.len(), requests.len(), "{engine}: {text}");
            for answer in &answers[1..4] {
                assert_eq!(answer["result"]["isError"], json!(true), "{engine}: {answer}");
                let error = answer["result"]["content"][0]["text"].as_str().unwrap();
                assert!(error.contains("CONNECTION_FAILED"), "{engine}: {error}");
                assert!(error.contains("within 300ms"), "{engine}: {error}");
            }
            assert_eq!(answers[4], json!({ "jsonrpc": "2.0", "id": "last", "result": {} }));
        }
    }
}
