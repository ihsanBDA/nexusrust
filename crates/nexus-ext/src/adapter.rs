//! WebExtension compatibility adapter.
//!
//! Translates a `manifest.json` into a [`PluginManifest`]. Unsupported API
//! usage is reported, never silently dropped: a translated extension must not
//! look healthier than it is.

use crate::error::ExtError;
use crate::manifest::PluginManifest;

/// Translates WebExtension manifests.
pub trait WebExtensionAdapter: Send + Sync {
    /// Parses and translates one `manifest.json`.
    ///
    /// Returns [`ExtError::Adapter`] for a manifest that cannot be expressed in
    /// the plugin model, with the unsupported keys named.
    fn translate(&self, manifest_json: &str) -> Result<PluginManifest, ExtError>;
}
