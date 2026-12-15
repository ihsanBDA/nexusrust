//! Plugin manifests and the permission model.
//!
//! A plugin can do exactly what its manifest lists, and nothing else. Unknown
//! permissions are rejected at load time instead of being ignored.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::ExtError;

/// Capabilities a plugin may request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Observe and block network requests.
    Network,
    /// Read and write plugin-scoped storage.
    Storage,
    /// List tabs and their URLs.
    Tabs,
    /// Inject scripts into pages.
    Scripting,
    /// Read or write the clipboard.
    Clipboard,
    /// Draw a sidebar panel.
    Sidebar,
    /// Add downloads.
    Downloads,
}

/// Where the plugin code lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginEntry {
    /// A sandboxed WASM module with its expected SHA-256.
    Wasm {
        /// Module path.
        path: PathBuf,
        /// Expected digest; an all-zero digest is rejected.
        sha256: [u8; 32],
    },
    /// A WebExtension `manifest.json`, translated by the adapter.
    WebExtension {
        /// Raw manifest text.
        manifest_json: String,
    },
}

/// A validated plugin manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    /// Stable id, lowercase letters, digits, dot, dash and underscore.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Semantic version, `major.minor.patch`.
    pub version: String,
    /// Granted capabilities, sorted and deduplicated.
    pub permissions: Vec<Permission>,
    /// Plugin code.
    pub entry: PluginEntry,
}

impl PluginManifest {
    /// Validates and normalises a manifest.
    pub fn new(
        id: &str,
        name: &str,
        version: &str,
        mut permissions: Vec<Permission>,
        entry: PluginEntry,
    ) -> Result<Self, ExtError> {
        if id.is_empty() || id.len() > 64 {
            return Err(ExtError::Manifest(format!(
                "id must be 1 to 64 characters, got {}",
                id.len()
            )));
        }
        if !id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
        {
            return Err(ExtError::Manifest(format!(
                "id must be lowercase letters, digits, dot, dash or underscore: {id:?}"
            )));
        }
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(ExtError::Manifest(
                "name must be 1 to 64 characters".to_owned(),
            ));
        }
        if !is_semver(version) {
            return Err(ExtError::Manifest(format!(
                "version must be major.minor.patch, got {version:?}"
            )));
        }
        if let PluginEntry::Wasm { sha256, .. } = &entry {
            if sha256.iter().all(|byte| *byte == 0) {
                return Err(ExtError::Integrity(
                    "WASM plugins need a non-zero SHA-256".to_owned(),
                ));
            }
        }
        permissions.sort_unstable();
        permissions.dedup();
        Ok(Self {
            id: id.to_owned(),
            name: name.to_owned(),
            version: version.to_owned(),
            permissions,
            entry,
        })
    }

    /// Whether a capability was granted.
    #[must_use]
    pub fn allows(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    /// Returns an error unless the capability was granted.
    pub fn require(
        &self,
        plugin: nexus_core::PluginId,
        permission: Permission,
    ) -> Result<(), ExtError> {
        if self.allows(permission) {
            Ok(())
        } else {
            Err(ExtError::PermissionDenied { plugin, permission })
        }
    }
}

fn is_semver(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::PluginId;

    fn entry() -> PluginEntry {
        PluginEntry::Wasm {
            path: PathBuf::from("plugin.wasm"),
            sha256: [7; 32],
        }
    }

    #[test]
    fn valid_manifest_is_accepted() {
        let manifest = PluginManifest::new(
            "ad-block.plus",
            "Ad Block Plus",
            "1.2.3",
            vec![Permission::Network, Permission::Storage],
            entry(),
        )
        .expect("valid manifest");
        assert!(manifest.allows(Permission::Network));
        assert!(!manifest.allows(Permission::Tabs));
    }

    #[test]
    fn permissions_are_sorted_and_deduplicated() {
        let manifest = PluginManifest::new(
            "notes",
            "Notes",
            "0.1.0",
            vec![Permission::Tabs, Permission::Storage, Permission::Tabs],
            entry(),
        )
        .expect("valid manifest");
        assert_eq!(
            manifest.permissions,
            vec![Permission::Storage, Permission::Tabs]
        );
    }

    #[test]
    fn uppercase_id_is_rejected() {
        assert!(PluginManifest::new("Notes", "Notes", "1.0.0", Vec::new(), entry()).is_err());
    }

    #[test]
    fn bad_version_is_rejected() {
        for version in ["1.0", "1.0.0.0", "v1.0.0", "1.0.x"] {
            assert!(
                PluginManifest::new("notes", "Notes", version, Vec::new(), entry()).is_err(),
                "{version}"
            );
        }
    }

    #[test]
    fn zero_hash_is_rejected() {
        let bad = PluginEntry::Wasm {
            path: PathBuf::from("plugin.wasm"),
            sha256: [0; 32],
        };
        assert!(PluginManifest::new("notes", "Notes", "1.0.0", Vec::new(), bad).is_err());
    }

    #[test]
    fn missing_permission_is_an_error() {
        let manifest = PluginManifest::new(
            "notes",
            "Notes",
            "1.0.0",
            vec![Permission::Storage],
            entry(),
        )
        .expect("valid manifest");
        assert_eq!(
            manifest.require(PluginId::new(1), Permission::Tabs),
            Err(ExtError::PermissionDenied {
                plugin: PluginId::new(1),
                permission: Permission::Tabs,
            })
        );
    }
}
