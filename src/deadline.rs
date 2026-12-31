use std::time::Duration;
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;

use crate::{Error, Result};

#[derive(Copy, Clone)]
pub(crate) struct Deadline(pub(crate) Instant);

impl Deadline {
    pub(crate) fn after(duration: Duration) -> Result<Self> {
        Instant::now()
            .checked_add(duration)
            .map(Self)
            .ok_or(Error::Invalid("timeout"))
    }

    pub(crate) async fn run<T>(
        self,
        cancel: &CancellationToken,
        phase: &'static str,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled(phase));
        }
        if Instant::now() >= self.0 {
            return Err(Error::Timeout(phase));
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Error::Cancelled(phase)),
            result = timeout_at(self.0, work) => result.unwrap_or(Err(Error::Timeout(phase))),
        }
    }
}
