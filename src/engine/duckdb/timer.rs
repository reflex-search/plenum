//! Statement timeout that ends with the statement.

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

use super::driver_error;
use crate::error::Result;

/// How often an expired timer fires again, in case the connection was idle the time before.
const REPEAT: Duration = Duration::from_millis(10);

/// Dropping this cancels the timer and ends its thread.
pub(super) struct Timer {
    _cancel: Sender<()>,
}

impl Timer {
    pub(super) fn start(timeout: Duration, interrupt: impl Fn() + Send + 'static) -> Result<Self> {
        let (cancel, cancelled) = channel();
        std::thread::Builder::new()
            .spawn(move || {
                let mut wait = timeout;
                while cancelled.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
                    interrupt();
                    wait = REPEAT;
                }
            })
            .map_err(driver_error("start the timeout thread"))?;
        Ok(Self { _cancel: cancel })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(90);
    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn dropping_the_timer_ends_its_thread_without_firing() {
        let (fired, observed) = channel();
        let timer = Timer::start(LONG, move || fired.send(()).unwrap()).unwrap();
        drop(timer);
        assert_eq!(observed.recv_timeout(SOON), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_timeout_that_hits_an_idle_connection_is_repeated_until_the_timer_drops() {
        let (fired, observed) = channel();
        let timer =
            Timer::start(Duration::from_millis(1), move || fired.send(()).unwrap()).unwrap();
        assert_eq!(observed.recv_timeout(SOON), Ok(()));
        assert_eq!(observed.recv_timeout(SOON), Ok(()));
        drop(timer);
        while let Ok(()) = observed.recv_timeout(SOON) {}
        assert_eq!(observed.recv_timeout(SOON), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_panicking_statement_still_ends_the_timer() {
        let (fired, observed) = channel();
        let timer = Timer::start(LONG, move || fired.send(()).unwrap()).unwrap();
        let statement = std::thread::spawn(move || {
            let _timer = timer;
            panic!("statement failed");
        });
        assert!(statement.join().is_err());
        assert_eq!(observed.recv_timeout(SOON), Err(RecvTimeoutError::Disconnected));
    }
}
