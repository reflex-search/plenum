# CLAUDE.md

Plenum is a read-only database CLI and MCP server for autonomous coding agents, written in Rust. It is an application, not a library: nothing outside this repository depends on its Rust API.

Before adding code, ask: **does this make autonomous agents safer, more deterministic, or more constrained?** If not, it does not belong here.

## How this repository is kept in shape

Most rules are checks, not prose. When one fails, its message says what to do instead. Never weaken, skip or baseline a check to get past it.

| Rule | Enforced by |
|---|---|
| Layers, engine isolation, comments, doc length, where SQL text lives, file size | `tests/guardrails.rs` |
| No panics, casts, `HashMap`, stray I/O, environment reads or commands | `Cargo.toml` `[lints]`, `clippy.toml` |
| Only checked SQL reaches an engine | the `ReadOnlySql` type |
| The read-only check has no holes | `tests/read_only_properties.rs`, `tests/live_read_only.rs`, Kani proofs in `src/capability/proofs.rs` |
| Concurrent and interrupted config saves lose nothing | `tests/config_store_model.rs` (Stateright), `tests/config_concurrency.rs` |
| The CLI and MCP server behave the same | `tests/cli_mcp_parity.rs` |
| Output shapes are stable | `tests/schema_drift.rs`, snapshots |

**Every correction becomes a check.** When a reviewer or user corrects something an agent wrote, add the test, lint or type that would have caught it, in the same change. Add prose here only when no check can express the rule.

The Stateright model is a hand-written copy of the save protocol in `src/config/store.rs`. Change both together.

## What no check can tell you

- **No query language abstraction.** SQL stays vendor-specific. Do not add compatibility layers, and do not share SQL between engines.
- **For machines only.** No REPL, TUI, autocomplete or human-friendly output. The one exception is the `plenum connect` wizard.
- **Explicit over implicit.** Nothing is inferred: no default databases, limits or permissions, no ambient credentials, no silent fallback. Missing input fails with a structured error.
- **Always read-only.** There is no flag that permits a write, and there must never be one. When unsure whether SQL can write, refuse it.
- **Stateless.** Each call reads the config, connects, runs, disconnects. No pooling, caching or sessions.
- **Engine quirks stay in the engine's folder.** If behaviour differs between server versions, report it in the output.

Out of scope: ORMs, query builders, migrations, schema inference, SQL injection prevention, row-level access control.

## Where things go

Each layer imports only from those before it:

`error`, `output` → `capability` → `engine` → `config` → `commands` → `main.rs`, `mcp.rs`

- A command is one folder in `src/commands/`: its input struct, validation and `run`. `main.rs` and `mcp.rs` only translate.
- A new option is one field on the input struct. It then exists as a CLI flag and as an MCP argument.
- An engine is one folder in `src/engine/`, with its SQL text in `sql.rs` and its read-only rules in `src/capability/<engine>.rs`.

There are exactly three commands: `connect`, `introspect` and `query`. No aliases, shorthand flags or nested commands.

## Security boundaries

- The MCP tools refuse `password_command` everywhere, because it runs a shell command, and refuse a plaintext `password` on `connect`. `sql_file` exists only on the CLI, because it reads arbitrary files.
- Passwords, DSNs and rejected values never appear in output, errors or logs.
- `--dsn-env` reads exactly the variable it names.
- Stdout carries only JSON.

`SECURITY.md` states what the read-only check cannot see.

## Working here

Write the failing test first, then the smallest code that passes it. Ask before adding a dependency. Prefer deletion over generalization.

Before every commit:

```bash
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

When engine, connection, capability or output code changed, also run the live suites against real servers (needs Docker):

```bash
scripts/test-live.sh
```

When an output type changed, regenerate the schemas and commit them:

```bash
cargo run --bin generate-schemas
```

CI also runs the Kani proofs and mutation-tests the lines a pull request changes. A surviving mutant means a missing test.

Live tests need the `PLENUM_TEST_MYSQL_DSN`, `PLENUM_TEST_MYSQL84_DSN`, `PLENUM_TEST_POSTGRES_DSN`, `PLENUM_TEST_CLICKHOUSE_DSN` and `PLENUM_TEST_CLICKHOUSE_TLS_DSN` variables and fail when one is missing. Seed data is in `tests/live/seed/`. Tests must be deterministic and never use cloud services.

## Pull requests and releases

The maintainer gives an agent that works at their request this standing permission, for its own pull requests:

- Commit, push, and open the pull request without asking, when the work is ready and you know of no unresolved blocker.
- Merge it without asking, when each check passes, it has no conflict, and each review comment has an answer. Then go on with the next part of the task.
- Release without asking, on the same terms, also when the merge itself publishes.

Ask the maintainer first about new spending, a deletion of data, the disclosure of a security problem, or the direction of the product. A pull request of another person is theirs to decide. What they say in a task wins over this section.
