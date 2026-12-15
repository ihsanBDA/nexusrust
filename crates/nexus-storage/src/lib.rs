#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Local persistence boundary: history, bookmarks, sessions and the password
//! vault.
//!
//! Phase 0 defines the contracts. Phase 2 implements them over `redb`
//! (history, bookmarks, sessions) and `argon2` + `chacha20poly1305` (vault).

pub mod bookmark;
pub mod containers;
pub mod encrypted_vault;
pub mod error;
pub mod history;
pub mod redb_bookmarks;
pub mod redb_history;
pub mod redb_store;
pub mod secret;
pub mod session;
pub mod vault;

pub use bookmark::{Bookmark, BookmarkKind, BookmarkStore, NewBookmark};
pub use containers::JsonContainerStore;
pub use encrypted_vault::EncryptedVault;
pub use error::StorageError;
pub use history::{HistoryQuery, HistoryStore, NewVisit, Visit};
pub use redb_bookmarks::RedbBookmarkStore;
pub use redb_history::RedbHistoryStore;
pub use redb_store::RedbSessionStore;
pub use secret::SecretString;
pub use session::{Session, SessionStore, SessionTab};
pub use vault::{Credential, CredentialSummary, PasswordVault};
