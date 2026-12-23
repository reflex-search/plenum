//! Driver errors as `PlenumError`.

use tokio_postgres::{error::SqlState, types::Type, Error};

use crate::error::PlenumError;

/// The driver's `Display` is only "db error"; the server's message is in `source()`.
pub(super) fn describe(e: &Error) -> String {
    std::error::Error::source(e).map_or_else(|| e.to_string(), |cause| format!("{e}: {cause}"))
}

pub(super) fn connection_error(action: &str, e: &Error) -> PlenumError {
    PlenumError::connection_failed(format!("Failed to {action}: {}", describe(e)))
}

pub(super) fn engine_error(action: &str, e: &Error) -> PlenumError {
    PlenumError::engine_error("postgres", format!("Failed to {action}: {}", describe(e)))
}

/// `QUERY_TIMEOUT` when the server cancelled the statement, otherwise `QUERY_FAILED`.
pub(super) fn query_error(action: &str, e: &Error) -> PlenumError {
    if is_statement_timeout(e) {
        PlenumError::query_timeout(format!(
            "Query cancelled by PostgreSQL server-side statement_timeout: {}",
            describe(e)
        ))
    } else {
        PlenumError::query_failed(format!("Failed to {action}: {}", describe(e)))
    }
}

/// `INVALID_INPUT` when the server could not read a parameter as its expected type.
pub(super) fn execute_error(e: &Error, types: &[Type]) -> PlenumError {
    let refused = e.as_db_error().and_then(|db| refused_parameter(db.where_()?));
    let expected = refused.and_then(|position| types.get(position.checked_sub(1)?));
    match (refused, expected) {
        (Some(position), Some(expected)) => PlenumError::invalid_input(format!(
            "Parameter ${position} cannot be bound as the expected type {}: {}",
            expected.name(),
            describe(e)
        )),
        _ => query_error("execute query", e),
    }
}

/// The position in a server context such as `portal "p0" parameter $2 = '...'`.
pub(super) fn refused_parameter(context: &str) -> Option<usize> {
    let (_, rest) = context.split_once("portal ")?;
    let (_, rest) = rest.split_once("parameter $")?;
    rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

pub(super) fn is_statement_timeout(e: &Error) -> bool {
    e.as_db_error().is_some_and(|db| {
        *db.code() == SqlState::QUERY_CANCELED && db.message().contains("statement timeout")
    })
}
