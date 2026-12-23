//! Bounded proofs about the lexer, run with `cargo kani --lib`.

use super::dialects;
use super::token::next_token;
use crate::engine::DatabaseType;

/// Every non-empty input yields an error or a token of 1 to `length` bytes.
///
/// `lex` starts each token where the last one ended, so its tokens then cover
/// the input exactly and it always finishes.
fn token_is_not_empty_and_fits<const LENGTH: usize>(engine: DatabaseType, setting: usize) {
    let buffer: [u8; LENGTH] = kani::any();
    let length: usize = kani::any();
    kani::assume(0 < length && length <= LENGTH);
    if let Ok((_, end)) = next_token(&buffer[..length], &dialects(engine)[setting]) {
        assert!(0 < end && end <= length);
    }
}

macro_rules! prove {
    ($name:ident, $engine:ident, $setting:literal) => {
        #[kani::proof]
        #[kani::unwind(10)]
        fn $name() {
            token_is_not_empty_and_fits::<8>(DatabaseType::$engine, $setting);
        }
    };
}

prove!(postgres_standard_strings, Postgres, 0);
prove!(postgres_backslash_strings, Postgres, 1);
prove!(mysql_default, MySQL, 0);
prove!(mysql_ansi_quotes, MySQL, 1);
prove!(mysql_no_backslash_escapes, MySQL, 2);
prove!(sqlite, SQLite, 0);
prove!(duckdb, DuckDB, 0);
prove!(clickhouse, ClickHouse, 0);
