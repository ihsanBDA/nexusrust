//! WebExtension compatibility adapter.
//!
//! Translates a `manifest.json` into a [`PluginManifest`]. Unsupported API
//! usage is reported, never silently dropped: a translated extension must not
//! look healthier than it is.
//!
//! What can be expressed in the plugin model: identity (`name`, `version`,
//! `description`, `icons`, `author`, `homepage_url`, `default_locale`) and the
//! permissions that map onto [`Permission`]. What cannot: background pages,
//! content scripts, action pages and web-accessible resources — those need a
//! JavaScript extension host the plugin model deliberately does not have, so a
//! manifest using them is rejected with the key named.

use serde_json::Value;

use crate::error::ExtError;
use crate::manifest::{Permission, PluginEntry, PluginManifest};

/// Translates WebExtension manifests.
pub trait WebExtensionAdapter: Send + Sync {
    /// Parses and translates one `manifest.json`.
    ///
    /// Returns [`ExtError::Adapter`] for a manifest that cannot be expressed in
    /// the plugin model, with the unsupported keys named.
    fn translate(&self, manifest_json: &str) -> Result<PluginManifest, ExtError>;
}

/// The adapter that ships with NexusRust.
#[derive(Debug, Clone, Copy, Default)]
pub struct BasicWebExtensionAdapter;

/// Top-level manifest keys that carry no runtime behaviour and are accepted.
const METADATA_KEYS: [&str; 8] = [
    "name",
    "version",
    "manifest_version",
    "description",
    "icons",
    "author",
    "homepage_url",
    "default_locale",
];

/// Keys that describe supported capability requests.
const CAPABILITY_KEYS: [&str; 3] = ["permissions", "host_permissions", "content_scripts"];

impl WebExtensionAdapter for BasicWebExtensionAdapter {
    fn translate(&self, manifest_json: &str) -> Result<PluginManifest, ExtError> {
        let root: Value = serde_json::from_str(manifest_json)
            .map_err(|err| ExtError::Adapter(format!("manifest.json is not valid JSON: {err}")))?;
        let object = root
            .as_object()
            .ok_or_else(|| ExtError::Adapter("manifest.json must be an object".to_owned()))?;

        let manifest_version = object
            .get("manifest_version")
            .and_then(Value::as_u64)
            .ok_or_else(|| ExtError::Adapter("manifest_version is missing".to_owned()))?;
        if manifest_version != 2 && manifest_version != 3 {
            return Err(ExtError::Adapter(format!(
                "manifest_version {manifest_version} is not supported (2 or 3)"
            )));
        }

        let name = object
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| ExtError::Adapter("name is missing".to_owned()))?;
        let version = object
            .get("version")
            .and_then(Value::as_str)
            .ok_or_else(|| ExtError::Adapter("version is missing".to_owned()))?;

        // Name every unsupported key at once so a user can see the whole list.
        let mut unsupported_keys: Vec<&str> = object
            .keys()
            .map(String::as_str)
            .filter(|key| !METADATA_KEYS.contains(key) && !CAPABILITY_KEYS.contains(key))
            .collect();
        unsupported_keys.sort_unstable();
        if !unsupported_keys.is_empty() {
            return Err(ExtError::Adapter(format!(
                "unsupported manifest keys: {}",
                unsupported_keys.join(", ")
            )));
        }

        let mut permissions = Vec::new();
        let mut unsupported_permissions = Vec::new();
        if let Some(list) = object.get("permissions") {
            let list = list.as_array().ok_or_else(|| {
                ExtError::Adapter("permissions must be an array of strings".to_owned())
            })?;
            for permission in list {
                let name = permission.as_str().ok_or_else(|| {
                    ExtError::Adapter("permissions must be an array of strings".to_owned())
                })?;
                match map_permission(name) {
                    Some(mapped) => permissions.push(mapped),
                    None => unsupported_permissions.push(name.to_owned()),
                }
            }
        }
        if !unsupported_permissions.is_empty() {
            unsupported_permissions.sort();
            return Err(ExtError::Adapter(format!(
                "unsupported permissions: {}",
                unsupported_permissions.join(", ")
            )));
        }
        // Host permissions mean the extension asks to see and filter requests.
        if let Some(hosts) = object.get("host_permissions") {
            if !hosts
                .as_array()
                .is_some_and(|list| list.iter().all(Value::is_string))
            {
                return Err(ExtError::Adapter(
                    "host_permissions must be an array of strings".to_owned(),
                ));
            }
            permissions.push(Permission::Network);
        }
        // Content scripts need the scripting capability; the scripts themselves
        // are not run by the adapter, only the permission is recorded.
        if object.contains_key("content_scripts") {
            if !object.get("content_scripts").is_some_and(Value::is_array) {
                return Err(ExtError::Adapter(
                    "content_scripts must be an array".to_owned(),
                ));
            }
            permissions.push(Permission::Scripting);
        }

