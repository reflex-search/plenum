//! One statement's answer, read row by row as it arrives.

use clickhouse::error::Error;
use clickhouse::query::{BytesCursor, Query};
use serde_json::Value;

use super::error::server_message;
use super::values::{read_header, read_row, Fault, Type};

type Result<T> = std::result::Result<T, Error>;

/// One line for the names, one for the types, then one for each row.
const FORMAT: &str = "JSONCompactEachRowWithNamesAndTypes";

/// Dropping it before the end closes the connection, which ends the query on the server.
pub(super) struct Rows {
    cursor: BytesCursor,
    received: Vec<u8>,
    /// How much of `received` has been returned as lines.
    consumed: usize,
    types: Vec<Type>,
    pub(super) columns: Vec<String>,
    /// Whether the server writes an error that comes after the first rows as one more row.
    error_may_be_a_row: bool,
    possible_error: Option<String>,
}

impl Rows {
    pub(super) async fn open(query: Query, error_may_be_a_row: bool) -> Result<Self> {
        let mut rows = Self {
            cursor: query.fetch_bytes(FORMAT)?,
            received: Vec::new(),
            consumed: 0,
            types: Vec::new(),
            columns: Vec::new(),
            error_may_be_a_row,
            possible_error: None,
        };
        rows.columns = rows.header().await?;
        rows.types = rows.header().await?.iter().map(|name| Type::parse(name)).collect();
        Ok(rows)
    }

    /// The next row, or `None` after the last one.
    ///
    /// An error in a result of one text column looks like its last row. When the server cannot be
    /// told to send errors otherwise, a last row that reads like one is taken for an error.
    pub(super) async fn next(&mut self) -> Result<Option<Vec<Value>>> {
        let Some(line) = self.line().await? else {
            return self.possible_error.take().map_or(Ok(None), |e| Err(Error::BadResponse(e)));
        };
        let row = match read_row(&line, &self.types) {
            Ok(row) => row,
            Err(fault) => return Err(self.explain(fault, line).await),
        };
        self.possible_error = match row.as_slice() {
            [Value::String(text)]
                if self.error_may_be_a_row
                    && text.starts_with("Code: ")
                    && text.contains("DB::")
                    && text.contains("Exception: ") =>
            {
                Some(text.clone())
            }
            _ => None,
        };
        Ok(Some(row))
    }

    async fn header(&mut self) -> Result<Vec<String>> {
        let Some(line) = self.line().await? else { return Ok(Vec::new()) };
        match read_header(&line) {
            Ok(names) => Ok(names),
            Err(fault) => Err(self.explain(fault, line).await),
        }
    }

    /// The next line without its line break. Every line of the format ends with one.
    async fn line(&mut self) -> Result<Option<Vec<u8>>> {
        let mut searched = self.consumed;
        loop {
            let unsearched = self.received.get(searched..).unwrap_or_default();
            if let Some(length) = unsearched.iter().position(|byte| *byte == b'\n') {
                let end = searched + length;
                let line = self.received.get(self.consumed..end).unwrap_or_default().to_vec();
                self.consumed = end + 1;
                return Ok(Some(line));
            }
            self.received.drain(..self.consumed.min(self.received.len()));
            self.consumed = 0;
            searched = self.received.len();
            match self.cursor.next().await? {
                Some(chunk) => self.received.extend_from_slice(&chunk),
                None if self.received.is_empty() => return Ok(None),
                None => {
                    let line = std::mem::take(&mut self.received);
                    return Err(self.explain(Fault::Malformed, line).await);
                }
            }
        }
    }

    /// The error for a line that is not a row, which is usually the server's own.
    async fn explain(&mut self, fault: Fault, line: Vec<u8>) -> Error {
        if fault == Fault::RepeatedKey {
            return Error::Custom(
                "a Map holds the same key twice, which a JSON object cannot; select mapKeys() and \
                 mapValues() of the column instead"
                    .to_string(),
            );
        }
        let mut answer = line;
        answer.push(b'\n');
        answer.extend_from_slice(self.received.get(self.consumed..).unwrap_or_default());
        loop {
            match self.cursor.next().await {
                Ok(Some(chunk)) => answer.extend_from_slice(&chunk),
                Err(e @ Error::BadResponse(_)) => return e,
                Ok(None) | Err(_) => break,
            }
        }
        let answer = String::from_utf8_lossy(&answer);
        let message = server_message(&answer);
        Error::BadResponse(if message.starts_with("Code: ") {
            message.to_string()
        } else {
            "the server's answer ends early or is not in the expected format".to_string()
        })
    }
}
