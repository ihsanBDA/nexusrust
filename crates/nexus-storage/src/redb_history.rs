//! `redb`-backed visit log.
//!
//! Rows are keyed by `(visited_ms, id)` so the newest-first scan is a reverse
//! range read instead of a sort. Search is a linear scan over the decoded rows:
//! the history is small enough to keep one document per visit, and a substring
//! search over it stays simple. When that stops being true, the upgrade is a
//! token index, not a schema change.

use nexus_core::VisitId;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition, backends::InMemoryBackend};

use crate::error::StorageError;
use crate::history::{HistoryQuery, HistoryStore, NewVisit, Visit};

const VISITS: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new("visits");
const NEXT_ID: TableDefinition<&str, u64> = TableDefinition::new("visits_meta");
const NEXT_ID_KEY: &str = "next_id";

/// Visit log in a `redb` database.
#[derive(Debug)]
pub struct RedbHistoryStore {
    db: Database,
}

impl RedbHistoryStore {
    /// Opens or creates the database file.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(io_error)?;
        }
        Database::create(path)
            .map(|db| Self { db })
            .map_err(io_error)
    }

    /// A store that never touches disk. Used by tests.
    pub fn in_memory() -> Result<Self, StorageError> {
        Database::builder()
            .create_with_backend(InMemoryBackend::new())
            .map(|db| Self { db })
            .map_err(io_error)
    }

    fn next_id(&self) -> Result<u64, StorageError> {
        let txn = self.db.begin_write().map_err(io_error)?;
        let next = {
            let mut meta = txn.open_table(NEXT_ID).map_err(io_error)?;
            let current = meta
                .get(NEXT_ID_KEY)
                .map_err(io_error)?
                .map_or(1, |value| value.value() + 1);
            meta.insert(NEXT_ID_KEY, current).map_err(io_error)?;
            current
        };
        txn.commit().map_err(io_error)?;
        Ok(next)
    }

    fn rows(&self) -> Result<Vec<(u64, u64, Visit)>, StorageError> {
        let txn = self.db.begin_read().map_err(io_error)?;
        let table = match txn.open_table(VISITS) {
            Ok(table) => table,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(err) => return Err(io_error(err)),
        };
        let mut rows = Vec::new();
        for entry in table.iter().map_err(io_error)? {
            let (key, value) = entry.map_err(io_error)?;
            let (visited_ms, id) = key.value();
            let visit: Visit = serde_json::from_slice(value.value()).map_err(|err| {
                StorageError::Corrupt(format!("stored visit {id} is not valid JSON: {err}"))
            })?;
            rows.push((visited_ms, id, visit));
        }
        Ok(rows)
    }
}

impl HistoryStore for RedbHistoryStore {
    fn record(&self, visit: NewVisit) -> Result<VisitId, StorageError> {
        if visit.private {
            return Err(StorageError::Corrupt(
                "a private visit must never be written to disk".to_owned(),
            ));
        }
        let id = VisitId::new(self.next_id()?);
        let stored = Visit {
            id,
            url: visit.url,
            title: visit.title,
            visited_ms: visit.visited_ms,
            profile: visit.profile,
            container: visit.container,
        };
        let bytes = serde_json::to_vec(&stored)
            .map_err(|err| StorageError::Corrupt(format!("cannot encode a visit: {err}")))?;
        let txn = self.db.begin_write().map_err(io_error)?;
        {
            let mut table = txn.open_table(VISITS).map_err(io_error)?;
            table
                .insert((stored.visited_ms, id.get()), bytes.as_slice())
                .map_err(io_error)?;
        }
        txn.commit().map_err(io_error)?;
        Ok(id)
    }

    fn search(&self, query: &HistoryQuery) -> Result<Vec<Visit>, StorageError> {
        let needle = query
            .text
            .as_ref()
            .map(|text| text.to_lowercase())
            .filter(|text| !text.is_empty());
        let mut rows = self.rows()?;
        rows.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
        Ok(rows
            .into_iter()
            .map(|(_, _, visit)| visit)
            .filter(|visit| {
                query.from_ms.is_none_or(|from| visit.visited_ms >= from)
                    && query.to_ms.is_none_or(|to| visit.visited_ms <= to)
                    && query
                        .container
                        .is_none_or(|container| visit.container == container)
                    && needle.as_ref().is_none_or(|needle| {
                        visit.url.as_str().to_lowercase().contains(needle)
                            || visit.title.to_lowercase().contains(needle)
                    })
            })
            .skip(query.offset)
            .take(if query.limit == 0 { 100 } else { query.limit })
            .collect())
    }

