use crate::capability::{HostCallBridge, HostCallMutations};
use crate::error::{PluginHostError, Result};
use doc_plugin_api::{HostRequest, HostResponse, PluginRequest, PluginResponse};
use wasmi::TrapCode;
use wasmi::errors::ErrorKind;
use wasmi::{
    Caller, Config, Engine, Instance, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
};

pub const DEFAULT_FUEL_BUDGET: u64 = 5_000_000;
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 16 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
/// Flat fuel charged per `host_call`, so host work (vault walks, JSON parsing) is never free.
pub const HOST_CALL_BASE_FUEL: u64 = 10_000;
/// Hard cap on `host_call`s within one plugin invocation.
pub const MAX_HOST_CALLS_PER_INVOCATION: u32 = 512;

/// Most tables a module may declare (Rust guests use one).
pub const MAX_TABLES: usize = 4;

struct WasmHostState {
    limits: StoreLimits,
    bridge: Option<HostCallBridge>,
    /// `host_call` is accepted only while `doc_handle` runs and no host call is in progress.
    /// From `doc_alloc` (called by the host to write a request or a host response) or
    /// `doc_dealloc` it would re-enter the host, nesting native frames until the stack overflows.
    host_calls_open: bool,
}

/// Fuel-metered, memory-capped `wasmi` WebAssembly plugin sandbox instance.
///
/// Guest ABI:
/// - Exports:
///   - `memory`: linear memory
///   - `doc_alloc(len: i32) -> i32`
///   - `doc_dealloc(ptr: i32, len: i32)` (optional)
///   - `doc_handle(req_ptr: i32, req_len: i32) -> i64` returning `(resp_ptr << 32) | resp_len`
/// - Optional Import:
///   - `"doc_host"::"host_call"(req_ptr: i32, req_len: i32) -> i64`
pub struct WasmPluginInstance {
    engine: Engine,
    module: Module,
    slot: Option<(Store<WasmHostState>, Instance)>,
    fuel_budget: u64,
    max_memory_bytes: usize,
}

impl WasmPluginInstance {
    pub fn from_bytes(wasm_bytes: &[u8]) -> Result<Self> {
        Self::from_bytes_with_limits(wasm_bytes, DEFAULT_FUEL_BUDGET, DEFAULT_MAX_MEMORY_BYTES)
    }

    pub fn from_bytes_with_limits(
        wasm_bytes: &[u8],
        fuel_budget: u64,
        max_memory_bytes: usize,
    ) -> Result<Self> {
        let mut inst = Self::compile_with_limits(wasm_bytes, fuel_budget, max_memory_bytes)?;
        // Eagerly instantiate once to catch invalid imports / missing exports on load
        inst.ensure_instance()?;
        Ok(inst)
    }

    /// Compile and check the module without instantiating it: no memory is allocated and no
    /// guest code (such as a `start` function) runs until the first call. For plugins that
    /// are installed but disabled.
    pub fn compile(wasm_bytes: &[u8]) -> Result<Self> {
        Self::compile_with_limits(wasm_bytes, DEFAULT_FUEL_BUDGET, DEFAULT_MAX_MEMORY_BYTES)
    }

    fn compile_with_limits(
        wasm_bytes: &[u8],
        fuel_budget: u64,
        max_memory_bytes: usize,
    ) -> Result<Self> {
        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        cfg.set_max_recursion_depth(256);
        let _ = cfg.set_max_stack_height(512 * 1024);
        cfg.set_max_cached_stacks(1);

        let engine = Engine::new(&cfg);
        let module = Module::new(&engine, wasm_bytes)
            .map_err(|e| PluginHostError::WasmCompile(e.to_string()))?;

        for (name, missing) in [
            ("memory", PluginHostError::MissingExport("memory")),
            ("doc_alloc", PluginHostError::MissingExport("doc_alloc")),
            ("doc_handle", PluginHostError::MissingExport("doc_handle")),
        ] {
            let found = module.exports().any(|e| {
                e.name() == name
                    && match e.ty() {
                        wasmi::ExternType::Memory(_) => name == "memory",
                        wasmi::ExternType::Func(_) => name != "memory",
                        _ => false,
                    }
            });
            if !found {
                return Err(missing);
            }
        }

        Ok(Self {
            engine,
            module,
            slot: None,
            fuel_budget,
            max_memory_bytes,
        })
    }

