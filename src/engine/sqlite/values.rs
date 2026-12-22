//! Conversion between `SQLite` values and JSON.

use base64::Engine;
use rusqlite::types::{Type, Value, ValueRef};
use serde_json::Value as Json;

use crate::error::{PlenumError, Result};

pub(super) fn from_json(value: &Json) -> Result<Value> {
    Ok(match value {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Integer(i64::from(*b)),
        Json::Number(n) => {
            n.as_i64().map(Value::Integer).or_else(|| n.as_f64().map(Value::Real)).ok_or_else(
                || PlenumError::invalid_input(format!("Parameter {n} is not a SQLite number")),
            )?
        }
        Json::String(s) => Value::Text(s.clone()),
        Json::Array(_) | Json::Object(_) => Value::Text(value.to_string()),
    })
}

/// BLOBs become Base64; NaN and infinities become null.
pub(super) fn to_json(row: &rusqlite::Row, idx: usize) -> rusqlite::Result<Json> {
    Ok(match row.get_ref(idx)? {
        ValueRef::Null => Json::Null,
        ValueRef::Integer(i) => Json::from(i),
        ValueRef::Real(f) => Json::from(f),
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(idx, Type::Text, Box::new(e))
            })?;
            Json::from(text)
        }
        ValueRef::Blob(bytes) => {
            Json::from(base64::engine::general_purpose::STANDARD.encode(bytes))
        }
    })
}
