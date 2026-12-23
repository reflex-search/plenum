//! Positional JSON values for the statement's `{name:Type}` placeholders.
//!
//! The server parses each value as the placeholder's type. It wraps numbers and dates that are out
//! of range and cuts digits that do not fit, all without an error, so those are refused here.

use serde_json::{Number, Value};

use super::types::{split_field, split_type};
use crate::capability::Placeholder;
use crate::error::{PlenumError, Result};

/// How the server reads a missing value that is not inside another one.
pub(super) const NULL: &str = "\\N";

/// The name and text of each parameter.
pub(super) fn bind(
    placeholders: &[Placeholder],
    values: &[Value],
) -> Result<Vec<(String, String)>> {
    if values.len() != placeholders.len() {
        return Err(PlenumError::invalid_input(format!(
            "The statement expects {} parameters, got {}",
            placeholders.len(),
            values.len()
        )));
    }
    let bound = |(position, (placeholder, value)): (usize, (&Placeholder, &Value))| {
        let Placeholder { name, data_type } = placeholder;
        write_value(value, data_type, false).map(|text| (name.clone(), text)).ok_or_else(|| {
            PlenumError::invalid_input(format!(
                "Parameter {position} cannot be bound: the value does not fit the expected type \
                 of {{{name}:{data_type}}}"
            ))
        })
    };
    (1..).zip(placeholders.iter().zip(values)).map(bound).collect()
}

/// Text that the server reads back unchanged as a `String` parameter.
pub(super) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\0' => escaped.push_str("\\0"),
            '\'' => escaped.push_str("\\'"),
            _ => escaped.push(c),
        }
    }
    escaped
}

/// `value` as `data_type`, or `None` when it does not fit. Text inside another value is quoted.
fn write_value(value: &Value, data_type: &str, inside: bool) -> Option<String> {
    let (head, arguments) = split_type(data_type);
    match (head, value) {
        ("Nullable", Value::Null) => Some(if inside { "NULL" } else { NULL }.to_string()),
        ("Nullable" | "LowCardinality", _) => write_value(value, arguments.first()?, inside),
        ("Array", Value::Array(items)) => {
            let element = arguments.first()?;
            join(items.iter().map(|item| write_value(item, element, true)), "[]")
        }
        ("Tuple", Value::Array(items)) if items.len() == arguments.len() => {
            let fields = items.iter().zip(&arguments);
            join(fields.map(|(item, field)| write_value(item, split_field(field).1, true)), "()")
        }
        ("Map", Value::Object(entries)) => {
            let [key_type, value_type] = arguments.as_slice() else { return None };
            let entry = |(key, value): (&String, &Value)| {
                let key = write_value(&Value::from(key.as_str()), key_type, true)?;
                Some(format!("{key}:{}", write_value(value, value_type, true)?))
            };
            join(entries.iter().map(entry), "{}")
        }
        ("Array" | "Tuple" | "Map" | "Nested", _) => None,
        _ => write_scalar(value, head, &arguments, inside),
    }
}

/// The parts, or `None` when one is missing, inside a pair of brackets.
fn join(parts: impl Iterator<Item = Option<String>>, brackets: &str) -> Option<String> {
    let (open, close) = brackets.split_at(1);
    Some(format!("{open}{}{close}", parts.collect::<Option<Vec<_>>>()?.join(",")))
}

fn write_scalar(value: &Value, head: &str, arguments: &[&str], inside: bool) -> Option<String> {
    let text = match value {
        Value::Null => return None,
        Value::Bool(_) if !matches!(head, "Bool" | "String") => return None,
        Value::Array(_) | Value::Object(_) if !matches!(head, "String" | "JSON") => return None,
        Value::Number(number) if !float_fits(number, head) => return None,
        Value::String(text) => text.clone(),
        _ => value.to_string(),
    };
    if !fits(&text, head, arguments) {
        return None;
    }
    let is_bare = integer_limits(head).is_some() || value.is_number() && head != "String";
    Some(match (is_bare, inside) {
        (true, _) => text,
        (false, true) => format!("'{}'", escape(&text)),
        (false, false) => escape(&text),
    })
}

