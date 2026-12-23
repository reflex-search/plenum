//! Conversions from the server's own text output to JSON, for results with a type that has no
//! binary conversion. A type nobody listed becomes a string with the server's text.

use std::iter::Peekable;
use std::str::Chars;

use base64::Engine;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use serde_json::Value;
use tokio_postgres::types::{Kind, Type};
use tokio_postgres::{SimpleQueryRow, Statement, Transaction};

use super::error::{engine_error, query_error};
use super::sql;
use super::values::{
    base_type, column, date_to_json, float_to_json, json_from_text, time_to_json,
    timestamp_to_json, timestamptz_to_json,
};
use crate::error::Result;

pub(super) struct TextColumn {
    kind: Type,
    /// The type of the elements and what separates them. `None` when the type is not an array.
    element: Option<(Type, char)>,
}

pub(super) async fn columns(
    transaction: &Transaction<'_>,
    statement: &Statement,
) -> Result<Vec<TextColumn>> {
    let mut columns = Vec::new();
    for column in statement.columns() {
        let kind = column.type_().clone();
        let element = array_element(transaction, &kind).await?;
        columns.push(TextColumn { kind, element });
    }
    Ok(columns)
}

/// The driver also calls types such as `int2vector` arrays, whose text is not an array literal,
/// and does not know that the pseudo-type `record[]` is one.
async fn array_element(transaction: &Transaction<'_>, kind: &Type) -> Result<Option<(Type, char)>> {
    let element = match kind.kind() {
        Kind::Array(element) => element,
        Kind::Pseudo => &Type::TEXT,
        _ => return Ok(None),
    };
    let row = transaction
        .query_opt(sql::ARRAY_DELIMITER, &[&kind.oid()])
        .await
        .map_err(|e| query_error("read the array's delimiter", &e))?;
    let delimiter: Option<i8> = row.map(|row| column(&row, 0, "delimiter")).transpose()?;
    let delimiter = delimiter.and_then(|c| u8::try_from(c).ok()).map(char::from);
    Ok(delimiter.map(|delimiter| (element.clone(), delimiter)))
}

pub(super) fn row_to_json(row: &SimpleQueryRow, columns: &[TextColumn]) -> Result<Vec<Value>> {
    let values = columns.iter().enumerate().map(|(idx, column)| {
        let text = row.try_get(idx).map_err(|e| engine_error("read a column", &e))?;
        Ok(text.map_or(Value::Null, |text| column.to_json(text)))
    });
    values.collect()
}

impl TextColumn {
    fn to_json(&self, text: &str) -> Value {
        self.element
            .as_ref()
            .and_then(|(element, delimiter)| array_to_json(element, *delimiter, text))
            .unwrap_or_else(|| scalar_to_json(&self.kind, text))
    }
}

/// The same JSON as the binary conversion gives. Text without one stays as it is.
pub(super) fn scalar_to_json(kind: &Type, text: &str) -> Value {
    match *base_type(kind) {
        Type::BOOL => Some(Value::Bool(text == "t")),
        Type::INT2 | Type::INT4 | Type::INT8 => text.parse::<i64>().ok().map(Value::from),
        Type::FLOAT4 => text.parse::<f32>().ok().map(|v| float_to_json(f64::from(v))),
        Type::FLOAT8 => text.parse::<f64>().ok().map(float_to_json),
        Type::JSON | Type::JSONB => Some(json_from_text(text)),
        Type::BYTEA => {
            bytes(text).map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes).into())
        }
        Type::DATE => date(text).map(date_to_json),
        Type::TIME => time(text).map(time_to_json),
        Type::TIMESTAMP => timestamp(text).map(timestamp_to_json),
        Type::TIMESTAMPTZ => timestamptz(text).map(|v| timestamptz_to_json(v.and_utc())),
        _ => None,
    }
    .unwrap_or_else(|| Value::String(text.to_string()))
}

/// `\x` and two digits for each byte.
fn bytes(text: &str) -> Option<Vec<u8>> {
    let digits = text.strip_prefix("\\x")?;
    (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok())
        .collect()
}

/// `0044-03-15 BC` is in the year -43 of the ISO calendar.
fn date(text: &str) -> Option<NaiveDate> {
    let (text, before_christ) = text.strip_suffix(" BC").map_or((text, false), |text| (text, true));
    let mut parts = text.splitn(3, '-');
    let year: i32 = parts.next()?.parse().ok()?;
    let year = if before_christ { 1 - year } else { year };
    NaiveDate::from_ymd_opt(year, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?)
}

fn time(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text, "%H:%M:%S%.f").ok()
}

fn timestamp(text: &str) -> Option<NaiveDateTime> {
    let (day, rest) = text.split_once(' ')?;
    match rest.strip_suffix(" BC") {
        Some(rest) => Some(date(&format!("{day} BC"))?.and_time(time(rest)?)),
        None => Some(date(day)?.and_time(time(rest)?)),
    }
}

/// The offset is `+HH`, `+HH:MM` or `+HH:MM:SS`. The result is in UTC.
fn timestamptz(text: &str) -> Option<NaiveDateTime> {
    let (moment, era) = text.strip_suffix(" BC").map_or((text, ""), |text| (text, " BC"));
    let sign = moment.rfind(['+', '-'])?;
    let (local, offset) = moment.split_at_checked(sign)?;
    let mut seconds = 0;
    for (part, unit) in offset.get(1..)?.split(':').zip([3600, 60, 1]) {
        seconds += part.parse::<i64>().ok()? * unit;
    }
    let ahead = TimeDelta::try_seconds(if offset.starts_with('-') { -seconds } else { seconds })?;
    timestamp(&format!("{local}{era}"))?.checked_sub_signed(ahead)
}

/// `None` when `text` is not an array literal. JSON has no place for lower bounds such as `[0:2]=`.
pub(super) fn array_to_json(element: &Type, delimiter: char, text: &str) -> Option<Value> {
    let body = if text.starts_with('[') { text.split_once('=')?.1 } else { text };
    let mut rest = body.chars().peekable();
    let array = dimension(&mut rest, element, delimiter)?;
    rest.next().is_none().then_some(array)
}

fn dimension(rest: &mut Peekable<Chars>, element: &Type, delimiter: char) -> Option<Value> {
    rest.next_if_eq(&'{')?;
    let mut items = Vec::new();
    if rest.next_if_eq(&'}').is_some() {
        return Some(Value::Array(items));
    }
    loop {
        items.push(match rest.peek()? {
            '{' => dimension(rest, element, delimiter)?,
            '"' => scalar_to_json(element, &quoted(rest)?),
            _ => match unquoted(rest, delimiter).as_str() {
                "NULL" => Value::Null,
                text => scalar_to_json(element, text),
            },
        });
        match rest.next()? {
            '}' => return Some(Value::Array(items)),
            c if c == delimiter => {}
            _ => return None,
        }
    }
}

fn quoted(rest: &mut Peekable<Chars>) -> Option<String> {
    rest.next_if_eq(&'"')?;
    let mut text = String::new();
    loop {
        match rest.next()? {
            '"' => return Some(text),
            '\\' => text.push(rest.next()?),
            c => text.push(c),
        }
    }
}

fn unquoted(rest: &mut Peekable<Chars>, delimiter: char) -> String {
    std::iter::from_fn(|| rest.next_if(|c| *c != delimiter && *c != '}')).collect()
}
