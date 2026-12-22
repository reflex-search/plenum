//! `DuckDB` rules.

use super::token::{
    after, called_names, matches_any, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token,
};

pub const DIALECTS: &[Dialect] = &[Dialect {
    backslash_text: false,
    double_quotes: DoubleQuotes::Name,
    name_quotes: b"`",
    sigils: Sigils::Postgres,
    comments: Comments::Standard,
    digit_led_names: false,
}];

const WRITE_WORDS: &[&str] = &[
    "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "COPY", "TRUNCATE", "DROP", "ALTER",
    "CREATE", "GRANT", "REVOKE", "RENAME", "ATTACH", "DETACH", "LOAD", "VACUUM", "REINDEX", "LOCK",
    "UNLOCK", "CALL", "INTO",
];

/// Functions that write, change settings, read raw pointers, or run SQL held in a string.
const FORBIDDEN_FUNCTIONS: &[&str] = &[
    "ADD_PARQUET_KEY",
    "ARROW_SCAN",
    "ARROW_SCAN_DUMB",
    "CHECKPOINT",
    "CREATE_EXTERNAL_RESOURCE",
    "DESTROY_EXTERNAL_RESOURCE",
    "DISABLE_LOGGING",
    "DISABLE_PROFILING",
    "ENABLE_LOGGING",
    "ENABLE_PROFILING",
    "FORCE_CHECKPOINT",
    "JSON_EXECUTE_SERIALIZED_SQL",
    "LOAD_AWS_CREDENTIALS",
    "MYSQL_EXECUTE",
    "MYSQL_QUERY",
    "NEXTVAL",
    "POSTGRES_ATTACH",
    "POSTGRES_EXECUTE",
    "POSTGRES_QUERY",
    "QUERY",
    "REGISTER_EXTERNAL_RESOURCE",
    "SEQ_SCAN",
    "SETVAL",
    "SQLITE_ATTACH",
    "SQLITE_QUERY",
    "START_UI",
    "START_UI_SERVER",
    "STOP_UI_SERVER",
    "TRUNCATE_DUCKDB_LOGS",
    "WRITE_LOG",
];

/// Pragmas whose argument selects what to read.
const PRAGMAS_WITH_ARGUMENT: &[&str] = &["TABLE_INFO", "STORAGE_INFO", "SHOW", "DATABASE_SIZE"];

const INTROSPECTION_PRAGMAS: &[&str] = &[
    "DATABASE_LIST",
    "DATABASE_SIZE",
    "SHOW_TABLES",
    "SHOW_TABLES_EXPANDED",
    "SHOW_DATABASES",
    "FUNCTIONS",
    "COLLATIONS",
    "VERSION",
    "PLATFORM",
    "USER_AGENT",
    "METADATA_INFO",
];

pub fn is_read_only(statement: &[Token]) -> bool {
    let inner = explained(statement).unwrap_or(statement);
    is_read(inner) || is_pragma(inner) || is_transaction_control(statement)
}

/// The statement after `EXPLAIN` and its options.
pub fn explained<'t, 'a>(statement: &'t [Token<'a>]) -> Option<&'t [Token<'a>]> {
    let rest = after(statement, &["EXPLAIN"])?;
    let rest = after(rest, &["ANALYZE"]).unwrap_or(rest);
    if rest.first().is_some_and(|token| token.is_symbol("(")) {
        let close = rest.iter().position(|token| token.is_symbol(")"))?;
        return rest.get(close + 1..);
    }
    Some(rest)
}

fn is_read(statement: &[Token]) -> bool {
    const STARTS: &[&str] = &["SELECT", "WITH", "SHOW", "DESCRIBE", "DESC", "SUMMARIZE"];
    matches!(statement, [first, _, ..] if first.is_one_of(STARTS))
        && !has_write_word(statement)
        && !called_names(statement).any(|name| FORBIDDEN_FUNCTIONS.contains(&name.as_str()))
}

fn has_write_word(statement: &[Token]) -> bool {
    statement.iter().enumerate().any(|(index, token)| {
        let called = statement.get(index + 1).is_some_and(|next| next.is_symbol("("));
        token.is_one_of(WRITE_WORDS) && !(called && token.is_word("REPLACE"))
    })
}

fn is_pragma(statement: &[Token]) -> bool {
    match after(statement, &["PRAGMA"]) {
        Some([name]) => name.is_one_of(INTROSPECTION_PRAGMAS),
        Some([name, open, argument, close]) => {
            name.is_one_of(PRAGMAS_WITH_ARGUMENT)
                && open.is_symbol("(")
                && (argument.is_name() || argument.kind == Kind::Text)
                && close.is_symbol(")")
        }
        _ => false,
    }
}

fn is_transaction_control(statement: &[Token]) -> bool {
    matches_any(statement, &[&["BEGIN"], &["COMMIT"], &["ROLLBACK"]], |rest| {
        rest.iter().all(|token| token.is_one_of(&["WORK", "TRANSACTION", "READ", "ONLY"]))
    }) || matches_any(
        statement,
        &[&["SAVEPOINT"], &["RELEASE"], &["RELEASE", "SAVEPOINT"]],
        |rest| matches!(rest, [name] if name.is_name()),
    )
}
