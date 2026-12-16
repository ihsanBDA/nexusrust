//! Sandboxed WASM plugin runtime, backed by `wasmi`.
//!
//! A plugin is a module with two exports and nothing else:
//!
//! ```wat
//! (export "nexus_alloc" (func (param i32) (result i32)))
//! (export "nexus_hook" (func (param i32 i32 i32) (result i64)))
//! ```
//!
//! `nexus_alloc(len)` returns a guest pointer the host may write `len` bytes to.
//! `nexus_hook(hook, ptr, len)` reads the request there and returns
//! `(ptr << 32) | len` for the reply, or `0` for an empty reply.
//!
//! No imports are linked: a module that imports anything fails to load. That is
//! the permission model in the strongest form the phase has — filesystem,
//! network and clock are reachable only through host functions, and none are
//! exported yet. Permissions in the manifest are recorded and shown; they gate
//! the host functions as those land.

use std::collections::BTreeMap;

use nexus_core::PluginId;
use sha2::{Digest, Sha256};
use wasmi::{Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

use crate::error::ExtError;
use crate::manifest::{PluginEntry, PluginManifest};
use crate::runtime::{PluginHook, PluginInfo, PluginRuntime};

/// Hook ordinal passed to the guest.
const fn hook_id(hook: PluginHook) -> i32 {
    match hook {
        PluginHook::OnRequest => 0,
        PluginHook::OnPageLoad => 1,
        PluginHook::OnSidebarRender => 2,
        PluginHook::OnOmniboxInput => 3,
        PluginHook::OnTabClosed => 4,
    }
}

/// One instantiated plugin.
struct Loaded {
    info: PluginInfo,
    instance: Instance,
    store: Store<()>,
}

impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loaded").field("info", &self.info).finish()
    }
}

/// WASM plugin runtime.
#[derive(Debug, Default)]
pub struct WasmPlugins {
    engine: Engine,
    loaded: BTreeMap<u64, Loaded>,
}

impl WasmPlugins {
    /// An empty runtime.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

fn memory_of(loaded: &Loaded) -> Result<Memory, ExtError> {
    loaded
        .instance
        .get_export(&loaded.store, "memory")
        .and_then(wasmi::Extern::into_memory)
        .ok_or_else(|| ExtError::Runtime("plugin exports no memory".to_owned()))
}

fn alloc_of(loaded: &Loaded) -> Result<TypedFunc<i32, i32>, ExtError> {
    loaded
        .instance
        .get_typed_func::<i32, i32>(&loaded.store, "nexus_alloc")
        .map_err(|err| ExtError::Runtime(format!("nexus_alloc is missing: {err}")))
}

fn hook_of(loaded: &Loaded) -> Result<TypedFunc<(i32, i32, i32), i64>, ExtError> {
    loaded
        .instance
        .get_typed_func::<(i32, i32, i32), i64>(&loaded.store, "nexus_hook")
        .map_err(|err| ExtError::Runtime(format!("nexus_hook is missing: {err}")))
}

impl PluginRuntime for WasmPlugins {
    fn load(&mut self, manifest: PluginManifest) -> Result<PluginId, ExtError> {
        let PluginEntry::Wasm { path, sha256 } = &manifest.entry else {
            return Err(ExtError::Runtime(
                "only WASM plugins are loaded by this runtime".to_owned(),
            ));
        };
        let bytes = std::fs::read(path)
            .map_err(|err| ExtError::Runtime(format!("cannot read {}: {err}", path.display())))?;
        let actual: [u8; 32] = Sha256::digest(&bytes).into();
        if actual != *sha256 {
            return Err(ExtError::Integrity(format!(
                "{} does not match its manifest digest",
                path.display()
            )));
        }

        let module = Module::new(&self.engine, &bytes[..]).map_err(|err| {
            ExtError::Runtime(format!("{} is not a module: {err}", path.display()))
        })?;
        let mut store = Store::new(&self.engine, ());
        // An empty linker: any import fails the instantiation, which is the
        // whole point of running plugins in a sandbox.
        let linker: Linker<()> = Linker::new(&self.engine);
        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(|err| ExtError::Runtime(format!("cannot instantiate the plugin: {err}")))?
            .start(&mut store)
            .map_err(|err| ExtError::Runtime(format!("plugin start failed: {err}")))?;

        let id = PluginId::new(self.loaded.len() as u64 + 1);
        let info = PluginInfo {
            id,
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            permissions: manifest.permissions.clone(),
        };
        let loaded = Loaded {
            info,
            instance,
            store,
        };
        // Fail at load if the ABI is not there, instead of at the first hook.
        memory_of(&loaded)?;
        alloc_of(&loaded)?;
        hook_of(&loaded)?;

        self.loaded.insert(id.get(), loaded);
        Ok(id)
    }

