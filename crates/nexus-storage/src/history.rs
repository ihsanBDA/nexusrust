//! History: full-text searchable visit log.

use nexus_core::{ContainerId, ProfileId, VisitId};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::StorageError;

/// A visit to record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewVisit {
    /// Page URL.
    pub url: Url,
    /// Page title at visit time.
    pub title: String,
    /// Visit time, Unix milliseconds.
    pub visited_ms: u64,
    /// Profile that visited it.
    pub profile: ProfileId,
    /// Container that visited it.
    pub container: ContainerId,
    /// Private visits are never persisted; the caller must refuse them.
    pub private: bool,
}

/// A stored visit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visit {
    /// Row identifier.
    pub id: VisitId,
    /// Page URL.
    pub url: Url,
    /// Page title at visit time.
    pub title: String,
    /// Visit time, Unix milliseconds.
    pub visited_ms: u64,
    /// Profile that visited it.
    pub profile: ProfileId,
    /// Container that visited it.
    pub container: ContainerId,
}

/// History search.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryQuery {
    /// Case-insensitive substring matched against URL and title.
    pub text: Option<String>,
    /// Inclusive lower bound, Unix milliseconds.
    pub from_ms: Option<u64>,
    /// Inclusive upper bound, Unix milliseconds.
    pub to_ms: Option<u64>,
    /// Only this container.
    pub container: Option<ContainerId>,
    /// Maximum rows.
    pub limit: usize,
    /// Rows to skip.
    pub offset: usize,
}

/// Visit log, newest first.
pub trait HistoryStore: Send + Sync {
    /// Records a visit. Private visits must be rejected with
    /// [`StorageError::Corrupt`]: nothing about private browsing may reach disk.
    fn record(&self, visit: NewVisit) -> Result<VisitId, StorageError>;
    /// Searches visits, newest first.
    fn search(&self, query: &HistoryQuery) -> Result<Vec<Visit>, StorageError>;
    /// Deletes visits in an inclusive time range, returning the count.
    fn delete_range(&self, from_ms: u64, to_ms: u64) -> Result<u64, StorageError>;
    /// Deletes everything.
    fn clear(&self) -> Result<(), StorageError>;
}
