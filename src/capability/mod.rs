//! The read-only check. SQL is split into tokens and judged by its engine's rules.
//!
//! Anything not known to be a read is refused.

pub mod token;

mod clickhouse;
mod duckdb;
mod mysql;
mod postgres;
mod sqlite;

#[cfg(kani)]
mod proofs;
#[cfg(test)]
mod tests;

use crate::engine::DatabaseType;
use crate::error::{PlenumError, Result};
pub use clickhouse::Placeholder;
use token::{lex, Dialect, Kind, LexError, Token};

/// SQL that has passed the read-only check for one specific engine.
///
/// [`ReadOnlySql::check`] is the only constructor, and engines accept nothing
/// else, so SQL cannot reach a database without passing the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlySql {
    sql: String,
    engine: DatabaseType,
    explained_from: Option<usize>,
}

struct Rules {
    dialects: &'static [Dialect],
    is_read_only: fn(&[Token]) -> bool,
    explained: for<'t, 'a> fn(&'t [Token<'a>]) -> Option<&'t [Token<'a>]>,
}

const fn rules(engine: DatabaseType) -> Rules {
    macro_rules! rules_of {
        ($engine:ident) => {
            Rules {
                dialects: $engine::DIALECTS,
                is_read_only: $engine::is_read_only,
                explained: $engine::explained,
            }
        };
    }
    match engine {
        DatabaseType::Postgres => rules_of!(postgres),
        DatabaseType::MySQL => rules_of!(mysql),
        DatabaseType::SQLite => rules_of!(sqlite),
        DatabaseType::DuckDB => rules_of!(duckdb),
        DatabaseType::ClickHouse => rules_of!(clickhouse),
    }
}

/// Every way `engine` may read SQL text, one per server setting that changes it.
#[must_use]
pub const fn dialects(engine: DatabaseType) -> &'static [Dialect] {
    rules(engine).dialects
}

fn significant_tokens<'a>(
    sql: &'a str,
    dialect: &Dialect,
) -> std::result::Result<Vec<Token<'a>>, LexError> {
    let mut tokens = lex(sql, dialect)?;
    tokens.retain(|token| !matches!(token.kind, Kind::Space | Kind::Comment));
    Ok(tokens)
}

impl ReadOnlySql {
    /// Check `sql` against `engine`'s read-only rules.
    ///
    /// # Errors
    /// `CAPABILITY_VIOLATION` when the statement could write, `INVALID_INPUT`
    /// when it is empty or contains more than one statement.
    pub fn check(sql: &str, engine: DatabaseType) -> Result<Self> {
        if sql.trim().is_empty() {
            return Err(PlenumError::invalid_input("Query cannot be empty"));
        }
        let refuse = |why: &str| {
            PlenumError::capability_violation(format!(
                "Plenum is read-only and cannot execute this query{why}. \
                 Please run this query manually:\n\n{sql}"
            ))
        };
        let rules = rules(engine);
        let mut explained_from = None;
        for dialect in rules.dialects {
            let mut statement = significant_tokens(sql, dialect)
                .map_err(|error| refuse(&format!(" ({} at byte {})", error.reason, error.at)))?;
            while statement.last().is_some_and(|token| token.is_symbol(";")) {
                statement.pop();
            }
            if statement.iter().any(|token| token.is_symbol(";")) {
                return Err(PlenumError::invalid_input(
                    "Multi-statement queries are not supported in MVP",
                ));
            }
            if !(rules.is_read_only)(&statement) {
                let name = (engine == DatabaseType::ClickHouse).then_some(&statement);
                let name = name.and_then(|statement| clickhouse::refused_function(statement));
                return Err(refuse(&name.map_or_else(String::new, |name| {
                    format!(
                        " (the function '{name}' is not allowed, or not with this first argument)"
                    )
                })));
            }
            explained_from =
                (rules.explained)(&statement).and_then(|inner| inner.first()).map(|t| t.start);
        }
        Ok(Self { sql: sql.to_string(), engine, explained_from })
    }

    /// The original statement text, unmodified.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.sql
    }

    /// The engine whose rules this statement passed.
    #[must_use]
    pub const fn engine(&self) -> DatabaseType {
        self.engine
    }

    /// The statement under an `EXPLAIN` prefix, or `None` when there is no such prefix.
    #[must_use]
    pub fn explained_statement(&self) -> Option<String> {
        self.sql.get(self.explained_from?..).map(str::to_string)
    }
    /// The distinct `{name:Type}` placeholders of a `ClickHouse` statement, in the order in which
    /// they first appear.
    #[must_use]
    pub fn clickhouse_placeholders(&self) -> Vec<Placeholder> {
        clickhouse::placeholders(&self.sql)
    }

    /// Whether a `ClickHouse` statement asks for a `WITH TOTALS` row.
    #[must_use]
    pub fn asks_for_clickhouse_totals(&self) -> bool {
        clickhouse::asks_for_totals(&self.sql)
    }
}