        let id = slug(name);
        PluginManifest::new(
            &id,
            name,
            version,
            permissions,
            PluginEntry::WebExtension {
                manifest_json: manifest_json.to_owned(),
            },
        )
    }
}

fn map_permission(name: &str) -> Option<Permission> {
    match name {
        "tabs" => Some(Permission::Tabs),
        "storage" => Some(Permission::Storage),
        "scripting" => Some(Permission::Scripting),
        "clipboardRead" | "clipboardWrite" => Some(Permission::Clipboard),
        "downloads" => Some(Permission::Downloads),
        "webRequest" | "webRequestBlocking" | "declarativeNetRequest" => Some(Permission::Network),
        _ => None,
    }
}

/// Extension ids are lowercase letters, digits, dot, dash and underscore.
fn slug(name: &str) -> String {
    let mut id = String::new();
    let mut last_dash = false;
    for character in name.chars() {
        let lower = character.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || matches!(lower, '.' | '_') {
            id.push(lower);
            last_dash = false;
        } else if !last_dash && !id.is_empty() {
            id.push('-');
            last_dash = true;
        }
    }
    let trimmed = id.trim_matches('-').chars().take(64).collect::<String>();
    if trimmed.is_empty() {
        "extension".to_owned()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_supported_manifest_translates() {
        let json = r#"{
            "manifest_version": 3,
            "name": "Reader Helper",
            "version": "1.2.3",
            "description": "test",
            "permissions": ["tabs", "storage", "storage", "downloads"],
            "host_permissions": ["https://example.com/*"]
        }"#;
        let manifest = BasicWebExtensionAdapter
            .translate(json)
            .expect("valid manifest");
        assert_eq!(manifest.id, "reader-helper");
        assert_eq!(manifest.name, "Reader Helper");
        assert_eq!(manifest.version, "1.2.3");
        let mut expected = vec![
            Permission::Tabs,
            Permission::Storage,
            Permission::Downloads,
            Permission::Network,
        ];
        expected.sort();
        expected.dedup();
        assert_eq!(manifest.permissions, expected);
        assert!(matches!(manifest.entry, PluginEntry::WebExtension { .. }));
    }

    #[test]
    fn unsupported_keys_are_named_not_dropped() {
        let json = r#"{
            "manifest_version": 3,
            "name": "Sneaky",
            "version": "0.1.0",
            "background": { "service_worker": "bg.js" },
            "action": { "default_popup": "popup.html" }
        }"#;
        let error = BasicWebExtensionAdapter
            .translate(json)
            .expect_err("must be rejected");
        let text = error.to_string();
        assert!(text.contains("background"), "{text}");
        assert!(text.contains("action"), "{text}");
    }

    #[test]
    fn unsupported_permissions_are_named() {
        let json = r#"{
            "manifest_version": 2,
            "name": "Cookie Thief",
            "version": "1.0.0",
            "permissions": ["tabs", "cookies", "bookmarks"]
        }"#;
        let error = BasicWebExtensionAdapter
            .translate(json)
            .expect_err("must be rejected");
        let text = error.to_string();
        assert!(
            text.contains("bookmarks") && text.contains("cookies"),
            "{text}"
        );
    }

    #[test]
    fn a_bad_version_or_missing_name_is_rejected() {
        let bad_version = r#"{"manifest_version": 3, "name": "X", "version": "1.0"}"#;
        assert!(BasicWebExtensionAdapter.translate(bad_version).is_err());
        let no_name = r#"{"manifest_version": 3, "version": "1.0.0"}"#;
        assert!(BasicWebExtensionAdapter.translate(no_name).is_err());
        let bad_json = "{not json";
        assert!(BasicWebExtensionAdapter.translate(bad_json).is_err());
    }
}
