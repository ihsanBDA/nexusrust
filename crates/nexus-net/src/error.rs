//! Network failures.

use nexus_core::DownloadId;

/// Failure from the network stack.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    /// The URL cannot be requested.
    #[error("invalid url: {0}")]
    InvalidUrl(String),
    /// A filter list could not be parsed or loaded.
    #[error("filter list rejected: {0}")]
    FilterList(String),
    /// No proxy is configured for this scope, or it is unusable.
    #[error("proxy unavailable: {0}")]
    ProxyUnavailable(String),
    /// The server answered with a non-success status.
    #[error("http status {status} for {url}")]
    Http {
        /// The URL requested.
        url: String,
        /// The status code.
        status: u16,
    },
    /// The server does not support the requested range.
    #[error("server does not support range requests: {0}")]
    RangeUnsupported(String),
    /// A download id is unknown.
    #[error("download not found: {0}")]
    DownloadNotFound(DownloadId),
    /// A download cannot make this transition, for example resuming a finished
    /// download.
    #[error("download {id} cannot {action} in state {state:?}")]
    InvalidTransition {
        /// The download.
        id: DownloadId,
        /// Attempted action.
        action: &'static str,
        /// Current state.
        state: crate::download::DownloadState,
    },
    /// A checksum did not match.
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    Checksum {
        /// Expected hex digest.
        expected: String,
        /// Actual hex digest.
        actual: String,
    },
    /// TLS or transport failure.
    #[error("transport error: {0}")]
    Transport(String),
    /// Local file failure.
    #[error("io error: {0}")]
    Io(String),
}
