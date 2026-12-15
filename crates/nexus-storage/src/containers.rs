//! Container persistence.
//!
//! One small JSON document next to the session: containers are user-authored
//! and few, so a text file is easier to inspect and back up than another table.
//! Writes go through a temporary file and a rename, so a crash mid-write leaves
//! the previous list intact.

use std::path::{Path, PathBuf};

use nexus_core::ContainerId;
use nexus_privacy::{Container, ContainerStore, PrivacyError};

use crate::error::StorageError;

/// Containers stored as `<profile>/containers.json`.
#[derive(Debug)]
pub struct JsonContainerStore {
    path: PathBuf,
}

impl JsonContainerStore {
    /// A store at an explicit path. The file is not read until [`Self::list`].
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// A store inside a profile directory.
    #[must_use]
    pub fn in_profile(profile: &Path) -> Self {
        Self::new(profile.join("containers.json"))
    }

    /// Path of the backing file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> Result<Vec<Container>, StorageError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => {
                return Err(StorageError::Io(format!(
                    "cannot read {}: {err}",
                    self.path.display()
                )));
            }
        };
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        serde_json::from_str(&text).map_err(|err| {
            StorageError::Corrupt(format!(
                "{} is not a container list: {err}",
                self.path.display()
            ))
        })
    }

    fn write(&self, containers: &[Container]) -> Result<(), StorageError> {
        if let Some(parent) = self.path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|err| {
                StorageError::Io(format!("cannot create {}: {err}", parent.display()))
            })?;
        }
        let json = serde_json::to_string_pretty(containers)
            .map_err(|err| StorageError::Corrupt(format!("cannot encode containers: {err}")))?;
        let temporary = self.path.with_extension("json.tmp");
        std::fs::write(&temporary, json).map_err(|err| {
            StorageError::Io(format!("cannot write {}: {err}", temporary.display()))
        })?;
        std::fs::rename(&temporary, &self.path).map_err(|err| {
            StorageError::Io(format!("cannot replace {}: {err}", self.path.display()))
        })
    }
}

impl ContainerStore for JsonContainerStore {
    fn list(&self) -> Result<Vec<Container>, PrivacyError> {
        self.read().map_err(into_privacy)
    }

    fn upsert(&self, container: &Container) -> Result<(), PrivacyError> {
        let mut containers = self.read().map_err(into_privacy)?;
        match containers
            .iter_mut()
            .find(|existing| existing.id == container.id)
        {
            Some(existing) => *existing = container.clone(),
            None => containers.push(container.clone()),
        }
        self.write(&containers).map_err(into_privacy)
    }

    fn delete(&self, id: ContainerId) -> Result<(), PrivacyError> {
        let mut containers = self.read().map_err(into_privacy)?;
        let before = containers.len();
        containers.retain(|container| container.id != id);
        if containers.len() == before {
            return Ok(());
        }
        self.write(&containers).map_err(into_privacy)
    }
}

fn into_privacy(err: StorageError) -> PrivacyError {
    PrivacyError::Storage(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "nexus-containers-{tag}-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ))
    }

    fn container(id: u64, name: &str) -> Container {
        Container::new(ContainerId::new(id), name, "3b82f6", None).expect("valid container")
    }

    #[test]
    fn missing_file_is_an_empty_list() {
        let store = JsonContainerStore::new(temp_path("missing"));
        assert_eq!(store.list().expect("list"), Vec::new());
    }

    #[test]
    fn containers_survive_a_reopen_and_keep_their_order() {
        let path = temp_path("roundtrip");
        let store = JsonContainerStore::new(&path);
        store.upsert(&container(2, "Work")).expect("upsert");
        store.upsert(&container(3, "Shopping")).expect("upsert");

        let reopened = JsonContainerStore::new(&path);
        let names: Vec<String> = reopened
            .list()
            .expect("list")
            .into_iter()
            .map(|container| container.name)
            .collect();
        assert_eq!(names, vec!["Work".to_owned(), "Shopping".to_owned()]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn upsert_replaces_in_place() {
        let path = temp_path("upsert");
        let store = JsonContainerStore::new(&path);
        store.upsert(&container(2, "Work")).expect("upsert");
        store.upsert(&container(2, "Client")).expect("replace");
        let containers = store.list().expect("list");
        assert_eq!(containers.len(), 1);
        assert_eq!(containers[0].name, "Client");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delete_removes_one_and_unknown_ids_are_harmless() {
        let path = temp_path("delete");
        let store = JsonContainerStore::new(&path);
        store.upsert(&container(2, "Work")).expect("upsert");
        store.upsert(&container(3, "Shop")).expect("upsert");
        store.delete(ContainerId::new(2)).expect("delete");
        store.delete(ContainerId::new(9)).expect("unknown id");
        let remaining = store.list().expect("list");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].name, "Shop");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_corrupt_document_is_reported_not_ignored() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "{not json").expect("write");
        let store = JsonContainerStore::new(&path);
        assert!(store.list().is_err());
        let _ = std::fs::remove_file(&path);
    }
}
