//! The tools: each is one command.
//!
//! This module turns tool arguments into the command's input and its result into a tool result.
//! The rules live in [`crate::commands`], except what the server's own flags add: a lock on the
//! bound connection, and ceilings.

use std::fmt::Display;
use std::num::{NonZeroU64, NonZeroUsize};

use schemars::gen::SchemaSettings;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::{fault, Fault, INTERNAL_ERROR, INVALID_PARAMS};
use crate::commands::connect::ConnectInput;
use crate::commands::connection::Binding;
use crate::commands::introspect::IntrospectInput;
use crate::commands::query::QueryInput;
use crate::commands::{connect, introspect, query, Failure, Reply};
use crate::error::{PlenumError, Result};
use crate::output::ErrorInfo;

const CONNECT: &str = "Test a database connection, or save one. Without 'save': connect, return \
    server details, disconnect; nothing is stored. The result's 'write_access' reports the rights \
    of the database user: unless 'can_write' is false, advise a database user that cannot write. \
    With 'save': store the described connection without connecting. Passwords are accepted only by \
    reference ('password_env', or 'keychain_service' with 'keychain_account'); 'password' and \
    'password_command' fail with CAPABILITY_VIOLATION.";

const CONNECT_LOCKED: &str = "Test the one database connection this server uses: connect, return \
    server details, disconnect. The result's 'write_access' reports the rights of the database \
    user: unless 'can_write' is false, advise a database user that cannot write.";

const INTROSPECT: &str = "Read database structure. Give exactly one operation: list_databases, \
    list_schemas, list_tables, list_views, list_indexes, describe_schema, table or view. \
    describe_schema returns every table and view in full, in place of one call per table; list \
    the names first when the schema may be large. The result's 'type' names its shape (table_list, \
    table_details, schema_details, ...).";

const DIFF: &str = "One more operation, diff_against, returns 'diff' with tables and views added, \
    removed and changed.";

const QUERY: &str = "Run one read-only SQL statement. Writes and DDL (INSERT, UPDATE, DELETE, \
    CREATE, DROP, ALTER, ...) always fail with CAPABILITY_VIOLATION: show the user such SQL to run \
    themselves. Large results can exceed your client's response limit, so set max_rows (start with \
    10) and page with offset. Bind user-supplied values with 'params'; Plenum enforces read-only \
    access, not SQL safety. Returns columns and rows, with rows_truncated when a limit cut them.";

const CHOOSE: &str = "Omit the connection fields to use the project's default connection, or name \
    a saved one with 'connection'; describe a one-off connection only when none is saved.";

const LOCKED: &str = "This server uses one fixed connection, which a call cannot change.";

/// The flags of `plenum mcp`.
#[derive(Default, clap::Args)]
pub struct ServerFlags {
    /// Pin config resolution to this project path (overrides the launcher's cwd)
    #[arg(long)]
    pub project_path: Option<String>,

    /// Pin to a named connection within the resolved project
    #[arg(long)]
    pub name: Option<String>,

    /// Read the DSN from this named environment variable at connection time.
    /// Only the named variable is read, never an ambient fallback.
    #[arg(long)]
    pub dsn_env: Option<String>,

    /// Refuse every tool argument that chooses, describes or saves a connection. Requires
    /// `--project-path` with `--name`, or `--dsn-env`.
    #[arg(long)]
    pub locked: bool,

    #[command(flatten)]
    pub ceilings: Ceilings,
}

/// Limits that every call gets and none may exceed.
#[derive(Default, clap::Args)]
pub struct Ceilings {
    /// Most rows a `query` call may ask for, and what it gets when it sets no `max_rows`
    #[arg(long)]
    pub max_rows: Option<NonZeroUsize>,

    /// Most bytes of rows a `query` call may ask for, and what it gets when it sets no `max_bytes`
    #[arg(long)]
    pub max_bytes: Option<NonZeroUsize>,

    /// Longest time limit a call may ask for, and what it gets when it sets no `timeout_ms`
    #[arg(long)]
    pub timeout_ms: Option<NonZeroU64>,
}

impl Ceilings {
    fn apply(&self, input: &mut QueryInput) -> Result<()> {
        cap("max_rows", &mut input.max_rows, self.max_rows.map(NonZeroUsize::get))?;
        cap("max_bytes", &mut input.max_bytes, self.max_bytes.map(NonZeroUsize::get))?;
        self.limit_time(&mut input.timeout_ms)
    }

