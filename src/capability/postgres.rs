//! `PostgreSQL` rules.

use super::token::{
    after, called_names, matches_any, Comments, Dialect, DoubleQuotes, Sigils, Token,
};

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

pub fn is_read_only(statement: &[Token]) -> bool {
    explained(statement)
        .map_or_else(|| is_query(statement) || is_transaction_control(statement), is_query)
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

fn is_query(statement: &[Token]) -> bool {
    matches!(statement, [first, _, ..] if first.is_one_of(&["SELECT", "WITH"]))
        && !has_write_word(statement)
        && !locks_rows(statement)
        && !called_names(statement).any(|name| is_forbidden_function(&name))
}

fn has_write_word(statement: &[Token]) -> bool {
    statement.iter().enumerate().any(|(index, token)| {
        let called = statement.get(index + 1).is_some_and(|next| next.is_symbol("("));
        token.is_one_of(WRITE_WORDS) && !(called && token.is_word("REPLACE"))
    })
}

fn locks_rows(statement: &[Token]) -> bool {
    statement.windows(3).any(|window| after(window, &["FOR", "KEY", "SHARE"]).is_some())
        || statement.windows(2).any(|window| after(window, &["FOR", "SHARE"]).is_some())
}

fn is_forbidden_function(name: &str) -> bool {
    SIDE_EFFECT_FUNCTIONS.contains(&name)
        || HIDDEN_SQL_FUNCTIONS.contains(&name)
        || FORBIDDEN_FUNCTION_FAMILIES.iter().any(|family| name.starts_with(family))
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
