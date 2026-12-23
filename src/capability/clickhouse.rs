//! `ClickHouse` rules.

use super::token::{
    after, called_names, lex, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token,
};

pub const DIALECTS: &[Dialect] = &[DIALECT];

const DIALECT: Dialect = Dialect {
    backslash_text: true,
    double_quotes: DoubleQuotes::PlainName,
    name_quotes: b"`",
    sigils: Sigils::ClickHouse,
    comments: Comments::ClickHouse,
    digit_led_names: true,
};

const WRITE_WORDS: &[&str] = &["INSERT", "UPDATE", "DELETE", "INTO"];

/// The only functions allowed as a table, all of them read-only by the server's own account.
///
/// `cluster` and `clusterAllReplicas` reach only the clusters in the server's configuration.
const TABLE_FUNCTIONS: &[&str] = &[
    "CLUSTER",
    "CLUSTERALLREPLICAS",
    "FUZZJSON",
    "FUZZQUERY",
    "GENERATERANDOM",
    "GENERATESERIES",
    "GENERATE_SERIES",
    "MERGE",
    "MERGETREEINDEX",
    "MERGETREEPROJECTION",
    "NULL",
    "NUMBERS",
    "NUMBERS_MT",
    "VALUES",
    "VIEW",
    "VIEWIFPERMITTED",
];

/// Refused wherever they are called, also inside an allowed table function.
///
/// They reach a file, a program or another server that the statement names, or they wait,
/// write to the log or Keeper, or read the request's own headers, which hold the password.
const FORBIDDEN_FUNCTIONS: &[&str] = &[
    "ARROWFLIGHT",
    "CATBOOSTEVALUATE",
    "COSN",
    "EXECUTABLE",
    "FILE",
    "FILECLUSTER",
    "GCS",
    "GCSCLUSTER",
    "GENERATESERIALID",
    "GETCLIENTHTTPHEADER",
    "HASCOLUMNINTABLE",
    "HIVE",
    "ICEBERG",
    "ICEBERGAZURE",
    "ICEBERGAZURECLUSTER",
    "ICEBERGHDFS",
    "ICEBERGHDFSCLUSTER",
    "ICEBERGLOCAL",
    "ICEBERGLOCALCLUSTER",
    "ICEBERGS3",
    "ICEBERGS3CLUSTER",
    "INPUT",
    "JDBC",
    "LOGTRACE",
    "MONGODB",
    "MYSQL",
    "ODBC",
    "OSS",
    "POSTGRESQL",
    "REDIS",
    "REMOTE",
    "REMOTESECURE",
    "S3",
    "S3CLUSTER",
    "SLEEP",
    "SLEEPEACHROW",
    "SQLITE",
    "URL",
    "URLCLUSTER",
    "YTSAURUS",
];

/// `AI` functions send their arguments to an outside provider.
const FORBIDDEN_FUNCTION_FAMILIES: &[&str] =
    &["AI", "AZUREBLOBSTORAGE", "DELTALAKE", "HDFS", "HUDI", "PAIMON"];

const EXPLAIN_KINDS: &[&[&str]] =
    &[&["AST"], &["SYNTAX"], &["QUERY", "TREE"], &["PIPELINE"], &["PLAN"], &["ESTIMATE"]];

/// Words that follow a column or table called `settings` or `format`, and never name a setting's
/// value or an output format.
const WORDS_AFTER_A_NAME: &[&str] = &[
    "AND",
    "ANTI",
    "ANY",
    "ARRAY",
    "AS",
    "ASC",
    "ASOF",
    "BETWEEN",
    "CROSS",
    "DESC",
    "DIV",
    "ELSE",
    "END",
    "EXCEPT",
    "FINAL",
    "FROM",
    "FULL",
    "GLOBAL",
    "GROUP",
    "HAVING",
    "ILIKE",
    "IN",
    "INNER",
    "INTERSECT",
    "IS",
    "JOIN",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MOD",
    "NOT",
    "NULLS",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "PREWHERE",
    "QUALIFY",
    "RIGHT",
    "SEMI",
    "THEN",
    "UNION",
    "USING",
    "WHEN",
    "WHERE",
    "WITH",
];

const WORDS_AFTER_THE_TABLES: &[&str] = &[
    "SELECT",
    "PREWHERE",
    "WHERE",
    "GROUP",
    "HAVING",
    "WINDOW",
    "QUALIFY",
    "ORDER",
    "LIMIT",
    "OFFSET",
    "UNION",
    "EXCEPT",
    "INTERSECT",
];

/// A `{name:Type}` placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    pub name: String,
    pub data_type: String,
}

pub fn is_read_only(statement: &[Token]) -> bool {
    let reads = explained(statement).map_or_else(
        || is_select(statement) || is_show(statement) || is_description(statement),
        is_select,
    );
    reads
        && !statement.iter().any(|token| token.is_one_of(WRITE_WORDS))
        && !has_output_or_settings_clause(statement)
        && !called_names(statement).any(|name| is_forbidden_function(&name))
        && !reads_from_an_unknown_function(statement)
}

/// The statement after `EXPLAIN`, its kind and its settings.
pub fn explained<'t, 'a>(statement: &'t [Token<'a>]) -> Option<&'t [Token<'a>]> {
    let rest = after(statement, &["EXPLAIN"])?;
    let mut rest = EXPLAIN_KINDS.iter().find_map(|kind| after(rest, kind)).unwrap_or(rest);
    while let [name, equals, _, tail @ ..] = rest {
        if !name.is_name() || !equals.is_symbol("=") {
            break;
        }
        rest = match tail {
            [comma, tail @ ..] if comma.is_symbol(",") => tail,
            _ => tail,
        };
    }
    Some(rest)
}

