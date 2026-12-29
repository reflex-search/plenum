# Plenum

**Agent-first database control CLI with least-privilege execution**

Plenum is a lightweight, deterministic database control tool designed specifically for autonomous AI coding agents. It lets an agent read a database and its schema, and refuses SQL that could write.

> **This is not a human-oriented database client.** If you're looking for a tool with interactive shells, autocomplete, or pretty-printed output, Plenum is not for you.

## What is Plenum?

Plenum enables AI agents to:
- **Introspect database schemas** safely and deterministically
- **Execute read-only SQL queries** with safety constraints
- **Ensure strict read-only access** - all write and DDL operations are rejected
- **Produce machine-parseable output** (JSON-only to stdout)

Plenum is exposed via a local MCP (Model Context Protocol) server, making it seamlessly integrable with AI agent frameworks.

## Key Features

- **Agent-First Design**: JSON-only output, no interactive UX, deterministic behavior
- **Vendor-Specific SQL**: No query abstraction layer - PostgreSQL SQL ≠ MySQL SQL ≠ SQLite SQL ≠ DuckDB SQL ≠ ClickHouse SQL
- **Strictly Read-Only**: SQL that could write is refused, with no flag to allow it. Use it with a [database user that cannot write](SECURITY.md)
- **Stateless Execution**: No persistent connections, no caching, no implicit state
- **Five Database Engines**: PostgreSQL, MySQL, SQLite, DuckDB, and ClickHouse support (first-class, equally constrained)

## Installation

### From Source

```bash
git clone https://github.com/reflex-search/plenum.git
cd plenum
cargo build --release
./target/release/plenum --help
```

### System Requirements

- Rust 1.89 or later
- Supported platforms: Linux, macOS, Windows

## Zero to Query

Two paths from nothing to a working query result.

### Path A — CLI-first (recommended for most setups)

**1. Save a connection:**

```bash
# Save a PostgreSQL connection to the current project (password via env var — never plaintext)
plenum connect --name dev --engine postgres \
  --host localhost --port 5432 --user myuser \
  --password-env PGPASSWORD --database mydb --save local
```

**2. Query immediately:**

```bash
plenum query --sql "SELECT COUNT(*) FROM users"
# => {"ok":true,"engine":"postgres","command":"query","data":{"columns":["count"],"rows":[[42]],...},"meta":{...}}
```

Plenum resolves the `dev` connection automatically from `.plenum/config.json` because it is the default for this project directory.

---

### Path B — MCP-first (for AI coding agents via Claude Desktop or editors)

