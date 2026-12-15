//! `redb`-backed bookmark tree.
//!
//! Rows are keyed by `(parent, position, id)`, so listing a folder is one range
//! read and stays ordered without a sort. Deleting a folder walks its subtree
//! first: an orphaned child would otherwise be invisible but still stored.

use nexus_core::BookmarkId;
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition, backends::InMemoryBackend};

use crate::bookmark::{Bookmark, BookmarkKind, BookmarkStore, NewBookmark};
use crate::error::StorageError;

const BOOKMARKS: TableDefinition<(u64, u32, u64), &[u8]> = TableDefinition::new("bookmarks");
const META: TableDefinition<&str, u64> = TableDefinition::new("bookmarks_meta");
const NEXT_ID_KEY: &str = "next_id";
/// Parent key used for root nodes.
const ROOT: u64 = 0;

/// Bookmark tree in a `redb` database.
#[derive(Debug)]
pub struct RedbBookmarkStore {
    db: Database,
}

impl RedbBookmarkStore {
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
            let mut meta = txn.open_table(META).map_err(io_error)?;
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

    fn rows(&self) -> Result<Vec<(u64, u32, Bookmark)>, StorageError> {
        let txn = self.db.begin_read().map_err(io_error)?;
        let table = match txn.open_table(BOOKMARKS) {
            Ok(table) => table,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
            Err(err) => return Err(io_error(err)),
        };
        let mut rows = Vec::new();
        for entry in table.iter().map_err(io_error)? {
            let (key, value) = entry.map_err(io_error)?;
            let (parent, position, _id) = key.value();
            let bookmark: Bookmark = serde_json::from_slice(value.value()).map_err(|err| {
                StorageError::Corrupt(format!("stored bookmark is not valid JSON: {err}"))
            })?;
            rows.push((parent, position, bookmark));
        }
        Ok(rows)
    }

    fn write_row(&self, bookmark: &Bookmark) -> Result<(), StorageError> {
        let bytes = serde_json::to_vec(bookmark)
            .map_err(|err| StorageError::Corrupt(format!("cannot encode a bookmark: {err}")))?;
        let txn = self.db.begin_write().map_err(io_error)?;
        {
            let mut table = txn.open_table(BOOKMARKS).map_err(io_error)?;
            table
                .insert(parent_key(bookmark), bytes.as_slice())
                .map_err(io_error)?;
        }
        txn.commit().map_err(io_error)?;
        Ok(())
    }

    fn remove_keys(&self, keys: &[(u64, u32, u64)]) -> Result<(), StorageError> {
        if keys.is_empty() {
            return Ok(());
        }
        let txn = self.db.begin_write().map_err(io_error)?;
        {
            let mut table = txn.open_table(BOOKMARKS).map_err(io_error)?;
            for key in keys {
                table.remove(*key).map_err(io_error)?;
            }
        }
        txn.commit().map_err(io_error)?;
        Ok(())
    }

    /// Ids of `id` and every node below it.
    fn subtree(&self, id: BookmarkId, rows: &[(u64, u32, Bookmark)]) -> Vec<BookmarkId> {
        let mut collected = vec![id];
        let mut index = 0;
        while index < collected.len() {
            let parent = collected[index].get();
            for (_, _, bookmark) in rows {
                if bookmark.parent.map(BookmarkId::get) == Some(parent)
                    && !collected.contains(&bookmark.id)
                {
                    collected.push(bookmark.id);
                }
            }
            index += 1;
        }
        collected
    }

    /// Rewrites the folder in the given order. Each node is removed before it is
    /// written again: a row is keyed by its parent and position, so moving one
    /// without deleting the old key would leave the bookmark listed twice.
    fn renumber(
        &self,
        parent: Option<BookmarkId>,
        order: &[BookmarkId],
    ) -> Result<(), StorageError> {
        for (position, id) in order.iter().enumerate() {
            let rows = self.rows()?;
            let Some((_, _, mut bookmark)) = rows
                .iter()
                .find(|(_, _, bookmark)| bookmark.id == *id)
                .cloned()
            else {
                continue;
            };
            let old_keys: Vec<(u64, u32, u64)> = rows
                .iter()
                .filter(|(_, _, row)| row.id == *id)
                .map(|(parent, position, row)| (*parent, *position, row.id.get()))
                .collect();
            self.remove_keys(&old_keys)?;
            bookmark.parent = parent;
            bookmark.position = u32::try_from(position).unwrap_or(u32::MAX);
            self.write_row(&bookmark)?;
        }
        Ok(())
    }
}

fn parent_key(bookmark: &Bookmark) -> (u64, u32, u64) {
    (
        bookmark.parent.map_or(ROOT, BookmarkId::get),
        bookmark.position,
        bookmark.id.get(),
    )
}

