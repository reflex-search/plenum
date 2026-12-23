//! Conversions between `PostgreSQL` and JSON values.

use base64::Engine;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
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

pub(super) fn base_type(ty: &Type) -> &Type {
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

/// The value's bytes, whatever its type.
struct Raw<'a>(&'a [u8]);

impl<'a> FromSql<'a> for Raw<'a> {
    fn from_sql(
        _ty: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(raw))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

/// Whether [`row_to_json`] converts the type from its binary form. The rest is read as text.
pub(super) const fn is_native(ty: &Type) -> bool {
    matches!(
        *ty,
        Type::BOOL
            | Type::INT2
            | Type::INT4
            | Type::INT8
            | Type::FLOAT4
            | Type::FLOAT8
            | Type::VARCHAR
            | Type::TEXT
            | Type::BPCHAR
            | Type::NAME
            | Type::JSON
            | Type::JSONB
            | Type::BYTEA
            | Type::TIMESTAMP
            | Type::TIMESTAMPTZ
            | Type::DATE
            | Type::TIME
            | Type::UUID
    )
}

fn value_to_json(row: &Row, idx: usize, ty: &Type) -> Result<Value> {
    let Some(Raw(raw)) = get(row, idx, "column")? else {
        return Ok(Value::Null);
    };
    if let Some(text) = beyond_calendar(ty, raw) {
        return Ok(Value::from(text));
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
        Type::JSON | Type::JSONB => json_from_text(json_text(raw)?),
        Type::BYTEA => Value::String(base64::engine::general_purpose::STANDARD.encode(raw)),
        Type::TIMESTAMP => timestamp_to_json(get(row, idx, "timestamp")?),
        Type::TIMESTAMPTZ => timestamptz_to_json(get(row, idx, "timestamptz")?),
        Type::DATE => date_to_json(get(row, idx, "date")?),
        Type::TIME => time_to_json(get(row, idx, "time")?),
        Type::UUID => Value::String(get::<uuid::Uuid>(row, idx, "UUID")?.to_string()),
        _ => {
            return Err(PlenumError::query_failed(format!(
                "PostgreSQL type '{}' has no binary conversion",
                ty.name()
            )))
        }
    })
}

/// Values of the date and time types that `chrono` cannot hold, as the server writes them.
fn beyond_calendar(ty: &Type, raw: &[u8]) -> Option<&'static str> {
    match (ty, raw) {
        (&Type::DATE | &Type::TIMESTAMP | &Type::TIMESTAMPTZ, [0x7f, rest @ ..])
            if rest.iter().all(|byte| *byte == 0xff) =>
        {
            Some("infinity")
        }
        (&Type::DATE | &Type::TIMESTAMP | &Type::TIMESTAMPTZ, [0x80, rest @ ..])
            if rest.iter().all(|byte| *byte == 0) =>
        {
            Some("-infinity")
        }
        (&Type::TIME, raw) if raw == MICROS_PER_DAY.to_be_bytes() => Some("24:00:00"),
        _ => None,
    }
}

const MICROS_PER_DAY: i64 = 86_400_000_000;

/// `jsonb` puts a version number, always 1, before the text.
fn json_text(raw: &[u8]) -> Result<&str> {
    std::str::from_utf8(raw.strip_prefix(&[1]).unwrap_or(raw))
        .map_err(|e| PlenumError::query_failed(format!("Failed to get JSON value: {e}")))
}

/// A string with the JSON text when it has a number that no JSON number of ours can hold.
pub(super) fn json_from_text(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::from(text))
}

pub(super) fn date_to_json(v: NaiveDate) -> Value {
    Value::String(v.format("%Y-%m-%d").to_string())
}

pub(super) fn time_to_json(v: NaiveTime) -> Value {
    Value::String(v.format("%H:%M:%S%.f").to_string())
}

pub(super) fn timestamp_to_json(v: NaiveDateTime) -> Value {
    Value::String(v.format("%Y-%m-%dT%H:%M:%S%.f").to_string())
}

pub(super) fn timestamptz_to_json(v: DateTime<Utc>) -> Value {
    Value::String(v.to_rfc3339())
}

fn get<'a, T: FromSql<'a>>(row: &'a Row, idx: usize, what: &str) -> Result<T> {
    row.try_get(idx).map_err(|e| {
        PlenumError::query_failed(format!("Failed to get {what} value: {}", describe(&e)))
    })
}

/// JSON has no `NaN` or infinity, so they become `null`.
pub(super) fn float_to_json(v: f64) -> Value {
    Number::from_f64(v).map_or(Value::Null, Value::Number)
}
