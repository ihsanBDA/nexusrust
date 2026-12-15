//! Multi-threaded download manager contract.

use std::path::PathBuf;

use nexus_core::DownloadId;
use url::Url;

use crate::error::NetError;

/// How to fetch one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadSpec {
    /// Source URL.
    pub url: Url,
    /// Final file path.
    pub destination: PathBuf,
    /// Parallel range connections, 1 to 16.
    pub segments: u8,
    /// Expected SHA-256, when the server or the user supplies one.
    pub expected_sha256: Option<[u8; 32]>,
    /// Referrer sent with every segment request.
    pub referrer: Option<Url>,
    /// Bandwidth ceiling for this download only, bytes per second.
    pub limit_bps: Option<u64>,
}

/// Download lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadState {
    /// Waiting for a worker.
    Queued,
    /// Transferring.
    Running,
    /// Stopped by the user, resumable.
    Paused,
    /// Finished and verified.
    Completed,
    /// Finished with an error.
    Failed(String),
    /// Removed by the user; partial file deleted.
    Cancelled,
}

/// Progress snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgress {
    /// Which download.
    pub id: DownloadId,
    /// Bytes written so far.
    pub downloaded: u64,
    /// Total size when the server sent `Content-Length`.
    pub total: Option<u64>,
    /// Current state.
    pub state: DownloadState,
    /// Recent throughput, bytes per second.
    pub speed_bps: u64,
    /// Active connections.
    pub active_segments: u8,
}

/// Queues, pauses, resumes and verifies downloads.
pub trait DownloadManager: Send + Sync {
    /// Queues a download.
    fn enqueue(&self, spec: DownloadSpec) -> Result<DownloadId, NetError>;
    /// Pauses a running download, keeping the partial file.
    fn pause(&self, id: DownloadId) -> Result<(), NetError>;
    /// Resumes a paused download from its recorded offsets.
    fn resume(&self, id: DownloadId) -> Result<(), NetError>;
    /// Cancels a download and deletes the partial file.
    fn cancel(&self, id: DownloadId) -> Result<(), NetError>;
    /// Current progress.
    fn progress(&self, id: DownloadId) -> Result<DownloadProgress, NetError>;
    /// All known downloads, newest first.
    fn list(&self) -> Vec<DownloadProgress>;
}