    /// Instantiate the module now (running its `start` function) unless it already is. An
    /// error means the plugin cannot run.
    pub fn ensure_instance(&mut self) -> Result<()> {
        if self.slot.is_some() {
            return Ok(());
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.max_memory_bytes)
            .table_elements(2048)
            .tables(MAX_TABLES)
            .instances(1)
            .memories(1)
            .build();
        let mut store = Store::new(
            &self.engine,
            WasmHostState {
                limits,
                bridge: None,
                host_calls_open: false,
            },
        );
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(self.fuel_budget)
            .map_err(|e| PluginHostError::WasmTrap(e.to_string()))?;

        let mut linker = Linker::<WasmHostState>::new(&self.engine);
        linker
            .func_wrap(
                "doc_host",
                "host_call",
                |mut caller: Caller<'_, WasmHostState>,
                 req_ptr: i32,
                 req_len: i32|
                 -> std::result::Result<i64, wasmi::Error> {
                    handle_host_call(&mut caller, req_ptr, req_len)
                },
            )
            .map_err(|e| PluginHostError::WasmCompile(e.to_string()))?;

        let instance = linker
            .instantiate_and_start(&mut store, &self.module)
            .map_err(|e| classify_wasmi_error(e))?;

        // Validate mandatory exports upfront
        if instance.get_memory(&store, "memory").is_none() {
            return Err(PluginHostError::MissingExport("memory"));
        }
        if instance
            .get_typed_func::<i32, i32>(&store, "doc_alloc")
            .is_err()
        {
            return Err(PluginHostError::MissingExport("doc_alloc"));
        }
        if instance
            .get_typed_func::<(i32, i32), i64>(&store, "doc_handle")
            .is_err()
        {
            return Err(PluginHostError::MissingExport("doc_handle"));
        }

        self.slot = Some((store, instance));
        Ok(())
    }

    pub fn invoke(
        &mut self,
        request: &PluginRequest,
        bridge: HostCallBridge,
    ) -> Result<(PluginResponse, HostCallMutations)> {
        let (result, mutations) = self.invoke_collecting(request, bridge);
        result.map(|resp| (resp, mutations))
    }

    /// Like [`Self::invoke`], but also returns the call's mutations when it fails. After a
    /// failure they hold only the notes already written to disk (`written_paths`), which the
    /// host must still re-index; queued effects and KV writes are discarded.
    pub fn invoke_collecting(
        &mut self,
        request: &PluginRequest,
        bridge: HostCallBridge,
    ) -> (Result<PluginResponse>, HostCallMutations) {
        let scope = bridge.mutations.kv_scope.clone();
        let result = self.invoke_attempt(request, bridge);
        match result {
            Ok((resp, muts)) => (Ok(resp), muts),
            Err(err) => {
                // The bridge (and the writes it recorded) is still in the store after a trap.
                let written_paths = self
                    .slot
                    .as_mut()
                    .and_then(|(store, _)| store.data_mut().bridge.take())
                    .map(|b| b.mutations.written_paths)
                    .unwrap_or_default();
                // Reset potentially poisoned guest linear memory after any trap or fuel exhaustion
                self.slot = None;
                let muts = HostCallMutations {
                    written_paths,
                    kv_scope: scope,
                    ..Default::default()
                };
                (Err(err), muts)
            }
        }
    }

    fn invoke_attempt(
        &mut self,
        request: &PluginRequest,
        bridge: HostCallBridge,
    ) -> Result<(PluginResponse, HostCallMutations)> {
        self.ensure_instance()?;

        let req_bytes = serde_json::to_vec(request)
            .map_err(|e| PluginHostError::InvalidResponse(e.to_string()))?;
        if req_bytes.len() > MAX_PAYLOAD_BYTES {
            return Err(PluginHostError::MemoryBounds(
                "request exceeds max payload size".into(),
            ));
        }

        self.invoke_inner(&req_bytes, bridge)
    }

