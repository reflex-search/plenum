//! `PostgreSQL` rules.

use super::refusal::{
    judge, refuse_functions, refuse_row_locks, refuse_words, require_known_form,
    require_more_than_one_word, Statement, Verdict,
};
use super::token::{after, matches_any, Comments, Dialect, DoubleQuotes, Sigils, Token};

/// `standard_conforming_strings` on and off.
pub const DIALECTS: &[Dialect] = &[STANDARD, Dialect { backslash_text: true, ..STANDARD }];

const STANDARD: Dialect = Dialect {
    backslash_text: false,
    double_quotes: DoubleQuotes::Name,
    name_quotes: &[],
    sigils: Sigils::Postgres,
    comments: Comments::Standard,
    digit_led_names: false,
};

const WRITE_WORDS: &[&str] = &[
    "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "COPY", "TRUNCATE", "DROP", "ALTER",
    "CREATE", "GRANT", "REVOKE", "RENAME", "ATTACH", "DETACH", "LOAD", "VACUUM", "REINDEX", "LOCK",
    "UNLOCK", "CALL", "INTO",
];

/// Functions that change state although the session is read-only.
///
/// Covers core and the contrib extensions. Functions from elsewhere need a
/// database role that cannot write.
const SIDE_EFFECT_FUNCTIONS: &[&str] = &[
    "AUTOPREWARM_DUMP_NOW",
    "AUTOPREWARM_START_WORKER",
    "BRIN_DESUMMARIZE_RANGE",
    "BRIN_SUMMARIZE_NEW_VALUES",
    "BRIN_SUMMARIZE_RANGE",
    "CONNECTBY",
    "GIN_CLEAN_PENDING_LIST",
    "HEAP_FORCE_FREEZE",
    "HEAP_FORCE_KILL",
    "LO_CREAT",
    "LO_CREATE",
    "LO_EXPORT",
    "LO_FROM_BYTEA",
    "LO_IMPORT",
    "LO_PUT",
    "LO_TRUNCATE",
    "LO_TRUNCATE64",
    "LO_UNLINK",
    "LOWRITE",
    "NEXTVAL",
    "PG_CANCEL_BACKEND",
    "PG_CREATE_RESTORE_POINT",
    "PG_DROP_REPLICATION_SLOT",
    "PG_EXPORT_SNAPSHOT",
    "PG_EXTENSION_CONFIG_DUMP",
    "PG_IMPORT_SYSTEM_COLLATIONS",
    "PG_LOG_BACKEND_MEMORY_CONTEXTS",
    "PG_LOG_STANDBY_SNAPSHOT",
    "PG_LOGICAL_EMIT_MESSAGE",
    "PG_LOGICAL_SLOT_GET_BINARY_CHANGES",
    "PG_LOGICAL_SLOT_GET_CHANGES",
    "PG_NEXTOID",
    "PG_NOTIFY",
    "PG_PROMOTE",
    "PG_RELOAD_CONF",
    "PG_REPLICATION_SLOT_ADVANCE",
    "PG_ROTATE_LOGFILE",
    "PG_ROTATE_LOGFILE_OLD",
    "PG_START_BACKUP",
    "PG_STAT_FORCE_NEXT_FLUSH",
    "PG_STAT_STATEMENTS_RESET",
    "PG_STOP_BACKUP",
    "PG_STOP_MAKING_PINNED_OBJECTS",
    "PG_SWITCH_WAL",
    "PG_SWITCH_XLOG",
    "PG_SYNC_REPLICATION_SLOTS",
    "PG_TERMINATE_BACKEND",
    "PG_TRUNCATE_VISIBILITY_MAP",
    "PG_WAL_REPLAY_PAUSE",
    "PG_WAL_REPLAY_RESUME",
    "PG_XLOG_REPLAY_PAUSE",
    "PG_XLOG_REPLAY_RESUME",
    "SET_CONFIG",
    "SETVAL",
];

/// Functions that run SQL held in a string, which this check cannot see.
const HIDDEN_SQL_FUNCTIONS: &[&str] = &[
    "QUERY_TO_XML",
    "QUERY_TO_XML_AND_XMLSCHEMA",
    "QUERY_TO_XMLSCHEMA",
    "TS_REWRITE",
    "TS_STAT",
    "XPATH_TABLE",
];

const FORBIDDEN_FUNCTION_FAMILIES: &[&str] = &[
    "BINARY_UPGRADE_",
    "CROSSTAB",
    "DBLINK",
    "PG_ADVISORY_",
    "PG_BACKUP_",
    "PG_BUFFERCACHE_EVICT",
    "PG_CLEAR_",
    "PG_COPY_",
    "PG_CREATE_LOGICAL_",
    "PG_CREATE_PHYSICAL_",
    "PG_FILE_",
    "PG_REPLICATION_ORIGIN_",
    "PG_RESTORE_",
    "PG_STAT_RESET",
    "PG_TRY_ADVISORY_",
    "POSTGRES_FDW_DISCONNECT",
];

