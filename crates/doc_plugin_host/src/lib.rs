pub mod capability;
pub mod error;
pub mod loader;
pub mod manager;
pub mod native;
pub mod wasm_runtime;
pub mod worker;

pub use capability::{CapabilityGuard, HostCallBridge};
pub use error::{PluginHostError, Result};
pub use loader::{DiscoveredPlugin, discover_plugins, discover_plugins_with};
pub use manager::PluginManager;
pub use native::NativePlugin;
pub use wasm_runtime::{DEFAULT_FUEL_BUDGET, DEFAULT_MAX_MEMORY_BYTES, WasmPluginInstance};
pub use worker::{DEFAULT_BACKGROUND_DEBOUNCE, ThreadedPluginRuntime};
