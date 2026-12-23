//! Conversions between `MySQL` and JSON values.

use base64::Engine;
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
    row.unwrap_raw()
        .into_iter()
        .map(|value| {
            value.map(value_to_json).ok_or_else(|| PlenumError::query_failed("Missing row value"))
        })
        .collect()
}

/// Bytes that are not UTF-8 become Base64.
pub(super) fn value_to_json(value: Value) -> Json {
    match value {
        Value::NULL => Json::Null,
        Value::Bytes(bytes) => Json::String(
            String::from_utf8(bytes)
                .unwrap_or_else(|e| base64::engine::general_purpose::STANDARD.encode(e.as_bytes())),
        ),
        Value::Int(i) => i.into(),
        Value::UInt(u) => u.into(),
        Value::Float(f) => float_to_json(f64::from(f)),
        Value::Double(d) => float_to_json(d),
        Value::Date(year, month, day, hour, minute, second, micros) => Json::String(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}"
        )),
        Value::Time(negative, days, hours, minutes, seconds, micros) => {
            let sign = if negative { "-" } else { "" };
            let hours = u64::from(days) * 24 + u64::from(hours);
            Json::String(format!("{sign}{hours}:{minutes:02}:{seconds:02}.{micros:06}"))
        }
    }
}

/// JSON has no `NaN` or infinity, so they become `null`.
fn float_to_json(v: f64) -> Json {
    Number::from_f64(v).map_or(Json::Null, Json::Number)
}
