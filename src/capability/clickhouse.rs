//! `ClickHouse` rules.

mod functions;

use functions::{AGGREGATE_FUNCTIONS, COMBINATORS, FUNCTIONS};

use super::refusal::{
    in_double_quotes, judge, refuse_words, require_more_than_one_word, Statement, Verdict,
};
use super::token::{after, lex, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token};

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

/// The only functions allowed as a table. Each reads tables, views or numbers.
///
/// `cluster` and `clusterAllReplicas` reach only the clusters in the server's configuration. Those
/// that take a table's structure as text are missing: it can hold any expression as a default.
const TABLE_FUNCTIONS: &str = "\
    cluster clusterAllReplicas generateSeries generate_series merge mergeTreeIndex \
    mergeTreeProjection numbers numbers_mt view";

/// These evaluate the parameters of the aggregate function that their first argument names.
const TAKE_AN_AGGREGATE: &str = "arrayReduce arrayReduceInRanges initializeAggregation";

/// Words that a parenthesis may follow without a function being called.
const KEYWORDS: &str = "\
    ALL AND ANY APPLY AS BETWEEN BY CASE COLUMNS CUBE DESC DESCRIBE DISTINCT DIV ELSE EXCEPT \
    FILTER FROM HAVING ILIKE IN INTERPOLATE INTERSECT INTERVAL JOIN LIKE LIMIT MOD NOT OFFSET ON \
    OR OVER PREWHERE QUALIFY REGEXP REPLACE ROLLUP SELECT SETS STALENESS STEP STRICT TABLE THEN TO \
    TOP UNION USING WHEN WHERE WITH";

/// The last word of each type name, which arguments may follow.
const TYPES: &str = "\
    AGGREGATEFUNCTION ARRAY BFLOAT16 BIGINT BINARY BIT BLOB BOOL BOOLEAN BYTE BYTEA CLOB DATE \
    DATE32 DATETIME DATETIME32 DATETIME64 DEC DECIMAL DECIMAL128 DECIMAL256 DECIMAL32 DECIMAL64 \
    DOUBLE PRECISION DYNAMIC ENUM ENUM16 ENUM8 FIXED FIXEDSTRING FLOAT FLOAT32 FLOAT64 GEOMETRY \
    INET4 INET6 INT INT1 INT128 INT16 INT256 INT32 INT64 INT8 INTEGER INTERVALDAY INTERVALHOUR \
    INTERVALMICROSECOND INTERVALMILLISECOND INTERVALMINUTE INTERVALMONTH INTERVALNANOSECOND \
    INTERVALQUARTER INTERVALSECOND INTERVALWEEK INTERVALYEAR IPV4 IPV6 JSON LINESTRING LONGBLOB \
    LONGTEXT LOWCARDINALITY MAP MEDIUMBLOB MEDIUMINT MEDIUMTEXT MULTILINESTRING MULTIPOLYGON CHAR \
    VARYING CHARACTER NCHAR OBJECT NESTED NOTHING NULLABLE NUMERIC NVARCHAR POINT POLYGON REAL \
    RING SET SIGNED SIMPLEAGGREGATEFUNCTION SINGLE SMALLINT UNSIGNED STRING TEXT TIME TIME64 \
    TIMESTAMP TINYBLOB TINYINT TINYTEXT TUPLE UINT128 UINT16 UINT256 UINT32 UINT64 UINT8 UUID \
    VARBINARY VARCHAR VARCHAR2 VARIANT YEAR";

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

/// A `{name:Type}` placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    pub name: String,
    pub data_type: String,
}

/// The words that may start a statement.
pub const STATEMENTS: &[Statement] = &[
    ("SELECT", check_read),
    ("WITH", check_read),
    ("EXPLAIN", check_explain),
    ("SHOW", check_read),
    ("DESCRIBE", check_read),
    ("DESC", check_read),
    ("EXISTS", check_read),
];

const QUERIES: &[Statement] = &[("SELECT", check_read), ("WITH", check_read)];

fn check_read(statement: &[Token]) -> Verdict {
    require_more_than_one_word(statement)?;
    refuse_words(statement, WRITE_WORDS, &[], in_double_quotes)?;
    refuse_clauses(statement)?;
    match unreviewed_call(statement) {
        None => Ok(()),
        Some(call) if call.is_name() => Err(format!(
            "the function '{}' is not on the list of functions that only read, or not with this \
             first argument",
            call.text
        )),
        Some(_) => Err("it calls something that is not a plain function name".to_string()),
    }
}