    fn invoke_inner(
        &mut self,
        req_bytes: &[u8],
        bridge: HostCallBridge,
    ) -> Result<(PluginResponse, HostCallMutations)> {
        let (store, instance) = self.slot.as_mut().expect("instance initialized");
        store
            .set_fuel(self.fuel_budget)
            .map_err(|e| PluginHostError::WasmTrap(e.to_string()))?;
        store.data_mut().bridge = Some(bridge);

        let alloc = instance
            .get_typed_func::<i32, i32>(&*store, "doc_alloc")
            .map_err(|_| PluginHostError::MissingExport("doc_alloc"))?;
        let dealloc = instance
            .get_typed_func::<(i32, i32), ()>(&*store, "doc_dealloc")
            .ok();
        let handle = instance
            .get_typed_func::<(i32, i32), i64>(&*store, "doc_handle")
            .map_err(|_| PluginHostError::MissingExport("doc_handle"))?;
        let memory = instance
            .get_memory(&*store, "memory")
            .ok_or(PluginHostError::MissingExport("memory"))?;

        let req_len = req_bytes.len() as i32;
        let req_ptr = alloc
            .call(&mut *store, req_len)
            .map_err(classify_wasmi_error)?;
        if req_ptr < 0 {
            return Err(PluginHostError::MemoryBounds(
                "doc_alloc returned negative pointer".into(),
            ));
        }

        memory
            .write(&mut *store, req_ptr as usize, req_bytes)
            .map_err(|e| PluginHostError::MemoryBounds(e.to_string()))?;

        store.data_mut().host_calls_open = true;
        let packed = handle.call(&mut *store, (req_ptr, req_len));
        store.data_mut().host_calls_open = false;
        let packed = packed.map_err(classify_wasmi_error)?;

        // A trapping `doc_dealloc` leaves the guest heap in an unknown state: a fault like any
        // other, so the instance is thrown away.
        if let Some(ref d) = dealloc {
            d.call(&mut *store, (req_ptr, req_len))
                .map_err(classify_wasmi_error)?;
        }

        let (resp_ptr, resp_len) = unpack_ptr_len(packed);
        if resp_len > MAX_PAYLOAD_BYTES {
            return Err(PluginHostError::MemoryBounds(format!(
                "response length {resp_len} exceeds max payload bytes"
            )));
        }

        let mut resp_buf = vec![0u8; resp_len];
        memory
            .read(&*store, resp_ptr, &mut resp_buf)
            .map_err(|e| PluginHostError::MemoryBounds(e.to_string()))?;

        if let Some(ref d) = dealloc {
            d.call(&mut *store, (resp_ptr as i32, resp_len as i32))
                .map_err(classify_wasmi_error)?;
        }

        // Parsed before the bridge is taken: on an invalid response the bridge stays in the
        // store, so `invoke_collecting` still reports the notes this call already wrote.
        let response: PluginResponse = serde_json::from_slice(&resp_buf)
            .map_err(|e| PluginHostError::InvalidResponse(e.to_string()))?;

        let mutations = store
            .data_mut()
            .bridge
            .take()
            .map(|b| b.mutations)
            .unwrap_or_default();

        Ok((response, mutations))
    }
}

/// Deduct `amount` fuel from the running invocation, trapping with `OutOfFuel` when exhausted.
fn charge_fuel(
    caller: &mut Caller<'_, WasmHostState>,
    amount: u64,
) -> std::result::Result<(), wasmi::Error> {
    let left = caller.get_fuel()?;
    if left < amount {
        caller.set_fuel(0)?;
        return Err(wasmi::Error::from(TrapCode::OutOfFuel));
    }
    caller.set_fuel(left - amount)
}

fn handle_host_call(
    caller: &mut Caller<'_, WasmHostState>,
    req_ptr: i32,
    req_len: i32,
) -> std::result::Result<i64, wasmi::Error> {
    if !caller.data().host_calls_open {
        return Err(wasmi::Error::new(
            "host_call is only allowed from doc_handle, outside another host call",
        ));
    }
    // Bound the number of host calls and charge for host-side work (base + bytes moved), so a
    // tight guest loop cannot turn a small fuel budget into unbounded host CPU or memory.
    if let Some(bridge) = caller.data_mut().bridge.as_mut() {
        bridge.host_calls += 1;
        if bridge.host_calls > MAX_HOST_CALLS_PER_INVOCATION {
            return Err(wasmi::Error::new(format!(
                "plugin exceeded {MAX_HOST_CALLS_PER_INVOCATION} host calls in one invocation"
            )));
        }
    }
    charge_fuel(caller, HOST_CALL_BASE_FUEL + req_len.max(0) as u64)?;

    if req_ptr < 0 || req_len < 0 || (req_len as usize) > MAX_PAYLOAD_BYTES {
        return write_host_response(
            caller,
            &HostResponse::Error {
                message: "invalid host_call pointer/length".into(),
            },
        );
    }

    let Some(wasmi::Extern::Memory(memory)) = caller.get_export("memory") else {
        return Ok(0);
    };

    let mut req_buf = vec![0u8; req_len as usize];
    if memory
        .read(&*caller, req_ptr as usize, &mut req_buf)
        .is_err()
    {
        return write_host_response(
            caller,
            &HostResponse::Error {
                message: "out-of-bounds read in host_call".into(),
            },
        );
    }

    let response = match serde_json::from_slice::<HostRequest>(&req_buf) {
        Ok(req) => {
            if let Some(bridge) = caller.data_mut().bridge.as_mut() {
                bridge.handle(req)
            } else {
                HostResponse::Error {
                    message: "host bridge unavailable".into(),
                }
            }
        }
        Err(e) => HostResponse::Error {
            message: format!("invalid HostRequest JSON: {e}"),
        },
    };

    write_host_response(caller, &response)
}

