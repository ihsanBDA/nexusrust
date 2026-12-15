//! Session save and restore.

use nexus_core::{ContainerId, GroupId};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::StorageError;

/// One tab in a saved session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionTab {
    /// Last committed URL.
    pub url: Url,
    /// Document title.
    pub title: String,
    /// Container the tab ran in.
    pub container: ContainerId,
    /// Group the tab belonged to.
    pub group: Option<GroupId>,
    /// Pin flag.
    pub pinned: bool,
    /// Scroll offset, pixels.
    pub scroll_y: f32,
}

/// A saved window state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Tabs in strip order.
    pub tabs: Vec<SessionTab>,
    /// Index of the active tab, clamped by the caller.
    pub active_index: usize,
    /// Save time, Unix milliseconds.
    pub saved_ms: u64,
}

/// Session persistence. Only one session is kept: the previous one.
pub trait SessionStore: Send + Sync {
    /// Replaces the saved session.
    fn save(&self, session: &Session) -> Result<(), StorageError>;
    /// Reads the saved session, `None` when there is none.
    fn load(&self) -> Result<Option<Session>, StorageError>;
    /// Deletes the saved session.
    fn clear(&self) -> Result<(), StorageError>;
}
