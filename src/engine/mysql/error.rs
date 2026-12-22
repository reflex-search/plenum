//! Driver errors as `PlenumError`.

use mysql_async::Error;

use crate::error::PlenumError;

const QUERY_TIMEOUT: u16 = 3024;
const NOT_PREPARABLE: u16 = 1295;

pub(super) fn connection_error(action: &str, e: &Error) -> PlenumError {
    PlenumError::connection_failed(format!("Failed to {action}: {e}"))
}

pub(super) fn engine_error(action: &str, e: &Error) -> PlenumError {
    PlenumError::engine_error("mysql", format!("Failed to {action}: {e}"))
}

/// `QUERY_TIMEOUT` when the server cancelled the statement, otherwise `QUERY_FAILED`.
pub(super) fn query_error(action: &str, e: &Error) -> PlenumError {
    if server_code(e) == Some(QUERY_TIMEOUT) {
        PlenumError::query_timeout(format!(
            "Query cancelled by MySQL server-side MAX_EXECUTION_TIME: {e}"
        ))
    } else {
        PlenumError::query_failed(format!("Failed to {action}: {e}"))
    }
}

/// The server parsed the statement, but only the text protocol can run it.
pub(super) fn is_not_preparable(e: &Error) -> bool {
    server_code(e) == Some(NOT_PREPARABLE)
}

const fn server_code(e: &Error) -> Option<u16> {
    match e {
        Error::Server(e) => Some(e.code),
        _ => None,
    }
}
