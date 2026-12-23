//! Reads one row of a `JSONCompactEachRow` answer into JSON values.
//!
//! The server puts bytes that are not UTF-8 and numbers of any size into its JSON, and `serde_json`
//! would refuse the first and round the second, so this reader follows the column types instead.

use base64::Engine;
use serde_json::{Map, Number, Value};

use super::types::{split_field, split_type};

/// How the values of a column are read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Type {
    /// Fits 64 bits, so it becomes a number.
    Integer,
    /// A wider integer or a decimal, which becomes text.
    Exact,
    Float,
    List(Box<Self>),
    Tuple(Vec<(Option<String>, Self)>),
    Map(Box<Self>),
    /// Everything that the JSON text itself describes: strings, dates, `Dynamic`, `JSON`.
    Other,
}

impl Type {
    pub(super) fn parse(name: &str) -> Self {
        let (head, arguments) = split_type(name);
        let argument = |index: usize| arguments.get(index).map_or(Self::Other, |t| Self::parse(t));
        match head {
            "Nullable" | "LowCardinality" | "SimpleAggregateFunction" => {
                argument(arguments.len().saturating_sub(1))
            }
            "Int8" | "Int16" | "Int32" | "Int64" | "UInt8" | "UInt16" | "UInt32" | "UInt64" => {
                Self::Integer
            }
            "Int128" | "Int256" | "UInt128" | "UInt256" | "Decimal" => Self::Exact,
            "Float32" | "Float64" | "BFloat16" | "Point" | "Ring" | "LineString"
            | "MultiLineString" | "Polygon" | "MultiPolygon" => Self::Float,
            "Array" => Self::List(Box::new(argument(0))),
            "Map" => Self::Map(Box::new(argument(1))),
            "Tuple" => Self::tuple(&arguments),
            "Nested" => Self::List(Box::new(Self::tuple(&arguments))),
            _ if head.starts_with("Interval") => Self::Integer,
            _ => Self::Other,
        }
    }

    fn tuple(fields: &[&str]) -> Self {
        let field = |field: &&str| {
            let (name, data_type) = split_field(field);
            (name, Self::parse(data_type))
        };
        Self::Tuple(fields.iter().map(field).collect())
    }

    fn element(&self, index: usize) -> &Self {
        match self {
            Self::List(element) => element,
            Self::Tuple(fields) => fields.get(index).map_or(&Self::Other, |(_, field)| field),
            Self::Float => &Self::Float,
            _ => &Self::Other,
        }
    }