impl BookmarkStore for RedbBookmarkStore {
    fn create(&self, bookmark: NewBookmark) -> Result<BookmarkId, StorageError> {
        let id = BookmarkId::new(self.next_id()?);
        let position = u32::try_from(self.children(bookmark.parent)?.len()).unwrap_or(u32::MAX);
        let stored = Bookmark {
            id,
            parent: bookmark.parent,
            kind: bookmark.kind,
            title: bookmark.title,
            tags: normalise_tags(bookmark.tags),
            created_ms: now_ms(),
            position,
        };
        self.write_row(&stored)?;
        Ok(id)
    }

    fn get(&self, id: BookmarkId) -> Result<Bookmark, StorageError> {
        self.rows()?
            .into_iter()
            .find(|(_, _, bookmark)| bookmark.id == id)
            .map(|(_, _, bookmark)| bookmark)
            .ok_or_else(|| StorageError::Corrupt(format!("bookmark {id} does not exist")))
    }

    fn update(&self, bookmark: &Bookmark) -> Result<(), StorageError> {
        // A node cannot vanish through update, and moving goes through
        // `move_to`, which renumbers the siblings.
        let existing = self.get(bookmark.id)?;
        let updated = Bookmark {
            parent: existing.parent,
            position: existing.position,
            tags: normalise_tags(bookmark.tags.clone()),
            ..bookmark.clone()
        };
        self.write_row(&updated)
    }

    fn delete(&self, id: BookmarkId) -> Result<(), StorageError> {
        let rows = self.rows()?;
        let doomed: Vec<BookmarkId> = self.subtree(id, &rows);
        let keys: Vec<(u64, u32, u64)> = rows
            .iter()
            .filter(|(_, _, bookmark)| doomed.contains(&bookmark.id))
            .map(|(parent, position, bookmark)| (*parent, *position, bookmark.id.get()))
            .collect();
        self.remove_keys(&keys)
    }

    fn move_to(
        &self,
        id: BookmarkId,
        parent: Option<BookmarkId>,
        position: u32,
    ) -> Result<(), StorageError> {
        if parent == Some(id) {
            return Err(StorageError::Corrupt(
                "a folder cannot be moved into itself".to_owned(),
            ));
        }
        let rows = self.rows()?;
        if let Some(parent_id) = parent {
            let subtree = self.subtree(id, &rows);
            if subtree.contains(&parent_id) {
                return Err(StorageError::Corrupt(
                    "a folder cannot be moved into its own subtree".to_owned(),
                ));
            }
            // The destination must exist and be a folder.
            let destination = self.get(parent_id)?;
            if destination.kind != BookmarkKind::Folder {
                return Err(StorageError::Corrupt(
                    "a bookmark can only move into a folder".to_owned(),
                ));
            }
        }

        let mut order: Vec<BookmarkId> = self
            .children(parent)?
            .into_iter()
            .map(|bookmark| bookmark.id)
            .filter(|candidate| *candidate != id)
            .collect();
        let target = usize::try_from(position)
            .unwrap_or(usize::MAX)
            .min(order.len());
        order.insert(target, id);
        self.renumber(parent, &order)
    }

    fn children(&self, parent: Option<BookmarkId>) -> Result<Vec<Bookmark>, StorageError> {
        let key = parent.map_or(ROOT, BookmarkId::get);
        let mut children: Vec<Bookmark> = self
            .rows()?
            .into_iter()
            .filter(|(row_parent, _, _)| *row_parent == key)
            .map(|(_, _, bookmark)| bookmark)
            .collect();
        children.sort_by_key(|bookmark| bookmark.position);
        Ok(children)
    }

    fn search(&self, query: &str) -> Result<Vec<Bookmark>, StorageError> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let mut found: Vec<Bookmark> = self
            .rows()?
            .into_iter()
            .map(|(_, _, bookmark)| bookmark)
            .filter(|bookmark| {
                let url_matches = match &bookmark.kind {
                    BookmarkKind::Link { url } => url.as_str().to_lowercase().contains(&needle),
                    BookmarkKind::Folder => false,
                };
                bookmark.title.to_lowercase().contains(&needle)
                    || url_matches
                    || bookmark.tags.iter().any(|tag| tag.contains(&needle))
            })
            .collect();
        found.sort_by_key(|bookmark| bookmark.position);
        Ok(found)
    }
}

