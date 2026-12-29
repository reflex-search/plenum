//! `MySQL` rules.

use super::refusal::{
    judge, refuse_functions, refuse_row_locks, refuse_words, require_known_form,
    require_more_than_one_word, Statement, Verdict,
};
use super::token::{
    after, called_names, matches_any, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token,
};

/// Every reading that `ANSI_QUOTES` and `NO_BACKSLASH_ESCAPES` can select.
pub const DIALECTS: &[Dialect] = &[
    DEFAULT,
    Dialect { double_quotes: DoubleQuotes::Name, ..DEFAULT },
    Dialect { backslash_text: false, double_quotes: DoubleQuotes::Name, ..DEFAULT },
];

const DEFAULT: Dialect = Dialect {
    backslash_text: true,
    double_quotes: DoubleQuotes::BackslashText,
    name_quotes: b"`",
    sigils: Sigils::Plain,
    comments: Comments::MySql,
    digit_led_names: true,
};

/// Reserved words, so an unquoted one is never a column name.
const WRITE_WORDS: &[&str] = &[
    "INSERT", "UPDATE", "DELETE", "REPLACE", "DROP", "ALTER", "CREATE", "GRANT", "REVOKE",
    "RENAME", "LOAD", "LOCK", "UNLOCK", "CALL", "INTO",
];

/// Functions that lock, or change server state although the session is read-only.
const FORBIDDEN_FUNCTIONS: &[&str] = &[
    "FLUSH_REWRITE_RULES",
    "GET_LOCK",
    "LOAD_REWRITE_RULES",
    "MYSQL_FIREWALL_FLUSH_STATUS",
    "RELEASE_ALL_LOCKS",
    "RELEASE_LOCK",
    "SET_FIREWALL_GROUP_MODE",
    "SET_FIREWALL_MODE",
];

const FORBIDDEN_FUNCTION_FAMILIES: &[&str] = &[
    "ASYNCHRONOUS_CONNECTION_FAILOVER_",
    "AUDIT_LOG_",
    "GROUP_REPLICATION_",
    "KEYRING_KEY_",
    "SERVICE_",
    "SYS_EVAL",
    "SYS_EXEC",
    "SYS_SET",
    "VERSION_TOKENS_",
];

const ROW_LOCKS: &[&[&str]] =
    &[&["FOR", "UPDATE"], &["FOR", "SHARE"], &["LOCK", "IN", "SHARE", "MODE"]];

/// The words that may start a statement.
pub const STATEMENTS: &[Statement] = &[
    ("SELECT", check_query),
    ("WITH", check_query),
    ("EXPLAIN", check_explain),
    ("SHOW", check_show),
    ("DESCRIBE", check_describe),
    ("DESC", check_describe),
    ("BEGIN", check_transaction_control),
    ("START", check_transaction_control),
    ("COMMIT", check_transaction_control),
    ("ROLLBACK", check_transaction_control),
    ("SAVEPOINT", check_transaction_control),
    ("RELEASE", check_transaction_control),
];

const QUERIES: &[Statement] = &[("SELECT", check_query), ("WITH", check_query)];

fn check_explain(statement: &[Token]) -> Verdict {
    judge(explained(statement).unwrap_or_default(), QUERIES, "the statement after EXPLAIN")
}

/// The statement after `EXPLAIN` and its options.
pub fn explained<'t, 'a>(statement: &'t [Token<'a>]) -> Option<&'t [Token<'a>]> {
    after(statement, &["EXPLAIN"]).map(without_explain_options)
}

fn without_explain_options<'t, 'a>(mut rest: &'t [Token<'a>]) -> &'t [Token<'a>] {
    loop {
        rest = match rest {
            [option, tail @ ..] if option.is_one_of(&["ANALYZE", "EXTENDED", "PARTITIONS"]) => tail,
            [format, equals, _, tail @ ..] if format.is_word("FORMAT") && equals.is_symbol("=") => {
                tail
            }
            _ => return rest,
        };
    }
}

fn check_query(statement: &[Token]) -> Verdict {
    require_more_than_one_word(statement)?;
    refuse_row_locks(statement, ROW_LOCKS)?;
    refuse_write_words(statement)?;
    check_functions(statement)
}

fn check_show(statement: &[Token]) -> Verdict {
    require_more_than_one_word(statement)?;
    refuse_words(statement, &["INTO"], &[], in_backquotes)?;
    check_functions(statement)
}

fn check_describe(statement: &[Token]) -> Verdict {
    require_more_than_one_word(statement)?;
    let described = statement.get(1..).unwrap_or_default();
    let has_only_names = described
        .iter()
        .all(|token| token.is_name() || token.kind == Kind::Text || token.is_symbol("."));
    if has_only_names {
        return refuse_write_words(described);
    }
    judge(
        without_explain_options(described),
        QUERIES,
        "what follows DESCRIBE is not just a name, and it",
    )
}

fn refuse_write_words(statement: &[Token]) -> Verdict {
    refuse_words(statement, WRITE_WORDS, &["REPLACE", "INSERT"], in_backquotes)
}

fn in_backquotes(name: &str) -> String {
    format!("`{name}`")
}

/// Refuses non-ASCII names too: the server folds some of them to ASCII ones.
fn check_functions(statement: &[Token]) -> Verdict {
    refuse_functions(statement, |name| {
        FORBIDDEN_FUNCTIONS.contains(&name)
            || FORBIDDEN_FUNCTION_FAMILIES.iter().any(|family| name.starts_with(family))
    })?;
    called_names(statement).find(|name| !name.is_ascii()).map_or(Ok(()), |name| {
        Err(format!(
            "it calls the function {}, whose name MySQL may read as another one because it is \
             not plain ASCII",
            name.to_lowercase()
        ))
    })
}

fn check_transaction_control(statement: &[Token]) -> Verdict {
    require_known_form(statement, is_transaction_control(statement))
}

fn is_transaction_control(statement: &[Token]) -> bool {
    matches_any(statement, &[&["BEGIN"], &["BEGIN", "WORK"]], |rest| matches!(rest, []))
        || matches_any(statement, &[&["START", "TRANSACTION"]], |rest| {
            rest.iter().all(|token| {
                token.is_one_of(&["WITH", "CONSISTENT", "SNAPSHOT", "READ", "ONLY"])
                    || token.is_symbol(",")
            })
        })
        || matches_any(statement, &[&["COMMIT"], &["ROLLBACK"]], |rest| {
            rest.iter().all(|token| token.is_one_of(&["WORK", "AND", "NO", "CHAIN", "RELEASE"]))
        })
        || matches_any(
            statement,
            &[
                &["SAVEPOINT"],
                &["RELEASE", "SAVEPOINT"],
                &["ROLLBACK", "TO"],
                &["ROLLBACK", "TO", "SAVEPOINT"],
                &["ROLLBACK", "WORK", "TO"],
                &["ROLLBACK", "WORK", "TO", "SAVEPOINT"],
            ],
            |rest| matches!(rest, [name] if name.is_name()),
        )
}
