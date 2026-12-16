//! Loading WASM plugins from disk.
//!
//! A plugin is one directory under `<profile>/plugins`:
//!
//! ```text
//! <dir>/<plugin-id>/
//!     manifest.json   { name, version, permissions, wasm, sha256 }
//!     plugin.wasm
//! ```
//!
//! The directory name is the plugin id. The `sha256` in the manifest is checked
//! against the module bytes before the runtime instantiates it, so a swapped
//! module fails loudly instead of running.

use std::path::{Component, Path};

use serde::Deserialize;

use crate::error::ExtError;
use crate::manifest::{Permission, PluginEntry, PluginManifest};
use crate::runtime::PluginRuntime;
use nexus_core::PluginId;

/// The manifest file inside a plugin directory.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PluginFile {
    name: String,
    version: String,
    #[serde(default)]
    permissions: Vec<Permission>,
    wasm: String,
    sha256: String,
}

/// Loads every plugin directory under `dir` into `runtime`, returning their ids
/// in name order.
///
/// A missing `dir` is not an error: on a fresh profile it does not exist yet.
pub fn load_plugins(
    runtime: &mut dyn PluginRuntime,
    dir: &Path,
) -> Result<Vec<PluginId>, ExtError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(ExtError::Runtime(format!(
                "cannot read the plugin directory {}: {err}",
                dir.display()
            )));
        }
    };

    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry
            .map_err(|err| ExtError::Runtime(format!("cannot list {}: {err}", dir.display())))?;
        let path = entry.path();
        let hidden = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with('.'));
        if path.is_dir() && !hidden {
            folders.push(path);
        }
    }
    folders.sort();

    let mut loaded = Vec::new();
    for folder in folders {
        let id = folder
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let manifest_path = folder.join("manifest.json");
        let text = std::fs::read_to_string(&manifest_path).map_err(|err| {
            ExtError::Manifest(format!(
                "{}: cannot read manifest.json: {err}",
                folder.display()
            ))
        })?;
        let file: PluginFile = serde_json::from_str(&text).map_err(|err| {
            ExtError::Manifest(format!(
                "{}: invalid manifest.json: {err}",
                folder.display()
            ))
        })?;
        let relative = Path::new(&file.wasm);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| matches!(component, Component::ParentDir | Component::RootDir))
        {
            return Err(ExtError::Manifest(format!(
                "{id}: the wasm path must stay inside the plugin directory"
            )));
        }
        let wasm_path = folder.join(relative);
        let digest = decode_hex32(&file.sha256)
            .ok_or_else(|| ExtError::Manifest(format!("{id}: sha256 must be 64 hex digits")))?;
        let manifest = PluginManifest::new(
            id,
            &file.name,
            &file.version,
            file.permissions,
            PluginEntry::Wasm {
                path: wasm_path,
                sha256: digest,
            },
        )
        .map_err(|err| ExtError::Manifest(format!("{id}: {err}")))?;
        loaded.push(runtime.load(manifest)?);
    }
    Ok(loaded)
}

fn decode_hex32(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (index, pair) in text.as_bytes().chunks(2).enumerate() {
        out[index] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::WasmPlugins;
    use sha2::{Digest, Sha256};

    /// A module that answers every hook with an empty reply.
    const IDLE_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "nexus_alloc") (param i32) (result i32) (i32.const 64))
  (func (export "nexus_hook") (param i32 i32 i32) (result i64) (i64.const 0)))
"#;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nexus-plugins-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn write_plugin(root: &Path, id: &str, digest: &str) {
        let folder = root.join(id);
        std::fs::create_dir_all(&folder).expect("plugin dir");
        std::fs::write(folder.join("plugin.wasm"), IDLE_WAT).expect("wasm");
        let manifest = format!(
            r#"{{"name":"Idle","version":"0.1.0","permissions":["storage"],"wasm":"plugin.wasm","sha256":"{}"}}"#,
            if digest.is_empty() {
                let bytes: [u8; 32] = Sha256::digest(IDLE_WAT.as_bytes()).into();
                bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
            } else {
                digest.to_owned()
            }
        );
        std::fs::write(folder.join("manifest.json"), manifest).expect("manifest");
    }

    #[test]
    fn a_plugin_directory_loads_and_answers_a_hook() {
        let dir = scratch("ok");
        write_plugin(&dir, "idle.test", "");
        let mut runtime = WasmPlugins::new();
        let ids = load_plugins(&mut runtime, &dir).expect("load");
        assert_eq!(ids.len(), 1);
        assert_eq!(runtime.list()[0].name, "Idle");
        let reply = runtime
            .call(ids[0], crate::PluginHook::OnPageLoad, b"{}")
            .expect("call");
        assert!(reply.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_digest_fails_load() {
        let dir = scratch("badhash");
        write_plugin(&dir, "bad.hash", &"11".repeat(32));
        let mut runtime = WasmPlugins::new();
        assert!(matches!(
            load_plugins(&mut runtime, &dir),
            Err(ExtError::Integrity(_))
        ));
        assert!(runtime.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_directory_is_empty_but_a_broken_plugin_is_an_error() {
        let mut runtime = WasmPlugins::new();
        assert!(
            load_plugins(&mut runtime, &scratch("missing").join("nope"))
                .expect("missing ok")
                .is_empty()
        );

        let dir = scratch("broken");
        std::fs::create_dir_all(dir.join("half")).expect("mkdir");
        std::fs::write(dir.join("half").join("manifest.json"), "{oops").expect("write");
        assert!(load_plugins(&mut runtime, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wasm_path_may_not_escape_the_plugin_folder() {
        let dir = scratch("escape");
        let folder = dir.join("escape.test");
        std::fs::create_dir_all(&folder).expect("mkdir");
        std::fs::write(
            folder.join("manifest.json"),
            r#"{"name":"E","version":"0.1.0","permissions":[],"wasm":"../evil.wasm","sha256":""}"#,
        )
        .expect("write");
        let mut runtime = WasmPlugins::new();
        assert!(load_plugins(&mut runtime, &dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
