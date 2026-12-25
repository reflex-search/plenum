//! The MCP server: JSON-RPC 2.0 over stdio, one JSON document per line.
//!
//! It serves two protocol eras. A request that names its version in `_meta` is answered by that
//! version alone; an `initialize` request opens the older, handshake-based one for the process.
//! The tools themselves are in [`tools`].

mod tools;

use std::io::{self, Write};

use serde::Deserialize;
use serde_json::{json, Value};

pub use tools::{Server, ServerFlags};

const INVALID_PARAMS: i32 = -32602;
const METHOD_NOT_FOUND: i32 = -32601;
const INTERNAL_ERROR: i32 = -32603;
const UNSUPPORTED_PROTOCOL_VERSION: i32 = -32022;

/// The stateless revision, whose results carry `resultType`, `serverInfo` and caching hints.
const STATELESS: &str = "2026-07-28";
const LATEST_WITH_HANDSHAKE: &str = "2025-11-25";
const SUPPORTED: [&str; 5] =
    [STATELESS, LATEST_WITH_HANDSHAKE, "2025-06-18", "2025-03-26", "2024-11-05"];

const PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// How long a client may reuse the tool list. It changes only with the server's flags and config.
const LIST_TTL_MS: u32 = 300_000;

/// The `error` member of a JSON-RPC response. Failed tool calls are not faults but tool results.
type Fault = Value;

fn fault(code: i32, message: impl Into<String>) -> Fault {
    json!({ "code": code, "message": message.into() })
}

#[derive(Deserialize)]
struct Request {
    #[serde(rename = "jsonrpc")]
    _version: String,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

/// Answer requests from stdin until it closes, or fail when stdin or stdout does.
///
/// Messages without a usable `id` (notifications, unparseable input) get no response, because
/// strict clients drop the connection on one.
pub async fn serve(server: &Server) -> io::Result<()> {
    let mut session = Session { server, initialized: false };
    let mut line = String::new();
    while io::stdin().read_line(&mut line)? > 0 {
        let response = match serde_json::from_str(&line) {
            Ok(Value::Array(batch)) => session.answer_batch(batch).await,
            Ok(message) => session.answer(message).await,
            Err(_) => None,
        };
        if let Some(response) = response {
            respond(&response)?;
        }
        line.clear();
    }
    Ok(())
}

#[expect(clippy::disallowed_methods, reason = "stdout carries the JSON-RPC responses")]
fn respond(response: &Value) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{response}")?;
    stdout.flush()
}

/// One client on stdio. Only `initialize` is remembered, as the older revisions require.
struct Session<'a> {
    server: &'a Server,
    initialized: bool,
}

impl Session<'_> {
    /// Revision 2025-03-26 requires servers to accept batches.
    async fn answer_batch(&mut self, batch: Vec<Value>) -> Option<Value> {
        let mut responses = Vec::new();
        for message in batch {
            responses.extend(self.answer(message).await);
        }
        (!responses.is_empty()).then_some(Value::Array(responses))
    }

    async fn answer(&mut self, message: Value) -> Option<Value> {
        let Request { id, method, params, .. } = serde_json::from_value(message).ok()?;
        let id = id?;
        Some(match self.result(&method, params).await {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(fault) => json!({ "jsonrpc": "2.0", "id": id, "error": fault }),
        })
    }

    async fn result(&mut self, method: &str, params: Value) -> Result<Value, Fault> {
        let version = &params["_meta"][PROTOCOL_VERSION];
        if version.is_null() && method == "initialize" {
            self.initialized = true;
            return Ok(initialize(&params["protocolVersion"]));
        }
        if version.is_null() && (self.initialized || method == "ping") {
            return self.call(method, params, false).await;
        }
        let version = requested_version(&params["_meta"])?;
        self.call(method, params, version == STATELESS).await
    }

    async fn call(&self, method: &str, params: Value, stateless: bool) -> Result<Value, Fault> {
        let mut result = match (method, stateless) {
            ("tools/list", _) => {
                let tools = self.server.list_tools();
                json!({ "tools": tools.map_err(|e| fault(INTERNAL_ERROR, e.message()))? })
            }
            ("tools/call", _) => self.server.call_tool(params).await?,
            ("server/discover", true) => {
                json!({ "supportedVersions": SUPPORTED, "capabilities": { "tools": {} } })
            }
            ("ping", false) => json!({}),
            ("resources/list", false) => json!({ "resources": [] }),
            ("prompts/list", false) => json!({ "prompts": [] }),
            _ => return Err(fault(METHOD_NOT_FOUND, format!("Unknown method: {method}"))),
        };
        if stateless {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({ SERVER_INFO: server_info() });
            if method != "tools/call" {
                result["ttlMs"] = json!(LIST_TTL_MS);
                result["cacheScope"] = json!("private");
            }
        }
        Ok(result)
    }
}

/// Agree to the version the client asked for, or offer the latest one that has this handshake.
fn initialize(asked: &Value) -> Value {
    let version = SUPPORTED
        .into_iter()
        .find(|version| *version != STATELESS && asked == version)
        .unwrap_or(LATEST_WITH_HANDSHAKE);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": server_info()
    })
}

fn server_info() -> Value {
    json!({ "name": "plenum", "version": env!("CARGO_PKG_VERSION") })
}

/// The version a self-describing request names, once its metadata is complete.
fn requested_version(meta: &Value) -> Result<&'static str, Fault> {
    let Some(requested) = meta[PROTOCOL_VERSION].as_str() else {
        return Err(fault(
            INVALID_PARAMS,
            format!(
                "Missing '{PROTOCOL_VERSION}' in params._meta. Send it with every request, or \
                 send 'initialize' first. Supported versions: {}",
                SUPPORTED.join(", ")
            ),
        ));
    };
    let Some(version) = SUPPORTED.into_iter().find(|version| *version == requested) else {
        let mut unsupported = fault(UNSUPPORTED_PROTOCOL_VERSION, "Unsupported protocol version");
        unsupported["data"] = json!({ "supported": SUPPORTED, "requested": requested });
        return Err(unsupported);
    };
    if !meta[CLIENT_CAPABILITIES].is_object() {
        return Err(fault(
            INVALID_PARAMS,
            format!(
                "Missing '{CLIENT_CAPABILITIES}' in params._meta: send an object, {{}} for none"
            ),
        ));
    }
    Ok(version)
}
