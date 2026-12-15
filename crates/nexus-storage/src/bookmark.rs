//! Hierarchical bookmarks with tags.

use nexus_core::BookmarkId;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::StorageError;

/// What a bookmark node is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookmarkKind {
    /// A link.
    Link {
        /// Target URL.
        url: Url,
    },
    /// A folder that holds other nodes.
    Folder,
}

/// A bookmark or a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    /// Node identifier.
    pub id: BookmarkId,
    /// Parent folder, `None` for a root node.
    pub parent: Option<BookmarkId>,
    /// Link or folder.
    pub kind: BookmarkKind,
    /// Display title.
    pub title: String,
    /// Tags, lowercased and deduplicated by the store.
    pub tags: Vec<String>,
    /// Creation time, Unix milliseconds.
    pub created_ms: u64,
    /// Sort position inside the parent.
    pub position: u32,
}

/// A bookmark to create. The store assigns the id and the position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBookmark {
    /// Parent folder.
    pub parent: Option<BookmarkId>,
    /// Link or folder.
    pub kind: BookmarkKind,
    /// Display title.
    pub title: String,
    /// Tags.
    pub tags: Vec<String>,
}

/// Bookmark tree persistence.
pub trait BookmarkStore: Send + Sync {
    /// Creates a node and returns its id.
    fn create(&self, bookmark: NewBookmark) -> Result<BookmarkId, StorageError>;
    /// Reads one node.
    fn get(&self, id: BookmarkId) -> Result<Bookmark, StorageError>;
    /// Renames, re-tags or re-links a node.
    fn update(&self, bookmark: &Bookmark) -> Result<(), StorageError>;
    /// Deletes a node and, for a folder, everything inside it.
    fn delete(&self, id: BookmarkId) -> Result<(), StorageError>;
    /// Moves a node to another folder at a position.
    fn move_to(
        &self,
        id: BookmarkId,
        parent: Option<BookmarkId>,
        position: u32,
    ) -> Result<(), StorageError>;
    /// Children of a folder, in order.
    fn children(&self, parent: Option<BookmarkId>) -> Result<Vec<Bookmark>, StorageError>;
    /// Nodes whose title, URL or tags contain `query`, case-insensitive.
    fn search(&self, query: &str) -> Result<Vec<Bookmark>, StorageError>;
}
