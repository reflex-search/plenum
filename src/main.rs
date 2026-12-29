//! The command line: parse flags, call the command, print its envelope.

#![cfg_attr(
    test,
    allow(
        clippy::as_conversions,
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::unreachable,
        reason = "test code"
    )
)]

use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue};
use clap::{CommandFactory, Parser, Subcommand};
use serde::Serialize;

use plenum::commands::connection::Binding;
use plenum::commands::{connect, introspect, query, Failure, Reply};
use plenum::output::emit;
use plenum::{mcp, ErrorEnvelope, ErrorInfo, SuccessEnvelope};

/// Agent-first database control CLI with least-privilege execution
#[derive(Parser)]
#[command(name = "plenum", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Configure and validate database connections
    Connect(Box<connect::ConnectInput>),

    /// Introspect database schema
    Introspect(Box<introspect::IntrospectInput>),

    /// Execute constrained SQL queries
    Query(Box<query::QueryInput>),

    /// Start MCP server (hidden from help, for AI agent integration)
    #[command(hide = true)]
    Mcp(mcp::ServerFlags),
}

/// Exits without waiting for a password command or DNS lookup that outlived the call's time limit.
fn main() -> ExitCode {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            return fail("", "unknown", ErrorInfo::new("INTERNAL_ERROR", error.to_string()))
        }
    };
    let code = runtime.block_on(run());
    runtime.shutdown_background();
    code
}

async fn run() -> ExitCode {
    let command = match Cli::try_parse() {
        Ok(cli) => cli.command,
        Err(error) if error.use_stderr() => return usage_error(&error),
        Err(help_or_version) => help_or_version.exit(),
    };
    if !matches!(command, Some(Command::Mcp(_))) {
        std::panic::set_hook(Box::new(|panic| {
            let _ = fail(
                "",
                "unknown",
                ErrorInfo::new("INTERNAL_ERROR", format!("Internal error: {panic}")),
            );
        }));
    }
    let binding = Binding::default();
    match command {
        Some(Command::Connect(input)) => report("connect", connect::run_cli(*input).await),
        Some(Command::Introspect(input)) => {
            report("introspect", introspect::run(*input, &binding).await)
        }
        Some(Command::Query(input)) => report("query", query::run(*input, &binding).await),
        Some(Command::Mcp(flags)) => serve_mcp(flags).await,
        None => fail(
            "",
            "unknown",
            ErrorInfo::new(
                "NO_SUBCOMMAND",
                "No subcommand provided. Use --help to see available commands.",
            ),
        ),
    }
}

async fn serve_mcp(flags: mcp::ServerFlags) -> ExitCode {
    let failure = match mcp::Server::new(flags) {
        Ok(server) => match mcp::serve(&server).await {
            Ok(()) => return ExitCode::SUCCESS,
            Err(error) => ErrorInfo::new("INTERNAL_ERROR", error.to_string()),
        },
        Err(error) => ErrorInfo::new(error.error_code(), error.message()),
    };
    report_mcp_failure(failure);
    ExitCode::FAILURE
}

/// Print the envelope to stderr, because stdout belongs to JSON-RPC here.
#[expect(clippy::print_stderr, reason = "the only channel the MCP server has left")]
fn report_mcp_failure(error: ErrorInfo) {
    let envelope = ErrorEnvelope::new("", "mcp", error);
    eprintln!("{}", serde_json::json!(envelope));
}

fn report<T: Serialize>(command: &str, result: Result<Reply<T>, Failure>) -> ExitCode {
    let engine_name = |engine: Option<plenum::DatabaseType>| engine.map_or("", |e| e.as_str());
    match result {
        Ok(reply) => {
            let engine = engine_name(reply.engine);
            print(&SuccessEnvelope::new(engine, command, reply.data, reply.meta), ExitCode::SUCCESS)
        }
        Err(failure) => print(
            &ErrorEnvelope::from_error(engine_name(failure.engine), command, &failure.error),
            ExitCode::FAILURE,
        ),
    }
}

fn fail(engine: &str, command: &str, error: ErrorInfo) -> ExitCode {
    print(&ErrorEnvelope::new(engine, command, error), ExitCode::FAILURE)
}

fn print(envelope: &impl Serialize, code: ExitCode) -> ExitCode {
    match emit(envelope) {
        Ok(()) => code,
        Err(_) => ExitCode::from(2),
    }
}

/// Report a mistake in the flags. `plenum mcp` keeps stdout for JSON-RPC, so it uses stderr.
fn usage_error(error: &clap::Error) -> ExitCode {
    let code = u8::try_from(error.exit_code()).map_or(ExitCode::FAILURE, ExitCode::from);
    let given = std::env::args().nth(1).unwrap_or_default();
    let cli = Cli::command();
    let command = cli.find_subcommand(&given).map_or("unknown", clap::Command::get_name);
    let message = usage_message(error);
    if command == "mcp" {
        report_mcp_failure(ErrorInfo::new("INVALID_INPUT", message));
        return code;
    }
    print(&ErrorEnvelope::new("", command, ErrorInfo::new("INVALID_INPUT", message)), code)
}

/// Describe a usage error without repeating values, which may be passwords or DSNs.
fn usage_message(error: &clap::Error) -> String {
    let context = |kind| error.get(kind).map(ToString::to_string).unwrap_or_default();
    let flags: Vec<String> = [ContextKind::InvalidArg, ContextKind::PriorArg]
        .into_iter()
        .filter_map(|kind| error.get(kind))
        .flat_map(|value| match value {
            ContextValue::Strings(args) => args.clone(),
            other => vec![other.to_string()],
        })
        .map(|arg| {
            if arg.starts_with('-') {
                arg.split([' ', '=']).next().unwrap_or_default().to_string()
            } else {
                "a positional argument (every input is a --flag)".to_string()
            }
        })
        .collect();
    let mut message = error.kind().to_string();
    if !flags.is_empty() {
        message = format!("{message}: {}", flags.join(", "));
    }
    let valid = context(ContextKind::ValidValue);
    if !valid.is_empty() {
        message = format!("{message} (valid values: {valid})");
    }
    if let Some(reason) = std::error::Error::source(error) {
        message = format!("{message} ({reason})");
    }
    let similar = context(ContextKind::SuggestedArg);
    if !similar.is_empty() {
        message = format!("{message} (similar: {similar})");
    }
    format!("{message}. Use --help to see the flags.")
}