    fn delete_range(&self, from_ms: u64, to_ms: u64) -> Result<u64, StorageError> {
        let doomed: Vec<(u64, u64)> = self
            .rows()?
            .into_iter()
            .filter(|(visited_ms, _, _)| *visited_ms >= from_ms && *visited_ms <= to_ms)
            .map(|(visited_ms, id, _)| (visited_ms, id))
            .collect();
        if doomed.is_empty() {
            return Ok(0);
        }
        let txn = self.db.begin_write().map_err(io_error)?;
        {
            let mut table = txn.open_table(VISITS).map_err(io_error)?;
            for key in &doomed {
                table.remove(*key).map_err(io_error)?;
            }
        }
        txn.commit().map_err(io_error)?;
        Ok(u64::try_from(doomed.len()).unwrap_or(u64::MAX))
    }

    fn clear(&self) -> Result<(), StorageError> {
        let txn = self.db.begin_write().map_err(io_error)?;
        match txn.delete_table(VISITS) {
            Ok(_) => {}
            Err(redb::TableError::TableDoesNotExist(_)) => {}
            Err(err) => return Err(io_error(err)),
        }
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
    use nexus_core::{ContainerId, ProfileId};
    use url::Url;

    fn visit(url: &str, title: &str, at: u64, container: u64) -> NewVisit {
        NewVisit {
            url: Url::parse(url).expect("url"),
            title: title.to_owned(),
            visited_ms: at,
            profile: ProfileId::new(1),
            container: ContainerId::new(container),
            private: false,
        }
    }

    fn store() -> RedbHistoryStore {
        RedbHistoryStore::in_memory().expect("in-memory store")
    }

    #[test]
    fn newest_first_order() {
        let store = store();
        store
            .record(visit("https://a.example/", "A", 1_000, 1))
            .expect("record");
        store
            .record(visit("https://b.example/", "B", 2_000, 1))
            .expect("record");
        let rows = store.search(&HistoryQuery::default()).expect("search");
        let titles: Vec<&str> = rows.iter().map(|visit| visit.title.as_str()).collect();
        assert_eq!(titles, vec!["B", "A"]);
    }

    #[test]
    fn text_search_matches_url_and_title_case_insensitively() {
        let store = store();
        store
            .record(visit("https://rust-lang.org/", "Rust", 1, 1))
            .expect("record");
        store
            .record(visit("https://example.com/", "Example", 2, 1))
            .expect("record");
        let query = HistoryQuery {
            text: Some("RUST".to_owned()),
            ..HistoryQuery::default()
        };
        let rows = store.search(&query).expect("search");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Rust");

        let by_url = HistoryQuery {
            text: Some("example.com".to_owned()),
            ..HistoryQuery::default()
        };
        assert_eq!(store.search(&by_url).expect("search").len(), 1);
    }

    #[test]
    fn container_and_time_filters_apply() {
        let store = store();
        store
            .record(visit("https://a.example/", "A", 1_000, 1))
            .expect("record");
        store
            .record(visit("https://a.example/", "A", 5_000, 2))
            .expect("record");
        let query = HistoryQuery {
            container: Some(ContainerId::new(2)),
            ..HistoryQuery::default()
        };
        assert_eq!(store.search(&query).expect("search").len(), 1);

        let ranged = HistoryQuery {
            from_ms: Some(2_000),
            ..HistoryQuery::default()
        };
        let rows = store.search(&ranged).expect("search");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].visited_ms, 5_000);
    }

    #[test]
    fn limit_and_offset_page_through() {
        let store = store();
        for at in 1..=5 {
            store
                .record(visit("https://a.example/", "A", at, 1))
                .expect("record");
        }
        let query = HistoryQuery {
            limit: 2,
            offset: 1,
            ..HistoryQuery::default()
        };
        let rows = store.search(&query).expect("search");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].visited_ms, 4);
        assert_eq!(rows[1].visited_ms, 3);
    }

    #[test]
    fn private_visits_are_refused() {
        let store = store();
        let mut private = visit("https://a.example/", "A", 1, 1);
        private.private = true;
        assert!(store.record(private).is_err());
        assert!(
            store
                .search(&HistoryQuery::default())
                .expect("search")
                .is_empty()
        );
    }

    #[test]
    fn delete_range_and_clear() {
        let store = store();
        for at in [1_000, 2_000, 3_000] {
            store
                .record(visit("https://a.example/", "A", at, 1))
                .expect("record");
        }
        assert_eq!(store.delete_range(1_500, 2_500).expect("delete"), 1);
        assert_eq!(
            store
                .search(&HistoryQuery::default())
                .expect("search")
                .len(),
            2
        );
        store.clear().expect("clear");
        assert!(
            store
                .search(&HistoryQuery::default())
                .expect("search")
                .is_empty()
        );
    }

    #[test]
    fn ids_are_unique_and_increasing() {
        let store = store();
        let first = store
            .record(visit("https://a.example/", "A", 1, 1))
            .expect("record");
        let second = store
            .record(visit("https://a.example/", "A", 1, 1))
            .expect("record");
        assert!(second.get() > first.get());
    }
}