Register Plenum in your MCP client config with the project path bound at registration time. **You must supply `--project-path`** — see the [cwd-Coupling Warning](#cwd-coupling-warning) below.

**Option 1 — use a saved named connection:**

```json
{
  "mcpServers": {
    "plenum": {
      "command": "plenum",
      "args": ["mcp", "--project-path", "/abs/path/to/your/project", "--name", "dev"]
    }
  }
}
```

Run `plenum connect` first (Path A) to save the connection, then add the stanza above.

**Option 2 — use a DSN from a named env var (no saved config needed):**

```json
{
  "mcpServers": {
    "plenum": {
      "command": "plenum",
      "args": ["mcp", "--dsn-env", "DATABASE_URL"]
    }
  }
}
```

`DATABASE_URL` is read at connection time from that env var only. No ambient credential scanning.

Once the MCP server is running the agent can call the `query` tool without any further setup.

---

## Usage

Plenum provides exactly three commands:

### 1. `plenum connect` - Configure Database Connections

Manage database connection configurations (interactive or non-interactive).

#### Flags

| Flag | Default | Description |
|------|---------|-------------|
| `--list` | — | List saved connections for the project as JSON (no secrets emitted) |
| `--name <NAME>` | `"default"` | Connection name |
| `--project-path <PATH>` | current directory | Project path for connection lookup |
| `--engine <ENGINE>` | — | Database engine: `postgres`, `mysql`, `sqlite`, `duckdb`, or `clickhouse` |
| `--host <HOST>` | — | Hostname (postgres/mysql/clickhouse) |
| `--port <PORT>` | — | Port (postgres/mysql/clickhouse) |
| `--user <USER>` | — | Username (postgres/mysql/clickhouse) |
| `--password <PASSWORD>` | — | Password (postgres/mysql/clickhouse; visible in process list — prefer `--password-env`) |
| `--password-env <VAR>` | — | Name of an environment variable whose value is the password |
| `--password-command <CMD>` | — | Shell command (`sh -c`) whose stdout is used as the password at connection time |
| `--keychain-service <SVC>` | — | OS keychain service name (pair with `--keychain-account`) |
| `--keychain-account <ACCT>` | — | OS keychain account name (pair with `--keychain-service`) |
| `--database <DATABASE>` | — | Database name (postgres/mysql/clickhouse) |
| `--file <FILE>` | — | SQLite/DuckDB file path |
| `--save <LOCATION>` | — | Save location: `local` (`.plenum/config.json`) or `global` (`~/.config/plenum/connections.json`) |
| `--ssl-mode <MODE>` | — | TLS/SSL mode: `disable`, `require`, `verify-ca`, or `verify-full` (postgres/mysql/clickhouse). On MySQL `verify-ca` also checks the host name, because of a bug in the driver |
| `--ssl-ca <PATH>` | — | PEM file with one or more CA certificates (required for `verify-ca`/`verify-full`). Only these are trusted, not the system's |
| `--ssl-cert <PATH>` | — | PEM client certificate for mTLS (must be paired with `--ssl-key`) |
| `--ssl-key <PATH>` | — | PEM client private key for mTLS (must be paired with `--ssl-cert`) |
| `--test` | — | Test connection liveness and return server metadata, including whether the database user could write, without saving config |
| `--timeout-ms <MS>` | none | With `--test`: time limit of the whole test, at least 1 |

#### Examples

```bash
# List saved connections for the current project
plenum connect --list

# Save a PostgreSQL connection globally (password via env var — recommended)
plenum connect --name prod --engine postgres --host db.example.com \
  --port 5432 --user readonly --password-env DB_PASSWORD \
  --database myapp --save global

# Save a PostgreSQL connection with full TLS verification
plenum connect --name prod-tls --engine postgres --host db.example.com \
  --user readonly --password-env DB_PASSWORD --database myapp \
  --ssl-mode verify-full --ssl-ca /etc/ssl/certs/ca.pem --save global

# Save a connection using OS keychain for the password
plenum connect --name staging --engine mysql --host staging.db.internal \
  --user agent --keychain-service MyApp --keychain-account db-staging \
  --database app --save local

# Save a connection using a shell command to retrieve the password (e.g. 1Password CLI)
plenum connect --name vault --engine postgres --host localhost \
  --user app --password-command "op read op://vault/db/password" \
  --database mydb --save global

# Save a SQLite connection
plenum connect --name dev --engine sqlite --file ./dev.db --save local

# Save a DuckDB connection
plenum connect --name analytics --engine duckdb --file ./analytics.duckdb --save local

# Save a ClickHouse connection (its HTTP port, here with TLS)
plenum connect --name events --engine clickhouse --host ch.example.com \
  --port 8443 --user readonly --password-env CH_PASSWORD --database logs \
  --ssl-mode verify-full --ssl-ca /etc/ssl/certs/ca.pem --save local

# Test a connection without saving
plenum connect --engine postgres --host localhost --user dev \
  --password-env DEV_DB_PASSWORD --database mydb --test
```

A test reports whether the database user could write if it did not go through Plenum:

```json
"write_access": { "can_write": true, "reasons": ["CREATE on schema public", "INSERT on public.orders"] }
```

`can_write` is `true` when the user holds any right to change data, schema or the server, `false` when every right that is checked is absent, and `null` when it cannot be determined; `reasons` then says why. The list is sorted and holds at most 20 entries, followed by `and N more`. For SQLite and DuckDB it reports whether the process can open the file for writing. Nothing is refused because of this report. [SECURITY.md](SECURITY.md#use-a-database-user-that-cannot-write) says what to do about it and what it leaves out.

Connection configurations are stored:
- **Local**: `.plenum/config.json` (team-shareable, per-project)
- **Global**: `~/.config/plenum/connections.json` (per-user)

These files use **different schemas**:

**Local** (`.plenum/config.json`) — flat `ProjectConfig`, already scoped to this directory:
```json
{
  "connections": {
    "local": { "engine": "sqlite", "file": "./app.db" },
    "prod":  { "engine": "postgres", "host": "db.example.com", "port": 5432,
               "user": "readonly", "database": "myapp", "password_env": "PROD_DB_PASSWORD" }
  },
  "default": "local"
}
```

**Global** (`~/.config/plenum/connections.json`) — `ConnectionRegistry`, projects keyed by absolute path:
```json
{
  "projects": {
    "/home/user/myapp": {
      "connections": {
        "local": { "engine": "sqlite", "file": "./app.db" },
        "prod":  { "engine": "postgres", "host": "db.example.com", "port": 5432,
                   "user": "readonly", "database": "myapp", "password_env": "PROD_DB_PASSWORD" }
      },
      "default": "local"
    }
  }
}
```

The first connection created for a project is automatically set as the default. Run `plenum connect --list` to see the current registry.

### 2. `plenum introspect` - Schema Introspection

Inspect database schema and return structured JSON.

#### Connection flags

| Flag | Default | Description |
|------|---------|-------------|
| `--dsn <DSN>` | — | One-off connection URL. Cannot be combined with `--name` or any connection flag except TLS. Accepted schemes: `postgres://`, `postgresql://`, `mysql://` (these three apply `?sslmode=` with a value of `--ssl-mode`, refuse other TLS options and ignore the rest), `clickhouse://` (the HTTP interface, port 8123 by default; add `--ssl-mode` for HTTPS; options after `?` are refused), `sqlite:`, `duckdb:` |
| `--name <NAME>` | the project's default | Saved connection. An unknown name is an error |
| `--project-path <PATH>` | current directory | Project path for connection lookup |
| `--engine <ENGINE>` | — | Engine override: `postgres`, `mysql`, `sqlite`, `duckdb`, or `clickhouse` |
| `--host <HOST>` | — | Host override. Needs a password flag too: a saved password is never sent to another server |
| `--port <PORT>` | — | Port override. Needs a password flag too |
| `--user <USER>` | — | Username override |
| `--password <PASSWORD>` | — | Password override |
| `--password-env <VAR>`, `--password-command <CMD>`, `--keychain-service` with `--keychain-account` | — | Password by reference, as in `connect` |
| `--database <DATABASE>` | — | Database override |
| `--file <FILE>` | — | SQLite/DuckDB file override |
| `--ssl-mode <MODE>` | — | TLS/SSL mode: `disable`, `require`, `verify-ca`, or `verify-full` (postgres/mysql/clickhouse). On MySQL `verify-ca` also checks the host name, because of a bug in the driver |
| `--ssl-ca <PATH>` | — | PEM file with one or more CA certificates (required for `verify-ca`/`verify-full`). Only these are trusted, not the system's |
| `--ssl-cert <PATH>` | — | PEM client certificate for mTLS (pair with `--ssl-key`) |
| `--ssl-key <PATH>` | — | PEM client private key for mTLS (pair with `--ssl-cert`) |

#### Operation flags

Give exactly one operation.

| Flag | Default | Description |
|------|---------|-------------|
| `--list-databases` | — | List all databases (requires a wildcard/no-database connection) |
| `--list-schemas` | — | List all schemas (PostgreSQL/DuckDB) |
| `--list-tables` | — | List all table names. On PostgreSQL that includes partitioned tables, their partitions and foreign tables |
| `--list-views` | — | List all view names, materialized views included |
| `--list-indexes [TABLE]` | — | List all indexes, optionally filtered to a single table |
| `--describe-schema` | — | Return full details for every table and view of the schema in one call, view definitions included. The output can be large: list the names first when you do not know the schema |
| `--table <TABLE>` | — | Return full details for a specific table |
| `--view <VIEW>` | — | Return details for a specific view |
| `--target-database <DB>` | — | Switch to a different database before introspecting |
| `--schema <SCHEMA>` | — | Filter results to a specific schema (PostgreSQL/MySQL/DuckDB/ClickHouse) |
| `--timeout-ms <MS>` | none | Time limit of the whole call, connecting included, at least 1. With `--diff-against` it covers both sides together |
| `--diff-against <NAME>` | — | Structural schema diff against another named connection. Mutually exclusive with all other operation flags. Returns tables/views added, removed, and changed (columns, indexes, foreign keys, primary keys, check constraints, view definitions) |
| `--diff-against-project-path <PATH>` | current project | Project path for the `--diff-against` connection (for cross-project comparison) |

#### Detail flags (apply when using `--table`)

| Flag | Default | Description |
|------|---------|-------------|
| `--columns <true\|false>` | `true` | Include column details |
| `--primary-key <true\|false>` | `true` | Include primary key details |
| `--foreign-keys <true\|false>` | `true` | Include foreign key details |
| `--indexes <true\|false>` | `true` | Include index details |
| `--check-constraints <true\|false>` | `true` | Include check constraints |

Each column has the engine's own full type in `data_type`, such as `character varying(255)` or `int unsigned`. `enum_values` and `generated` appear only on enum and generated columns.

Introspecting PostgreSQL needs version 12 or newer. What an engine does not tell is not guessed:

- SQLite and DuckDB store no name for some constraints. Plenum then makes one up from the table name, such as `check_users_0`.
- An index part that is an expression is listed as its text. SQLite's is the text of `CREATE INDEX`, so it can end in `COLLATE` or `DESC`.
- `partial` marks an index that covers only some rows, so its `unique` holds only for those.
- A MySQL index on the start of a column is listed with its length, as `code(10)`.
- MySQL check constraints that are `NOT ENFORCED` are left out. Servers without check constraints report none.
- ClickHouse has no unique indexes or foreign keys. The listed indexes are its data-skipping indexes, and `ASSUME` constraints are left out because the server does not check them. `EPHEMERAL` columns are left out too, because no query can read them. A table or view with columns that the user may not read is marked `incomplete`; its key, indexes and checks are still whole.
- MySQL gives no view definition to a user without the `SHOW VIEW` privilege.
- MySQL hides columns from a user with rights to only some of them. The table or view is then marked `incomplete`: columns, keys, indexes and checks can be missing, but a listed key is whole. Foreign keys are left out. In a diff, `incomplete` means that a difference may only be a missing right. `INVISIBLE` columns that the user may not read are not noticed.
- PostgreSQL lists every column of a table that the role has any right to, also those it may not read.
- `invalid` marks a PostgreSQL index that failed to build or is still being built. It guarantees nothing, so its `unique` is false.

#### Examples

```bash
# List the tables of a saved connection
plenum introspect --name prod --list-tables

# One-off introspection via DSN (no saved config needed)
plenum introspect --dsn "postgres://user:pass@localhost/mydb" --list-tables

# List all databases on a server. The connection was saved with --database "*"
plenum introspect --name server --list-databases

# Then look inside one of them
plenum introspect --name server --target-database app --list-tables

# List all schemas (PostgreSQL)
plenum introspect --name prod --list-schemas

# List tables in a specific schema
plenum introspect --name prod --list-tables --schema public

# List views
plenum introspect --name prod --list-views

# List indexes for a specific table
plenum introspect --name prod --list-indexes users

# Get full details for every table and view in one call
plenum introspect --name prod --describe-schema

# Get full details for a table (columns, PKs, FKs, indexes, checks)
plenum introspect --name prod --table users

# Get table details without indexes
plenum introspect --name prod --table users --indexes false

# Get details for a view
plenum introspect --name prod --view active_users

# Diff current schema against a saved baseline (useful in CI)
plenum introspect --name prod --diff-against baseline

# Cross-project schema diff
plenum introspect --name prod \
  --diff-against staging \
  --diff-against-project-path /other/project
```

### 3. `plenum query` - Read-Only Query Execution

Execute read-only SQL queries with safety constraints:

```bash
# Read-only query
plenum query --name prod --sql "SELECT * FROM users WHERE id = 1"

# With row limit (recommended for large tables)
plenum query --name prod --sql "SELECT * FROM large_table" \
  --max-rows 100 --timeout-ms 5000

# Introspection queries
plenum query --name prod --sql "SHOW TABLES"
plenum query --name prod --sql "DESCRIBE users"

# Complex query with joins
plenum query --name prod --sql "
  SELECT u.name, o.total
  FROM users u
  JOIN orders o ON u.id = o.user_id
  WHERE o.status = 'completed'
" --max-rows 50
```

Useful flags: `--param` binds one value to the next placeholder (repeat it; on ClickHouse, to the next new name among its `{name:Type}` placeholders, where a value that the server would change to fit the type is refused), `--offset` pages with `--max-rows`, `--max-bytes` caps the result size, `--timeout-ms` limits the whole call from the password lookup to the last row (without it there is no limit), `--check-only` tests the SQL without connecting, `--explain-format structured` returns a plan tree. `plenum query --help` lists them all.

MySQL values take the JSON form of their column's type, with or without `--param`: integers, `FLOAT`, `DOUBLE` and `YEAR` are numbers, `DECIMAL` is an exact string, and dates and times are strings such as `2024-01-02`, `01:02:03.500` and `2024-01-02T03:04:05`.

**Read-Only Enforcement:**

A statement is permitted only if it starts with one of these words and passes the rules below:

| Engine | Permitted |
|--------|-----------|
| PostgreSQL | `SELECT`, `WITH`, `EXPLAIN`, `SHOW`, `BEGIN`, `START`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `RELEASE` |
| MySQL | `SELECT`, `WITH`, `EXPLAIN`, `SHOW`, `DESCRIBE`, `DESC`, `BEGIN`, `START`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `RELEASE` |
| SQLite | `SELECT`, `WITH`, `EXPLAIN`, `PRAGMA`, `BEGIN`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `RELEASE` |
| DuckDB | `SELECT`, `WITH`, `SHOW`, `DESCRIBE`, `DESC`, `SUMMARIZE`, `PRAGMA`, `EXPLAIN`, `BEGIN`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `RELEASE` |
| ClickHouse | `SELECT`, `WITH`, `EXPLAIN`, `SHOW`, `DESCRIBE`, `DESC`, `EXISTS` |

- PostgreSQL's `SHOW` reads settings, such as `SHOW server_version` or `SHOW ALL`. Use `plenum introspect` for tables
- `PRAGMA` is permitted only for pragmas on a list, and only in the form that reads
- `EXPLAIN` is permitted before `SELECT` and `WITH`. SQLite also permits it before `PRAGMA`, and DuckDB before `PRAGMA`, `SHOW`, `DESCRIBE` and `SUMMARIZE`
- `BEGIN` and `START` are permitted only without a mode that allows writing

These are **rejected**:

- Every other statement: `INSERT`, `UPDATE`, `DELETE`, `CREATE`, `DROP`, `ALTER`, `COPY`, `CALL` and `SET`, but also reads that are written as `TABLE x`, `VALUES (1)` or `(SELECT 1)`
- Words that can write, such as `UPDATE` or `INTO`, anywhere outside quotes. Quote a column that has such a name: `"update"`, or with backquotes on MySQL
- Row locks (`FOR UPDATE`, `FOR SHARE`) on PostgreSQL and MySQL
- `nextval` and other functions with side effects. On ClickHouse, every function that is not on a reviewed list, and the clauses `SETTINGS` and `FORMAT`
- SQL whose meaning depends on a server setting. Write a quote inside text as `''`, not `\'`

The error message says which of these rules refused the statement, so an agent can correct a read. **For write operations**, present the SQL from the message to the user for manual execution.

## Output Format

All commands output structured JSON to stdout:

**Success:**
```json
{
  "ok": true,
  "engine": "postgres",
  "command": "query",
  "data": { ... },
  "meta": {
    "execution_ms": 42,
    "rows_returned": 10
  }
}
```

**Error:**
```json
{
  "ok": false,
  "engine": "postgres",
  "command": "query",
  "error": {
    "code": "CAPABILITY_VIOLATION",
    "message": "Capability violation: Plenum is read-only and cannot execute this query: the statement starts with CREATE, which is not a known read statement here (allowed: SELECT, WITH, EXPLAIN, SHOW, BEGIN, START, COMMIT, ROLLBACK, SAVEPOINT, RELEASE). Please run this query manually:\n\nCREATE TABLE users (id INT)"
  }
}
```

### JSON Schemas

Machine-consumable JSON Schema (Draft 7) files for every output envelope are checked into [`schemas/`](schemas/):

| File | Validates |
|------|-----------|
| [`schemas/error_envelope.json`](schemas/error_envelope.json) | All error responses |
| [`schemas/connect_success.json`](schemas/connect_success.json) | `plenum connect` success response |
| [`schemas/introspect_success.json`](schemas/introspect_success.json) | `plenum introspect` success response |
| [`schemas/query_success.json`](schemas/query_success.json) | `plenum query` success response |

All schemas include `meta.contract_version` — agents should check this field to guard against silent breaking changes.

Schemas are generated directly from the Rust types via `schemars`. To regenerate after a type change:

```bash
cargo run --bin generate-schemas
```

A drift test (`tests/schema_drift.rs`) fails CI if checked-in schemas diverge from the live types.

### Error Codes

Plenum returns stable, machine-parseable error codes. Agents should check the `error.code` field for programmatic error handling:

| Code | Description | When It Occurs |
|------|-------------|----------------|
| `CAPABILITY_VIOLATION` | Operation blocked - Plenum is read-only | The SQL could write, locks rows, has side effects, or does not start with a known read statement |
| `CONNECTION_FAILED` | Database connection failed | Invalid credentials, unreachable host, database doesn't exist, or no connection within `timeout_ms` |
| `QUERY_TIMEOUT` | Work stopped at `timeout_ms` | The query or introspection was connected, but took longer than the time left |
| `QUERY_FAILED` | Query execution failed | SQL syntax errors, missing tables or columns |
| `INVALID_INPUT` | Malformed input or missing parameters | Missing required flags, invalid engine type, etc. |
| `ENGINE_ERROR` | Engine-specific database error | Database-specific errors wrapped for consistency |
| `CONFIG_ERROR` | Configuration file or connection registry error | Missing config file, invalid JSON, connection name not found |

**Example error handling:**
```json
{
  "ok": false,
  "engine": "postgres",
  "command": "query",
  "error": {
    "code": "CAPABILITY_VIOLATION",
    "message": "Capability violation: Plenum is read-only and cannot execute this query: it calls the function nextval, which can have side effects or run SQL that this check cannot see. Please run this query manually:\n\nSELECT nextval('users_id_seq')"
  }
}
```

Agents should:
1. Check `ok` field first (true = success, false = error)
2. Match on `error.code` for programmatic handling
3. Use `error.message` for logging/debugging (agent-appropriate, no sensitive data)

Mistakes in the flags also return a JSON envelope on stdout, with exit code 2. Other failures exit with code 1.

## MCP Integration

Plenum exposes all three CLI commands as MCP tools via a local MCP server. The server is started with `plenum mcp` and connection binding is controlled at registration time:

```bash
plenum mcp --project-path /abs/path/to/project          # pin to a project (recommended)
plenum mcp --project-path /abs/path/to/project --name prod  # pin to a named connection
plenum mcp --dsn-env DATABASE_URL                        # read DSN from a named env var
```

### Recommended for agents: one locked connection with ceilings

```json
{
  "mcpServers": {
    "plenum": {
      "command": "plenum",
      "args": [
        "mcp", "--project-path", "/abs/path/to/your/project", "--name", "dev", "--locked",
        "--max-rows", "1000", "--max-bytes", "200000", "--timeout-ms", "30000"
      ]
    }
  }
}
```

Without `--locked`, the binding is only a default: a tool call can name another connection, server or file. With it, the agent can use only the bound connection.

| Flag | Effect |
|------|--------|
| `--locked` | Every argument that chooses, describes or saves a connection fails with `CAPABILITY_VIOLATION` and is absent from the tool schemas. `connect` only tests the bound connection. Needs `--project-path` with `--name`, or `--dsn-env`. `target_database` stays available only if the bound connection's database is `*`. DuckDB opens with no access to other files or URLs. |
| `--max-rows N` | A `query` call that omits `max_rows` gets `N`. One that asks for more fails with `INVALID_INPUT`. |
| `--max-bytes N` | The same for `max_bytes`. |
| `--timeout-ms N` | The same for `timeout_ms`, on `query`, `introspect` and the test of `connect`. The server answers one request at a time, so without a limit a database that never answers also blocks every later request. |

The ceilings work with or without `--locked`. [SECURITY.md](SECURITY.md#what---locked-does-not-stop) states what the lock does not stop. In short: if the agent can edit the project's files, use `--dsn-env`, because a config file it can edit can redirect the connection.

The server speaks MCP `2026-07-28`, and the older `2025-11-25`, `2025-06-18`, `2025-03-26` and `2024-11-05` for clients that send `initialize`.

If the flags do not fit together, the server does not start and prints a JSON error envelope on stderr.

### cwd-Coupling Warning

When `plenum mcp` is started **without** `--project-path` or `--dsn-env`, connection resolution falls back to the server process's working directory. MCP clients (Claude Desktop, editors, daemons) launch `plenum mcp` from arbitrary directories — often not your project root. The result is a failed resolution, not a wrong connection: the tool call fails with a structured error that names the missing flag to add.

**Always supply `--project-path` or `--dsn-env` in your `mcpServers` stanza.**

### mcpServers configuration

```json
{
  "mcpServers": {
    "plenum": {
      "command": "plenum",
      "args": ["mcp", "--project-path", "/abs/path/to/your/project", "--name", "dev"]
    }
  }
}
```

### MCP tools

Each CLI command maps to one MCP tool. Tool-call arguments mirror the CLI flags and, unless the server is `--locked`, take precedence over the binding set at server start. An unknown argument is an error.

A failed call returns a tool result with `isError: true`. Its text is JSON with Plenum's `code` and `message`, for example `{"code": "CAPABILITY_VIOLATION", "message": "..."}`. JSON-RPC errors are only for malformed requests, unknown methods and unknown tools.

#### `connect` tool

Validates and persists a database connection **by credential reference**. Inline plaintext passwords and `password_command` are rejected with `CAPABILITY_VIOLATION` at the MCP boundary — never pass raw secrets through tool arguments.

| Field | Description |
|-------|-------------|
| `engine` | `postgres`, `mysql`, `sqlite`, `duckdb`, or `clickhouse` |
| `host`, `port`, `user`, `database` | Server coordinates (postgres/mysql/clickhouse) |
| `file` | File path (sqlite/duckdb) |
| `password_env` | Name of env var holding the password |
| `keychain_service` + `keychain_account` | OS keychain lookup pair (both required together) |
| `save` | `"local"` (`.plenum/config.json`) or `"global"` (`~/.config/plenum/connections.json`) |
| `project_path` | Absolute path of the project to save the connection under |
| `name` | Connection name (defaults to `"default"`) |

At most one credential-reference source (`password_env` or the keychain pair) may be supplied per call.

Without `save`, the tool tests the connection and returns the same data as `plenum connect --test`, including `write_access`.

`password_command` is rejected on every MCP tool because it executes a shell command. Accepting it from tool arguments would let an agent run arbitrary commands on the host. Use `--password-command` from the CLI (`plenum connect`) instead — a human types it there.

#### `introspect` tool

Retrieves schema information. Accepts the same credential-reference fields (`password_env`, `keychain_service`/`keychain_account`) for one-off explicit connections — secrets are resolved at connect time and never appear in tool arguments or logs.

#### `query` tool

Executes a constrained, read-only SQL query. Accepts the same credential-reference fields as `introspect`. Bind user-supplied values with `params`, and page large results with `max_rows` and `offset`.

## Architecture

Plenum is built around strict architectural principles:

### Core Principles

[CLAUDE.md](CLAUDE.md) holds the rules, and [ARCHITECTURE.md](ARCHITECTURE.md) the design.

### Security Model

Plenum's security boundary is **strict read-only enforcement**, not SQL validation. [SECURITY.md](SECURITY.md) states what it stops, what it cannot see and how to set up the database user.

#### Credential Security

Credentials are stored as **plaintext JSON** in config files:
- Local: `.plenum/config.json` (team-shareable)
- Global: `~/.config/plenum/connections.json` (user-private)

**Recommendations:**
- Use `password_env` for production (environment variables)
- Restrict local config files that hold a password (`chmod 600`). New global ones already are
- Avoid `--password` CLI flag (visible in process listings)

#### Credential Sourcing Safety Rules

Plenum's credential sourcing is deterministic and reference-based. These rules hold unconditionally:

1. **Explicit reference only** — The MCP `connect` tool rejects inline plaintext passwords with `CAPABILITY_VIOLATION`. Credentials flow through Plenum only as named references (`password_env`, `keychain_service`/`keychain_account`). MCP tools reject `password_command` because it executes a shell command; it is available only from the CLI. The CLI `--password` flag is available but strongly discouraged (visible in process listings and shell history).
2. **No ambient pickup** — `--dsn-env` reads exactly the one env var you name. Plenum never scans `DATABASE_URL`, `PGPASSWORD`, or any other ambient variable on its own.
3. **No scanning** — Plenum reads only the two fixed config file paths (`.plenum/config.json` and `~/.config/plenum/connections.json`). No directory walking, no inference from arbitrary paths.
4. **Deterministic resolution** — Given the same `--project-path`, `--name`, and env vars, the same connection is always resolved. The precedence order is: explicit CLI flags → local config → global config → structured error.

### Database Drivers

Plenum uses native, engine-specific drivers (NOT sqlx):
- **PostgreSQL**: `tokio-postgres`
- **MySQL**: `mysql_async`
- **SQLite**: `rusqlite`
- **DuckDB**: `duckdb`
- **ClickHouse**: `clickhouse`

This ensures maximum isolation between engines and preserves vendor-specific behavior.

## Building from Source

```bash
# Clone repository
git clone https://github.com/reflex-search/plenum.git
cd plenum

# Build
cargo build --release

# Run tests
cargo test

# Check code quality
cargo fmt --check
cargo clippy --all-targets --all-features

# Install locally
cargo install --path .
```

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for development guidelines.

## Documentation

- [CLAUDE.md](CLAUDE.md) - Rules for contributing agents
- [ARCHITECTURE.md](ARCHITECTURE.md) - Internal design
- [CONTRIBUTING.md](CONTRIBUTING.md) - Development guidelines
- [SECURITY.md](SECURITY.md) - Security model, threat analysis, and vulnerability reporting
- [CHANGELOG.md](CHANGELOG.md) - What changed
- [PROJECT_PLAN.md](PROJECT_PLAN.md), [RESEARCH.md](RESEARCH.md), [PROBLEMS.md](PROBLEMS.md) - Planning notes from the first version, kept for history. They do not describe the current code

## Contributing

Contributions must adhere to Plenum's core principles. Before adding code, ask:

> **"Does this make autonomous agents safer, more deterministic, or more constrained?"**

If the answer is no, it does not belong in Plenum.

See [CONTRIBUTING.md](CONTRIBUTING.md) for detailed guidelines.

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

## Acknowledgements

Plenum follows the architecture pattern established by [reflex-search](https://github.com/reflex-search/reflex) for MCP integration.
