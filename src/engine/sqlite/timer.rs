//! Statement timeout that ends with the statement.

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

use super::driver_error;
use crate::error::Result;

/// Dropping this cancels the timer and ends its thread.
pub(super) struct Timer {
    _cancel: Sender<()>,
}

impl Timer {
    pub(super) fn start(
        timeout: Duration,
        on_timeout: impl FnOnce() + Send + 'static,
    ) -> Result<Self> {
        let (cancel, cancelled) = channel();
        std::thread::Builder::new()
            .spawn(move || {
                if cancelled.recv_timeout(timeout) == Err(RecvTimeoutError::Timeout) {
                    on_timeout();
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
    fn timer_fires_after_the_timeout() {
        let (fired, observed) = channel();
        let _timer =
            Timer::start(Duration::from_millis(1), move || fired.send(()).unwrap()).unwrap();
        assert_eq!(observed.recv_timeout(SOON), Ok(()));
    }
}