    fn unload(&mut self, id: PluginId) -> Result<(), ExtError> {
        self.loaded
            .remove(&id.get())
            .map(|_| ())
            .ok_or(ExtError::PluginNotFound(id))
    }

    fn call(
        &mut self,
        id: PluginId,
        hook: PluginHook,
        payload: &[u8],
    ) -> Result<Vec<u8>, ExtError> {
        let Some(loaded) = self.loaded.get_mut(&id.get()) else {
            return Err(ExtError::PluginNotFound(id));
        };
        let memory = memory_of(loaded)?;
        let alloc = alloc_of(loaded)?;
        let entry = hook_of(loaded)?;

        let len = i32::try_from(payload.len())
            .map_err(|_| ExtError::Runtime("payload is too large for the ABI".to_owned()))?;
        let pointer = alloc
            .call(&mut loaded.store, len)
            .map_err(|err| ExtError::Runtime(format!("nexus_alloc trapped: {err}")))?;
        if pointer < 0 {
            return Err(ExtError::Runtime(
                "nexus_alloc returned a bad pointer".to_owned(),
            ));
        }
        memory
            .write(&mut loaded.store, pointer as usize, payload)
            .map_err(|err| {
                ExtError::Runtime(format!("payload does not fit in guest memory: {err}"))
            })?;

        let reply = entry
            .call(&mut loaded.store, (hook_id(hook), pointer, len))
            .map_err(|err| ExtError::Runtime(format!("nexus_hook trapped: {err}")))?;
        if reply <= 0 {
            return Ok(Vec::new());
        }
        let raw = u64::try_from(reply)
            .map_err(|_| ExtError::Runtime("nexus_hook returned a negative length".to_owned()))?;
        let reply_ptr = usize::try_from(raw >> 32)
            .map_err(|_| ExtError::Runtime("reply pointer does not fit".to_owned()))?;
        let reply_len = usize::try_from(raw & 0xffff_ffff)
            .map_err(|_| ExtError::Runtime("reply length does not fit".to_owned()))?;
        if reply_len > 16 * 1024 * 1024 {
            return Err(ExtError::Runtime(format!(
                "plugin tried to return {reply_len} bytes"
            )));
        }
        let mut reply = vec![0_u8; reply_len];
        memory
            .read(&loaded.store, reply_ptr, &mut reply)
            .map_err(|err| ExtError::Runtime(format!("reply is outside guest memory: {err}")))?;
        Ok(reply)
    }

