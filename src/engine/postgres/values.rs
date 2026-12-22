//! Conversions between `PostgreSQL` and JSON values.

use base64::Engine;
use serde_json::{Number, Value};
use tokio_postgres::types::{FromSql, ToSql, Type};
use tokio_postgres::Row;

use super::error::{describe, engine_error};
use crate::error::{PlenumError, Result};

pub(super) type Param = Box<dyn ToSql + Sync + Send>;

/// Read a catalog column; a conversion failure is an error, never a panic.
pub(super) fn column<'a, T: FromSql<'a>>(row: &'a Row, idx: usize, what: &str) -> Result<T> {
    row.try_get(idx).map_err(|e| engine_error(&format!("read {what}"), &e))
}

pub(super) fn json_to_param(value: &Value) -> Result<Param> {
    Ok(match value {
        Value::Null => Box::new(Option::<String>::None),
        Value::Bool(b) => Box::new(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Box::new(i)
            } else if let Some(f) = n.as_f64() {
                Box::new(f)
            } else {
                return Err(PlenumError::invalid_input(format!("Cannot bind number {n}")));
            }
        }
        Value::String(s) => Box::new(s.clone()),
        Value::Array(_) | Value::Object(_) => Box::new(value.to_string()),
    })
}

pub(super) fn row_to_json(row: &Row) -> Result<Vec<Value>> {
    row.columns()
        .iter()
        .enumerate()
        .map(|(idx, column)| value_to_json(row, idx, column.type_()))
        .collect()
}

/// Accepts every type, so a `NULL` is seen before any type conversion can fail.
struct NullProbe;

impl<'a> FromSql<'a> for NullProbe {
    fn from_sql(
        _ty: &Type,
        _raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

fn value_to_json(row: &Row, idx: usize, ty: &Type) -> Result<Value> {
    if get::<Option<NullProbe>>(row, idx, "column")?.is_none() {
        return Ok(Value::Null);
    }

    Ok(match *ty {
        Type::BOOL => Value::Bool(get(row, idx, "boolean")?),
        Type::INT2 => Value::Number(get::<i16>(row, idx, "i16")?.into()),
        Type::INT4 => Value::Number(get::<i32>(row, idx, "i32")?.into()),
        Type::INT8 => Value::Number(get::<i64>(row, idx, "i64")?.into()),
        Type::FLOAT4 => float_to_json(f64::from(get::<f32>(row, idx, "f32")?)),
        Type::FLOAT8 => float_to_json(get(row, idx, "f64")?),
        Type::VARCHAR | Type::TEXT | Type::BPCHAR | Type::NAME => {
            Value::String(get(row, idx, "string")?)
        }
        Type::JSON | Type::JSONB => get(row, idx, "JSON")?,
        Type::BYTEA => {
            let bytes: &[u8] = get(row, idx, "bytea")?;
            Value::String(base64::engine::general_purpose::STANDARD.encode(bytes))
        }
        Type::TIMESTAMP => {
            let v: chrono::NaiveDateTime = get(row, idx, "timestamp")?;
            Value::String(v.format("%Y-%m-%dT%H:%M:%S").to_string())
        }
        Type::TIMESTAMPTZ => {
            let v: chrono::DateTime<chrono::Utc> = get(row, idx, "timestamptz")?;
            Value::String(v.to_rfc3339())
        }
        Type::DATE => {
            let v: chrono::NaiveDate = get(row, idx, "date")?;
            Value::String(v.format("%Y-%m-%d").to_string())
        }
        Type::TIME => {
            let v: chrono::NaiveTime = get(row, idx, "time")?;
            Value::String(v.format("%H:%M:%S").to_string())
        }
        Type::UUID => Value::String(get::<uuid::Uuid>(row, idx, "UUID")?.to_string()),
        _ => Value::String(row.try_get(idx).map_err(|e| {
            PlenumError::query_failed(format!(
                "Failed to convert PostgreSQL type '{}' to JSON: {}",
                ty.name(),
                describe(&e)
            ))
        })?),
    })
}

fn get<'a, T: FromSql<'a>>(row: &'a Row, idx: usize, what: &str) -> Result<T> {
    row.try_get(idx).map_err(|e| {
        PlenumError::query_failed(format!("Failed to get {what} value: {}", describe(&e)))
    })
}

/// JSON has no `NaN` or infinity, so they become `null`.
fn float_to_json(v: f64) -> Value {
    Number::from_f64(v).map_or(Value::Null, Value::Number)
}
