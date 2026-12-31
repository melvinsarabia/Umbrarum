//! Structured, diagnostic-safe operation failures.

use std::io;
use thiserror::Error;

/// The result of an Umbrarum operation.
pub type Result<T> = std::result::Result<T, Error>;

/// A transport failed before a usable result was available.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[non_exhaustive]
pub enum Failure {
    /// A connection could not be established.
    Connect,
    /// A configured proxy could not establish the requested connection.
    Proxy,
    /// The remote endpoint disconnected.
    Disconnected,
    /// The response could not be decoded.
    Decode,
    /// A request failed during transfer.
    Transfer,
    /// An invalid response or protocol frame arrived.
    Protocol,
}

/// A failed operation. HTTP response statuses are returned as data.
#[derive(Error, Debug, Clone)]
#[non_exhaustive]
pub enum Error {
    /// Invalid input, detected before the affected operation.
    #[error("invalid {0}")]
    Invalid(&'static str),
    /// The shared deadline expired.
    #[error("{0} timed out")]
    Timeout(&'static str),
    /// The cancellation signal was received.
    #[error("{0} cancelled")]
    Cancelled(&'static str),
    /// A resource has already been closed.
    #[error("{0} is closed")]
    Closed(&'static str),
    /// A caller or protocol capacity was reached.
    #[error("{resource} exceeded the limit of {limit}")]
    Limit {
        /// Which resource reached its bound.
        resource: &'static str,
        /// Configured maximum, in bytes for data or items for a queue.
        limit: usize,
    },
    /// The selected engine cannot provide a requested outcome.
    #[error("unsupported capability: {0}")]
    Unsupported(&'static str),
    /// A bounded subscription discarded events or records.
    #[error("network observer lost {lost} events or records")]
    Lagged {
        /// Number of newly reported losses.
        lost: u64,
    },
    /// The server refused discovery or the WebSocket upgrade.
    #[error("authentication rejected during {0}")]
    Authentication(&'static str),
    /// A request or protocol transport failed.
    #[error("{phase} failed ({kind:?})")]
    Transport {
        /// Operation in progress.
        phase: &'static str,
        /// Transport failure category.
        kind: Failure,
    },
    /// An OS call failed. Paths and arguments are omitted.
    #[error("{phase} failed ({kind:?})")]
    Io {
        /// Lifecycle step.
        phase: &'static str,
        /// Operating system error category.
        kind: io::ErrorKind,
    },
    /// CDP rejected a command. The remote message may contain secrets and is omitted.
    #[error("{method} returned protocol error {code}")]
    Protocol {
        /// Command that failed.
        method: &'static str,
        /// CDP error code.
        code: i64,
    },
    /// A remote result was malformed or did not match the requested effect.
    #[error("unexpected result during {0}")]
    Unexpected(&'static str),
    /// A script threw an exception or returned an unserializable result.
    #[error("page evaluation failed")]
    Evaluation,
    /// The two cookie stores diverged or the source changed during a transfer.
    #[error("cookie conflict on {count} entries")]
    CookieConflict {
        /// Number of conflicting entries.
        count: usize,
    },
    /// A cookie cannot be represented safely in the destination.
    #[error("cookie transfer rejected: {0}")]
    CookieScope(&'static str),
    /// A possibly effectful operation was sent without receiving a definitive result.
    ///
    /// Inspect the destination before deciding whether to retry.
    #[error("outcome of {operation} is unknown: {cause}")]
    Uncertain {
        /// Operation which may already have executed.
        operation: &'static str,
        /// Why confirmation was lost.
        #[source]
        cause: Box<Error>,
    },
    /// A response, header or application value failed conversion.
    #[error("could not decode {0}")]
    Decode(&'static str),
}

impl Error {
    /// Returns true when the caller cannot safely infer that nothing happened.
    pub fn is_uncertain(&self) -> bool {
        matches!(self, Self::Uncertain { .. })
    }

    #[cfg(any(feature = "browser", feature = "http"))]
    pub(crate) fn uncertain(self, operation: &'static str) -> Self {
        if self.is_uncertain() {
            self
        } else {
            Self::Uncertain {
                operation,
                cause: Box::new(self),
            }
        }
    }

    #[cfg(feature = "browser")]
    pub(crate) fn io(phase: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |e| Self::Io {
            phase,
            kind: e.kind(),
        }
    }
}
