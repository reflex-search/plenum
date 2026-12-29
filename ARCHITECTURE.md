# Architecture

Plenum answers three requests, `connect`, `introspect` and `query`, from two surfaces: the command line and an MCP server over stdio. Both run the same code.

```
main.rs (CLI flags)      mcp.rs (JSON-RPC)
        \                    /
         commands/<name>  input struct, validation, run
              |
           config/        saved connections, credentials
              |
           engine/        pick the engine, run it
              |
         capability/      the read-only check
              |
        error, output     structured errors, JSON envelopes
```

A layer imports only from the layers below it. `tests/guardrails.rs` fails when one does not.

## Commands

Each folder in `src/commands/` owns one command. Its input struct derives the CLI flags, the MCP argument parser and the MCP schema, so the two surfaces cannot drift. Fields that exist on one surface only are marked, and `tests/cli_mcp_parity.rs` lists them.

A command chooses its connection in `src/commands/connection.rs`. There are four sources: a DSN, a saved connection by name, a complete set of fields, or the project's default. Fields given with a saved connection override its values.

## The read-only check

`ReadOnlySql::check` is the only way to build the type that engines accept. It works in two steps:

1. `src/capability/token.rs` splits the text into tokens using the engine's own lexical rules. Text without one certain reading is refused. Where a server setting changes the reading, such as MySQL's `NO_BACKSLASH_ESCAPES`, the statement must pass under every setting.
2. The engine's rules in `src/capability/<engine>.rs` judge the tokens: allowed statement kinds, forbidden words and forbidden functions. Each rule returns its reason with its verdict, so the message in a refusal always names the rule that caused it. `src/capability/refusal.rs` holds the wording.

Each engine then opens a read-only session or file as a second barrier. `SECURITY.md` explains what neither can stop.

## Engines

PostgreSQL, MySQL, SQLite, DuckDB and ClickHouse each have a folder in `src/engine/` that implements `DatabaseEngine`: validate, introspect, execute. Engines share result types and nothing else. Only `src/engine/mod.rs` names the concrete engines.

Validating a connection also reports which rights to write the database user holds. Each engine reads them from its own catalogs, and a failed read makes the answer unknown instead of failing the test. For the embedded engines, `src/engine/file_access.rs` asks the operating system about the file.

Every engine stops reading at `max_rows` or `max_bytes`; `Page` in `src/engine/query.rs` says when. PostgreSQL reads through a portal, so the server computes no more rows than were asked for, but it starts no parallel workers for a portal read in parts. With `max_bytes` each batch is sized by the rows before it, and its rows are read one at a time, so memory stays near the budget plus one row. MySQL streams, and closing the connection ends an unfinished query when the server next sends rows. On ClickHouse, Plenum asks the server to end a query whose connection closes. Plenum never sends `KILL`: behind a proxy the connection number may belong to someone else.

PostgreSQL values with a JSON form of their own are read in binary. When a result has any other type, all of it is read as the server's own text through `FETCH`, so no type can make a query fail. That text needs ISO dates, hex `bytea` and full float digits, which are set for that one transaction.

One deadline covers a whole call. `Deadline` in `src/engine/deadline.rs` starts when the command does, and looking up the password, connecting and the work itself each get what is left of it. The password is looked up on a thread of its own, because a password command or the keychain can wait forever. A command that is given up is not killed. Opening a SQLite or DuckDB file cannot be interrupted, so there the limit holds from the moment the file is open.

SQLite and DuckDB stop slow work from a timer thread that repeats its interrupt until the work ends. For a query, PostgreSQL uses the server's `statement_timeout`, with a later client deadline as a backstop. MySQL, and introspection on PostgreSQL, use a client deadline, with a later server limit as a backstop. ClickHouse gets the same limit on both sides, and closing the connection ends the query.

ClickHouse has no session: every HTTP request carries `readonly=1`, and Plenum first asks the server to confirm it. A user whose profile is already read-only may be forbidden to send settings. With `readonly = 1` in the profile, Plenum then sends none. It refuses the user if the profile lets a query end early and count as complete, and only its own deadline ends a slow call and the server may keep working on the query.

## Config

Local connections are in `<project>/.plenum/config.json`, global ones in `connections.json` in the user's config directory. Local wins over global.

Only `src/config/store.rs` writes these files. A save locks `<config>.lock`, reads the file again, writes `<config>.tmp`, syncs it and renames it over the config, so concurrent saves are not lost and readers never see half a file. `tests/config_store_model.rs` checks the protocol with Stateright, including a crash at every step.

Only `src/config/credentials.rs` reads environment variables, runs password commands or opens the keychain.

## The MCP server

`src/mcp.rs` speaks the protocol and `src/mcp/tools.rs` describes and calls the tools.

The server serves two protocol eras in one process. A request that names its version in `_meta` stands alone, as revision 2026-07-28 requires. An `initialize` request opens the older, handshake-based protocol, and is the only thing the server remembers between requests.

With `--locked`, each tool accepts only the arguments in `Tool::arguments_when_locked`. The list names what is safe, so a new argument is refused until someone adds it, and a unit test fails until someone decides.

## Output

The CLI prints one JSON envelope from `src/output.rs`. The MCP server returns the same data as a tool result. A failed tool call is a result with `isError: true`, whose text is JSON with Plenum's `code` and `message`, so the model sees it. JSON-RPC errors are for protocol faults. `schemas/` holds the generated JSON Schemas.
