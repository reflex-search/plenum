//! Type names, as the server writes them in a result's header and a user in a placeholder.

/// `Array(Nullable(String))` as `Array` and its arguments; a plain name has none.
pub(super) fn split_type(name: &str) -> (&str, Vec<&str>) {
    let name = name.trim();
    match name.split_once('(') {
        Some((head, rest)) => (head.trim(), split_list(rest.strip_suffix(')').unwrap_or(rest))),
        None => (name, Vec::new()),
    }
}

/// Types with other names, which may be written in any case, unlike the server's own names in
/// [`CASE_SENSITIVE`].
const ALIASES: &[(&str, &[&str])] = &[
    ("Bool", &["BOOL", "BOOLEAN"]),
    ("Date", &["DATE"]),
    ("Date32", &["DATE32"]),
    ("DateTime", &["DATETIME", "TIMESTAMP"]),
    ("DateTime32", &["DATETIME32"]),
    ("DateTime64", &["DATETIME64"]),
    ("Decimal", &["DECIMAL", "DEC", "FIXED", "NUMERIC"]),
    ("Decimal32", &["DECIMAL32"]),
    ("Decimal64", &["DECIMAL64"]),
    ("Decimal128", &["DECIMAL128"]),
    ("Decimal256", &["DECIMAL256"]),
    ("Enum", &["ENUM"]),
    ("FixedString", &["BINARY"]),
    ("Float32", &["FLOAT", "REAL", "SINGLE"]),
    ("Float64", &["DOUBLE", "DOUBLE PRECISION"]),
    ("IPv4", &["INET4"]),
    ("IPv6", &["INET6"]),
    ("Int8", &["BYTE", "INT1", "INT1 SIGNED", "TINYINT", "TINYINT SIGNED"]),
    ("Int16", &["SMALLINT", "SMALLINT SIGNED"]),
    ("Int32", &["INT", "INTEGER", "MEDIUMINT"]),
    ("Int32", &["INT SIGNED", "INTEGER SIGNED", "MEDIUMINT SIGNED"]),
    ("Int64", &["BIGINT", "BIGINT SIGNED", "SIGNED"]),
    ("String", &["BLOB", "BYTEA", "CHAR", "CHARACTER", "CLOB", "LONGBLOB", "LONGTEXT"]),
    ("String", &["MEDIUMBLOB", "MEDIUMTEXT", "NCHAR", "NVARCHAR", "TEXT", "TINYBLOB"]),
    ("String", &["TINYTEXT", "VARBINARY", "VARCHAR", "VARCHAR2"]),
    ("Time", &["TIME"]),
    ("Time64", &["TIME64"]),
    ("UInt8", &["INT1 UNSIGNED", "TINYINT UNSIGNED"]),
    ("UInt16", &["SMALLINT UNSIGNED", "YEAR"]),
    ("UInt32", &["INT UNSIGNED", "INTEGER UNSIGNED", "MEDIUMINT UNSIGNED"]),
    ("UInt64", &["BIGINT UNSIGNED", "BIT", "SET", "UNSIGNED"]),
];

const CASE_SENSITIVE: &[&str] = &[
    "Array",
    "Enum16",
    "Enum8",
    "FixedString",
    "Float32",
    "Float64",
    "IPv4",
    "IPv6",
    "Identifier",
    "Int128",
    "Int16",
    "Int256",
    "Int32",
    "Int64",
    "Int8",
    "LowCardinality",
    "Map",
    "Nullable",
    "String",
    "Tuple",
    "UInt128",
    "UInt16",
    "UInt256",
    "UInt32",
    "UInt64",
    "UInt8",
    "UUID",
];

/// The server's own name for the type that `head` names, or `None` when a parameter cannot have
/// it. All `IntervalDay` and its like are `Interval`.
pub(super) fn canonical_name(head: &str) -> Option<&'static str> {
    const UNITS: &[&str] = &[
        "Nanosecond",
        "Microsecond",
        "Millisecond",
        "Second",
        "Minute",
        "Hour",
        "Day",
        "Week",
        "Month",
        "Quarter",
        "Year",
    ];
    if let Some(name) = CASE_SENSITIVE.iter().find(|name| **name == head) {
        return Some(name);
    }
    if head.strip_prefix("Interval").is_some_and(|unit| UNITS.contains(&unit)) {
        return Some("Interval");
    }
    let words = head.split_ascii_whitespace().collect::<Vec<_>>().join(" ").to_ascii_uppercase();
    ALIASES.iter().find(|(_, others)| others.contains(&words.as_str())).map(|(name, _)| *name)
}

