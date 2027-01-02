# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- `Cargo.lock` is committed, so a release is built with the dependency versions that were tested

---

## [5.0.0] - 2026-12-29

### Breaking

- MySQL: a value has the same JSON form with and without parameters, decided by the column's type. Without parameters every value was a string: integers, `FLOAT`, `DOUBLE` and `YEAR` are now numbers, also in `SHOW` and `EXPLAIN`, and `DATETIME` and `TIMESTAMP` are written `2024-01-02T03:04:05`. With parameters, a `DATE` is `2024-01-02` instead of `2024-01-02T00:00:00.000000`, hours have two digits, and a fraction of a second appears only when there is one, with three or six digits as on PostgreSQL. A `FLOAT` keeps every digit, where it had six without parameters. `DECIMAL` is still an exact string
- `timeout_ms` limits the whole call: looking up the password, connecting and the work. It started only once the connection was open. Not connecting in time is `CONNECTION_FAILED`, and running out of time afterwards is `QUERY_TIMEOUT`
- `plenum mcp --timeout-ms` is a ceiling for `query`, `introspect` and the test of `connect`, not only for `query`

### Security

- `SECURITY.md` asks for vulnerabilities to be reported privately through GitHub, not in a public issue

### Added

- `introspect` and `connect --test` take `--timeout-ms`, and the MCP `introspect` and `connect` tools take `timeout_ms`. There is still no limit when none is given
- PostgreSQL: `query` accepts `SHOW`: `SHOW ALL`, one setting such as `SHOW server_version`, `SHOW TIME ZONE`, `SHOW TRANSACTION ISOLATION LEVEL` and `SHOW SESSION AUTHORIZATION`. The README said that it was permitted, but it was refused

### Changed

- A refused statement says why: the word it starts with and the ones the engine allows, the word to quote when it is a column name, the function, or the clause that locks rows. The code is still `CAPABILITY_VIOLATION`, and apart from PostgreSQL's `SHOW` the same statements are accepted as before
- The error for several statements in one call says to send one at a time
- MCP: tool results and errors are compact JSON, without indentation, so a result costs the agent fewer tokens

### Fixed

- A server that accepts a connection and never answers made a call hang despite `timeout_ms`, and the MCP server with it. So did a password command, keychain or DNS lookup that does not return. Plenum stops waiting for the command but does not kill it
- The README lists what `query` permits on each engine. It named `SHOW`, `DESCRIBE` and `PRAGMA` for all of them
- Both license texts are included, as `LICENSE-MIT` and `LICENSE-APACHE`. Only the MIT text was, although the license is MIT or Apache-2.0
- The repository's `.mcp.json` no longer names paths of one machine. It starts `plenum` from `PATH`, or the binary in `PLENUM_BIN`

---

## [4.0.0] - 2026-12-23

### Breaking

- MCP: a failed tool call is a result with `isError: true` whose text is JSON with `code` and `message`, so the model sees it. It was the JSON-RPC error `-32603`. Unknown tools and malformed calls return `-32602`
- MCP: a request needs `initialize` first, or its protocol version in `_meta`. `ping` needs neither
- `introspect` reports the engine's full column type: `character varying(255)` instead of `character varying`, `mood` instead of `USER-DEFINED`, `text[]` instead of `ARRAY`, `int unsigned` instead of `int`
- PostgreSQL introspection needs version 12 or later
- `query` refuses `timeout_ms` 0 on every engine
- `sslmode` in a PostgreSQL or MySQL DSN is applied. It was ignored, so `?sslmode=require` could connect without encryption. A value other than `disable`, `require`, `verify-ca` or `verify-full`, such as `prefer`, and any other TLS option are refused

### Security

- PostgreSQL: `--ssl-mode` `require`, `verify-ca` and `verify-full` no longer fall back to an unencrypted connection when the server, or someone between it and Plenum, says that it has no TLS. The connection fails instead
- `verify-ca` and `verify-full` trust only the certificates in `--ssl-ca`, as documented. PostgreSQL also trusted every authority that the system trusts, and MySQL a built-in list of public ones. On PostgreSQL the file may now hold several certificates; only the first was read

