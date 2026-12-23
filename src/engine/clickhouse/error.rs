//! Driver errors as `PlenumError`.

use clickhouse::error::Error;

use crate::error::PlenumError;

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
///
/// No row starts with `Code: ` and a line break in one is escaped, so a line that does is the
/// server's own. An error can also break off a row, and then the last one in the text is taken.
pub(super) fn server_message(answer: &str) -> &str {
    let start = if answer.starts_with("Code: ") {
        0
    } else {
        let own_line = answer.find("\nCode: ").map(|line_break| line_break + 1);
        own_line.or_else(|| answer.rfind("Code: ")).unwrap_or(0)
    };
    let message = answer.get(start..).unwrap_or(answer).trim();
    if answer.trim_start().starts_with('[') {
        message.trim_end_matches("\"]")
    } else {
        message
    }
}

/// Whether the message is about the error with this number and name.
///
/// The statement can put any text into the middle, as with `throwIf`, but the server ends with
/// ` (NAME) (version 25.8.1 (official build))`. The driver does not pass on the header with the
/// number and may cut off the start, so the number counts only when the end is missing.
fn is_error(message: &str, number: &str, name: &str) -> bool {
    message.rsplit_once(" (version ").map_or_else(
        || {
            let rest = message.strip_prefix("Code: ").and_then(|rest| rest.strip_prefix(number));
            rest.is_some_and(|rest| rest.starts_with('.'))
        },
        |(before, _)| before.ends_with(&format!("({name})")),
    )
}

pub(super) fn is_read_only_refusal(e: &Error) -> bool {
    matches!(e, Error::BadResponse(answer)
        if is_error(server_message(answer), "164", "READONLY"))
}

pub(super) fn connection_error(e: &Error) -> PlenumError {
    PlenumError::connection_failed(format!("Failed to connect to ClickHouse: {}", describe(e)))
}

pub(super) fn query_error(e: &Error) -> PlenumError {
    failed_query(&describe(e))
}

/// The placeholder whose value the server could not read.
///
/// Such an error ends with the placeholder's name, or has a number of its own. Where a statement
/// only quotes the same words, the server adds what it was doing or a closing quote.
fn refused_parameter(message: &str) -> Option<&str> {
    let (text, _) = message.rsplit_once(" (version ")?.0.rsplit_once(". (")?;
    let text = if is_error(message, "457", "BAD_QUERY_PARAMETER") {
        text.rsplit_once(" because it isn't parsed completely")?.0
    } else {
        text
    };
    let (_, name) = text.strip_suffix('\'')?.rsplit_once(" for query parameter '")?;
    (!name.contains(['\'', '`'])).then_some(name)
}

/// `QUERY_TIMEOUT` when the server's own limit ended the query, `INVALID_INPUT` when it could not
/// read a parameter, otherwise `QUERY_FAILED`. The server repeats a refused value, Plenum does not.
pub(super) fn failed_query(message: &str) -> PlenumError {
    if let Some(name) = refused_parameter(message) {
        return PlenumError::invalid_input(format!(
            "The server cannot read the value for {{{name}}} as the placeholder's type"
        ));
    }
    if is_error(message, "159", "TIMEOUT_EXCEEDED") || is_error(message, "160", "TOO_SLOW") {
        return PlenumError::query_timeout(format!(
            "Query cancelled by ClickHouse server-side max_execution_time: {message}"
        ));
    }
    PlenumError::query_failed(format!("Failed to execute query: {message}"))
}