/// The kind and the settings of `EXPLAIN` are judged with the statement after them.
fn check_explain(statement: &[Token]) -> Verdict {
    let explained = explained(statement).unwrap_or_default();
    judge(explained, QUERIES, "the statement after EXPLAIN")?;
    check_read(statement)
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

/// `SETTINGS` could lift limits, `FORMAT` changes the answer, and `PARALLEL WITH` adds a statement.
fn refuse_clauses(statement: &[Token]) -> Verdict {
    for (index, token) in statement.iter().enumerate() {
        let rest = statement.get(index + 1..).unwrap_or_default();
        let names_a_setting_or_format = match rest {
            [name, equals, ..] if equals.is_symbol("=") => name.is_name(),
            [name, ..] => name.is_name() && !name.is_one_of(WORDS_AFTER_A_NAME),
            [] => false,
        };
        if names_a_setting_or_format && token.is_one_of(&["SETTINGS", "FORMAT"]) {
            return Err(format!(
                "it has a {} clause, which could lift limits or change the output; leave it out, \
                 or if it is meant as a name, quote it as {}",
                token.text.to_uppercase(),
                in_double_quotes(token.text)
            ));
        }
        if token.is_word("PARALLEL") && after(rest, &["WITH"]).is_some() {
            return Err("PARALLEL WITH adds a second statement".to_string());
        }
    }
    Ok(())
}

/// Every name before a parenthesis or after `APPLY` must be in a list, wherever it stands: no
/// guess is needed about where a table, a function or an alias is expected. This is the first
/// that is not.
fn unreviewed_call<'t, 'a>(statement: &'t [Token<'a>]) -> Option<&'t Token<'a>> {
    statement.iter().enumerate().find_map(|(index, token)| {
        let rest = statement.get(index + 1..).unwrap_or_default();
        if token.is_word("APPLY") && !rest.is_empty() && !applies_a_reviewed_function(rest) {
            return rest.iter().find(|token| !token.is_symbol("("));
        }
        let [open, arguments @ ..] = rest else { return None };
        if !open.is_symbol("(") {
            return None;
        }
        let name = token.folded();
        let is_reviewed = match token.kind {
            Kind::Word if lists(KEYWORDS, &name) || lists(TYPES, &name) => true,
            Kind::Word | Kind::QuotedName => {
                is_function(&name)
                    || lists(TABLE_FUNCTIONS, &name)
                    || takes_a_reviewed_text(&name, arguments)
            }
            Kind::Text => false,
            _ => !token.is_symbol("}"),
        };
        (!is_reviewed).then_some(token)
    })
}

/// `* APPLY f`, `* APPLY(f(0.5), 'prefix')` and `* APPLY(x -> f(x))`, whose `f(x)` is a call like
/// any other. Before a comma or `)`, `apply` is a name.
fn applies_a_reviewed_function(rest: &[Token]) -> bool {
    let rest = match rest {
        [open, rest @ ..] if open.is_symbol("(") => rest,
        _ => rest,
    };
    match rest {
        [_, dash, arrow, ..] if dash.is_symbol("-") && arrow.is_symbol(">") => true,
        [open, _, close, dash, arrow, ..]
            if open.is_symbol("(")
                && close.is_symbol(")")
                && dash.is_symbol("-")
                && arrow.is_symbol(">") =>
        {
            true
        }
        [name, ..] => {
            name.is_name() && is_function(&name.folded())
                || name.is_symbol(",")
                || name.is_symbol(")")
        }
        [] => false,
    }
}

fn lists(names: &str, name: &str) -> bool {
    names.split_ascii_whitespace().any(|known| known.eq_ignore_ascii_case(name))
}

fn is_function(name: &str) -> bool {
    lists(FUNCTIONS, name) || {
        let mut base = name.to_string();
        while !lists(AGGREGATE_FUNCTIONS, &base) {
            let shorter = COMBINATORS
                .split_ascii_whitespace()
                .find_map(|suffix| base.strip_suffix(&suffix.to_uppercase()));
            let Some(shorter) = shorter else { return false };
            base = shorter.to_string();
        }
        true
    }
}

/// `format` is also a table function whose second argument is a structure, but no format has a
/// brace in its name. An aggregate function without parameters has nothing to evaluate.
fn takes_a_reviewed_text(name: &str, arguments: &[Token]) -> bool {
    let [text, comma, ..] = arguments else { return false };
    let is_plain = |text: &str| text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    text.kind == Kind::Text
        && comma.is_symbol(",")
        && (name == "FORMAT" && text.text.contains('{')
            || lists(TAKE_AN_AGGREGATE, name) && is_plain(text.text.trim_matches('\'')))
}

/// The distinct placeholders, in the order in which their names first appear. A name with two types
/// is there twice.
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
        let placeholder = data_type.map(|data_type| Placeholder {
            name: name.text.to_string(),
            data_type: data_type.trim().to_string(),
        });
        found.extend(placeholder.filter(|placeholder| !found.contains(placeholder)));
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
