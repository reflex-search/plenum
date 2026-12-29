//! The time limit of one call.

use std::future::Future;
use std::time::{Duration, Instant};

use crate::error::{PlenumError, Result};

/// When a call must be finished, connecting included. The default sets no limit.
#[derive(Debug, Clone, Copy, Default)]
pub struct Deadline(Option<(Instant, Duration)>);

impl Deadline {
    /// Start the clock now.
    #[must_use]
    pub fn after(timeout_ms: Option<u64>) -> Self {
        Self(timeout_ms.map(|ms| (Instant::now(), Duration::from_millis(ms))))
    }

    /// The time left, or `None` without a limit.
    #[must_use]
    pub fn left(self) -> Option<Duration> {
        self.0.map(|(start, limit)| limit.saturating_sub(start.elapsed()))
    }

    /// Wait for a step without which there is no connection.
    ///
    /// # Errors
    /// `CONNECTION_FAILED` when the time runs out, otherwise the error of `step`.
    pub async fn connect<T>(self, step: impl Future<Output = Result<T>>) -> Result<T> {
        self.wait(step).await.unwrap_or_else(|limit| {
            Err(PlenumError::connection_failed(format!("Did not connect within {limit}ms")))
        })
    }

    /// Wait for what the connection was opened for.
    ///
    /// # Errors
    /// `QUERY_TIMEOUT` when the time runs out, otherwise the error of `work`.
    pub async fn work<T>(self, work: impl Future<Output = Result<T>>) -> Result<T> {
        self.wait(work).await.unwrap_or_else(|limit| {
            Err(PlenumError::query_timeout(format!(
                "Exceeded the client-side timeout of {limit}ms"
            )))
        })
    }

    async fn wait<T>(self, future: impl Future<Output = T>) -> std::result::Result<T, u128> {
        match self.0.zip(self.left()) {
            Some(((_, limit), left)) => {
                tokio::time::timeout(left, future).await.map_err(|_| limit.as_millis())
            }
            None => Ok(future.await),
        }
    }

    /// For work that is interrupted at the deadline: `QUERY_TIMEOUT` instead of the engine's error
    /// about the interruption.
    pub fn interrupted<T>(self, result: Result<T>) -> Result<T> {
        match (result, self.0, self.left()) {
            (
                Err(PlenumError::EngineError { detail, .. }),
                Some((_, limit)),
                Some(Duration::ZERO),
            ) => Err(PlenumError::query_timeout(format!(
                "Exceeded the timeout of {}ms: {detail}",
                limit.as_millis()
            ))),
            (result, ..) => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[tokio::test]
    async fn the_error_says_what_the_time_ran_out_for_and_names_the_limit() {
        let deadline = Deadline::after(Some(20));
        let connecting = deadline.connect(pending::<Result<()>>()).await.unwrap_err();
        assert_eq!(connecting.error_code(), "CONNECTION_FAILED");
        assert!(connecting.message().contains("Did not connect within 20ms"), "{connecting}");

        assert_eq!(deadline.left(), Some(Duration::ZERO), "both steps share one clock");
        let working = deadline.work(pending::<Result<()>>()).await.unwrap_err();
        assert_eq!(working.error_code(), "QUERY_TIMEOUT");
        assert!(working.message().contains("20ms"), "{working}");
    }

    #[tokio::test]
    async fn a_step_that_ends_in_time_keeps_its_own_result() {
        for deadline in
            [Deadline::default(), Deadline::after(None), Deadline::after(Some(u64::MAX))]
        {
            assert_eq!(deadline.connect(ready(Ok(1))).await.unwrap(), 1);
            let refused = ready(Err::<(), _>(PlenumError::invalid_input("no")));
            assert_eq!(deadline.work(refused).await.unwrap_err().error_code(), "INVALID_INPUT");
        }
        assert_eq!(Deadline::after(None).left(), None);
    }

    #[test]
    fn only_an_engine_error_after_the_deadline_is_an_interruption() {
        let code = |timeout_ms, error| {
            let result = Deadline::after(timeout_ms).interrupted(Err::<(), _>(error));
            result.unwrap_err().error_code()
        };
        let engine_error = || PlenumError::engine_error("sqlite", "interrupted");
        assert_eq!(code(Some(0), engine_error()), "QUERY_TIMEOUT");
        assert_eq!(code(Some(90_000), engine_error()), "ENGINE_ERROR");
        assert_eq!(code(None, engine_error()), "ENGINE_ERROR");
        assert_eq!(code(Some(0), PlenumError::invalid_input("no table")), "INVALID_INPUT");
        assert!(Deadline::after(Some(0)).interrupted(Ok(())).is_ok());
    }
}
