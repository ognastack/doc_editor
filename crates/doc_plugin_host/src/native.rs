use crate::capability::HostCallBridge;
use doc_plugin_api::{PluginManifest, PluginRequest, PluginResponse};

/// Compile-time native plugin interface using the exact same manifest, capability,
/// and request/response contract as sandboxed Wasm plugins.
pub trait NativePlugin: Send {
    fn manifest(&self) -> PluginManifest;
    fn handle(&mut self, request: PluginRequest, host: &mut HostCallBridge) -> PluginResponse;
}
