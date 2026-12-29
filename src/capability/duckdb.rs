//! `DuckDB` rules.

use super::refusal::{
    in_double_quotes, judge, refuse_functions, refuse_words, refused_pragma, require_known_form,
    require_more_than_one_word, Statement, Verdict,
};
use super::token::{after, matches_any, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token};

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

/// The words that may start a statement.
pub const STATEMENTS: &[Statement] = &[
    ("SELECT", check_read),
    ("WITH", check_read),
    ("SHOW", check_read),
    ("DESCRIBE", check_read),
    ("DESC", check_read),
    ("SUMMARIZE", check_read),
    ("PRAGMA", check_pragma),
    ("EXPLAIN", check_explain),
    ("BEGIN", check_transaction_control),
    ("COMMIT", check_transaction_control),
    ("ROLLBACK", check_transaction_control),
    ("SAVEPOINT", check_transaction_control),
    ("RELEASE", check_transaction_control),
];

const EXPLAINABLE: &[Statement] = &[
    ("SELECT", check_read),
    ("WITH", check_read),
    ("SHOW", check_read),
    ("DESCRIBE", check_read),
    ("DESC", check_read),
    ("SUMMARIZE", check_read),
    ("PRAGMA", check_pragma),
];

fn check_explain(statement: &[Token]) -> Verdict {
    let explained = explained(statement).ok_or("the options of EXPLAIN do not end")?;
    judge(explained, EXPLAINABLE, "the statement after EXPLAIN")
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

fn check_read(statement: &[Token]) -> Verdict {
    require_more_than_one_word(statement)?;
    refuse_words(statement, WRITE_WORDS, &["REPLACE"], in_double_quotes)?;
    refuse_functions(statement, |name| FORBIDDEN_FUNCTIONS.contains(&name))
}

fn check_pragma(statement: &[Token]) -> Verdict {
    let [_, name, rest @ ..] = statement else { return require_more_than_one_word(statement) };
    let bare = name.is_one_of(INTROSPECTION_PRAGMAS);
    let with_argument = name.is_one_of(PRAGMAS_WITH_ARGUMENT);
    let is_read = match rest {
        [] => bare,
        [open, argument, close] => {
            with_argument
                && open.is_symbol("(")
                && (argument.is_name() || argument.kind == Kind::Text)
                && close.is_symbol(")")
        }
        _ => false,
    };
    if is_read {
        return Ok(());
    }
    Err(refused_pragma(name, bare, with_argument))
}

fn check_transaction_control(statement: &[Token]) -> Verdict {
    require_known_form(statement, is_transaction_control(statement))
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
