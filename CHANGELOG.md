# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security

- **Statements hidden from the read-only check could write.** On MySQL, `--` without a following space and backslash-escaped quotes could hide a second statement that switched off the read-only session, and `INTO OUTFILE` could write server files. On PostgreSQL, escape strings, dollar quotes, nested comments and quoted function names could hide `lo_export`. The check now splits SQL by each engine's own rules and refuses text without one certain reading
- **PostgreSQL: `--list-indexes <table>` was open to SQL injection** and could write. The name is now a bound parameter
- MySQL runs exactly one statement per call, and every PostgreSQL and MySQL session is read-only, including for `introspect` and `connect --test`
- Saving a connection again from the interactive picker replaced its `password_env` with the plaintext password
- Errors no longer repeat a DSN or a rejected value, which could contain a password
- TLS options given with a DSN were ignored, and `ssl_ca` without `ssl_mode` meant no TLS. The first now applies, the second is an error
- New global config files are readable only by their owner
- SQLite is updated from 3.46.0 to 3.54.1, which fixes CVE-2026-119375: a crafted database file could make queries return stray process memory

### Breaking

- Refused now: `FOR UPDATE`/`FOR SHARE`, `nextval`, `setval`, `set_config`, advisory and named locks, functions that run SQL held in a string, `READ WRITE` transactions, SQLite `BEGIN IMMEDIATE`/`EXCLUSIVE`, and nested comments
- Refused now: text whose end depends on a server setting, such as `'it\'s'` on MySQL. Write `'it''s'`
- MCP tools reject unknown arguments, and arguments out of range, instead of ignoring or truncating them
- An unknown `--name` is an error even when other connection flags are given
- Overriding the `host` or `port` of a saved connection needs a password source in the same call. A saved password is no longer sent to another server
- A DSN cannot be combined with other connection fields except TLS
- `--explain-format` rejects unknown values
- A password source given with SQLite or DuckDB is an error, and so is an empty password variable
- Mistakes in CLI flags return a JSON `INVALID_INPUT` envelope on stdout and exit with code 2
- A wrong number of PostgreSQL parameters is `INVALID_INPUT` instead of `QUERY_FAILED`
- Saving a connection needs write access to the config's directory, and does not create the target of a dangling symlink
- Building needs Rust 1.89
- `introspect` checks its options before it looks up the connection, so those errors no longer name an engine

### Added

- MCP `query`: `offset`, `params` and `check_only`. All MCP tools: `ssl_mode`, `ssl_ca`, `ssl_cert` and `ssl_key`
- MCP errors carry Plenum's error code in `error.data.code`
- CLI `query` and `introspect`: `--password-env`, `--password-command`, `--keychain-service` and `--keychain-account`. CLI `query`: `--target-database`
- CI: guardrail tests, Kani proofs and mutation tests of changed lines
- `plenum mcp` connection binding at server registration: `--project-path`, `--name`, and `--dsn-env` decouple resolution from the launcher's cwd ([REF-297](/REF/issues/REF-297))
- MCP `connect` save mode (`save`: `"local"` | `"global"`, `project_path`, `name`) that persists connections by credential reference; `password_env` and `keychain_service`/`keychain_account` accepted on `connect`, `introspect`, and `query` ([REF-298](/REF/issues/REF-298))
- `plenum connect` wizard offers plaintext, env var, shell command, and OS keychain credential sources ([REF-299](/REF/issues/REF-299))
- `mcp_stanza` in `plenum connect --save` output: a ready-to-paste `mcpServers` block for the saved connection ([REF-299](/REF/issues/REF-299))
- JSON Schema `schemas/connect_save_success.json` for the `connect --save` envelope, covered by schema drift ([REF-304](/REF/issues/REF-304))
- `--diff-against` flag for `plenum introspect` — read-only schema diff against a prior snapshot ([REF-281](/REF/issues/REF-281))
- Live-DB test harness: Docker Compose fixtures, vendor seed SQL per engine, gated test suites, and `scripts/test-live.sh` orchestration ([REF-275](/REF/issues/REF-275))
- MySQL 8.0 and 8.4 live test matrix: connect, introspect, query, safety, and envelope coverage ([REF-276](/REF/issues/REF-276))
- PostgreSQL 16 live test matrix: connect, introspect, query, read-only safety, and output envelope coverage ([REF-277](/REF/issues/REF-277))
- SQLite offline parity test suite ([REF-278](/REF/issues/REF-278))
- CI job `live-db-tests` wired via `scripts/test-live.sh` ([REF-279](/REF/issues/REF-279))
- `--dsn` one-off connection flag for `plenum query` and `plenum introspect` ([REF-272](/REF/issues/REF-272))
- `password_command` and `keychain_entry` credential sources on stored connections ([REF-271](/REF/issues/REF-271))
- `max_bytes` byte-budget guard on query results for MCP token-limit safety ([REF-269](/REF/issues/REF-269))
- `--list` flag on `plenum connect` to enumerate saved connections as JSON ([REF-268](/REF/issues/REF-268))
- `--test` ping flag on `plenum connect` for connection validation ([REF-267](/REF/issues/REF-267))
- Versioned JSON Schemas (Draft 7) for all output envelopes in `schemas/`; schema drift test fails CI on divergence ([REF-265](/REF/issues/REF-265))
- Column comments and estimated row counts in `plenum introspect` output ([REF-263](/REF/issues/REF-263))
- Session-level read-only enforcement at the database-driver level for all engines ([REF-261](/REF/issues/REF-261))
- `--password-env` end-to-end support on `plenum connect` ([REF-36](/REF/issues/REF-36))

