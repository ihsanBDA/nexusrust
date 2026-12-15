//! `redb`-backed session store.
//!
//! One table with one key: the session is a single small JSON document.
//! `redb` gives crash-safe commits without a C dependency.

use std::path::Path;

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition, backends::InMemoryBackend};

use crate::error::StorageError;
use crate::session::{Session, SessionStore};

const SESSIONS: TableDefinition<&str, &[u8]> = TableDefinition::new("sessions");
const LAST_SESSION: &str = "last";

/// Session persistence in a `redb` database.
#[derive(Debug)]
pub struct RedbSessionStore {
    db: Database,
}

impl RedbSessionStore {
    /// Opens or creates the database file, creating its directory first: the
    /// profile directory does not exist on a first run.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(io_error)?;
        }
        Database::create(path)
            .map(|db| Self { db })
            .map_err(io_error)
    }

    /// A store that never touches disk. Used by tests and private sessions.
    pub fn in_memory() -> Result<Self, StorageError> {
        Database::builder()
            .create_with_backend(InMemoryBackend::new())
            .map(|db| Self { db })
            .map_err(io_error)
    }

    fn write_session(&self, bytes: &[u8]) -> Result<(), StorageError> {
        let txn = self.db.begin_write().map_err(io_error)?;
        {
            let mut table = txn.open_table(SESSIONS).map_err(io_error)?;
            table.insert(LAST_SESSION, bytes).map_err(io_error)?;
        }
        txn.commit().map_err(io_error)?;
        Ok(())
    }
}

impl SessionStore for RedbSessionStore {
    fn save(&self, session: &Session) -> Result<(), StorageError> {
        let bytes = serde_json::to_vec(session)
            .map_err(|err| StorageError::Corrupt(format!("cannot encode session: {err}")))?;
        self.write_session(&bytes)
    }

    fn load(&self) -> Result<Option<Session>, StorageError> {
        let txn = self.db.begin_read().map_err(io_error)?;
        let table = match txn.open_table(SESSIONS) {
            Ok(table) => table,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(err) => return Err(io_error(err)),
        };
        let Some(value) = table.get(LAST_SESSION).map_err(io_error)? else {
            return Ok(None);
        };
        let session = serde_json::from_slice(value.value()).map_err(|err| {
            StorageError::Corrupt(format!("saved session is not valid JSON: {err}"))
        })?;
        Ok(Some(session))
    }

    fn clear(&self) -> Result<(), StorageError> {
        let txn = self.db.begin_write().map_err(io_error)?;
        txn.delete_table(SESSIONS).map_err(io_error)?;
        txn.commit().map_err(io_error)?;
        Ok(())
    }
}

fn io_error(error: impl std::fmt::Display) -> StorageError {
    StorageError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::{ContainerId, GroupId};
    use url::Url;

    fn session() -> Session {
        Session {
            tabs: vec![
                crate::session::SessionTab {
                    url: Url::parse("https://example.com/a").expect("test url"),
                    title: "A".to_owned(),
                    container: ContainerId::new(1),
                    group: Some(GroupId::new(1)),
                    pinned: false,
                    scroll_y: 120.0,
                },
                crate::session::SessionTab {
                    url: Url::parse("https://example.org/b").expect("test url"),
                    title: "B".to_owned(),
                    container: ContainerId::new(2),
                    group: None,
                    pinned: true,
                    scroll_y: 0.0,
                },
            ],
            active_index: 1,
            saved_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn saved_session_round_trips() {
        let store = RedbSessionStore::in_memory().expect("in-memory db");
        let session = session();
        store.save(&session).expect("save");
        assert_eq!(store.load().expect("load"), Some(session));
    }

    #[test]
    fn empty_store_loads_none() {
        let store = RedbSessionStore::in_memory().expect("in-memory db");
        assert_eq!(store.load().expect("load"), None);
    }

    #[test]
    fn saving_twice_keeps_only_the_new_session() {
        let store = RedbSessionStore::in_memory().expect("in-memory db");
        let mut first = session();
        store.save(&first).expect("save first");
        first.active_index = 0;
        first.saved_ms = 2;
        store.save(&first).expect("save second");
        assert_eq!(store.load().expect("load"), Some(first));
    }

    #[test]
    fn clear_removes_the_session() {
        let store = RedbSessionStore::in_memory().expect("in-memory db");
        store.save(&session()).expect("save");
        store.clear().expect("clear");
        assert_eq!(store.load().expect("load"), None);
    }

    #[test]
    fn corrupt_json_is_reported_not_ignored() {
        let store = RedbSessionStore::in_memory().expect("in-memory db");
        store.write_session(b"{not json").expect("raw write");
        assert!(matches!(
            store.load().expect_err("must be corrupt"),
            StorageError::Corrupt(_)
        ));
    }

    #[test]
    fn open_creates_a_missing_profile_directory() {
        let dir = std::env::temp_dir().join(format!(
            "nexus-profile-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let path = dir.join("nested").join("session.redb");
        let store = RedbSessionStore::open(&path).expect("open");
        store.save(&session()).expect("save");
        assert!(path.exists());
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_store_survives_reopen() {
        let path = std::env::temp_dir().join(format!(
            "nexus-session-{}-{}.redb",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        {
            let store = RedbSessionStore::open(&path).expect("open");
            store.save(&session()).expect("save");
        }
        let reopened = RedbSessionStore::open(&path).expect("reopen");
        assert_eq!(reopened.load().expect("load"), Some(session()));
        drop(reopened);
        let _ = std::fs::remove_file(&path);
    }
}