    fn limit_time(&self, timeout_ms: &mut Option<u64>) -> Result<()> {
        cap("timeout_ms", timeout_ms, self.timeout_ms.map(NonZeroU64::get))
    }

    /// Tell the agent each ceiling where it looks for the argument.
    fn describe(&self, properties: &mut Map<String, Value>) {
        for (name, ceiling) in [
            ("max_rows", json!(self.max_rows)),
            ("max_bytes", json!(self.max_bytes)),
            ("timeout_ms", json!(self.timeout_ms)),
        ] {
            let Some(property) = properties.get_mut(name).filter(|_| !ceiling.is_null()) else {
                continue;
            };
            let description = property["description"].as_str().unwrap_or_default();
            property["description"] = json!(format!(
                "{description} This server's ceiling is {ceiling}: a call that omits it gets \
                 {ceiling}, and one that asks for more fails with INVALID_INPUT."
            ));
            property["maximum"] = ceiling;
        }
    }
}

fn cap<T: Copy + PartialOrd + Display>(
    name: &str,
    asked: &mut Option<T>,
    ceiling: Option<T>,
) -> Result<()> {
    let Some(ceiling) = ceiling else { return Ok(()) };
    if *asked.get_or_insert(ceiling) > ceiling {
        return Err(PlenumError::invalid_input(format!(
            "'{name}' is above this server's ceiling of {ceiling}. Ask for {ceiling} or less, or \
             leave it out to get {ceiling}"
        )));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Introspect,
    Query,
    Connect,
}

impl Tool {
    const ALL: [Self; 3] = [Self::Introspect, Self::Query, Self::Connect];

    const fn name(self) -> &'static str {
        match self {
            Self::Introspect => "introspect",
            Self::Query => "query",
            Self::Connect => "connect",
        }
    }

    /// The arguments a locked server still takes. Any other is refused, so a new field is refused
    /// until someone decides that it cannot reach another database.
    const fn arguments_when_locked(self) -> &'static [&'static str] {
        match self {
            Self::Introspect => &[
                "check_constraints",
                "columns",
                "describe_schema",
                "foreign_keys",
                "indexes",
                "list_databases",
                "list_indexes",
                "list_schemas",
                "list_tables",
                "list_views",
                "primary_key",
                "schema",
                "table",
                "timeout_ms",
                "view",
            ],
            Self::Query => &[
                "check_only",
                "explain_format",
                "max_bytes",
                "max_rows",
                "offset",
                "params",
                "sql",
                "time_only",
                "timeout_ms",
            ],
            Self::Connect => &["timeout_ms"],
        }
    }

    fn description(self, locked: bool) -> String {
        match (self, locked) {
            (Self::Introspect, false) => format!("{INTROSPECT} {DIFF} {CHOOSE}"),
            (Self::Introspect, true) => format!("{INTROSPECT} {LOCKED}"),
            (Self::Query, false) => format!("{QUERY} {CHOOSE}"),
            (Self::Query, true) => format!("{QUERY} {LOCKED}"),
            (Self::Connect, false) => CONNECT.to_string(),
            (Self::Connect, true) => CONNECT_LOCKED.to_string(),
        }
    }

    fn schema(self) -> Result<Value> {
        match self {
            Self::Introspect => input_schema::<IntrospectInput>(),
            Self::Query => input_schema::<QueryInput>(),
            Self::Connect => input_schema::<ConnectInput>(),
        }
    }
}

/// `params` of a `tools/call` request.
#[derive(Deserialize)]
struct ToolCall {
    name: String,
    arguments: Option<Map<String, Value>>,
}

/// The tools as the server's flags allow them.
#[derive(Default)]
pub struct Server {
    binding: Binding,
    ceilings: Ceilings,
}

impl Server {
    /// Check that the flags fit together.
    ///
    /// # Errors
    /// `INVALID_INPUT` for contradictory flags, or `--locked` without one connection to lock to.
    pub fn new(flags: ServerFlags) -> Result<Self> {
        let ServerFlags { project_path, name, dsn_env, locked, ceilings } = flags;
        let binding = Binding::new(project_path, name, dsn_env)?;
        let binding = if locked { binding.lock()? } else { binding };
        Ok(Self { binding, ceilings })
    }

    pub(super) fn list_tools(&self) -> Result<Vec<Value>> {
        Tool::ALL.into_iter().map(|tool| self.describe(tool)).collect()
    }

