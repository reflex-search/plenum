//! `MySQL` rules.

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

pub fn is_read_only(statement: &[Token]) -> bool {
    if let Some(inner) = explained(statement) {
        return is_query(inner);
    }
    is_query(statement)
        || is_show(statement)
        || is_describe(statement)
        || is_transaction_control(statement)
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

fn is_query(statement: &[Token]) -> bool {
    matches!(statement, [first, _, ..] if first.is_one_of(&["SELECT", "WITH"]))
        && !has_write_word(statement)
        && !statement.windows(2).any(|window| after(window, &["FOR", "SHARE"]).is_some())
        && calls_only_reads(statement)
}

fn is_show(statement: &[Token]) -> bool {
    after(statement, &["SHOW"]).is_some_and(|rest| {
        !rest.is_empty()
            && !rest.iter().any(|token| token.is_word("INTO"))
            && calls_only_reads(rest)
    })
}

fn is_describe(statement: &[Token]) -> bool {
    let described = after(statement, &["DESCRIBE"]).or_else(|| after(statement, &["DESC"]));
    described.is_some_and(|rest| {
        is_query(without_explain_options(rest))
            || !rest.is_empty()
                && !has_write_word(rest)
                && rest.iter().all(|token| {
                    token.is_name() || token.kind == Kind::Text || token.is_symbol(".")
                })
    })
}

fn has_write_word(statement: &[Token]) -> bool {
    statement.iter().enumerate().any(|(index, token)| {
        let called = statement.get(index + 1).is_some_and(|next| next.is_symbol("("));
        token.is_one_of(WRITE_WORDS) && !(called && token.is_one_of(&["REPLACE", "INSERT"]))
    })
}

/// Refuses non-ASCII names too: the server folds some of them to ASCII ones.
fn calls_only_reads(statement: &[Token]) -> bool {
    called_names(statement).all(|name| {
        name.is_ascii()
            && !FORBIDDEN_FUNCTIONS.contains(&name.as_str())
            && !FORBIDDEN_FUNCTION_FAMILIES.iter().any(|family| name.starts_with(family))
    })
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