### Fixed

- Concurrent `connect --save` runs lost connections, and an interrupted save could empty the config file
- A SQLite or DuckDB timeout that expired before the query started was lost, so the query ran without a limit
- MCP `introspect` with `diff_against` looked in the server's working directory instead of the bound project
- `connect --list --project-path X` did not list the connections in X's own config
- `--diff-against` reports an index or foreign key that kept its name but changed. It is in both the removed and the added list
- Non-ASCII characters in a DSN, percent-encoded or not, are no longer garbled
- SQLite: names with quotes or reserved words, tables such as `sqlite3data`, unnamed foreign key targets and composite primary keys are reported correctly
- "Available connections" and saved config files now have a stable order
- PostgreSQL: parameters bind to every numeric type, text, dates, JSON and enums, structured `EXPLAIN` works, and errors include the server's message
- MySQL: describing a view or an expression index no longer crashes, integers above 2^63 keep their value, connections close after errors, and a `SELECT` after a comment returns its rows
- `;` inside text, and a tab or line break after `SELECT`, are no longer refused
- DuckDB: compile against `duckdb` 1.10506.0, where `Value` is `#[non_exhaustive]`; `UHUGEINT` converts to a string, `GEOMETRY` (WKB) to Base64, and an unknown value type is a structured `QUERY_FAILED` error instead of a guess
- `plenum connect --project-path X --save local` reported success but persisted nothing when run from another directory; it now writes `X/.plenum/config.json` ([REF-303](/REF/issues/REF-303))
- PostgreSQL: correct NULL detection, composite foreign-key introspection, and view definitions ([REF-277](/REF/issues/REF-277))
- MySQL: route text-protocol statements correctly; classify `EXPLAIN`; surface timeout as a first-class error ([REF-258](/REF/issues/REF-258))
- Build: vendor OpenSSL for hermetic release builds ([REF-258](/REF/issues/REF-258))
- Capability: reject `WITH`-CTE DML bypasses across all engines ([REF-41](/REF/issues/REF-41))

### Security

- MCP `connect` rejects inline plaintext `password` with `CAPABILITY_VIOLATION` ([REF-298](/REF/issues/REF-298))
- All MCP tools reject `password_command` with `CAPABILITY_VIOLATION`: it executes a shell command, so accepting it from tool arguments gave agents arbitrary command execution. The CLI flag and wizard still offer it.

### Changed

- SQLite: tighten read-only `PRAGMA` allowlist ([REF-44](/REF/issues/REF-44))
- Code style: `rustfmt` and `clippy` pedantic lint compliance enforced across the tree ([REF-258](/REF/issues/REF-258))
- Docs: live-DB testing directives added to `CLAUDE.md` ([REF-275](/REF/issues/REF-275))

---

## [2.1.1] - 2026-10-30

### Security