/// `false` for text that the server would silently change to make it fit.
fn fits(text: &str, head: &str, arguments: &[&str]) -> bool {
    let scale = |index: usize| arguments.get(index).and_then(|scale| scale.parse().ok());
    if let Some((minimum, maximum)) = integer_limits(head) {
        return integer_is_between(text, &minimum, &maximum);
    }
    match head {
        "Decimal" => fraction_fits(text, scale(1).unwrap_or(0)),
        "Decimal32" | "Decimal64" | "Decimal128" | "Decimal256" => {
            fraction_fits(text, scale(0).unwrap_or(0))
        }
        "Date" => date_is_between(text, "1970-01-01", "2149-06-06"),
        "Date32" => date_is_between(text, "1900-01-01", "2299-12-31"),
        "DateTime" | "DateTime32" => {
            integer_is_between(text, "0", "4294967295")
                || date_is_between(text, "1970-01-01", "2106-02-06")
        }
        "DateTime64" => {
            date_is_between(text, "1900-01-01", "2299-12-31")
                && fraction_fits(text.get(10..).unwrap_or_default(), scale(0).unwrap_or(3))
        }
        "Time64" => fraction_fits(text, scale(0).unwrap_or(3)),
        _ => true,
    }
}

/// As text, because the limits of the widest types fit no number type.
fn integer_limits(head: &str) -> Option<(String, String)> {
    const INT256: &str =
        "57896044618658097711785492504343953926634992332820282019728792003956564819967";
    const UINT256: &str =
        "115792089237316195423570985008687907853269984665640564039457584007913129639935";
    let limits = |minimum: &dyn ToString, maximum: &dyn ToString| {
        Some((minimum.to_string(), maximum.to_string()))
    };
    match head {
        "Int8" => limits(&i8::MIN, &i8::MAX),
        "Int16" => limits(&i16::MIN, &i16::MAX),
        "Int32" => limits(&i32::MIN, &i32::MAX),
        "Int64" => limits(&i64::MIN, &i64::MAX),
        "Int128" => limits(&i128::MIN, &i128::MAX),
        "Int256" => Some((format!("-{INT256}"), INT256.to_string())),
        "UInt8" => limits(&0, &u8::MAX),
        "UInt16" => limits(&0, &u16::MAX),
        "UInt32" => limits(&0, &u32::MAX),
        "UInt64" => limits(&0, &u64::MAX),
        "UInt128" => limits(&0, &u128::MAX),
        "UInt256" => limits(&0, &UINT256),
        _ => None,
    }
}

fn integer_is_between(text: &str, minimum: &str, maximum: &str) -> bool {
    let (digits, limit) = match text.strip_prefix('-') {
        Some(digits) => (digits, minimum.trim_start_matches('-')),
        None => (text, maximum),
    };
    let significant = digits.trim_start_matches('0');
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && (significant.len(), significant) <= (limit.len(), limit)
}

/// Whether no digit after the point is lost. An exponent could move the point, so it is refused.
fn fraction_fits(text: &str, scale: usize) -> bool {
    let fraction = text.split_once('.').map_or("", |(_, fraction)| fraction);
    !text.contains(['e', 'E']) && fraction.trim_end_matches('0').len() <= scale
}

/// Dates in ISO form sort like text.
fn date_is_between(text: &str, first: &str, last: &str) -> bool {
    text.get(..10).is_some_and(|date| {
        let shaped = date.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
        shaped && first <= date && date <= last
    })
}

/// An integer that a float would round is refused, as is a number beyond `Float32`.
fn float_fits(number: &Number, head: &str) -> bool {
    let exact = number.is_f64()
        || number.as_f64().is_some_and(|float| float.to_string() == number.to_string());
    match head {
        "Float64" => exact,
        "Float32" | "BFloat16" => {
            let float = number.to_string().parse::<f32>().ok().filter(|float| float.is_finite());
            exact
                && float
                    .is_some_and(|float| float.to_string().parse::<f64>().ok() == number.as_f64())
        }
        _ => true,
    }
}
