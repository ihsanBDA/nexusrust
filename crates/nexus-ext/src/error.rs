//! Extension failures.

use nexus_core::PluginId;

use crate::manifest::Permission;

/// Failure from the extension layer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExtError {
    /// The manifest is malformed or incomplete.
    #[error("invalid manifest: {0}")]
    Manifest(String),
    /// The plugin asked for a capability it was not granted.
    #[error("plugin {plugin} is missing permission {permission:?}")]
    PermissionDenied {
        /// Plugin that asked.
        plugin: PluginId,
        /// Capability it needs.
        permission: Permission,
    },
    /// No plugin with this id is loaded.
    #[error("plugin not found: {0}")]
    PluginNotFound(PluginId),
    /// The WASM module failed to load or trapped.
    #[error("plugin runtime error: {0}")]
    Runtime(String),
    /// The module hash does not match the manifest.
    #[error("plugin integrity check failed: {0}")]
    Integrity(String),
    /// A WebExtension manifest cannot be translated.
    #[error("webextension adapter: {0}")]
    Adapter(String),
}