- MySQL: bump `mysql_async` to `0.37` so it no longer pulls the vulnerable transitive `zstd` 0.13 / `zstd-safe` 7 crates; this clears the `cargo audit` failure ([RUSTSEC-2026-0391](https://rustsec.org/advisories/RUSTSEC-2026-0391), [RUSTSEC-2026-0398](https://rustsec.org/advisories/RUSTSEC-2026-0398), [RUSTSEC-2026-0403](https://rustsec.org/advisories/RUSTSEC-2026-0403))

### Changed

- DuckDB: unpinned to `1.20000.1` now that duckdb-rs #923 fixes aarch64 static-extension linking; 2.1.0 pinned `=1.10506.0` to dodge the broken 1.20000.0 ([duckdb-rs #920](https://github.com/duckdb/duckdb-rs/issues/920))

---

## [2.1.0] - 2026-10-27

### Added

- `plenum mcp` connection binding at server registration: `--project-path`, `--name`, and `--dsn-env` decouple resolution from the launcher's cwd ([REF-297](/REF/issues/REF-297))
- MCP `connect` save mode (`save`: `"local"` | `"global"`, `project_path`, `name`) that persists connections by credential reference; `password_env` and `keychain_service`/`keychain_account` accepted on `connect`, `introspect`, and `query` ([REF-298](/REF/issues/REF-298))
- `plenum connect` wizard offers plaintext, env var, shell command, and OS keychain credential sources; `mcp_stanza` in `--save` output provides a ready-to-paste `mcpServers` block ([REF-299](/REF/issues/REF-299))
- JSON Schema `schemas/connect_save_success.json` for the `connect --save` envelope, covered by schema drift ([REF-304](/REF/issues/REF-304))

### Fixed

- Capability: close read-only bypasses reachable from an accepted `SELECT`. PostgreSQL `dblink`/`dblink_exec`, `lo_import`, and `lo_export` are now rejected. MySQL `/*! */` and `/*+ */` executable comments are now rejected. The comment stripper is now quote-aware, so a string literal can no longer hide SQL from the classifier. Live side-effect tests on PostgreSQL 16 and MySQL 8.0/8.4 prove database state is unchanged
- `plenum connect --project-path X --save local` reported success but persisted nothing when run from another directory; it now writes `X/.plenum/config.json` ([REF-303](/REF/issues/REF-303))
- DuckDB: compile against `duckdb` 1.10506.0, where `Value` is `#[non_exhaustive]`; `UHUGEINT` converts to a string, `GEOMETRY` (WKB) to Base64, and an unknown value type is a structured `QUERY_FAILED` error instead of a guess
- Build/lint: satisfy Rust 1.99 `clippy` lints (`unused_async_trait_impl`, `assert_is_empty`)
- Build: pin DuckDB to `=1.10506.0` so `aarch64-unknown-linux-gnu` release binaries link; a newer duckdb-rs regressed aarch64 static-extension linking under GNU ld ([duckdb-rs #920](https://github.com/duckdb/duckdb-rs/issues/920))

### Security

- All MCP tools reject `password_command` with `CAPABILITY_VIOLATION`: it executes a shell command, so accepting it from tool arguments gave agents arbitrary command execution. The CLI flag and wizard still offer it
- MCP `connect` rejects inline plaintext `password` with `CAPABILITY_VIOLATION` ([REF-298](/REF/issues/REF-298))

---

## [0.1.0] - 2026-01-09

### Added

- `plenum connect` command: interactive wizard and non-interactive flag-driven connection configuration; local (`.plenum/config.json`) and global (`~/.config/plenum/connections.json`) storage; named connections with per-project default pointer
- `plenum introspect` command: schema introspection returning tables, columns, primary keys, foreign keys, and indexes as JSON
- `plenum query` command: constrained read-only SQL execution with `--max-rows` and `--timeout-ms` safety guards
- `plenum mcp` command: MCP server exposing all three commands as tools
- PostgreSQL, MySQL, and SQLite engine implementations behind a shared trait; no cross-engine SQL sharing
- Capability enforcement model: write and DDL operations rejected before execution
- JSON-only stdout contract: success and error envelopes with stable `ok`, `engine`, `command`, `data`, and `meta` fields
- Session-level `readonly` flag on `StoredConnection`
- Wildcard database support for MySQL and PostgreSQL engines
- Execution time (`execution_ms`) field in query result metadata
- Row representation as ordered `Vec<(String, Value)>` across all engines
- Release pipeline: crates.io and npm publishing workflows