    fn list(&self) -> Vec<PluginInfo> {
        self.loaded
            .values()
            .map(|loaded| loaded.info.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Permission;

    /// A plugin that copies the request into its own buffer and returns it
    /// backwards, so the test can see the payload round-trip.
    const ECHO_WAT: &str = r#"
(module
  (memory (export "memory") 2)
  (global $next (mut i32) (i32.const 1024))
  (func (export "nexus_alloc") (param $len i32) (result i32)
    (local $ptr i32)
    (local.set $ptr (global.get $next))
    (global.set $next (i32.add (global.get $next) (local.get $len)))
    (local.get $ptr))
  (func (export "nexus_hook") (param $hook i32) (param $ptr i32) (param $len i32) (result i64)
    (local $out i32)
    (local $index i32)
    (local.set $out (call 0 (local.get $len)))
    (block $done
      (loop $copy
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.load8_u (i32.sub (i32.add (local.get $ptr) (local.get $len)) (i32.add (local.get $index) (i32.const 1)))))
        (local.set $index (i32.add (local.get $index) (i32.const 1)))
        (br $copy)))
    (i64.or
      (i64.shl (i64.extend_i32_u (local.get $out)) (i64.const 32))
      (i64.extend_i32_u (local.get $len)))))
"#;

    fn manifest(wasm: &[u8], digest: [u8; 32]) -> PluginManifest {
        // Tests run in parallel in one process: a per-process counter is the
        // only naming that cannot collide when two tests land in the same
        // nanosecond.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("nexus-plugin-{}-{serial}.wasm", std::process::id()));
        std::fs::write(&path, wasm).expect("write plugin");
        PluginManifest::new(
            "echo",
            "Echo",
            "0.1.0",
            vec![Permission::Network],
            PluginEntry::Wasm {
                path,
                sha256: digest,
            },
        )
        .expect("manifest")
    }

    fn echo_module() -> Vec<u8> {
        // `wasmi` compiles WAT text directly, so the test stores the source and
        // hashes the same bytes the loader reads.
        ECHO_WAT.as_bytes().to_vec()
    }

    #[test]
    fn a_plugin_round_trips_a_payload() {
        let wasm = echo_module();
        let digest: [u8; 32] = Sha256::digest(&wasm).into();
        let mut plugins = WasmPlugins::new();
        let id = plugins.load(manifest(&wasm, digest)).expect("load");
        assert_eq!(plugins.list().len(), 1);

        let reply = plugins
            .call(id, PluginHook::OnRequest, b"abcdef")
            .expect("call");
        assert_eq!(reply, b"fedcba");
    }

    #[test]
    fn a_bad_digest_is_refused() {
        let wasm = echo_module();
        let mut plugins = WasmPlugins::new();
        let result = plugins.load(manifest(&wasm, [7_u8; 32]));
        assert!(matches!(result, Err(ExtError::Integrity(_))));
        assert!(plugins.list().is_empty());
    }

    #[test]
    fn a_module_with_imports_does_not_load() {
        let wat = r#"(module (import "env" "now" (func)) (func (export "nexus_alloc") (param i32) (result i32) (i32.const 0)) (func (export "nexus_hook") (param i32 i32 i32) (result i64) (i64.const 0)) (memory (export "memory") 1))"#;
        let wasm = wat.as_bytes().to_vec();
        let digest: [u8; 32] = Sha256::digest(&wasm).into();
        let mut plugins = WasmPlugins::new();
        assert!(matches!(
            plugins.load(manifest(&wasm, digest)),
            Err(ExtError::Runtime(_))
        ));
    }

    #[test]
    fn unload_forgets_the_plugin() {
        let wasm = echo_module();
        let digest: [u8; 32] = Sha256::digest(&wasm).into();
        let mut plugins = WasmPlugins::new();
        let id = plugins.load(manifest(&wasm, digest)).expect("load");
        plugins.unload(id).expect("unload");
        assert!(matches!(
            plugins.call(id, PluginHook::OnPageLoad, b"x"),
            Err(ExtError::PluginNotFound(_))
        ));
        assert!(plugins.unload(id).is_err());
    }

    #[test]
    fn hook_ids_are_stable() {
        assert_eq!(hook_id(PluginHook::OnRequest), 0);
        assert_eq!(hook_id(PluginHook::OnPageLoad), 1);
        assert_eq!(hook_id(PluginHook::OnSidebarRender), 2);
        assert_eq!(hook_id(PluginHook::OnOmniboxInput), 3);
        assert_eq!(hook_id(PluginHook::OnTabClosed), 4);
    }
}
