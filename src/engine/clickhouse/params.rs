//! Positional JSON values for the statement's `{name:Type}` placeholders.
//!
//! The server parses each value as the placeholder's type. It wraps numbers and dates that are out
//! of range, turns February 31 into March 2 and cuts digits that do not fit, all without an error,
//! so those are refused here. A type whose values are not checked is refused too: `JSON` and
//! `Dynamic` even guess dates.
//!
//! shortcut: a time that daylight saving skips is moved by the server; that needs its time zones.

use serde_json::{Number, Value};

use super::types::{canonical_name, split_field, split_type};
use crate::capability::Placeholder;
use crate::error::{PlenumError, Result};

/// How the server reads a missing value that is not inside another one.
pub(super) const NULL: &str = "\\N";

/// A number for a `Float32` or `Float64` that the server has to read back, see [`Floats::check`].
#[derive(Debug, Default)]
pub(super) struct Floats {
    single: Vec<String>,
    double: Vec<String>,
}

impl Floats {
    /// As one array for each type, or `None` when there is nothing to check.
    pub(super) fn as_parameters(&self) -> Option<Vec<(String, String)>> {
        let array = |name: &str, items: &[String]| (name.into(), format!("[{}]", items.join(",")));
        let is_empty = self.single.is_empty() && self.double.is_empty();
        (!is_empty).then(|| vec![array("single", &self.single), array("double", &self.double)])
    }

    /// The server's quick reader misses the nearest float for a few numbers in any spelling. How it
    /// rounds depends on its processor, so only its own answer, `row`, tells.
    pub(super) fn check(&self, row: &[Value]) -> Result<()> {
        let numbers = |index: usize| {
            let items = row.get(index).and_then(Value::as_array).into_iter().flatten();
            items.map(ToString::to_string).collect::<Vec<_>>()
        };
        let read = |text: &String| text.parse::<f64>().ok();
        let read_single = |text: &String| text.parse::<f32>().ok();
        if numbers(0).iter().map(read_single).eq(self.single.iter().map(read_single))
            && numbers(1).iter().map(read).eq(self.double.iter().map(read))
        {
            return Ok(());
        }
        Err(PlenumError::invalid_input(
            "A Float32 or Float64 parameter cannot be bound: this server would read it as another \
             number. Bind it as String and read it in the statement with JSONExtractFloat()",
        ))
    }
}

