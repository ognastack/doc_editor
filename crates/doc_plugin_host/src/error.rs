use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PluginHostError {
    #[error("I/O error reading plugin at {0}: {1}")]
    Io(PathBuf, std::io::Error),

    #[error("Invalid plugin manifest at {0}: {1}")]
    InvalidManifest(PathBuf, String),

    #[error("Unsupported plugin API version {got} (host expects {expected})")]
    UnsupportedApiVersion { got: u32, expected: u32 },

    #[error("Plugin entry escapes plugin directory: {0}")]
    InvalidEntryPath(String),

    #[error("Failed to compile Wasm module: {0}")]
    WasmCompile(String),

    #[error("Plugin exceeded CPU fuel budget (possible infinite loop)")]
    OutOfFuel,

    #[error("Plugin trapped during execution: {0}")]
    WasmTrap(String),

    #[error("Plugin missing required Wasm export '{0}'")]
    MissingExport(&'static str),

    #[error("Plugin response exceeded safety bounds: {0}")]
    MemoryBounds(String),

    #[error("Invalid JSON response from plugin: {0}")]
    InvalidResponse(String),

    #[error("Capability denied: {0}")]
    CapabilityDenied(String),
}

pub type Result<T> = std::result::Result<T, PluginHostError>;
