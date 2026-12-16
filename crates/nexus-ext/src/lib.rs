#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Extension boundary: sandboxed WASM plugins and a WebExtension adapter.
//!
//! Phase 0 defines the manifest, the permission model and the runtime
//! contract. Phase 4 implements the runtime over `wasmtime`.

pub mod adapter;
pub mod error;
pub mod loader;
pub mod manifest;
pub mod runtime;
pub mod wasm;

pub use adapter::{BasicWebExtensionAdapter, WebExtensionAdapter};
pub use error::ExtError;
pub use loader::load_plugins;
pub use manifest::{Permission, PluginEntry, PluginManifest};
pub use runtime::{PluginHook, PluginInfo, PluginRuntime};
pub use wasm::WasmPlugins;