/// The name and text of each parameter.
pub(super) fn bind(
    placeholders: &[Placeholder],
    values: &[Value],
    floats: &mut Floats,
) -> Result<Vec<(String, String)>> {
    let same_name = |a: &Placeholder| placeholders.iter().filter(|b| a.name == b.name).count();
    if let Some(Placeholder { name, .. }) = placeholders.iter().find(|p| same_name(p) > 1) {
        return Err(PlenumError::invalid_input(format!(
            "The placeholder {{{name}}} has more than one type. Use another name for each type"
        )));
    }
    if values.len() != placeholders.len() {
        return Err(PlenumError::invalid_input(format!(
            "The statement expects {} parameters, got {}",
            placeholders.len(),
            values.len()
        )));
    }
    let bound = |(position, (placeholder, value)): (usize, (&Placeholder, &Value))| {
        let Placeholder { name, data_type } = placeholder;
        write_value(value, data_type, false, floats).map(|text| (name.clone(), text)).ok_or_else(
            || {
                PlenumError::invalid_input(format!(
                "Parameter {position} cannot be bound: the value does not fit the expected type \
                 of {{{name}:{data_type}}}, or a parameter cannot have this type"
            ))
            },
        )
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
fn write_value(
    value: &Value,
    data_type: &str,
    inside: bool,
    floats: &mut Floats,
) -> Option<String> {
    let (head, arguments) = split_type(data_type);
    let head = canonical_name(head)?;
    match (head, value) {
        ("Nullable", Value::Null) => Some(if inside { "NULL" } else { NULL }.to_string()),
        ("Nullable" | "LowCardinality", _) => {
            write_value(value, arguments.first()?, inside, floats)
        }
        ("Array", Value::Array(items)) => {
            let element = arguments.first()?;
            join(items.iter().map(|item| write_value(item, element, true, floats)), "[]")
        }
        ("Tuple", Value::Array(items)) if items.len() == arguments.len() => {
            let fields = items.iter().zip(&arguments);
            join(
                fields.map(|(item, field)| write_value(item, split_field(field).1, true, floats)),
                "()",
            )
        }
        ("Map", Value::Object(entries)) => {
            let [key_type, value_type] = arguments.as_slice() else { return None };
            let entry = |(key, value): (&String, &Value)| {
                let key = write_value(&Value::from(key.as_str()), key_type, true, floats)?;
                Some(format!("{key}:{}", write_value(value, value_type, true, floats)?))
            };
            join(entries.iter().map(entry), "{}")
        }
        ("Array" | "Tuple" | "Map", _) => None,
        _ => {
            let text = write_scalar(value, head, &arguments, inside)?;
            let number = text.trim_matches('\'');
            match head {
                _ if !number.contains('.') && number.len() <= 15 => {}
                "Float32" => floats.single.push(number.to_string()),
                "Float64" => floats.double.push(number.to_string()),
                _ => {}
            }
            Some(text)
        }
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
        Value::Array(_) | Value::Object(_) if head != "String" => return None,
        Value::String(text) => text.clone(),
        _ => value.to_string(),
    };
    if !fits(&text, head, arguments) {
        return None;
    }
    let text = match head {
        "Float32" => spell_float(text.parse::<f32>().ok()?.into()),
        "Float64" => spell_float(text.parse().ok()?),
        _ => text,
    };
    let is_bare = integer_limits(head).is_some() || value.is_number() && head != "String";
    Some(match (is_bare, inside) {
        (true, _) => text,
        (false, true) => format!("'{}'", escape(&text)),
        (false, false) => escape(&text),
    })
}

/// `false` for text that the server would silently change to make it fit.
///
/// A time zone can move the first and the last day out of the range, so only `'UTC'` has them.
/// Seconds since 1970 must have ten digits, because `20240101` is meant as a date.
fn fits(text: &str, head: &str, arguments: &[&str]) -> bool {
    let number = |index: usize, default: usize| {
        arguments.get(index).map_or(Some(default), |argument| argument.parse().ok())
    };
    if let Some((minimum, maximum)) = integer_limits(head) {
        return arguments.is_empty() && integer_is_between(text, &minimum, &maximum);
    }
    let is_utc = arguments.last().is_some_and(|zone| zone.eq_ignore_ascii_case("'UTC'"));
    let days = |first, last, inner_first, inner_last| {
        if is_utc {
            (first, last)
        } else {
            (inner_first, inner_last)
        }
    };
    match head {
        "Decimal" => number(1, 0).is_some_and(|scale| fraction_fits(text, scale)),
        "Decimal32" | "Decimal64" | "Decimal128" | "Decimal256" => {
            number(0, 0).is_some_and(|scale| fraction_fits(text, scale))
        }
        "Float32" | "Float64" => float_fits(text, head),
        "Date" => is_moment(text, ("1970-01-01", "2149-06-06"), None),
        "Date32" => is_moment(text, ("1900-01-01", "2299-12-31"), None),
        "DateTime" | "DateTime32"
            if arguments.first().is_none_or(|zone| zone.starts_with('\'')) =>
        {
            let days = days("1970-01-01", "2106-02-06", "1970-01-02", "2106-02-05");
            is_number_up_to(text, 10, "4294967295") && !text.starts_with('0')
                || is_moment(text, days, Some(0))
        }
        "DateTime" | "DateTime64" => {
            let days = days("1900-01-01", "2299-12-31", "1900-01-02", "2299-12-30");
            number(0, 3).is_some_and(|scale| is_moment(text, days, Some(scale)))
        }
        "Time" => is_clock(text.trim_start_matches('-'), "999", 0),
        "Time64" => {
            number(0, 3).is_some_and(|scale| is_clock(text.trim_start_matches('-'), "999", scale))
        }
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
        "Int64" | "Interval" => limits(&i64::MIN, &i64::MAX),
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
    text.contains(|c: char| c.is_ascii_digit())
        && !text.contains(['e', 'E'])
        && fraction.trim_end_matches('0').len() <= scale
}

/// `YYYY-MM-DD` between two days, which in this form sort like text. With a scale, a time may
/// follow after a space or `T`.
fn is_moment(text: &str, (first, last): (&str, &str), scale: Option<usize>) -> bool {
    let Some((date, time)) = text.split_at_checked(10) else { return false };
    let [year, month, day] = date.split('-').collect::<Vec<_>>()[..] else { return false };
    let is_leap_year = year.parse::<u16>().is_ok_and(|year| {
        year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400)
    });
    let last_of_month = match month {
        "02" if is_leap_year => "29",
        "02" => "28",
        "04" | "06" | "09" | "11" => "30",
        _ => "31",
    };
    is_number_up_to(year, 4, "9999")
        && is_number_up_to(month, 2, "12")
        && is_number_up_to(day, 2, last_of_month)
        && month != "00"
        && day != "00"
        && (first..=last).contains(&date)
        && (time.is_empty()
            || time
                .strip_prefix([' ', 'T'])
                .zip(scale)
                .is_some_and(|(time, scale)| is_clock(time, "23", scale)))
}

/// `hh:mm:ss`, with a fraction of at most `scale` digits.
fn is_clock(text: &str, last_hour: &str, scale: usize) -> bool {
    let [hours, minutes, seconds] = text.split(':').collect::<Vec<_>>()[..] else { return false };
    let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, "0"));
    is_number_up_to(hours, hours.len().max(2), last_hour)
        && is_number_up_to(minutes, 2, "59")
        && is_number_up_to(seconds, 2, "59")
        && !fraction.is_empty()
        && fraction.bytes().all(|byte| byte.is_ascii_digit())
        && fraction.trim_end_matches('0').len() <= scale
}

fn is_number_up_to(text: &str, width: usize, last: &str) -> bool {
    text.len() == width && !text.starts_with('-') && integer_is_between(text, "0", last)
}

/// The server's quick reader multiplies by a power of ten and adds up what is before and after the
/// point. Without an exponent, and with the float's own digits after the point, both steps are
/// nearly always exact.
fn spell_float(float: f64) -> String {
    let plain = float.to_string();
    if !plain.contains('.') {
        return plain.to_lowercase();
    }
    let zeros = plain.len() - plain.trim_start_matches(['-', '0', '.']).len();
    format!("{float:.precision$}", precision = zeros + 35).trim_end_matches('0').to_string()
}

/// An integer that a float would round is refused, as is a number beyond its range.
fn float_fits(text: &str, head: &str) -> bool {
    let Ok(number) = text.parse::<Number>() else {
        let word = text.trim_start_matches('-');
        return ["nan", "inf"].iter().any(|known| word.eq_ignore_ascii_case(known));
    };
    let Some(float) = number.as_f64().filter(|float| float.is_finite()) else { return false };
    let exact = text.contains(['.', 'e', 'E']) || float.to_string() == text;
    let single = || text.parse::<f32>().ok().filter(|float| float.is_finite());
    exact
        && (head == "Float64"
            || single().is_some_and(|single| single.to_string().parse() == Ok(float)))
}
