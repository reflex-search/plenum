# Security

## What Plenum protects

Plenum runs SQL written by an AI agent and refuses anything that could change data. It assumes the agent is honest but may be wrong, or may have been misled by text it read.

It enforces:

- **Read-only access.** Every statement passes a check before any connection opens, and every session or database file is opened read-only.
- **Limits.** `max_rows`, `max_bytes` and `timeout_ms`, when given. `plenum mcp --max-rows`, `--max-bytes` and `--timeout-ms` set ceilings that a call cannot exceed. A time limit covers connecting too, but does not kill a `password_command` that is still running.
- **One connection**, when the MCP server runs with `--locked`.
- **Credential references.** The MCP `connect` tool refuses plaintext passwords. Passwords never appear in output or errors.

It does not prevent SQL injection, restrict which data can be read, limit request rates or keep an audit log. Bind user-supplied values with `params` instead of putting them in the SQL text.

## Use a database user that cannot write

**This is the most important setting.** The check knows the statements and the built-in functions of each engine. It cannot know what a user-defined function or a third-party extension does, and a function can have effects that a read-only session does not stop. If the database user has no right to do harm, no gap in the check matters.

- **PostgreSQL:** a role with only `CONNECT`, `USAGE` and `SELECT`. Not a superuser, and not a member of `pg_write_server_files`, `pg_execute_server_program` or `pg_signal_backend`.
- **MySQL:** a user with only `SELECT` (and `SHOW VIEW`). In particular, no `FILE`.
- **ClickHouse:** a user with only `SELECT` on the databases it needs. The server's `readonly` mode does not stop `BACKUP`, `KILL` or `SYSTEM STOP MERGES`, so do not grant them. If its settings profile has `readonly = 1`, Plenum cannot set a time limit on the server: a query that timed out can keep running there, so set `max_execution_time` in the profile. Rows that the profile filters out, with `additional_table_filters` or `additional_result_filter`, are missing without a notice.
- **SQLite and DuckDB:** file permissions that deny writing.

`plenum connect --test`, and the MCP `connect` tool without `save`, check this and report it as `write_access`. Aim for `"can_write": false`. It is a report, not a gate: Plenum refuses nothing because of it. It reads catalogs only and covers the connected database plus the rights that reach the whole server.

- **`null` means unknown, not safe.** That is the answer when a catalog cannot be read, or when the only right found may or may not allow writing: `EXECUTE` on a PostgreSQL `SECURITY DEFINER` function, on an extension's function that its author closed to `PUBLIC`, or on a MySQL routine.
- **Roles count even when inactive**, because `SET ROLE` activates them. ClickHouse can list the rights that come through roles only since `SHOW GRANTS FINAL` exists; on an older server the answer is `null`.
- **What nearly every user may do is not counted**, or the report would say "can write" for all of them: temporary tables (PostgreSQL's `TEMP`, MySQL's `CREATE TEMPORARY TABLES`, ClickHouse's `CREATE TEMPORARY TABLE`), new large objects in PostgreSQL, and the user's own password and settings. None of them changes existing data.
- **PostgreSQL before version 15 lets every role create tables in the schema `public`.** The report names it; `REVOKE CREATE ON SCHEMA public FROM PUBLIC` removes it.
- **MySQL applies grants that it does not list for you.** A grant to an account with the same name and a wider host, or to the anonymous user, also works for your login. The report finds one that allows `INSERT` or `UPDATE` on an existing table, or that opens another database. It cannot see others, such as one that allows only `DELETE` on a table you may read anyway. Remove such accounts.
- **MySQL views run with the rights of their author.** Reading one can run a routine that writes, and the report cannot see it.
- **For SQLite and DuckDB** the report says whether this process can open the file for writing now. A process that owns the file or can write to its folder could still change its permissions or replace it.

Reading is not restricted: functions such as PostgreSQL's `pg_read_file` and MySQL's `LOAD_FILE` are allowed and work if the user has the privilege. DuckDB can read any file that the Plenum process can, and URLs with the extensions it downloads by itself, except in an MCP server started with `--locked`. On ClickHouse, only functions on a reviewed list may be called. Those that name a file, URL or other server, wait, write to the server's log or read SQL from a text are not on it, nor are functions and parameterized views that a user defined (unless one has the name of a data type, a keyword or a listed function), nor any function newer than ClickHouse 25.8. But tables, views and dictionaries that someone defined over such a source can be read.

## What `--locked` does not stop

`plenum mcp --locked` refuses every tool argument that would choose, describe or save another connection. Two ways past it remain:

- **The config file is read on every call.** An agent that can edit files, with its own tools, can point the bound name at another server, or give it a `password_command`, which runs a shell command. The project's `.plenum/config.json` wins over the global config, so saving the connection globally does not help. If the agent can write to the project, start the server with `--dsn-env`, which reads no config file.
- **SQL reaches whatever the database user can.**
  - **PostgreSQL:** the other schemas of the database, foreign tables, and server files if the user has that right.
  - **MySQL:** every database on the server that the user may read, as `other_db.table`, or with `schema` in `introspect`.
  - **SQLite:** only the bound file. `ATTACH` is refused, and no function or virtual table it is built with opens another file.
  - **DuckDB:** only the bound database. A locked server opens it with external access and extension loading disabled, and with its configuration locked, so SQL cannot read other files, databases or URLs. What needs any of these fails too: views that read a file, and the JSON, Parquet and time zone functions, which DuckDB loads as extensions.
  - **ClickHouse:** every database on the server that the user may read, and the servers of the clusters in its configuration through `cluster()`. Locked or not, SQL cannot name another file, server or URL, also not inside a text such as a table structure, but it can read tables, views and dictionaries that someone defined over one.

## How the check works

The SQL is split into tokens by the engine's own lexical rules and judged on those tokens. Text that has no certain reading is refused, and so is anything not known to be a read. See [ARCHITECTURE.md](ARCHITECTURE.md).

What supports it:

- tests for every bypass found so far, run against real PostgreSQL, MySQL and ClickHouse servers in `tests/live_read_only.rs`
- random statements run against a writable SQLite database in `tests/read_only_properties.rs`, which must never change it
- Kani proofs that splitting off one token never panics, always advances and stays inside the text, for every input of up to 8 bytes

For ClickHouse, a live test tries every function of the server in every place the grammar has for one. It fails when a server has a function that nobody has reviewed.

The proofs do not cover the per-engine rules. Those rest on tests and review.

## Credentials

Config files are plain JSON. Prefer a reference over a stored password:

| Source | Stored in the config | CLI | MCP |
|---|---|---|---|
| `password_env` | the variable's name | yes | yes |
| `keychain_service` with `keychain_account` | the entry's name | yes | yes |
| `password_command` | the command | yes | refused |
| `password` | the password itself | yes | refused by `connect` |

- `--password` is visible in process lists and shell history.
- New global config files are readable only by their owner. Local ones follow your umask, because teams commit them.
- **Review `password_command` in configs you did not write.** A saved connection runs its command whenever it is used, including through the MCP server, and `.plenum/config.json` can arrive with a repository.
- **A saved password goes only to the server it was saved for.** A call that overrides the host or port must bring its own password source.
- **A call may name any environment variable as its password, and any host to send it to.** Start the MCP server with `--locked`, which refuses both, or with only the variables it needs.

`plenum mcp --dsn-env NAME` reads only the variable `NAME`. Plenum never looks for credentials by itself.

## Report a vulnerability

Open an issue at <https://github.com/reflex-search/plenum/issues> with the `security` label. Say what is affected, but leave out working exploit SQL until a fix is released.
