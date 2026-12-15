//! Plugin runtime contract.

use nexus_core::PluginId;

use crate::error::ExtError;
use crate::manifest::{Permission, PluginManifest};

/// Extension point a plugin may hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginHook {
    /// Inspect or block a request.
    OnRequest,
    /// Observe a finished page load.
    OnPageLoad,
    /// Render a sidebar panel.
    OnSidebarRender,
    /// Contribute omnibox suggestions.
    OnOmniboxInput,
    /// Observe a closed tab.
    OnTabClosed,
}

/// A loaded plugin, as shown in the extensions page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    /// Plugin id.
    pub id: PluginId,
    /// Display name.
    pub name: String,
    /// Version.
    pub version: String,
    /// Granted capabilities.
    pub permissions: Vec<Permission>,
}

/// Loads and runs sandboxed plugins.
///
/// A plugin runs with no ambient authority: filesystem, network and clock are
/// only reachable through host functions gated by [`Permission`].
pub trait PluginRuntime: Send + Sync {
    /// Validates, loads and registers a plugin.
    fn load(&mut self, manifest: PluginManifest) -> Result<PluginId, ExtError>;
    /// Unloads a plugin and releases its instance.
    fn unload(&mut self, id: PluginId) -> Result<(), ExtError>;
    /// Calls a hook with a JSON payload and returns the JSON reply.
    fn call(&mut self, id: PluginId, hook: PluginHook, payload: &[u8])
    -> Result<Vec<u8>, ExtError>;
    /// Loaded plugins.
    fn list(&self) -> Vec<PluginInfo>;
}
