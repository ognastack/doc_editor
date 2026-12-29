//! Ergonomic Rust guest SDK for writing sandboxed WebAssembly plugins for Doc Editor.
//!
//! Compile plugins with `cargo build --release --target wasm32-unknown-unknown`
//! and place the resulting `.wasm` file alongside a `plugin.json` manifest.

pub use doc_plugin_api::*;
pub use serde_json;

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "doc_host")]
unsafe extern "C" {
    fn host_call(req_ptr: i32, req_len: i32) -> i64;
}

/// Allocate `len` bytes in guest linear memory (used by the host ABI).
pub fn alloc_buffer(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as i32
}

/// Free a buffer previously allocated by [`alloc_buffer`].
///
/// # Safety
/// `ptr` and `len` must correspond to a valid allocation created by [`alloc_buffer`].
pub unsafe fn dealloc_buffer(ptr: i32, len: i32) {
    if ptr == 0 || len <= 0 {
        return;
    }
    unsafe {
        let _ = Vec::from_raw_parts(ptr as *mut u8, 0, len as usize);
    }
}

/// Pack `(ptr, len)` into the host ABI's `i64` wire return format.
pub fn pack_ptr_len(ptr: usize, len: usize) -> i64 {
    (((ptr as u64) << 32) | (len as u32 as u64)) as i64
}

/// Unpack an `i64` wire return value into `(ptr, len)`.
pub fn unpack_ptr_len(packed: i64) -> (usize, usize) {
    let raw = packed as u64;
    ((raw >> 32) as usize, (raw & 0xFFFF_FFFF) as usize)
}

/// Invoke a capability-checked synchronous host function from inside a Wasm plugin.
pub fn call_host(request: &HostRequest) -> HostResponse {
    #[cfg(target_arch = "wasm32")]
    {
        let Ok(req_bytes) = serde_json::to_vec(request) else {
            return HostResponse::Error {
                message: "failed to serialize HostRequest".into(),
            };
        };
        let packed = unsafe { host_call(req_bytes.as_ptr() as i32, req_bytes.len() as i32) };
        if packed == 0 {
            return HostResponse::Error {
                message: "host_call returned null".into(),
            };
        }
        let (ptr, len) = unpack_ptr_len(packed);
        if ptr == 0 || len == 0 {
            return HostResponse::Error {
                message: "empty host response".into(),
            };
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        let parsed =
            serde_json::from_slice::<HostResponse>(bytes).unwrap_or_else(|e| HostResponse::Error {
                message: format!("invalid HostResponse JSON: {e}"),
            });
        unsafe { dealloc_buffer(ptr as i32, len as i32) };
        parsed
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = request;
        HostResponse::Error {
            message: "call_host is only available inside wasm32 guest builds".into(),
        }
    }
}

/// The design values of the theme the app draws ([`ThemeTokens`], schema
/// [`THEME_TOKENS_SCHEMA`]): colours as hex, radii, spacing, fonts and text sizes, for drawing
/// SVG blocks and panels that match the app. Needs no capability, and may be called while
/// rendering.
///
/// `None` outside the app, before it has drawn, or when the app gives another schema than this
/// SDK reads (the host is asked for its own, and the SDK checks it, so a newer host never
/// refuses an older plugin): draw with your own colours then.
///
/// To draw again when the theme changes, subscribe to the `theme_changed` event: the app then
/// also draws your blocks again. Without it, blocks keep the look they were drawn with until
/// their note changes; slots are drawn again whenever plugins are synced, so they read the new
/// values then. Font names are text a theme file sets: escape them (as XML attribute text)
/// before putting them in an SVG.
pub fn theme_tokens() -> Option<ThemeTokens> {
    match call_host(&HostRequest::GetThemeTokens { schema: None }) {
        HostResponse::ThemeTokens { tokens } => readable_tokens(tokens),
        _ => None,
    }
}

/// `tokens`, if this SDK reads their schema.
fn readable_tokens(tokens: ThemeTokens) -> Option<ThemeTokens> {
    (tokens.schema == THEME_TOKENS_SCHEMA).then_some(tokens)
}

/// Internal runtime entrypoint helper invoked by [`export_plugin!`].
///
/// # Safety
/// `req_ptr` and `req_len` must point to valid UTF-8 JSON bytes in guest linear memory.
pub unsafe fn dispatch_request<F>(req_ptr: i32, req_len: i32, handler: F) -> i64
where
    F: FnOnce(PluginRequest) -> PluginResponse,
{
    let req_bytes = if req_ptr == 0 || req_len <= 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(req_ptr as *const u8, req_len as usize) }
    };

    let response = match serde_json::from_slice::<PluginRequest>(req_bytes) {
        Ok(req) => handler(req),
        Err(err) => PluginResponse::Error {
            message: format!("invalid PluginRequest JSON: {err}"),
        },
    };

    let out = serde_json::to_vec(&response)
        .unwrap_or_else(|_| br#"{"status":"error","message":"serialization failed"}"#.to_vec());
    // The host frees this buffer with `doc_dealloc(ptr, len)`, which rebuilds it with capacity
    // `len`. `Vec::shrink_to_fit` does not guarantee `capacity == len`; a boxed slice does.
    let out: Box<[u8]> = out.into_boxed_slice();
    let len = out.len();
    let ptr = Box::into_raw(out) as *mut u8 as usize;
    pack_ptr_len(ptr, len)
}

/// Export the standard Doc Editor Wasm plugin ABI (`doc_alloc`, `doc_dealloc`, `doc_handle`)
/// wired to your `fn(PluginRequest) -> PluginResponse` handler.
#[macro_export]
macro_rules! export_plugin {
    ($handler:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn doc_alloc(len: i32) -> i32 {
            $crate::alloc_buffer(len)
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn doc_dealloc(ptr: i32, len: i32) {
            unsafe { $crate::dealloc_buffer(ptr, len) }
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn doc_handle(req_ptr: i32, req_len: i32) -> i64 {
            unsafe { $crate::dispatch_request(req_ptr, req_len, $handler) }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_of_another_schema_are_not_read() {
        let mine = ThemeTokens {
            schema: THEME_TOKENS_SCHEMA,
            ..Default::default()
        };
        assert!(readable_tokens(mine.clone()).is_some());
        let newer = ThemeTokens {
            schema: THEME_TOKENS_SCHEMA + 1,
            ..mine
        };
        assert!(readable_tokens(newer).is_none());
    }
}