### Added

- ClickHouse is the fifth engine: `--engine clickhouse` or a `clickhouse://` DSN, over HTTP, with TLS modes, `{name:Type}` parameters, structured explain, introspection and `write_access`. Only reviewed functions may be called, every request runs in the server's read-only mode, and parameters that the server would change are refused
- `plenum mcp --locked` limits an agent to the bound connection: arguments that choose, describe or save another one are refused and not offered. DuckDB SQL cannot open other files or URLs there. `SECURITY.md` says what the lock does not stop
- `plenum mcp --max-rows`, `--max-bytes` and `--timeout-ms` are ceilings for every `query` call. A call that omits a limit gets the ceiling, and one that asks for more is refused
- MCP protocol 2026-07-28 with `server/discover`, version negotiation for older clients, and tool annotations
- `introspect --describe-schema` returns every table and view of a schema in one call
- `introspect` reports `enum_values`, `generated` expressions, `check_constraints`, `materialized` views, `partial` indexes, and `referenced_schema` when a foreign key leaves the schema. `--diff-against` compares them
- `incomplete` marks a table, view or diff entry when the user's rights hide columns, and `invalid` marks a PostgreSQL index that failed to build
- PostgreSQL: materialized views and foreign tables are listed and described
- `connect --test` and the MCP `connect` tool report `write_access`: whether the database user, or this process for SQLite and DuckDB files, could write outside Plenum, and through which rights

### Changed

- `max_rows` and `max_bytes` stop the work instead of trimming a complete result. With `--max-rows 1`, a query over 1.5 million rows took about 17 MB of memory instead of more than 500 MB on PostgreSQL and MySQL. One very large row is still read whole
- PostgreSQL uses no parallel workers for a query with `max_rows` or `max_bytes`, or whose result has a type without a JSON form of its own
- PostgreSQL's client-side timeout returns `QUERY_TIMEOUT` instead of `QUERY_FAILED`
- Number parameters keep every digit, and one too large for the database is refused
- MCP startup errors are JSON on stderr
- A MySQL prefix index lists `code(10)` instead of `code`
- PostgreSQL lists every column of a visible table, also those the role may not read

### Fixed

- PostgreSQL: a query failed when any column was `numeric`, an enum, an array, `interval`, `inet` or another type without a conversion. Every type is returned now, `numeric` as an exact string
- PostgreSQL: timestamps and times lost their fractions of a second, and infinite dates failed the query
- PostgreSQL: dates and timestamps in far years failed the query. Years past 9999 are written with a sign, such as `+12000-01-01`
- PostgreSQL: numbers in `json` and `jsonb` values were rounded to a float
- PostgreSQL: a read-only role saw no primary keys, foreign keys or view definitions
- PostgreSQL: foreign keys were mixed up when two tables share a constraint name, and expression, `INCLUDE` and partial indexes listed wrong columns
- PostgreSQL: an index that failed to build was reported as unique, and `nullable` ignored `NOT NULL` in nested domains
- MySQL: a user with rights to single columns saw partial primary and foreign keys
- MySQL: a result without rows lists its columns
- MySQL: describing a missing table or view is `INVALID_INPUT`, and default expressions are no longer escaped twice
- MySQL and SQLite left expressions out of an index, so a unique index on `(a, lower(b))` looked unique on `a`
- SQLite: generated columns were missing
- `time_only` reports `rows_truncated` when a limit cut the count
- MCP: `tools/call` with `params` that are not an object no longer stops the server

---

## [3.0.1] - 2026-12-23

### Security

- npm: the installer no longer depends on `axios` and other packages with known vulnerabilities, which `npm audit` reported

---

## [3.0.0] - 2026-12-22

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
