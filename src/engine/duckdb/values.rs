//! Conversion between `DuckDB` values and JSON.

use base64::Engine;
use duckdb::types::{TimeUnit, Value};
use serde_json::Value as Json;

use crate::error::{PlenumError, Result};

pub(super) fn from_json(value: &Json) -> Result<Value> {
    Ok(match value {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Boolean(*b),
        Json::Number(n) => {
            n.as_i64().map(Value::BigInt).or_else(|| n.as_f64().map(Value::Double)).ok_or_else(
                || PlenumError::invalid_input(format!("Parameter {n} is not a DuckDB number")),
            )?
        }
        Json::String(s) => Value::Text(s.clone()),
        Json::Array(_) | Json::Object(_) => Value::Text(value.to_string()),
    })
}

/// ISO-8601, or the raw microseconds when chrono cannot represent the value.
fn format_timestamp(unit: TimeUnit, value: i64) -> Json {
    let micros = unit.to_micros(value);
    chrono::DateTime::from_timestamp_micros(micros).map_or_else(
        || Json::Number(micros.into()),
        |dt| Json::String(dt.naive_utc().format("%Y-%m-%d %H:%M:%S%.6f").to_string()),
    )
}

fn format_time(unit: TimeUnit, value: i64) -> Json {
    let micros = unit.to_micros(value);
    let raw = Json::Number(micros.into());
    let Ok(secs) = u32::try_from(micros / 1_000_000) else { return raw };
    let Ok(sub_micros) = u32::try_from(micros % 1_000_000) else { return raw };
    chrono::NaiveTime::from_num_seconds_from_midnight_opt(secs, sub_micros * 1000).map_or_else(
        || Json::Number(micros.into()),
        |t| Json::String(t.format("%H:%M:%S%.6f").to_string()),
    )
}

fn format_date(days_since_epoch: i32) -> Json {
    chrono::DateTime::from_timestamp(i64::from(days_since_epoch) * 86_400, 0).map_or_else(
        || Json::Number(days_since_epoch.into()),
        |dt| Json::String(dt.date_naive().format("%Y-%m-%d").to_string()),
    )
}

/// Values JSON cannot hold exactly become strings, never approximations.
pub(super) fn to_json(value: &Value) -> Result<Json> {
    let json = match value {
        Value::Null => Json::Null,
        Value::Boolean(b) => Json::Bool(*b),
        Value::TinyInt(i) => Json::Number((*i).into()),
        Value::SmallInt(i) => Json::Number((*i).into()),
        Value::Int(i) => Json::Number((*i).into()),
        Value::BigInt(i) => Json::Number((*i).into()),
        Value::HugeInt(i) => Json::String(i.to_string()),
        Value::UHugeInt(i) => Json::String(i.to_string()),
        Value::UTinyInt(i) => Json::Number((*i).into()),
        Value::USmallInt(i) => Json::Number((*i).into()),
        Value::UInt(i) => Json::Number((*i).into()),
        Value::UBigInt(i) => Json::Number((*i).into()),
        Value::Float(f) => Json::from(f64::from(*f)),
        Value::Double(f) => Json::from(*f),
        Value::Decimal(d) => Json::String(d.to_string()),
        Value::Timestamp(unit, v) => format_timestamp(*unit, *v),
        Value::Text(s) | Value::Enum(s) => Json::String(s.clone()),
        Value::Blob(b) | Value::Geometry(b) => {
            Json::String(base64::engine::general_purpose::STANDARD.encode(b))
        }
        Value::Date32(d) => format_date(*d),
        Value::Time64(unit, v) => format_time(*unit, *v),
        Value::Interval { months, days, nanos } => serde_json::json!({
            "months": months,
            "days": days,
            "nanos": nanos,
        }),
        Value::List(items) | Value::Array(items) => {
            Json::Array(items.iter().map(to_json).collect::<Result<_>>()?)
        }
        Value::Struct(map) => {
            let obj = map
                .iter()
                .map(|(k, v)| Ok((k.clone(), to_json(v)?)))
                .collect::<Result<serde_json::Map<String, Json>>>()?;
            Json::Object(obj)
        }
        Value::Map(map) => {
            let obj = map
                .iter()
                .map(|(k, v)| {
                    let key = match k {
                        Value::Text(s) | Value::Enum(s) => s.clone(),
                        other => match to_json(other)? {
                            Json::String(s) => s,
                            j => j.to_string(),
                        },
                    };
                    Ok((key, to_json(v)?))
                })
                .collect::<Result<serde_json::Map<String, Json>>>()?;
            Json::Object(obj)
        }
        Value::Union(inner) => to_json(inner)?,
        other => {
            return Err(PlenumError::query_failed(format!(
                "Unsupported DuckDB value type in result set: {:?}",
                other.data_type()
            )));
        }
    };
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uhugeint_converts_to_a_string() {
        let json = to_json(&Value::UHugeInt(u128::MAX)).expect("convert");
        assert_eq!(json, serde_json::json!("340282366920938463463374607431768211455"));
    }

    #[test]
    fn geometry_converts_to_base64_wkb() {
        let json = to_json(&Value::Geometry(vec![0xDE, 0xAD, 0xBE, 0xEF])).expect("convert");
        assert_eq!(json, serde_json::json!("3q2+7w=="));
    }
}