/// The parts between commas that are not inside parentheses or quotes.
pub(super) fn split_list(list: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0_usize;
    for (index, c) in unquoted(list) {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(list.get(start..index).unwrap_or_default().trim());
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(list.get(start..).unwrap_or_default().trim());
    parts.retain(|part| !part.is_empty());
    parts
}

/// The characters outside quoted text and names, with their positions.
fn unquoted(text: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut quote = None;
    let mut escaped = false;
    text.char_indices().filter(move |(_, c)| {
        if escaped {
            escaped = false;
        } else if quote.is_some() {
            escaped = *c == '\\';
            quote = quote.filter(|open| open != c);
        } else if matches!(c, '\'' | '`') {
            quote = Some(*c);
        } else {
            return true;
        }
        false
    })
}

fn find_unquoted(text: &str, wanted: &str) -> Option<usize> {
    unquoted(text)
        .map(|(at, _)| at)
        .find(|at| text.get(*at..).is_some_and(|tail| tail.starts_with(wanted)))
}

/// The text of a quoted name or value, and what follows it. The server escapes with a backslash.
fn split_quoted(text: &str) -> Option<(String, &str)> {
    let quote = text.chars().next().filter(|c| matches!(c, '\'' | '`'))?;
    let mut plain = String::new();
    let mut chars = text.chars();
    chars.next();
    while let Some(c) = chars.next() {
        match c {
            _ if c == quote => return Some((plain, chars.as_str())),
            '\\' => plain.extend(chars.next().map(|escaped| match escaped {
                '0' => '\0',
                'b' => '\u{8}',
                'f' => '\u{c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                other => other,
            })),
            other => plain.push(other),
        }
    }
    None
}

/// The parts of a key or index: plain column names, or expressions such as `toDate(time)`.
pub(super) fn key_parts(key: &str) -> Vec<String> {
    let part = |part| match split_quoted(part) {
        Some((name, "")) => name,
        _ => part.to_string(),
    };
    split_list(key).into_iter().map(part).collect()
}

/// A tuple element such as `price Decimal(9, 2)` as its name and type.
pub(super) fn split_field(field: &str) -> (Option<String>, &str) {
    if let Some((name, data_type)) = split_quoted(field) {
        return (Some(name), data_type.trim());
    }
    match field.split_once(' ') {
        Some((name, data_type)) if !name.contains('(') => {
            (Some(name.to_string()), data_type.trim())
        }
        _ => (None, field),
    }
}

/// The names in an `Enum` type, also when it is nullable.
pub(super) fn enum_values(data_type: &str) -> Option<Vec<String>> {
    match split_type(data_type) {
        ("Nullable" | "LowCardinality", arguments) => enum_values(arguments.first()?),
        ("Enum8" | "Enum16", arguments) => {
            arguments.into_iter().map(|value| Some(split_quoted(value)?.0)).collect()
        }
        _ => None,
    }
}

/// What stands between the parentheses of a `CREATE TABLE` statement as the server writes it: the
/// columns, then `INDEX name ...`, `CONSTRAINT name ...` and others, each with a quoted name where
/// one is needed.
///
/// A user with only `SELECT` may read this statement, but not the server's own list of indexes.
pub(super) fn table_elements(create_table: &str) -> Vec<&str> {
    let query = find_unquoted(create_table, " AS ").unwrap_or(create_table.len());
    let open = find_unquoted(create_table, "(").filter(|open| *open < query);
    let body = open.and_then(|open| create_table.get(open + 1..)).unwrap_or_default();
    let mut depth = 0_usize;
    let end = unquoted(body).find(|(_, c)| {
        let closes = *c == ')' && depth == 0;
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        closes
    });
    split_list(end.and_then(|(end, _)| body.get(..end)).unwrap_or_default())
}

/// The name of a column that a statement can read. An `EPHEMERAL` one exists only while inserting.
pub(super) fn readable_column(element: &str) -> Option<String> {
    let (name, rest) = split_quoted(element)?;
    find_unquoted(rest, " EPHEMERAL").is_none().then_some(name)
}

/// The name and condition of a `CHECK` constraint. The server does not enforce an `ASSUME` one.
pub(super) fn check_constraint(element: &str) -> Option<(String, String)> {
    let (name, rest) = split_field(element.strip_prefix("CONSTRAINT ")?);
    Some((name?, rest.strip_prefix("CHECK ")?.to_string()))
}

/// The name and expression of a data-skipping index.
pub(super) fn index(element: &str) -> Option<(String, &str)> {
    let (name, rest) = split_field(element.strip_prefix("INDEX ")?);
    let expression = rest.get(..find_unquoted(rest, " TYPE ")?)?;
    let inner = expression.strip_prefix('(').and_then(|inner| inner.strip_suffix(')'));
    Some((name?, inner.unwrap_or(expression)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_splits_into_its_head_and_arguments() {
        for (name, head, arguments) in [
            ("UInt8", "UInt8", vec![]),
            ("DateTime64(3, 'Europe/Berlin')", "DateTime64", vec!["3", "'Europe/Berlin'"]),
            ("Map(String, Array(Tuple(a Int8, b Int8)))", "Map", {
                vec!["String", "Array(Tuple(a Int8, b Int8))"]
            }),
            (r"Enum8('a,\'(' = 1, 'b' = 2)", "Enum8", vec![r"'a,\'(' = 1", "'b' = 2"]),
            ("Tuple(`a,b` Int8, c Int8)", "Tuple", vec!["`a,b` Int8", "c Int8"]),
            ("Tuple()", "Tuple", vec![]),
        ] {
            assert_eq!(split_type(name), (head, arguments), "{name}");
        }
    }

    #[test]
    fn a_tuple_element_splits_into_its_name_and_type() {
        for (field, name, data_type) in [
            ("UInt8", None, "UInt8"),
            ("Decimal(9, 2)", None, "Decimal(9, 2)"),
            ("price Decimal(9, 2)", Some("price"), "Decimal(9, 2)"),
            (r"`a \`b` Int8", Some("a `b"), "Int8"),
        ] {
            assert_eq!(split_field(field), (name.map(String::from), data_type), "{field}");
        }
    }

    #[test]
    fn enum_values_are_the_names_without_their_numbers() {
        let names = |data_type| enum_values(data_type).unwrap_or_default().join("|");
        assert_eq!(names(r"Enum8('it\'s, (' = 1, 'b\\n = 2' = 2)"), r"it's, (|b\n = 2");
        assert_eq!(names("LowCardinality(Nullable(Enum16('a' = -1)))"), "a");
        assert_eq!(enum_values("Array(Enum8('a' = 1))"), None);
        assert_eq!(enum_values("String"), None);
    }

    #[test]
    fn only_a_whole_name_loses_its_quotes_in_a_key() {
        assert_eq!(key_parts(r"id, `we ird`, `a`+`b`"), ["id", "we ird", "`a`+`b`"]);
        assert_eq!(key_parts(""), Vec::<String>::new());
    }

    #[test]
    fn indexes_and_checks_are_found_among_the_columns() {
        let create = r"CREATE TABLE db.`t(` (`a` Int8, `INDEX x` Int8, `b'(` String COMMENT 'x\', CONSTRAINT y CHECK 1', INDEX i a TYPE minmax GRANULARITY 1, INDEX `j j` (a, lower(`b'(`)) TYPE set(100) GRANULARITY 1, CONSTRAINT pos CHECK (a > 0) AND (a IN (1, 2)), CONSTRAINT `we ird` CHECK `b'(` != 'z,)', CONSTRAINT asm ASSUME a < 5) ENGINE = MergeTree ORDER BY (a, INDEX)";
        let elements = table_elements(create);
        let checks: Vec<_> = elements.iter().filter_map(|e| check_constraint(e)).collect();
        assert_eq!(
            checks,
            [
                ("pos".to_string(), "(a > 0) AND (a IN (1, 2))".to_string()),
                ("we ird".to_string(), "`b'(` != 'z,)'".to_string()),
            ]
        );
        let indexes: Vec<_> = elements.iter().filter_map(|e| index(e)).collect();
        assert_eq!(indexes, [("i".to_string(), "a"), ("j j".to_string(), "a, lower(`b'(`)")]);
        assert_eq!(table_elements("CREATE VIEW db.v AS SELECT (`a`, 1)"), Vec::<&str>::new());
        let columns: Vec<_> = elements.iter().filter_map(|e| readable_column(e)).collect();
        assert_eq!(columns, ["a", "INDEX x", "b'("]);
        assert_eq!(readable_column("`e` UInt8 EPHEMERAL 5"), None);
        assert_eq!(readable_column("`e` String COMMENT ' EPHEMERAL'"), Some("e".to_string()));
    }
}
