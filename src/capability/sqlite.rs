//! `SQLite` rules.

use super::token::{
    after, called_names, matches_any, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token,
};

pub const DIALECTS: &[Dialect] = &[Dialect {
    backslash_text: false,
    double_quotes: DoubleQuotes::Name,
    name_quotes: b"`[",
    sigils: Sigils::Sqlite,
    comments: Comments::Standard,
    digit_led_names: false,
}];

/// Reserved words, so an unquoted one is never a column name.
const WRITE_WORDS: &[&str] = &["INSERT", "UPDATE", "DELETE", "CREATE", "DROP", "ALTER", "INTO"];

const FORBIDDEN_FUNCTIONS: &[&str] = &["FTS3_TOKENIZER", "LOAD_EXTENSION", "OPTIMIZE"];

/// Pragmas whose argument selects what to read.
const PRAGMAS_WITH_ARGUMENT: &[&str] = &[
    "TABLE_INFO",
    "TABLE_XINFO",
    "INDEX_LIST",
    "INDEX_INFO",
    "INDEX_XINFO",
    "FOREIGN_KEY_LIST",
    "FOREIGN_KEY_CHECK",
    "INTEGRITY_CHECK",
    "QUICK_CHECK",
];

/// Pragmas that only read, in any form.
const INTROSPECTION_PRAGMAS: &[&str] = &[
    "TABLE_LIST",
    "DATABASE_LIST",
    "DATA_VERSION",
    "COMPILE_OPTIONS",
    "COLLATION_LIST",
    "FUNCTION_LIST",
    "MODULE_LIST",
    "PRAGMA_LIST",
    "INTEGRITY_CHECK",
    "QUICK_CHECK",
    "FREELIST_COUNT",
    "PAGE_COUNT",
];

/// Pragmas that read when bare and write when given a value.
const SETTABLE_PRAGMAS: &[&str] = &[
    "SCHEMA_VERSION",
    "JOURNAL_MODE",
    "USER_VERSION",
    "APPLICATION_ID",
    "ENCODING",
    "PAGE_SIZE",
    "AUTO_VACUUM",
    "MAX_PAGE_COUNT",
    "FOREIGN_KEYS",
    "SYNCHRONOUS",
    "CACHE_SIZE",
];

pub fn is_read_only(statement: &[Token]) -> bool {
    let inner = explained(statement).unwrap_or(statement);
    is_query(inner) || is_pragma(inner) || is_transaction_control(statement)
}

/// The statement after `EXPLAIN` or `EXPLAIN QUERY PLAN`.
pub fn explained<'t, 'a>(statement: &'t [Token<'a>]) -> Option<&'t [Token<'a>]> {
    after(statement, &["EXPLAIN", "QUERY", "PLAN"]).or_else(|| after(statement, &["EXPLAIN"]))
}

fn is_query(statement: &[Token]) -> bool {
    matches!(statement, [first, _, ..] if first.is_one_of(&["SELECT", "WITH"]))
        && !statement.iter().any(|token| token.is_one_of(WRITE_WORDS))
        && !statement.iter().any(is_writing_pragma_table)
        && !called_names(statement).any(|name| FORBIDDEN_FUNCTIONS.contains(&name.as_str()))
}

/// `pragma_x` tables run `PRAGMA x`, and take their value from a hidden column too.
fn is_writing_pragma_table(token: &Token) -> bool {
    if !token.is_name() && token.kind != Kind::Text {
        return false;
    }
    token.folded().strip_prefix("PRAGMA_").is_some_and(|pragma| {
        pragma.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            && !PRAGMAS_WITH_ARGUMENT.contains(&pragma)
            && !INTROSPECTION_PRAGMAS.contains(&pragma)
    })
}

fn is_pragma(statement: &[Token]) -> bool {
    let named = |name: &Token, lists: &[&[&str]]| lists.iter().any(|list| name.is_one_of(list));
    match after(statement, &["PRAGMA"]) {
        Some([name]) => named(name, &[INTROSPECTION_PRAGMAS, SETTABLE_PRAGMAS]),
        Some([name, open, argument, close]) => {
            named(name, &[PRAGMAS_WITH_ARGUMENT])
                && open.is_symbol("(")
                && (argument.is_name() || matches!(argument.kind, Kind::Text | Kind::Number))
                && close.is_symbol(")")
        }
        _ => false,
    }
}

fn is_transaction_control(statement: &[Token]) -> bool {
    matches_any(
        statement,
        &[
            &["BEGIN"],
            &["BEGIN", "TRANSACTION"],
            &["BEGIN", "DEFERRED"],
            &["BEGIN", "DEFERRED", "TRANSACTION"],
            &["COMMIT"],
            &["COMMIT", "TRANSACTION"],
            &["ROLLBACK"],
            &["ROLLBACK", "TRANSACTION"],
        ],
        |rest| matches!(rest, []),
    ) || matches_any(
        statement,
        &[
            &["SAVEPOINT"],
            &["RELEASE"],
            &["RELEASE", "SAVEPOINT"],
            &["ROLLBACK", "TO"],
            &["ROLLBACK", "TO", "SAVEPOINT"],
            &["ROLLBACK", "TRANSACTION", "TO"],
            &["ROLLBACK", "TRANSACTION", "TO", "SAVEPOINT"],
        ],
        |rest| matches!(rest, [name] if name.is_name()),
    )
}
