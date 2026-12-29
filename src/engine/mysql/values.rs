//! Conversions between `MySQL` and JSON values.

use base64::Engine;
use mysql_async::consts::ColumnType;
use mysql_async::prelude::FromValue;
use mysql_async::{Row, Value};
use serde_json::{Number, Value as Json};

use crate::error::{PlenumError, Result};

/// Read a catalog column; a conversion failure is an error, where the driver's `get` panics.
pub(super) fn column<T: FromValue>(row: &Row, idx: usize, what: &str) -> Result<T> {
    let failed = |reason: String| {
        PlenumError::engine_error("mysql", format!("Failed to extract {what}: {reason}"))
    };
    row.get_opt(idx)
        .ok_or_else(|| failed("no such column".to_string()))?
        .map_err(|e| failed(e.to_string()))
}

pub(super) fn json_to_param(value: &Json) -> Result<Value> {
    Ok(match value {
        Json::Null => Value::NULL,
        Json::Bool(b) => Value::Int(i64::from(*b)),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(u) = n.as_u64() {
                Value::UInt(u)
            } else if let Some(f) = n.as_f64() {
                Value::Double(f)
            } else {
                return Err(PlenumError::invalid_input(
                    "A numeric parameter is not a MySQL number",
                ));
            }
        }
        Json::String(s) => Value::Bytes(s.clone().into_bytes()),
        Json::Array(_) | Json::Object(_) => Value::Bytes(value.to_string().into_bytes()),
    })
}

pub(super) fn row_to_json(row: Row) -> Result<Vec<Json>> {
    let columns = row.columns();
    row.unwrap_raw()
        .into_iter()
        .zip(columns.iter())
        .map(|(value, column)| {
            value
                .map(|value| value_to_json(value, column.column_type()))
                .ok_or_else(|| PlenumError::query_failed("Missing row value"))
        })
        .collect()
}

/// Bytes that are not UTF-8 become Base64. Only the text protocol sends an integer as bytes.
pub(super) fn value_to_json(value: Value, column: ColumnType) -> Json {
    match value {
        Value::NULL => Json::Null,
        Value::Bytes(bytes) => match String::from_utf8(bytes) {
            Ok(text) if is_integer(column) => text.parse().map_or(Json::String(text), Json::Number),
            Ok(text) => Json::String(text),
            Err(e) => base64::engine::general_purpose::STANDARD.encode(e.as_bytes()).into(),
        },
        Value::Int(i) => i.into(),
        Value::UInt(u) => u.into(),
        Value::Float(f) => float_to_json(f64::from(f)),
        Value::Double(d) => float_to_json(d),
        Value::Date(year, month, day, hour, minute, second, micros) => {
            let date = format!("{year:04}-{month:02}-{day:02}");
            if matches!(column, ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE) {
                return Json::String(date);
            }
            Json::String(format!("{date}T{}", clock(hour.into(), minute, second, micros)))
        }
        Value::Time(negative, days, hours, minutes, seconds, micros) => {
            let sign = if negative { "-" } else { "" };
            let hours = u64::from(days) * 24 + u64::from(hours);
            Json::String(format!("{sign}{}", clock(hours, minutes, seconds, micros)))
        }
    }
}

const fn is_integer(column: ColumnType) -> bool {
    matches!(
        column,
        ColumnType::MYSQL_TYPE_TINY
            | ColumnType::MYSQL_TYPE_SHORT
            | ColumnType::MYSQL_TYPE_INT24
            | ColumnType::MYSQL_TYPE_LONG
            | ColumnType::MYSQL_TYPE_LONGLONG
            | ColumnType::MYSQL_TYPE_YEAR
    )
}

/// The fraction has no digits when it is zero, otherwise three or six.
fn clock(hours: u64, minutes: u8, seconds: u8, micros: u32) -> String {
    let fraction = match (micros / 1000, micros % 1000) {
        (0, 0) => String::new(),
        (millis, 0) => format!(".{millis:03}"),
        _ => format!(".{micros:06}"),
    };
    format!("{hours:02}:{minutes:02}:{seconds:02}{fraction}")
}

/// JSON has no `NaN` or infinity, so they become `null`.
fn float_to_json(v: f64) -> Json {
    Number::from_f64(v).map_or(Json::Null, Json::Number)
}