fn write_host_response(
    caller: &mut Caller<'_, WasmHostState>,
    resp: &HostResponse,
) -> std::result::Result<i64, wasmi::Error> {
    let Ok(bytes) = serde_json::to_vec(resp) else {
        return Ok(0);
    };
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Ok(0);
    }
    charge_fuel(caller, bytes.len() as u64)?;
    let Some(wasmi::Extern::Func(alloc_fn)) = caller.get_export("doc_alloc") else {
        return Ok(0);
    };
    let Ok(alloc) = alloc_fn.typed::<i32, i32>(&*caller) else {
        return Ok(0);
    };
    caller.data_mut().host_calls_open = false;
    let ptr = alloc.call(&mut *caller, bytes.len() as i32);
    caller.data_mut().host_calls_open = true;
    let ptr = ptr?;
    if ptr < 0 {
        return Ok(0);
    }
    let Some(wasmi::Extern::Memory(memory)) = caller.get_export("memory") else {
        return Ok(0);
    };
    if memory.write(&mut *caller, ptr as usize, &bytes).is_err() {
        return Ok(0);
    }
    Ok(pack_ptr_len(ptr as usize, bytes.len()))
}

pub fn pack_ptr_len(ptr: usize, len: usize) -> i64 {
    (((ptr as u64) << 32) | (len as u32 as u64)) as i64
}

pub fn unpack_ptr_len(packed: i64) -> (usize, usize) {
    let raw = packed as u64;
    let ptr = (raw >> 32) as usize;
    let len = (raw & 0xFFFF_FFFF) as usize;
    (ptr, len)
}