fn is_select(statement: &[Token]) -> bool {
    matches!(statement, [first, _, ..] if first.is_one_of(&["SELECT", "WITH"]))
}

fn is_show(statement: &[Token]) -> bool {
    matches!(statement, [first, _, ..] if first.is_word("SHOW"))
}

fn is_description(statement: &[Token]) -> bool {
    matches!(statement, [first, _, ..] if first.is_one_of(&["DESCRIBE", "DESC", "EXISTS"]))
}

/// `SETTINGS` could lift limits, `FORMAT` changes the answer, and `PARALLEL WITH` adds a statement.
fn has_output_or_settings_clause(statement: &[Token]) -> bool {
    statement.iter().enumerate().any(|(index, token)| {
        let rest = statement.get(index + 1..).unwrap_or_default();
        let names_a_setting_or_format = match rest {
            [name, equals, ..] if equals.is_symbol("=") => name.is_name(),
            [name, ..] => name.is_name() && !name.is_one_of(WORDS_AFTER_A_NAME),
            [] => false,
        };
        names_a_setting_or_format && token.is_one_of(&["SETTINGS", "FORMAT"])
            || token.is_word("PARALLEL") && after(rest, &["WITH"]).is_some()
    })
}

fn is_forbidden_function(name: &str) -> bool {
    FORBIDDEN_FUNCTIONS.contains(&name)
        || FORBIDDEN_FUNCTION_FAMILIES.iter().any(|family| name.starts_with(family))
}

/// What is known about the innermost open parenthesis.
#[derive(Clone, Copy, Default)]
struct Group {
    is_query: bool,
    lists_tables: bool,
}

/// Whether a function stands where a table is expected without being one of [`TABLE_FUNCTIONS`].
fn reads_from_an_unknown_function(statement: &[Token]) -> bool {
    let mut outer: Vec<Group> = Vec::new();
    let mut group = Group { is_query: true, lists_tables: false };
    let mut expects_table = false;
    for (index, token) in statement.iter().enumerate() {
        let (before, rest) = statement.split_at(index);
        let called = matches!(rest, [_, open, ..] if open.is_symbol("("));
        if expects_table
            && called
            && token.is_name()
            && !TABLE_FUNCTIONS.contains(&token.folded().as_str())
        {
            return true;
        }
        expects_table = false;
        if token.is_symbol("(") {
            outer.push(group);
            group = Group::default();
        } else if token.is_symbol(")") {
            group = outer.pop().unwrap_or(group);
        } else if token.is_symbol(",") {
            expects_table = group.lists_tables;
        }
        if matches!(before, [.., last] if last.is_word("AS") || last.is_symbol(".")) {
            continue;
        }
        if token.is_one_of(WORDS_AFTER_THE_TABLES) {
            group.is_query |= token.is_word("SELECT");
            group.lists_tables = false;
        } else if token.is_word("FROM") && !is_from_of_an_expression(before) {
            group.is_query |= matches!(before, [.., last] if last.is_symbol("("));
            group.lists_tables = group.is_query;
            expects_table = group.is_query;
        } else if token.is_word("JOIN") {
            group.lists_tables =
                !ends_with(before, &["ARRAY"]) || ends_with(before, &["AS", "ARRAY"]);
            expects_table = group.lists_tables;
        } else if index == 0 && token.is_one_of(&["DESCRIBE", "DESC"]) || token.is_word("TABLE") {
            expects_table = true;
        }
    }
    false
}

/// `IS DISTINCT FROM x` and `WITH FILL FROM x` compare or count, they name no table.
fn is_from_of_an_expression(before: &[Token]) -> bool {
    let words = [["IS", "DISTINCT"], ["NOT", "DISTINCT"], ["WITH", "FILL"]];
    words.iter().any(|words| ends_with(before, words))
}

fn ends_with(tokens: &[Token], words: &[&str]) -> bool {
    let start = tokens.len().saturating_sub(words.len());
    tokens.get(start..).is_some_and(|tail| matches!(after(tail, words), Some([])))
}

/// The distinct placeholders, in the order in which their names first appear.
pub fn placeholders(sql: &str) -> Vec<Placeholder> {
    let tokens = significant(sql);
    let mut found: Vec<Placeholder> = Vec::new();
    for (index, window) in tokens.windows(3).enumerate() {
        let [open, name, colon] = window else { continue };
        if !open.is_symbol("{") || name.kind != Kind::Word || !colon.is_symbol(":") {
            continue;
        }
        let close = tokens.iter().skip(index).find(|token| token.is_symbol("}"));
        let data_type = close.and_then(|close| sql.get(colon.start + 1..close.start));
        if let Some(data_type) = data_type.filter(|_| found.iter().all(|p| p.name != name.text)) {
            found.push(Placeholder {
                name: name.text.to_string(),
                data_type: data_type.trim().to_string(),
            });
        }
    }
    found
}

pub fn asks_for_totals(sql: &str) -> bool {
    significant(sql).windows(2).any(|window| after(window, &["WITH", "TOTALS"]).is_some())
}

fn significant(sql: &str) -> Vec<Token<'_>> {
    let mut tokens = lex(sql, &DIALECT).unwrap_or_default();
    tokens.retain(|token| !matches!(token.kind, Kind::Space | Kind::Comment));
    tokens
}
