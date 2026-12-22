//! Conversions between `PostgreSQL` and JSON values.

use base64::Engine;
use serde_json::{Number, Value};
use tokio_postgres::types::{private, to_sql_checked, Format, FromSql, IsNull, Kind, ToSql, Type};
use tokio_postgres::Row;

use super::error::{describe, engine_error};
use crate::error::{PlenumError, Result};

/// Read a catalog column; a conversion failure is an error, never a panic.
pub(super) fn column<'a, T: FromSql<'a>>(row: &'a Row, idx: usize, what: &str) -> Result<T> {
    row.try_get(idx).map_err(|e| engine_error(&format!("read {what}"), &e))
}

/// A parameter in text form, so the server parses it as the type the statement expects.
#[derive(Debug, PartialEq)]
pub(super) struct Param(Option<String>);

impl ToSql for Param {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut private::BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        self.0.to_sql(&Type::TEXT, out)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    fn encode_format(&self, _ty: &Type) -> Format {
        Format::Text
    }

    to_sql_checked!();
}

/// Refuse what the server would silently round or reinterpret; it refuses the rest itself.
pub(super) fn json_to_param(position: usize, value: &Value, expected: &Type) -> Result<Param> {
    let base = base_type(expected);
    let is_text =
        matches!(*base, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN);
    let fits = match value {
        Value::Null => return Ok(Param(None)),
        Value::String(s) if !matches!(*base, Type::JSON | Type::JSONB) => {
            return Ok(Param(Some(s.clone())));
        }
        _ if matches!(*base, Type::JSON | Type::JSONB) => true,
        Value::Bool(_) => is_text || *base == Type::BOOL,
        Value::Number(n) => match *base {
            Type::FLOAT4 => fits_float4(n),
            Type::FLOAT8 => fits_float8(n),
            Type::INT2 | Type::INT4 | Type::INT8 | Type::OID | Type::NUMERIC => true,
            _ => is_text,
        },
        Value::String(_) | Value::Array(_) | Value::Object(_) => is_text,
    };
    if fits {
        return Ok(Param(Some(value.to_string())));
    }
    Err(PlenumError::invalid_input(format!(
        "Parameter ${position} cannot be bound: the value does not fit the expected type {}",
        expected.name()
    )))
}

fn base_type(ty: &Type) -> &Type {
    match ty.kind() {
        Kind::Domain(base) => base_type(base),
        _ => ty,
    }
}

/// `0.1` fits although it has no exact binary form, because `real` prints it back unchanged.
fn fits_float4(n: &Number) -> bool {
    n.to_string()
        .parse::<f32>()
        .is_ok_and(|v| v.is_finite() && v.to_string().parse::<f64>().ok() == n.as_f64())
        && fits_float8(n)
}

fn fits_float8(n: &Number) -> bool {
    n.is_f64() || n.as_f64().is_some_and(|v| v.to_string() == n.to_string())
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
