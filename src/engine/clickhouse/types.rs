//! Type names, as the server writes them in a result's header and a user in a placeholder.

/// `Array(Nullable(String))` as `Array` and its arguments; a plain name has none.
pub(super) fn split_type(name: &str) -> (&str, Vec<&str>) {
    let name = name.trim();
    match name.split_once('(') {
        Some((head, rest)) => (head.trim(), split_list(rest.strip_suffix(')').unwrap_or(rest))),
        None => (name, Vec::new()),
    }
}

/// The parts between commas that are not inside parentheses or quotes.
pub(super) fn split_list(list: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0_usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, c) in list.char_indices() {
        if escaped {
            escaped = false;
        } else if quote.is_some() {
            escaped = c == '\\';
            quote = quote.filter(|open| *open != c);
        } else {
            match c {
                '\'' | '`' => quote = Some(c),
                '(' | '[' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    parts.push(list.get(start..index).unwrap_or_default().trim());
                    start = index + 1;
                }
                _ => {}
            }
        }
    }
    parts.push(list.get(start..).unwrap_or_default().trim());
    parts.retain(|part| !part.is_empty());
    parts
}

/// A tuple element such as `price Decimal(9, 2)` as its name and type.
pub(super) fn split_field(field: &str) -> (Option<String>, &str) {
    if let Some(rest) = field.strip_prefix('`') {
        let mut escaped = false;
        let close = rest.char_indices().find(|(_, c)| {
            let closes = *c == '`' && !escaped;
            escaped = *c == '\\' && !escaped;
            closes
        });
        if let Some((name, data_type)) = close.and_then(|(at, _)| rest.split_at_checked(at)) {
            let name = name.replace("\\`", "`").replace("\\\\", "\\");
            return (Some(name), data_type.trim_start_matches('`').trim());
        }
    }
    match field.split_once(' ') {
        Some((name, data_type)) if !name.contains('(') => {
            (Some(name.to_string()), data_type.trim())
        }
        _ => (None, field),
    }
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
}
