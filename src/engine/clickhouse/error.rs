//! Driver errors as `PlenumError`.

use clickhouse::error::Error;

use crate::error::PlenumError;

pub(super) const READONLY: u32 = 164;
const TIMEOUT_EXCEEDED: u32 = 159;
const TOO_SLOW: u32 = 160;

/// The driver's message with its causes, which hold the reason a connection failed.
pub(super) fn describe(e: &Error) -> String {
    if let Error::BadResponse(answer) = e {
        return server_message(answer).to_string();
    }
    let mut message = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !message.contains(&cause_text) {
            message = format!("{message}: {cause_text}");
        }
        source = cause.source();
    }
    message
}

/// The server's error inside an answer that may also hold rows or JSON punctuation.
pub(super) fn server_message(answer: &str) -> &str {
    let start = answer.rfind("Code: ").unwrap_or(0);
    let message = answer.get(start..).unwrap_or(answer).trim();
    if answer.trim_start().starts_with('[') {
        message.trim_end_matches("\"]")
    } else {
        message
    }
}

/// The number in `Code: 159. DB::Exception: ...`.
fn code_of(message: &str) -> Option<u32> {
    message.strip_prefix("Code: ")?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

pub(super) fn server_code(e: &Error) -> Option<u32> {
    match e {
        Error::BadResponse(answer) => code_of(server_message(answer)),
        _ => None,
    }
}

pub(super) fn connection_error(e: &Error) -> PlenumError {
    PlenumError::connection_failed(format!("Failed to connect to ClickHouse: {}", describe(e)))
}

pub(super) fn query_error(e: &Error) -> PlenumError {
    failed_query(&describe(e))
}

/// `QUERY_TIMEOUT` when the server's own limit ended the query, `INVALID_INPUT` when it could not
/// read a parameter, otherwise `QUERY_FAILED`. The server repeats a refused value, Plenum does not.
pub(super) fn failed_query(message: &str) -> PlenumError {
    if let Some((_, rest)) = message.split_once("for query parameter '") {
        let name = rest.split('\'').next().unwrap_or_default();
        return PlenumError::invalid_input(format!(
            "The server cannot read the value for {{{name}}} as the placeholder's type"
        ));
    }
    if matches!(code_of(message), Some(TIMEOUT_EXCEEDED | TOO_SLOW)) {
        return PlenumError::query_timeout(format!(
            "Query cancelled by ClickHouse server-side max_execution_time: {message}"
        ));
    }
    PlenumError::query_failed(format!("Failed to execute query: {message}"))
}