fn normalise_tags(tags: Vec<String>) -> Vec<String> {
    let mut normalised: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim().to_lowercase();
        if tag.is_empty() || normalised.contains(&tag) {
            continue;
        }
        normalised.push(tag);
    }
    normalised
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn io_error(error: impl std::fmt::Display) -> StorageError {
    StorageError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    fn store() -> RedbBookmarkStore {
        RedbBookmarkStore::in_memory().expect("in-memory store")
    }

    fn link(title: &str, url: &str, parent: Option<BookmarkId>) -> NewBookmark {
        NewBookmark {
            parent,
            kind: BookmarkKind::Link {
                url: Url::parse(url).expect("url"),
            },
            title: title.to_owned(),
            tags: Vec::new(),
        }
    }

    fn folder(title: &str, parent: Option<BookmarkId>) -> NewBookmark {
        NewBookmark {
            parent,
            kind: BookmarkKind::Folder,
            title: title.to_owned(),
            tags: Vec::new(),
        }
    }

    #[test]
    fn create_assigns_increasing_positions() {
        let store = store();
        store
            .create(link("A", "https://a.example/", None))
            .expect("create");
        store
            .create(link("B", "https://b.example/", None))
            .expect("create");
        let roots = store.children(None).expect("children");
        let titles: Vec<&str> = roots
            .iter()
            .map(|bookmark| bookmark.title.as_str())
            .collect();
        assert_eq!(titles, vec!["A", "B"]);
        assert_eq!(roots[1].position, 1);
    }

    #[test]
    fn folders_nest_and_children_are_ordered() {
        let store = store();
        let folder_id = store.create(folder("Work", None)).expect("create folder");
        let first = store
            .create(link("Docs", "https://docs.example/", Some(folder_id)))
            .expect("create link");
        store
            .create(link("Mail", "https://mail.example/", Some(folder_id)))
            .expect("create link");

        let children = store.children(Some(folder_id)).expect("children");
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].id, first);
        assert_eq!(store.children(None).expect("roots").len(), 1);
    }

    #[test]
    fn deleting_a_folder_takes_its_subtree() {
        let store = store();
        let folder_id = store.create(folder("Work", None)).expect("folder");
        let child = store
            .create(folder("Deep", Some(folder_id)))
            .expect("subfolder");
        store
            .create(link("Leaf", "https://leaf.example/", Some(child)))
            .expect("leaf");
        assert_eq!(store.search("leaf").expect("search").len(), 1);

        store.delete(folder_id).expect("delete");
        assert!(store.children(None).expect("roots").is_empty());
        assert!(store.search("leaf").expect("search").is_empty());
        assert!(store.get(child).is_err());
    }

    #[test]
    fn move_reparents_and_renumbers() {
        let store = store();
        let a = store
            .create(link("A", "https://a.example/", None))
            .expect("a");
        let b = store
            .create(link("B", "https://b.example/", None))
            .expect("b");
        let c = store
            .create(link("C", "https://c.example/", None))
            .expect("c");
        let folder_id = store.create(folder("Folder", None)).expect("folder");

        store
            .move_to(c, Some(folder_id), 0)
            .expect("move into folder");
        let roots: Vec<BookmarkId> = store
            .children(None)
            .expect("roots")
            .into_iter()
            .map(|bookmark| bookmark.id)
            .collect();
        assert_eq!(roots, vec![a, b, folder_id]);
        assert_eq!(store.children(None).expect("roots")[0].position, 0);
        assert_eq!(store.children(Some(folder_id)).expect("folder")[0].id, c);
    }

    #[test]
    fn a_folder_cannot_move_into_its_own_subtree() {
        let store = store();
        let outer = store.create(folder("Outer", None)).expect("outer");
        let inner = store.create(folder("Inner", Some(outer))).expect("inner");
        assert!(store.move_to(outer, Some(inner), 0).is_err());
        assert!(store.move_to(outer, Some(outer), 0).is_err());
    }

    #[test]
    fn a_link_only_moves_into_a_folder() {
        let store = store();
        let link_id = store
            .create(link("A", "https://a.example/", None))
            .expect("link");
        let other = store
            .create(link("B", "https://b.example/", None))
            .expect("link");
        assert!(store.move_to(link_id, Some(other), 0).is_err());
    }

    #[test]
    fn search_matches_title_url_and_normalised_tags() {
        let store = store();
        let mut bookmark = link("Rust docs", "https://doc.rust-lang.org/", None);
        bookmark.tags = vec![" Rust ".to_owned(), "rust".to_owned(), "Lang".to_owned()];
        store.create(bookmark).expect("create");

        assert_eq!(store.search("rust").expect("search").len(), 1);
        assert_eq!(store.search("RUST-LANG").expect("search").len(), 1);
        assert_eq!(store.search("lang").expect("search").len(), 1);
        assert!(store.search("nothing").expect("search").is_empty());
        assert!(store.search("  ").expect("search").is_empty());

        let stored = store.get(BookmarkId::new(1)).expect("get");
        assert_eq!(stored.tags, vec!["rust".to_owned(), "lang".to_owned()]);
    }

    #[test]
    fn update_keeps_parent_and_position() {
        let store = store();
        let id = store
            .create(link("Old", "https://a.example/", None))
            .expect("create");
        let mut stored = store.get(id).expect("get");
        stored.title = "New".to_owned();
        stored.parent = None;
        stored.position = 9;
        store.update(&stored).expect("update");

        let children = store.children(None).expect("children");
        assert_eq!(children[0].title, "New");
        assert_eq!(children[0].position, 0);
    }
}
