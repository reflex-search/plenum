//! The MCP server: JSON-RPC 2.0 over stdio, one JSON document per line.
//!
//! Each tool is one command. This module turns tool arguments into the command's input and its
//! result into a tool result; the rules live in [`crate::commands`].

use std::io::{self, BufRead, BufReader, Write};

use schemars::gen::SchemaSettings;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::commands::connect::ConnectInput;
use crate::commands::connection::Binding;
use crate::commands::introspect::IntrospectInput;
use crate::commands::query::QueryInput;
use crate::commands::{connect, introspect, query, Failure, Reply};
use crate::error::{PlenumError, Result};

const METHOD_NOT_FOUND: i32 = -32601;
const INTERNAL_ERROR: i32 = -32603;

const CONNECT: &str = "Test a database connection, or save one. Without 'save': connect, return \
    server details, disconnect; nothing is stored. With 'save': store the described connection \
    without connecting. Passwords are accepted only by reference ('password_env', or \
    'keychain_service' with 'keychain_account'); 'password' and 'password_command' fail with \
    CAPABILITY_VIOLATION.";

const INTROSPECT: &str = "Read database structure. Give exactly one operation: list_databases, \
    list_schemas, list_tables, list_views, list_indexes, describe_schema, table, view or \
    diff_against. describe_schema returns every table and view in full, so it saves one call per \
    table; list the names first when the schema may be large. Omit the connection fields to use \
    the project's default connection, or name a saved one with 'connection'; describe a one-off \
    connection only when none is saved. The result's 'type' names its shape (table_list, \
    table_details, schema_details, ...); diff_against returns 'diff' with tables and views added, \
    removed and changed.";

const QUERY: &str = "Run one read-only SQL statement. Writes and DDL (INSERT, UPDATE, DELETE, \
    CREATE, DROP, ALTER, ...) always fail with CAPABILITY_VIOLATION: show the user such SQL to run \
    themselves. Omit the connection fields to use the project's default connection, or name a \
    saved one with 'connection'; describe a one-off connection only when none is saved. Large \
    results can exceed your client's response limit, so set max_rows (start with 10) and page with \
    offset. Bind user-supplied values with 'params'; Plenum enforces read-only access, not SQL \
    safety. Returns columns and rows, with rows_truncated when a limit cut them.";

#[derive(Deserialize)]
struct Request {
    #[serde(rename = "jsonrpc")]
    _version: String,
    id: Option<Value>,
    method: String,
    params: Option<Value>,
}

/// Answer requests from stdin until it closes, or fail when stdin or stdout does.
///
/// Lines without a usable `id` (notifications, unparseable input) get no response, because strict
/// clients drop the connection on one.
pub async fn serve(binding: &Binding) -> io::Result<()> {
    for line in BufReader::new(io::stdin()).lines() {
        let Ok(Request { id: Some(id), method, params, .. }) = serde_json::from_str(&line?) else {
            continue;
        };
        respond(&answer(&id, &method, params, binding).await)?;
    }
    Ok(())
}

#[expect(clippy::disallowed_methods, reason = "stdout carries the JSON-RPC responses")]
fn respond(response: &Value) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{response}")?;
    stdout.flush()
}

async fn answer(id: &Value, method: &str, params: Option<Value>, binding: &Binding) -> Value {
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "plenum", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => list_tools(),
        "tools/call" => call_tool(params.unwrap_or_default(), binding).await,
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => {
            let message = format!("Unknown method: {method}");
            let error = json!({ "code": METHOD_NOT_FOUND, "message": message });
            return json!({ "jsonrpc": "2.0", "id": id, "error": error });
        }
    };
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": INTERNAL_ERROR,
                "message": error.message(),
                "data": { "code": error.error_code() }
            }
        }),
    }
}

fn list_tools() -> Result<Value> {
    let tool = |name: &str, description: &str, schema: Value| json!({ "name": name, "description": description, "inputSchema": schema });
    Ok(json!({ "tools": [
        tool("introspect", INTROSPECT, input_schema::<IntrospectInput>()?),
        tool("query", QUERY, input_schema::<QueryInput>()?),
        tool("connect", CONNECT, input_schema::<ConnectInput>()?),
    ] }))
}

async fn call_tool(mut params: Value, binding: &Binding) -> Result<Value> {
    let arguments = params["arguments"].take();
    match params["name"].as_str() {
        Some("connect") => {
            tool_result(connect::run(parse_arguments(arguments, true)?, binding).await)
        }
        Some("introspect") => {
            tool_result(introspect::run(parse_arguments(arguments, false)?, binding).await)
        }
        Some("query") => tool_result(query::run(parse_arguments(arguments, false)?, binding).await),
        Some(name) => Err(PlenumError::invalid_input(format!("Unknown tool: {name}"))),
        None => Err(PlenumError::invalid_input("Missing tool name")),
    }
}

fn tool_result<T: Serialize>(result: std::result::Result<Reply<T>, Failure>) -> Result<Value> {
    let data = result.map_err(|failure| failure.error)?.data;
    let text = serde_json::to_string_pretty(&data).map_err(|e| unserializable(&e))?;
    Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": false }))
}

