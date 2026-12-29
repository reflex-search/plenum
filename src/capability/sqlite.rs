//! `SQLite` rules.

use super::refusal::{
    in_double_quotes, judge, refuse_functions, refuse_words, refused_pragma, require_known_form,
    require_more_than_one_word, Statement, Verdict,
};
use super::token::{after, matches_any, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token};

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

/// The words that may start a statement.
pub const STATEMENTS: &[Statement] = &[
    ("SELECT", check_query),
    ("WITH", check_query),
    ("EXPLAIN", check_explain),
    ("PRAGMA", check_pragma),
    ("BEGIN", check_transaction_control),
    ("COMMIT", check_transaction_control),
    ("ROLLBACK", check_transaction_control),
    ("SAVEPOINT", check_transaction_control),
    ("RELEASE", check_transaction_control),
];

const EXPLAINABLE: &[Statement] =
    &[("SELECT", check_query), ("WITH", check_query), ("PRAGMA", check_pragma)];

fn check_explain(statement: &[Token]) -> Verdict {
    judge(explained(statement).unwrap_or_default(), EXPLAINABLE, "the statement after EXPLAIN")
}

/// The statement after `EXPLAIN` or `EXPLAIN QUERY PLAN`.
pub fn explained<'t, 'a>(statement: &'t [Token<'a>]) -> Option<&'t [Token<'a>]> {
    after(statement, &["EXPLAIN", "QUERY", "PLAN"]).or_else(|| after(statement, &["EXPLAIN"]))
}

fn check_query(statement: &[Token]) -> Verdict {
    require_more_than_one_word(statement)?;
    refuse_words(statement, WRITE_WORDS, &[], in_double_quotes)?;
    if let Some(table) = statement.iter().find(|token| is_writing_pragma_table(token)) {
        return Err(format!(
            "{} is not on the list of pragma tables that only read",
            table.folded().to_lowercase()
        ));
    }
    refuse_functions(statement, |name| FORBIDDEN_FUNCTIONS.contains(&name))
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

fn check_pragma(statement: &[Token]) -> Verdict {
    let [_, name, rest @ ..] = statement else { return require_more_than_one_word(statement) };
    let bare = name.is_one_of(INTROSPECTION_PRAGMAS) || name.is_one_of(SETTABLE_PRAGMAS);
    let with_argument = name.is_one_of(PRAGMAS_WITH_ARGUMENT);
    let is_read = match rest {
        [] => bare,
        [open, argument, close] => {
            with_argument
                && open.is_symbol("(")
                && (argument.is_name() || matches!(argument.kind, Kind::Text | Kind::Number))
                && close.is_symbol(")")
        }
        _ => false,
    };
    if is_read {
        return Ok(());
    }
    if rest.first().is_some_and(|token| token.is_symbol(".")) {
        return Err("PRAGMA takes no schema name here; leave it out".to_string());
    }
    Err(refused_pragma(name, bare, with_argument))
}

fn check_transaction_control(statement: &[Token]) -> Verdict {
    require_known_form(statement, is_transaction_control(statement))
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
