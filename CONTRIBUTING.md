# Contributing to Plenum

[CLAUDE.md](CLAUDE.md) holds the rules, for people and agents alike: scope, where code goes, and the checks to run before a commit. [ARCHITECTURE.md](ARCHITECTURE.md) explains the design.

## Setup

You need a current stable Rust toolchain. Docker is needed only for the live database tests.

```bash
git clone https://github.com/reflex-search/plenum.git
cd plenum
cargo test
```

The first build compiles DuckDB from source, which takes several minutes. To work on another engine without it:

```bash
cargo test --no-default-features --features sqlite,mysql,postgres
```

The repository's `.mcp.json` gives Claude Code a Plenum server for this project. It needs `plenum` on `PATH` (`cargo install --path .`), or `PLENUM_BIN` set to the path of a binary.

## Live database tests

`scripts/test-live.sh` starts seeded MySQL 8.0, MySQL 8.4, PostgreSQL 16 and ClickHouse 25.8 containers, runs the live suites and removes the containers. With `--keep` the containers stay up; remove them with:

```bash
docker compose -f tests/live/compose.yaml down --volumes
```

To use servers you already have, export the DSN variables named in CLAUDE.md and run:

```bash
cargo test --test live_mysql --test live_postgres --test live_clickhouse --test live_read_only -- --include-ignored
```

## Pull requests

Branch from `main`, start with a failing test, and pass every check in CLAUDE.md. Add a line to the Unreleased section of [CHANGELOG.md](CHANGELOG.md) for anything a user would notice.

By contributing, you agree that your work is licensed under MIT OR Apache-2.0.