const ROW_LOCKS: &[&[&str]] = &[
    &["FOR", "UPDATE"],
    &["FOR", "NO", "KEY", "UPDATE"],
    &["FOR", "SHARE"],
    &["FOR", "KEY", "SHARE"],
];

const TRANSACTION_MODES: &[&str] = &[
    "WORK",
    "TRANSACTION",
    "ISOLATION",
    "LEVEL",
    "SERIALIZABLE",
    "REPEATABLE",
    "READ",
    "COMMITTED",
    "UNCOMMITTED",
    "ONLY",
    "NOT",
    "DEFERRABLE",
];

/// The words that may start a statement.
pub const STATEMENTS: &[Statement] = &[
    ("SELECT", check_query),
    ("WITH", check_query),
    ("EXPLAIN", check_explain),
    ("SHOW", check_show),
    ("BEGIN", check_transaction_control),
    ("START", check_transaction_control),
    ("COMMIT", check_transaction_control),
    ("ROLLBACK", check_transaction_control),
    ("SAVEPOINT", check_transaction_control),
    ("RELEASE", check_transaction_control),
];

const QUERIES: &[Statement] = &[("SELECT", check_query), ("WITH", check_query)];

fn check_explain(statement: &[Token]) -> Verdict {
    let explained = explained(statement).ok_or("the options of EXPLAIN do not end")?;
    judge(explained, QUERIES, "the statement after EXPLAIN")
}

/// The statement after `EXPLAIN` and its options.
pub fn explained<'t, 'a>(statement: &'t [Token<'a>]) -> Option<&'t [Token<'a>]> {
    let mut rest = after(statement, &["EXPLAIN"])?;
    if rest.first().is_some_and(|token| token.is_symbol("(")) {
        let close = rest.iter().position(|token| token.is_symbol(")"))?;
        return rest.get(close + 1..);
    }
    while let Some((option, tail)) = rest.split_first() {
        if !option.is_one_of(&["ANALYZE", "ANALYSE", "VERBOSE"]) {
            break;
        }
        rest = tail;
    }
    Some(rest)
}

fn check_query(statement: &[Token]) -> Verdict {
    require_more_than_one_word(statement)?;
    refuse_row_locks(statement, ROW_LOCKS)?;
    refuse_words(statement, WRITE_WORDS, &["REPLACE"], quoted)?;
    refuse_functions(statement, is_forbidden_function)
}

/// The server folds an unquoted name to lower case.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.to_lowercase())
}

/// The whole grammar of `SHOW`: a setting's name, of which `ALL` is one, or a phrase. It takes no
/// expression, so it cannot call anything.
fn check_show(statement: &[Token]) -> Verdict {
    let names_a_setting = matches_any(statement, &[&["SHOW"]], |rest| match rest {
        [name] => name.is_name(),
        [scope, dot, name] => scope.is_name() && dot.is_symbol(".") && name.is_name(),
        _ => false,
    });
    let is_phrase = matches_any(
        statement,
        &[
            &["SHOW", "TIME", "ZONE"],
            &["SHOW", "TRANSACTION", "ISOLATION", "LEVEL"],
            &["SHOW", "SESSION", "AUTHORIZATION"],
        ],
        |rest| rest.is_empty(),
    );
    if names_a_setting || is_phrase {
        return Ok(());
    }
    Err("SHOW reads only settings here: SHOW ALL, SHOW and one setting's name, SHOW TIME ZONE, \
         SHOW TRANSACTION ISOLATION LEVEL or SHOW SESSION AUTHORIZATION, with nothing after it"
        .to_string())
}

fn is_forbidden_function(name: &str) -> bool {
    SIDE_EFFECT_FUNCTIONS.contains(&name)
        || HIDDEN_SQL_FUNCTIONS.contains(&name)
        || FORBIDDEN_FUNCTION_FAMILIES.iter().any(|family| name.starts_with(family))
}

fn check_transaction_control(statement: &[Token]) -> Verdict {
    require_known_form(statement, is_transaction_control(statement))
}

fn is_transaction_control(statement: &[Token]) -> bool {
    matches_any(statement, &[&["BEGIN"], &["START", "TRANSACTION"]], |rest| {
        rest.iter().all(|token| token.is_one_of(TRANSACTION_MODES) || token.is_symbol(","))
    }) || matches_any(statement, &[&["COMMIT"], &["ROLLBACK"]], |rest| {
        rest.iter().all(|token| token.is_one_of(&["WORK", "TRANSACTION", "AND", "NO", "CHAIN"]))
    }) || matches_any(
        statement,
        &[
            &["SAVEPOINT"],
            &["RELEASE"],
            &["RELEASE", "SAVEPOINT"],
            &["ROLLBACK", "TO"],
            &["ROLLBACK", "TO", "SAVEPOINT"],
            &["ROLLBACK", "WORK", "TO"],
            &["ROLLBACK", "WORK", "TO", "SAVEPOINT"],
            &["ROLLBACK", "TRANSACTION", "TO"],
            &["ROLLBACK", "TRANSACTION", "TO", "SAVEPOINT"],
        ],
        |rest| matches!(rest, [name] if name.is_name()),
    )
}