    fn entry(&self, key: &str) -> &Self {
        match self {
            Self::Map(value) => value,
            Self::Tuple(fields) => fields
                .iter()
                .find(|(name, _)| name.as_deref() == Some(key))
                .map_or(&Self::Other, |(_, field)| field),
            _ => &Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    /// Not a row: usually the server's error text in place of one.
    Malformed,
    /// A `Map` may hold a key twice, a JSON object may not.
    RepeatedKey,
}

type Read<T> = std::result::Result<T, Fault>;

/// One line of the answer: an array with one value for each of `types`.
pub(super) fn read_row(line: &[u8], types: &[Type]) -> Read<Vec<Value>> {
    let fields = types.iter().map(|data_type| (None, data_type.clone())).collect();
    let mut reader = Reader { rest: line };
    match reader.value(&Type::Tuple(fields))? {
        Value::Array(row) if row.len() == types.len() && reader.rest.is_empty() => Ok(row),
        _ => Err(Fault::Malformed),
    }
}

/// A header line: an array of strings.
pub(super) fn read_header(line: &[u8]) -> Read<Vec<String>> {
    let mut reader = Reader { rest: line };
    match reader.value(&Type::Other)? {
        Value::Array(names) if reader.rest.is_empty() => names
            .into_iter()
            .map(|name| match name {
                Value::String(name) => Ok(name),
                _ => Err(Fault::Malformed),
            })
            .collect(),
        _ => Err(Fault::Malformed),
    }
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn value(&mut self, data_type: &Type) -> Read<Value> {
        self.skip_spaces();
        match self.rest {
            [b'"', ..] => {
                text_value(bytes_to_text(self.string()?), data_type).ok_or(Fault::Malformed)
            }
            [b'[', ..] => self.array(data_type),
            [b'{', ..] => self.object(data_type),
            [b'0'..=b'9' | b'-', ..] => {
                let end = self
                    .rest
                    .iter()
                    .position(|byte| {
                        !matches!(byte, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                    })
                    .unwrap_or(self.rest.len());
                let number = std::str::from_utf8(self.take(end)).map_err(|_| Fault::Malformed)?;
                number_value(number, data_type).ok_or(Fault::Malformed)
            }
            _ => {
                for (word, value) in
                    [("null", Value::Null), ("true", true.into()), ("false", false.into())]
                {
                    if let Some(rest) = self.rest.strip_prefix(word.as_bytes()) {
                        self.rest = rest;
                        return Ok(value);
                    }
                }
                Err(Fault::Malformed)
            }
        }
    }

    fn array(&mut self, data_type: &Type) -> Read<Value> {
        let mut values = Vec::new();
        self.items(b'[', b']', |reader| {
            values.push(reader.value(data_type.element(values.len()))?);
            Ok(())
        })?;
        Ok(Value::Array(values))
    }

    fn object(&mut self, data_type: &Type) -> Read<Value> {
        let mut entries = Map::new();
        self.items(b'{', b'}', |reader| {
            let key = bytes_to_text(reader.string()?);
            reader.expect(b':')?;
            let value = reader.value(data_type.entry(&key))?;
            entries.insert(key, value).map_or(Ok(()), |_| Err(Fault::RepeatedKey))
        })?;
        Ok(Value::Object(entries))
    }

    fn items(
        &mut self,
        open: u8,
        close: u8,
        mut item: impl FnMut(&mut Self) -> Read<()>,
    ) -> Read<()> {
        self.expect(open)?;
        self.skip_spaces();
        if self.rest.first() == Some(&close) {
            return self.expect(close);
        }
        loop {
            self.skip_spaces();
            item(self)?;
            if self.expect(b',').is_err() {
                return self.expect(close);
            }
        }
    }

    fn string(&mut self) -> Read<Vec<u8>> {
        self.expect(b'"')?;
        let mut bytes = Vec::new();
        loop {
            let plain = self.rest.iter().position(|byte| matches!(byte, b'"' | b'\\'));
            bytes.extend_from_slice(self.take(plain.ok_or(Fault::Malformed)?));
            match self.rest {
                [b'"', rest @ ..] => {
                    self.rest = rest;
                    return Ok(bytes);
                }
                [_, escape, rest @ ..] => {
                    self.rest = rest;
                    self.unescape(*escape, &mut bytes)?;
                }
                _ => return Err(Fault::Malformed),
            }
        }
    }

    fn unescape(&mut self, escape: u8, bytes: &mut Vec<u8>) -> Read<()> {
        bytes.push(match escape {
            b'"' | b'\\' | b'/' => escape,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'u' => {
                let character = std::str::from_utf8(self.take(4))
                    .ok()
                    .and_then(|digits| u32::from_str_radix(digits, 16).ok())
                    .and_then(char::from_u32)
                    .ok_or(Fault::Malformed)?;
                bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
                return Ok(());
            }
            _ => return Err(Fault::Malformed),
        });
        Ok(())
    }

    fn skip_spaces(&mut self) {
        self.rest = self.rest.trim_ascii_start();
    }

    fn expect(&mut self, byte: u8) -> Read<()> {
        self.skip_spaces();
        let (first, rest) = self.rest.split_first().ok_or(Fault::Malformed)?;
        if *first != byte {
            return Err(Fault::Malformed);
        }
        self.rest = rest;
        Ok(())
    }

    /// At most `count` bytes, fewer at the end of the line.
    fn take(&mut self, count: usize) -> &'a [u8] {
        let (taken, rest) = self.rest.split_at(count.min(self.rest.len()));
        self.rest = rest;
        taken
    }
}

/// A quoted number belongs to a server or profile that quotes them.
fn text_value(text: String, data_type: &Type) -> Option<Value> {
    match data_type {
        Type::Integer => number_value(&text, data_type),
        Type::Float => Some(number_value(&text, data_type).unwrap_or(Value::Null)),
        _ => Some(Value::String(text)),
    }
}

/// Bytes that are not UTF-8 become Base64.
fn bytes_to_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|e| base64::engine::general_purpose::STANDARD.encode(e.as_bytes()))
}

/// `None` when `text` is not a number of this type. `NaN` and infinity have none in JSON.
fn number_value(text: &str, data_type: &Type) -> Option<Value> {
    let float = || Number::from_f64(text.parse().ok()?).map(Value::Number);
    let integer = || {
        let signed = text.parse::<i64>().map(Value::from).ok();
        signed.or_else(|| text.parse::<u64>().map(Value::from).ok())
    };
    match data_type {
        Type::Integer => integer(),
        Type::Float => float(),
        Type::Other => integer()
            .or_else(|| {
                float().filter(|value| digits(&value.to_string()) == digits(text))?;
                text.parse().ok().map(Value::Number)
            })
            .or_else(|| Some(Value::from(text))),
        _ => Some(Value::from(text)),
    }
}

/// The significant digits, which tell whether a float still stands for the text it was read from.
fn digits(number: &str) -> String {
    let mantissa = number.split(['e', 'E']).next().unwrap_or(number);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    digits.trim_matches('0').to_string()
}