    fn describe(&self, tool: Tool) -> Result<Value> {
        let mut schema = tool.schema()?;
        if let Some(properties) = schema["properties"].as_object_mut() {
            properties.retain(|name, _| self.takes(tool, name));
            self.ceilings.describe(properties);
        }
        Ok(json!({
            "name": tool.name(),
            "description": tool.description(self.binding.is_locked()),
            "inputSchema": schema,
            "annotations": { "readOnlyHint": tool != Tool::Connect || self.binding.is_locked() }
        }))
    }

    /// Whether this server lets a call use an argument that the tool has.
    fn takes(&self, tool: Tool, argument: &str) -> bool {
        !self.binding.is_locked()
            || tool.arguments_when_locked().contains(&argument)
            || argument == "target_database"
                && self.binding.leaves_database_open().is_ok_and(|open| open)
    }

    /// Run one tool. A command that fails is a result with `isError`, so that the model sees why.
    ///
    /// # Errors
    /// The JSON-RPC error for a request that is malformed or names no tool.
    pub(super) async fn call_tool(&self, params: Value) -> std::result::Result<Value, Fault> {
        let ToolCall { name, arguments } = serde_json::from_value(params).map_err(|_| {
            fault(INVALID_PARAMS, "tools/call needs a 'name' and, if any, 'arguments' as an object")
        })?;
        let tool = Tool::ALL
            .into_iter()
            .find(|tool| tool.name() == name)
            .ok_or_else(|| fault(INVALID_PARAMS, format!("Unknown tool: {name}")))?;
        let outcome = self.run(tool, arguments.unwrap_or_default()).await;
        let is_error = outcome.is_err();
        let text = outcome
            .or_else(|error| to_text(&ErrorInfo::new(error.error_code(), error.message())))
            .map_err(|error| fault(INTERNAL_ERROR, error.message()))?;
        Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
    }

    async fn run(&self, tool: Tool, arguments: Map<String, Value>) -> Result<String> {
        match tool {
            Tool::Connect => {
                let mut input: ConnectInput = self.parse(tool, arguments)?;
                if input.save.is_none() {
                    self.ceilings.limit_time(&mut input.timeout_ms)?;
                }
                data(connect::run(input, &self.binding).await)
            }
            Tool::Introspect => {
                let mut input: IntrospectInput = self.parse(tool, arguments)?;
                self.ceilings.limit_time(&mut input.timeout_ms)?;
                data(introspect::run(input, &self.binding).await)
            }
            Tool::Query => {
                let mut input = self.parse(tool, arguments)?;
                self.ceilings.apply(&mut input)?;
                data(query::run(input, &self.binding).await)
            }
        }
    }

    /// Parse tool arguments, refusing whatever this surface or this server must not accept.
    fn parse<T: DeserializeOwned>(
        &self,
        tool: Tool,
        mut arguments: Map<String, Value>,
    ) -> Result<T> {
        if arguments.contains_key("password_command") {
            return Err(PlenumError::capability_violation(
                "'password_command' runs a shell command, so MCP tools always refuse it with \
                 CAPABILITY_VIOLATION. Use 'password_env', or 'keychain_service' with \
                 'keychain_account'",
            ));
        }
        if tool == Tool::Connect
            && arguments.get("password").is_some_and(|password| !password.is_null())
        {
            return Err(PlenumError::capability_violation(
                "The connect tool always refuses a plaintext 'password' with \
                 CAPABILITY_VIOLATION. Use 'password_env', or 'keychain_service' with \
                 'keychain_account'",
            ));
        }
        let schema = tool.schema()?;
        if let Some(unknown) =
            arguments.keys().find(|name| schema["properties"].get(name).is_none())
        {
            return Err(PlenumError::invalid_input(format!("Unknown argument '{unknown}'")));
        }
        arguments.retain(|_, value| !value.is_null());
        if let Some(refused) = arguments.keys().find(|name| !self.takes(tool, name)) {
            return Err(PlenumError::capability_violation(format!(
                "This server is locked to one connection, so it refuses '{refused}'. Leave it \
                 out; only whoever starts the server can choose another connection"
            )));
        }
        serde_json::from_value(Value::Object(arguments.clone()))
            .map_err(|_| invalid_argument::<T>(arguments))
    }
}

fn data<T: Serialize>(result: std::result::Result<Reply<T>, Failure>) -> Result<String> {
    to_text(&result.map_err(|failure| failure.error)?.data)
}

fn to_text(data: &impl Serialize) -> Result<String> {
    serde_json::to_string_pretty(data).map_err(|e| unserializable(&e))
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
mod tests;