fn classify_wasmi_error(err: wasmi::Error) -> PluginHostError {
    if matches!(err.kind(), ErrorKind::Fuel(_))
        || err
            .as_trap_code()
            .is_some_and(|code| format!("{code:?}").contains("OutOfFuel"))
    {
        return PluginHostError::OutOfFuel;
    }
    PluginHostError::WasmTrap(err.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use doc_plugin_api::{Capability, HostRequest, HostResponse, PluginEvent};
    use doc_storage::config::AppConfig;
    use std::collections::HashSet;

    /// Minimal hand-encoded valid Wasm binary:
    /// - Exports linear memory (1 page)
    /// - `doc_alloc(len: i32) -> i32`: returns 1024
    /// - `doc_handle(ptr: i32, len: i32) -> i64`: infinite loop `(loop (br 0))`
    fn wasm_infinite_loop_module() -> Vec<u8> {
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        // Type section (id=1): 2 types
        // type 0: (i32) -> (i32)
        // type 1: (i32, i32) -> (i64)
        let type_sec = vec![
            0x02, // count
            0x60, 0x01, 0x7F, 0x01, 0x7F, // (i32) -> (i32)
            0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E, // (i32, i32) -> (i64)
        ];
        push_section(&mut w, 1, &type_sec);
        // Function section (id=3): func 0 -> type 0, func 1 -> type 1
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        // Memory section (id=5): 1 memory min=1 page
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        // Export section (id=7): memory, doc_alloc, doc_handle
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 0);
        push_export(&mut exp, "doc_handle", 0x00, 1);
        push_section(&mut w, 7, &exp);
        // Code section (id=10):
        // body 0: i32.const 1024; end
        let body0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B];
        // body 1: loop (empty) br 0 end; i64.const 0; end
        let body1 = vec![0x00, 0x03, 0x40, 0x0C, 0x00, 0x0B, 0x42, 0x00, 0x0B];
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        w
    }

    /// Minimal hand-encoded Wasm binary whose `doc_handle` executes `unreachable` trap.
    fn wasm_trap_module() -> Vec<u8> {
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x02, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E,
        ];
        push_section(&mut w, 1, &type_sec);
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 0);
        push_export(&mut exp, "doc_handle", 0x00, 1);
        push_section(&mut w, 7, &exp);
        let body0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B];
        let body1 = vec![0x00, 0x00, 0x0B]; // unreachable
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        w
    }

    /// Minimal hand-encoded Wasm binary that returns `{"status":"ok"}` stored in a data segment.
    pub(crate) fn wasm_ok_module() -> Vec<u8> {
        let resp = br#"{"status":"ok"}"#;
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x02, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E,
        ];
        push_section(&mut w, 1, &type_sec);
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 0);
        push_export(&mut exp, "doc_handle", 0x00, 1);
        push_section(&mut w, 7, &exp);
        // body 0: return 1024 for doc_alloc
        let body0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B];
        // body 1: return (32 << 32) | resp.len()
        let packed = pack_ptr_len(32, resp.len());
        let mut body1 = vec![0x00, 0x42];
        encode_sleb128(&mut body1, packed);
        body1.push(0x0B);
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        // Data section (id=11): active segment at offset 32 (positive 1-byte SLEB128)
        let mut data = vec![0x01, 0x00, 0x41, 32, 0x0B];
        data.push(resp.len() as u8);
        data.extend_from_slice(resp);
        push_section(&mut w, 11, &data);
        w
    }

    /// Wasm module that answers `{"status":"ok"}` to every request except
    /// `ui_action`, where it traps. The host writes the request JSON at the
    /// pointer `doc_alloc` returns; serde puts the `op` tag first, so byte 7
    /// (`{"op":"u`) is `u` only for `ui_action`.
    pub(crate) fn wasm_ui_action_trap_module() -> Vec<u8> {
        let resp = br#"{"status":"ok"}"#;
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x02, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E,
        ];
        push_section(&mut w, 1, &type_sec);
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 0);
        push_export(&mut exp, "doc_handle", 0x00, 1);
        push_section(&mut w, 7, &exp);
        let body0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B]; // i32.const 1024
        // local.get 0; i32.load8_u offset=7; i32.const 'u'; i32.eq;
        // if unreachable end; i64.const packed; end
        let mut body1 = vec![
            0x00, 0x20, 0x00, 0x2D, 0x00, 0x07, 0x41, 0xF5, 0x00, 0x46, 0x04, 0x40, 0x00, 0x0B,
            0x42,
        ];
        encode_sleb128(&mut body1, pack_ptr_len(32, resp.len()));
        body1.push(0x0B);
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        let mut data = vec![0x01, 0x00, 0x41, 32, 0x0B];
        data.push(resp.len() as u8);
        data.extend_from_slice(resp);
        push_section(&mut w, 11, &data);
        w
    }

    /// Wasm module whose `doc_handle` makes one `doc_host::host_call` with the JSON `req`,
    /// then either answers `{"status":"ok"}` or, with `trap_after`, traps. With `only_op`, it
    /// does so only for requests whose `op` starts with that letter (`{"op":"e…` is byte 7)
    /// and just answers ok to the rest.
    pub(crate) fn wasm_host_call_once_module(
        req: &[u8],
        trap_after: bool,
        only_op: Option<u8>,
    ) -> Vec<u8> {
        wasm_host_call_once_module_responding(req, trap_after, only_op, OK)
    }

    const OK: &[u8] = br#"{"status":"ok"}"#;

    /// [`wasm_host_call_once_module`] whose `doc_handle` returns `resp` (under 100 bytes).
    pub(crate) fn wasm_host_call_once_module_responding(
        req: &[u8],
        trap_after: bool,
        only_op: Option<u8>,
        resp: &[u8],
    ) -> Vec<u8> {
        assert!(resp.len() < 100);
        assert!(req.len() < 100);
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x02, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E,
        ];
        push_section(&mut w, 1, &type_sec);
        let mut imp = vec![0x01];
        push_vec(&mut imp, b"doc_host");
        push_vec(&mut imp, b"host_call");
        imp.extend_from_slice(&[0x00, 0x01]);
        push_section(&mut w, 2, &imp);
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 1);
        push_export(&mut exp, "doc_handle", 0x00, 2);
        push_section(&mut w, 7, &exp);
        let body0 = vec![0x00, 0x41, 0x80, 0x10, 0x0B]; // i32.const 2048
        let mut body1 = vec![0x00];
        if let Some(op) = only_op {
            // local.get 0; i32.load8_u offset=7; i32.const op; i32.ne; if; return ok; end
            body1.extend_from_slice(&[0x20, 0x00, 0x2D, 0x00, 0x07, 0x41]);
            encode_sleb128(&mut body1, op as i64);
            body1.extend_from_slice(&[0x47, 0x04, 0x40, 0x42]);
            encode_sleb128(&mut body1, pack_ptr_len(768, OK.len()));
            body1.extend_from_slice(&[0x0F, 0x0B]);
        }
        // i32.const 16; i32.const len; call 0; drop; then trap or return packed response
        body1.extend_from_slice(&[0x41, 16, 0x41, req.len() as u8, 0x10, 0x00, 0x1A]);
        if trap_after {
            body1.extend_from_slice(&[0x00, 0x0B]);
        } else {
            body1.push(0x42);
            encode_sleb128(&mut body1, pack_ptr_len(512, resp.len()));
            body1.push(0x0B);
        }
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        // Three active segments: the request at 16, the response at 512, and the plain
        // `ok` answer to other requests at 768.
        let mut data = vec![0x03, 0x00, 0x41, 16, 0x0B];
        data.push(req.len() as u8);
        data.extend_from_slice(req);
        data.extend_from_slice(&[0x00, 0x41]);
        encode_sleb128(&mut data, 512);
        data.push(0x0B);
        data.push(resp.len() as u8);
        data.extend_from_slice(resp);
        data.extend_from_slice(&[0x00, 0x41]);
        encode_sleb128(&mut data, 768);
        data.push(0x0B);
        data.push(OK.len() as u8);
        data.extend_from_slice(OK);
        push_section(&mut w, 11, &data);
        w
    }

    /// Wasm module whose `doc_alloc` itself calls `doc_host::host_call(0, 0)`, so every host
    /// response the host allocates for re-enters the host.
    fn wasm_reentrant_alloc_module() -> Vec<u8> {
        let resp = br#"{"status":"ok"}"#;
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x02, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E,
        ];
        push_section(&mut w, 1, &type_sec);
        let mut imp = vec![0x01];
        push_vec(&mut imp, b"doc_host");
        push_vec(&mut imp, b"host_call");
        imp.extend_from_slice(&[0x00, 0x01]);
        push_section(&mut w, 2, &imp);
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 1);
        push_export(&mut exp, "doc_handle", 0x00, 2);
        push_section(&mut w, 7, &exp);
        // i32.const 0; i32.const 0; call 0; drop; i32.const 2048; end
        let body0 = vec![
            0x00, 0x41, 0x00, 0x41, 0x00, 0x10, 0x00, 0x1A, 0x41, 0x80, 0x10, 0x0B,
        ];
        let mut body1 = vec![0x00, 0x42];
        encode_sleb128(&mut body1, pack_ptr_len(512, resp.len()));
        body1.push(0x0B);
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        let mut data = vec![0x01, 0x00, 0x41];
        encode_sleb128(&mut data, 512);
        data.push(0x0B);
        data.push(resp.len() as u8);
        data.extend_from_slice(resp);
        push_section(&mut w, 11, &data);
        w
    }

    /// Wasm module that declares `count` one-element `funcref` tables.
    fn wasm_many_tables_module(count: u8) -> Vec<u8> {
        let resp = br#"{"status":"ok"}"#;
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x02, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E,
        ];
        push_section(&mut w, 1, &type_sec);
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        // Table section (id=4): `count` x (funcref, min=1)
        let mut tables = vec![count];
        for _ in 0..count {
            tables.extend_from_slice(&[0x70, 0x00, 0x01]);
        }
        push_section(&mut w, 4, &tables);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 0);
        push_export(&mut exp, "doc_handle", 0x00, 1);
        push_section(&mut w, 7, &exp);
        let body0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B];
        let mut body1 = vec![0x00, 0x42];
        encode_sleb128(&mut body1, pack_ptr_len(32, resp.len()));
        body1.push(0x0B);
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        let mut data = vec![0x01, 0x00, 0x41, 32, 0x0B];
        data.push(resp.len() as u8);
        data.extend_from_slice(resp);
        push_section(&mut w, 11, &data);
        w
    }

    #[test]
    fn a_host_call_from_inside_doc_alloc_is_refused_instead_of_recursing() {
        // Run on a stack the size of the plugin worker's.
        let handle = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let cfg = AppConfig::default();
                let mut inst =
                    WasmPluginInstance::from_bytes(&wasm_reentrant_alloc_module()).unwrap();
                let bridge = HostCallBridge::new("re", HashSet::new(), None, None, &cfg);
                inst.invoke(&PluginRequest::Init { vault_name: None }, bridge)
                    .map(|_| ())
            })
            .unwrap();
        let err = handle.join().unwrap().unwrap_err();
        assert!(
            matches!(err, PluginHostError::WasmTrap(ref m) if m.contains("doc_handle")),
            "got {err:?}"
        );
    }

    #[test]
    fn a_module_may_not_declare_many_tables() {
        assert!(WasmPluginInstance::from_bytes(&wasm_many_tables_module(1)).is_ok());
        assert!(WasmPluginInstance::from_bytes(&wasm_many_tables_module(64)).is_err());
    }

    /// Wasm module whose `start` function traps (so instantiating it fails).
    pub(crate) fn wasm_start_trap_module() -> Vec<u8> {
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x03, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E, 0x60, 0x00,
            0x00,
        ];
        push_section(&mut w, 1, &type_sec);
        push_section(&mut w, 3, &[0x03, 0x00, 0x01, 0x02]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 0);
        push_export(&mut exp, "doc_handle", 0x00, 1);
        push_section(&mut w, 7, &exp);
        push_section(&mut w, 8, &[0x02]); // start = func 2
        let body0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B];
        let body1 = vec![0x00, 0x42, 0x00, 0x0B];
        let body2 = vec![0x00, 0x00, 0x0B]; // unreachable
        let mut code = vec![0x03];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_vec(&mut code, &body2);
        push_section(&mut w, 10, &code);
        w
    }

    #[test]
    fn compiling_a_module_runs_none_of_its_code() {
        assert!(WasmPluginInstance::from_bytes(&wasm_start_trap_module()).is_err());
        let mut inst = WasmPluginInstance::compile(&wasm_start_trap_module()).unwrap();
        assert!(inst.slot.is_none());
        // Its start function runs (and traps) on the first call.
        let cfg = AppConfig::default();
        let bridge = HostCallBridge::new("s", HashSet::new(), None, None, &cfg);
        assert!(
            inst.invoke(&PluginRequest::Init { vault_name: None }, bridge)
                .is_err()
        );
        assert!(matches!(
            WasmPluginInstance::compile(&wasm_many_tables_module(1)[..20]),
            Err(PluginHostError::WasmCompile(_))
        ));
    }

    /// [`wasm_ok_module`] plus a `doc_dealloc` export that traps.
    fn wasm_dealloc_trap_module() -> Vec<u8> {
        let resp = br#"{"status":"ok"}"#;
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x03, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E, 0x60, 0x02,
            0x7F, 0x7F, 0x00,
        ];
        push_section(&mut w, 1, &type_sec);
        push_section(&mut w, 3, &[0x03, 0x00, 0x01, 0x02]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x04];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 0);
        push_export(&mut exp, "doc_handle", 0x00, 1);
        push_export(&mut exp, "doc_dealloc", 0x00, 2);
        push_section(&mut w, 7, &exp);
        let body0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B];
        let mut body1 = vec![0x00, 0x42];
        encode_sleb128(&mut body1, pack_ptr_len(32, resp.len()));
        body1.push(0x0B);
        let body2 = vec![0x00, 0x00, 0x0B]; // unreachable
        let mut code = vec![0x03];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_vec(&mut code, &body2);
        push_section(&mut w, 10, &code);
        let mut data = vec![0x01, 0x00, 0x41, 32, 0x0B];
        data.push(resp.len() as u8);
        data.extend_from_slice(resp);
        push_section(&mut w, 11, &data);
        w
    }

    #[test]
    fn a_trap_in_doc_dealloc_is_a_fault() {
        let cfg = AppConfig::default();
        let mut inst = WasmPluginInstance::from_bytes(&wasm_dealloc_trap_module()).unwrap();
        let bridge = HostCallBridge::new("d", HashSet::new(), None, None, &cfg);
        let err = inst
            .invoke(&PluginRequest::Init { vault_name: None }, bridge)
            .unwrap_err();
        assert!(matches!(err, PluginHostError::WasmTrap(_)), "got {err:?}");
        assert!(inst.slot.is_none(), "the faulted instance is discarded");
    }

    /// Wasm module whose `doc_handle` calls `doc_host::host_call(ShowToast)` in an endless loop.
    fn wasm_host_call_spam_module() -> Vec<u8> {
        let req = br#"{"call":"show_toast","message":"spam"}"#;
        let mut w = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
        let type_sec = vec![
            0x02, 0x60, 0x01, 0x7F, 0x01, 0x7F, 0x60, 0x02, 0x7F, 0x7F, 0x01, 0x7E,
        ];
        push_section(&mut w, 1, &type_sec);
        // Import section (id=2): doc_host.host_call : type 1 -> func 0
        let mut imp = vec![0x01];
        push_vec(&mut imp, b"doc_host");
        push_vec(&mut imp, b"host_call");
        imp.extend_from_slice(&[0x00, 0x01]);
        push_section(&mut w, 2, &imp);
        // funcs 1 (doc_alloc: type 0) and 2 (doc_handle: type 1)
        push_section(&mut w, 3, &[0x02, 0x00, 0x01]);
        push_section(&mut w, 5, &[0x01, 0x00, 0x01]);
        let mut exp = vec![0x03];
        push_export(&mut exp, "memory", 0x02, 0);
        push_export(&mut exp, "doc_alloc", 0x00, 1);
        push_export(&mut exp, "doc_handle", 0x00, 2);
        push_section(&mut w, 7, &exp);
        let body0 = vec![0x00, 0x41, 0x80, 0x10, 0x0B]; // i32.const 2048
        // loop: i32.const 16; i32.const len; call 0; drop; br 0; end; i64.const 0; end
        let body1 = vec![
            0x00,
            0x03,
            0x40,
            0x41,
            16,
            0x41,
            req.len() as u8,
            0x10,
            0x00,
            0x1A,
            0x0C,
            0x00,
            0x0B,
            0x42,
            0x00,
            0x0B,
        ];
        let mut code = vec![0x02];
        push_vec(&mut code, &body0);
        push_vec(&mut code, &body1);
        push_section(&mut w, 10, &code);
        let mut data = vec![0x01, 0x00, 0x41, 16, 0x0B];
        data.push(req.len() as u8);
        data.extend_from_slice(req);
        push_section(&mut w, 11, &data);
        w
    }

    #[test]
    fn host_calls_are_metered_and_capped() {
        let cfg = AppConfig::default();
        let req = PluginRequest::Init { vault_name: None };

        // Default budget: base host-call fuel exhausts the invocation long before host work piles up
        let mut inst = WasmPluginInstance::from_bytes(&wasm_host_call_spam_module()).unwrap();
        let bridge = HostCallBridge::new("spam", HashSet::new(), None, None, &cfg);
        let err = inst.invoke(&req, bridge).unwrap_err();
        assert!(matches!(err, PluginHostError::OutOfFuel), "got {err:?}");

        // Huge fuel budget: the per-invocation host call cap still stops the loop
        let mut inst = WasmPluginInstance::from_bytes_with_limits(
            &wasm_host_call_spam_module(),
            u64::MAX / 2,
            1 << 20,
        )
        .unwrap();
        let bridge = HostCallBridge::new("spam", HashSet::new(), None, None, &cfg);
        let err = inst.invoke(&req, bridge).unwrap_err();
        assert!(
            matches!(err, PluginHostError::WasmTrap(ref m) if m.contains("host calls")),
            "got {err:?}"
        );
    }

    #[test]
    fn host_effects_and_kv_are_bounded() {
        use crate::capability::{MAX_KV_KEYS, MAX_KV_VALUE_BYTES, MAX_TOASTS_PER_CALL};
        let cfg = AppConfig::default();
        let mut bridge = HostCallBridge::new(
            "kv",
            HashSet::from([Capability::StorageKv]),
            None,
            None,
            &cfg,
        );
        for _ in 0..MAX_TOASTS_PER_CALL + 5 {
            bridge.handle(HostRequest::ShowToast {
                message: "x".repeat(10_000),
            });
        }
        assert_eq!(bridge.mutations.toasts.len(), MAX_TOASTS_PER_CALL);
        assert!(bridge.mutations.toasts.iter().all(|t| t.len() <= 500));

        let big = serde_json::Value::String("v".repeat(MAX_KV_VALUE_BYTES + 1));
        assert!(matches!(
            bridge.handle(HostRequest::KvSet {
                key: "big".into(),
                value: big
            }),
            HostResponse::Error { .. }
        ));
        for i in 0..MAX_KV_KEYS {
            assert_eq!(
                bridge.handle(HostRequest::KvSet {
                    key: format!("k{i}"),
                    value: serde_json::json!(i),
                }),
                HostResponse::Ack
            );
        }
        assert!(matches!(
            bridge.handle(HostRequest::KvSet {
                key: "one-too-many".into(),
                value: serde_json::json!(1),
            }),
            HostResponse::Error { .. }
        ));
    }

    fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        encode_uleb128(out, payload.len());
        out.extend_from_slice(payload);
    }

    fn push_vec(out: &mut Vec<u8>, payload: &[u8]) {
        encode_uleb128(out, payload.len());
        out.extend_from_slice(payload);
    }

    fn push_export(out: &mut Vec<u8>, name: &str, kind: u8, idx: u8) {
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
        out.push(kind);
        out.push(idx);
    }

    fn encode_uleb128(out: &mut Vec<u8>, mut v: usize) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_sleb128(out: &mut Vec<u8>, mut v: i64) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            if !done {
                b |= 0x80;
            }
            out.push(b);
            if done {
                break;
            }
        }
    }

    #[test]
    fn wasm_sandbox_handles_ok_fuel_cutoff_and_traps() {
        let cfg = AppConfig::default();

        // 1. Valid plugin responds Ok
        let mut ok_inst = WasmPluginInstance::from_bytes(&wasm_ok_module()).unwrap();
        let bridge = HostCallBridge::new("ok", HashSet::new(), None, None, &cfg);
        let (resp, _) = ok_inst
            .invoke(
                &PluginRequest::OnEvent {
                    event: PluginEvent::NoteSaved {
                        rel_path: "Welcome.md".into(),
                    },
                },
                bridge,
            )
            .unwrap();
        assert_eq!(resp, PluginResponse::Ok);

        // 2. Infinite loop is terminated deterministically by fuel limit
        let mut loop_inst = WasmPluginInstance::from_bytes_with_limits(
            &wasm_infinite_loop_module(),
            10_000,
            1 << 20,
        )
        .unwrap();
        let bridge = HostCallBridge::new("loop", HashSet::new(), None, None, &cfg);
        let err = loop_inst
            .invoke(
                &PluginRequest::Init {
                    vault_name: Some("Test".into()),
                },
                bridge,
            )
            .unwrap_err();
        assert!(
            matches!(err, PluginHostError::OutOfFuel),
            "expected OutOfFuel, got {err:?}"
        );

        // 3. Explicit unreachable trap is isolated as WasmTrap
        let mut trap_inst = WasmPluginInstance::from_bytes(&wasm_trap_module()).unwrap();
        let bridge = HostCallBridge::new(
            "trap",
            HashSet::from([Capability::VaultRead]),
            None,
            None,
            &cfg,
        );
        let err = trap_inst
            .invoke(&PluginRequest::Init { vault_name: None }, bridge)
            .unwrap_err();
        assert!(matches!(err, PluginHostError::WasmTrap(_)));
    }
}