fn unserializable(error: &serde_json::Error) -> PlenumError {
    PlenumError::engine_error("plenum", format!("could not serialize the response: {error}"))
}

/// The JSON Schema a client sees for a command's input: plain types, nothing nested or nullable.
fn input_schema<T: JsonSchema>() -> Result<Value> {
    let settings = SchemaSettings::draft07().with(|settings| {
        settings.option_add_null_type = false;
        settings.inline_subschemas = true;
    });
    let root = settings.into_generator().into_root_schema_for::<T>();
    let mut root = serde_json::to_value(root).map_err(|e| unserializable(&e))?;
    let mut properties = root["properties"].take();
    for property in properties.as_object_mut().into_iter().flat_map(Map::values_mut) {
        let Some(property) = property.as_object_mut() else { continue };
        property.remove("format");
        property.retain(|key, value| key != "default" || !value.is_null());
        if property.get("type") == Some(&json!("integer")) {
            property.insert("type".to_string(), json!("number"));
        }
        if property.get("items") == Some(&json!(true)) {
            property.insert("items".to_string(), json!({}));
        }
    }
    let mut schema = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false
    });
    if let Some(required) = root.get("required") {
        schema["required"] = required.clone();
    }
    Ok(schema)
}

/// Parse tool arguments, refusing whatever this surface must not accept.
fn parse_arguments<T>(arguments: Value, is_connect: bool) -> Result<T>
where
    T: DeserializeOwned + JsonSchema,
{
    let mut arguments = match arguments {
        Value::Null => Map::new(),
        Value::Object(arguments) => arguments,
        _ => return Err(PlenumError::invalid_input("Tool arguments must be a JSON object")),
    };
    if arguments.contains_key("password_command") {
        return Err(PlenumError::capability_violation(
            "'password_command' runs a shell command, so MCP tools always refuse it with \
             CAPABILITY_VIOLATION. Use 'password_env', or 'keychain_service' with 'keychain_account'",
        ));
    }
    if is_connect && arguments.get("password").is_some_and(|password| !password.is_null()) {
        return Err(PlenumError::capability_violation(
            "The connect tool always refuses a plaintext 'password' with CAPABILITY_VIOLATION. Use \
             'password_env', or 'keychain_service' with 'keychain_account'",
        ));
    }
    let schema = input_schema::<T>()?;
    if let Some(unknown) = arguments.keys().find(|name| schema["properties"].get(name).is_none()) {
        return Err(PlenumError::invalid_input(format!("Unknown argument '{unknown}'")));
    }
    arguments.retain(|_, value| !value.is_null());
    serde_json::from_value(Value::Object(arguments.clone()))
        .map_err(|_| invalid_argument::<T>(arguments))
}

/// Name the argument that does not parse and what was expected, without repeating its value, which
/// may be a secret.
fn invalid_argument<T: DeserializeOwned>(arguments: Map<String, Value>) -> PlenumError {
    let error = arguments.into_iter().find_map(|(name, value)| {
        let error = serde_json::from_value::<T>(json!({ name.clone(): value })).err()?.to_string();
        let expected = error.rsplit_once(", expected ").map_or("another value", |(_, e)| e);
        Some(format!("Invalid value for argument '{name}': expected {expected}"))
    });
    PlenumError::invalid_input(error.unwrap_or_else(|| "Invalid arguments".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ping_returns_empty_result_not_an_error() {
        let response = answer(&json!(1), "ping", None, &Binding::default()).await;
        assert_eq!(response, json!({ "jsonrpc": "2.0", "id": 1, "result": {} }));
    }

    #[tokio::test]
    async fn unknown_method_returns_json_rpc_method_not_found() {
        let response = answer(&json!(7), "does/not/exist", None, &Binding::default()).await;
        assert_eq!(response["error"]["code"], json!(-32601));
    }

    #[tokio::test]
    async fn a_call_without_params_is_invalid_input() {
        let response = answer(&json!(1), "tools/call", None, &Binding::default()).await;
        assert_eq!(response["error"]["data"]["code"], json!("INVALID_INPUT"));
    }

    #[test]
    fn a_rejected_value_is_described_but_never_repeated() {
        for (arguments, name, expected) in [
            (json!({ "password": 12345 }), "password", "a string"),
            (json!({ "port": 70000 }), "port", "u16"),
            (json!({ "engine": "12345" }), "engine", "`postgres`"),
        ] {
            let error = parse_arguments::<QueryInput>(arguments, false).err().unwrap().message();
            assert!(error.contains(name) && error.contains(expected), "{error}");
            assert!(!error.contains("12345") && !error.contains("70000"), "{error}");
        }
    }

    #[test]
    fn connect_save_rejects_invalid_location() {
        let arguments = json!({ "save": "cloud", "engine": "sqlite", "file": "/tmp/x.db" });
        let error = parse_arguments::<ConnectInput>(arguments, true).err().unwrap().message();
        assert!(error.contains("local") && error.contains("global"), "{error}");
    }
}
