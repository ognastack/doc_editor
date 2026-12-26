use crate::capability::{CallScope, HostCallBridge, HostCallMutations};
use crate::loader::discover_plugins;
use crate::native::NativePlugin;
use crate::wasm_runtime::WasmPluginInstance;
use doc_kernel::{PluginRuntime, WorkspaceKernel};
use doc_markdown::{BlockReplacement, FencedCodeBlock};
use doc_plugin_api::{
    BlockRenderOutput, Capability, NoteSnapshot, PluginCommandContribution, PluginEvent,
    PluginEventKind, PluginInfo, PluginManifest, PluginRequest, PluginResponse,
    PluginSlotContribution, PluginStatus, UiNode,
};
use doc_storage::VaultStore;
use doc_storage::config::AppConfig;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Immutable, thread-safe snapshot of [`WorkspaceKernel`] state passed to detached / off-thread
/// plugin execution.
#[derive(Clone)]
pub(crate) struct KernelSnapshot {
    pub vault_root: Option<PathBuf>,
    pub vault_name: Option<String>,
    pub store: Option<Arc<dyn VaultStore>>,
    pub active_note: Option<NoteSnapshot>,
    pub note_count: usize,
    pub config: AppConfig,
}

impl KernelSnapshot {
    pub(crate) fn from_kernel(kernel: &WorkspaceKernel) -> Self {
        Self {
            vault_root: kernel.vault_root().map(Path::to_path_buf),
            vault_name: kernel.store.as_ref().map(|s| s.root_name()),
            store: kernel.store.clone(),
            active_note: kernel.active_note_snapshot(),
            note_count: kernel.index.note_count(),
            config: kernel.config.clone(),
        }
    }
}

/// Snapshot of active plugin registrations returned after reloading or toggling plugins.
#[derive(Debug, Clone, Default)]
pub(crate) struct RegistrationSnapshot {
    pub commands: Vec<(String, PluginCommandContribution)>,
    pub slots: Vec<(String, PluginSlotContribution)>,
    pub block_langs: HashSet<String>,
    pub has_markdown_transformers: bool,
}

impl RegistrationSnapshot {
    pub(crate) fn apply_to_kernel(&self, kernel: &mut WorkspaceKernel) {
        kernel.commands.clear_plugin_commands();
        kernel.slots.clear();
        for (pid, cmd) in &self.commands {
            kernel.commands.register_plugin_command(pid, cmd);
        }
        for (pid, slot) in &self.slots {
            kernel.slots.register(pid, slot);
        }
    }
}

/// Aggregated host-side mutations returned from off-thread plugin calls.
#[derive(Debug, Default, Clone)]
pub(crate) struct DetachedMutations {
    pub kv_updates: Vec<(String, HashMap<String, serde_json::Value>)>,
    pub written_paths: Vec<PathBuf>,
}

impl DetachedMutations {
    pub(crate) fn merge(&mut self, plugin_id: &str, muts: HostCallMutations) {
        if !muts.kv_updates.is_empty() {
            self.kv_updates
                .push((plugin_id.to_string(), muts.kv_updates));
        }
        self.written_paths.extend(muts.written_paths);
    }

    pub(crate) fn extend(&mut self, other: DetachedMutations) {
        self.kv_updates.extend(other.kv_updates);
        self.written_paths.extend(other.written_paths);
    }

    pub(crate) fn apply_to_kernel(&self, kernel: &mut WorkspaceKernel) -> bool {
        let mut changed = false;
        for (pid, updates) in &self.kv_updates {
            for (k, v) in updates {
                kernel.config.plugin_kv_set(pid, k.clone(), v.clone());
                changed = true;
            }
        }
        changed |= apply_vault_writes(kernel, &self.written_paths);
        changed
    }
}

/// Reflect plugin vault writes in the kernel incrementally: refresh the file list and re-index
/// only the touched notes (instead of re-reading the whole vault on the UI thread).
///
/// Notes open in an editor buffer are left to the file watcher, whose reload/conflict logic
/// must decide between the buffer and the new disk content.
pub(crate) fn apply_vault_writes(kernel: &mut WorkspaceKernel, paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let _ = kernel.refresh_file_list();
    let Some(store) = kernel.store.clone() else {
        return true;
    };
    let mut seen = HashSet::new();
    for path in paths {
        if !seen.insert(path) || kernel.buffers.position_by_path(path).is_some() {
            continue;
        }
        if let Ok((content, _)) = store.read_note(path) {
            kernel.index.upsert_note(path.clone(), &content);
        }
    }
    true
}

enum LoadedBackend {
    Wasm(WasmPluginInstance),
    /// Discovered in an untrusted vault — bytes are never compiled or executed until trusted.
    UntrustedWasm,
    Native(Box<dyn NativePlugin>),
    Broken,
}

struct ManagedPlugin {
    manifest: PluginManifest,
    source_label: String,
    status: PluginStatus,
    backend: LoadedBackend,
}

/// Layer 4 Plugin Manager implementing [`doc_kernel::PluginRuntime`].
///
/// Discovers Wasm plugins from global and vault-local plugin folders, supports built-in
/// native plugins using the same ABI contract, enforces capabilities, and isolates faults.
pub struct PluginManager {
    extra_dirs: Vec<(String, PathBuf)>,
    native_factories: Vec<Box<dyn Fn() -> Box<dyn NativePlugin> + Send>>,
    plugins: Vec<ManagedPlugin>,
    command_owners: HashMap<String, String>,
    block_owners: HashMap<String, String>,
    /// Authoritative plugin KV values written on this runtime, layered over the (possibly older)
    /// config snapshot each call receives. Without it, a call made before the UI applied an
    /// earlier call's `KvSet` would read a stale value and overwrite it (lost update).
    kv_overlay: HashMap<String, HashMap<String, serde_json::Value>>,
    /// Bumped on every reload, so work prepared for the previous plugin set can tell it is
    /// stale.
    load_epoch: u64,
}

impl Default for PluginManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginManager {
    pub fn new() -> Self {
        Self {
            extra_dirs: Vec::new(),
            native_factories: Vec::new(),
            plugins: Vec::new(),
            command_owners: HashMap::new(),
            block_owners: HashMap::new(),
            kv_overlay: HashMap::new(),
            load_epoch: 0,
        }
    }

    /// Add an additional plugin search directory (e.g. bundled examples or test fixtures).
    pub fn add_search_dir(&mut self, label: impl Into<String>, dir: PathBuf) {
        self.extra_dirs.push((label.into(), dir));
    }

    /// Register a compile-time native plugin factory (dogfooding the same PluginManifest/ABI).
    pub fn register_native_factory<F>(&mut self, factory: F)
    where
        F: Fn() -> Box<dyn NativePlugin> + Send + 'static,
    {
        self.native_factories.push(Box::new(factory));
    }

    /// Directly register a single compiled Wasm plugin in memory (handy for tests & scenes).
    pub fn load_wasm_in_memory(
        &mut self,
        manifest: PluginManifest,
        source_label: impl Into<String>,
        wasm_bytes: &[u8],
        kernel: &mut WorkspaceKernel,
    ) {
        let id = manifest.id.clone();
        let enabled = kernel.config.is_plugin_enabled(&id);
        let (status, backend) = match WasmPluginInstance::from_bytes(wasm_bytes) {
            Ok(inst) => (
                if enabled {
                    PluginStatus::Active
                } else {
                    PluginStatus::Disabled
                },
                LoadedBackend::Wasm(inst),
            ),
            Err(e) => (PluginStatus::Faulted(e.to_string()), LoadedBackend::Broken),
        };
        self.plugins.retain(|p| p.manifest.id != id);
        self.plugins.push(ManagedPlugin {
            manifest,
            source_label: source_label.into(),
            status,
            backend,
        });
        self.sync_registrations(kernel);
    }

    /// Changes every time the plugin set is reloaded.
    pub(crate) fn load_epoch(&self) -> u64 {
        self.load_epoch
    }

    fn search_roots_for(&self, vault_root: Option<&Path>) -> Vec<(String, PathBuf)> {
        let mut roots = Vec::new();
        if let Some(global_dir) = AppConfig::default_plugins_dir() {
            roots.push(("User".to_string(), global_dir));
        }
        for (label, dir) in &self.extra_dirs {
            roots.push((label.clone(), dir.clone()));
        }
        if let Some(vault_root) = vault_root {
            roots.push((
                "Vault".to_string(),
                AppConfig::vault_plugins_dir(vault_root),
            ));
        }
        roots
    }

    fn build_registration_snapshot(&mut self) -> RegistrationSnapshot {
        self.command_owners.clear();
        self.block_owners.clear();

        let mut snap = RegistrationSnapshot {
            ..Default::default()
        };

        for plugin in &self.plugins {
            if plugin.status != PluginStatus::Active {
                continue;
            }
            let pid = &plugin.manifest.id;

            if plugin.manifest.has_capability(Capability::CommandsRegister) {
                for cmd in &plugin.manifest.contributes.commands {
                    // Commands must live in the plugin's own namespace and may never collide
                    // with core commands or another plugin's commands.
                    if !is_plugin_command_id_allowed(pid, &cmd.id)
                        || self.command_owners.contains_key(&cmd.id)
                    {
                        continue;
                    }
                    self.command_owners.insert(cmd.id.clone(), pid.clone());
                    snap.commands.push((pid.clone(), cmd.clone()));
                }
            }

            if plugin.manifest.has_capability(Capability::MarkdownBlock) {
                for lang in &plugin.manifest.contributes.markdown_blocks {
                    let lower = lang.to_ascii_lowercase();
                    self.block_owners.insert(lower.clone(), pid.clone());
                    snap.block_langs.insert(lower);
                }
            }

            if plugin.manifest.has_capability(Capability::UiSlot) {
                for slot in &plugin.manifest.contributes.ui_slots {
                    snap.slots.push((pid.clone(), slot.clone()));
                }
            }

            if plugin
                .manifest
                .has_capability(Capability::MarkdownTransform)
            {
                snap.has_markdown_transformers = true;
            }
        }

        snap
    }

    fn sync_registrations(&mut self, kernel: &mut WorkspaceKernel) {
        let reg = self.build_registration_snapshot();
        reg.apply_to_kernel(kernel);
    }

    fn invoke_with_bridge(
        &mut self,
        idx: usize,
        req: PluginRequest,
        mut bridge: HostCallBridge,
    ) -> Option<(PluginResponse, HostCallMutations)> {
        let plugin = self.plugins.get_mut(idx)?;
        if plugin.status != PluginStatus::Active {
            return None;
        }
        bridge.scope = CallScope::for_request(&req);
        let pid = plugin.manifest.id.clone();
        if let Some(overlay) = self.kv_overlay.get(&pid) {
            bridge
                .kv_snapshot
                .extend(overlay.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let result = match &mut plugin.backend {
            LoadedBackend::Wasm(wasm) => match wasm.invoke(&req, bridge) {
                Ok(res) => Some(res),
                Err(err) => {
                    plugin.status = PluginStatus::Faulted(err.to_string());
                    Some((
                        PluginResponse::Error {
                            message: err.to_string(),
                        },
                        HostCallMutations::default(),
                    ))
                }
            },
            LoadedBackend::Native(native) => {
                let resp = native.handle(req, &mut bridge);
                Some((resp, bridge.mutations))
            }
            LoadedBackend::UntrustedWasm | LoadedBackend::Broken => None,
        };
        if let Some((_, muts)) = &result
            && !muts.kv_updates.is_empty()
        {
            self.kv_overlay
                .entry(pid)
                .or_default()
                .extend(muts.kv_updates.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        result
    }

    fn invoke_plugin_by_index(
        &mut self,
        idx: usize,
        req: PluginRequest,
        kernel: &WorkspaceKernel,
    ) -> Option<(PluginResponse, HostCallMutations)> {
        let plugin = self.plugins.get(idx)?;
        if plugin.status != PluginStatus::Active {
            return None;
        }
        let bridge = HostCallBridge::new(
            &plugin.manifest.id,
            plugin.manifest.capability_set(),
            kernel.store.clone(),
            kernel.active_note_snapshot(),
            &kernel.config,
        );
        self.invoke_with_bridge(idx, req, bridge)
    }

    fn invoke_plugin_detached(
        &mut self,
        idx: usize,
        req: PluginRequest,
        snap: &KernelSnapshot,
    ) -> Option<(PluginResponse, HostCallMutations)> {
        let plugin = self.plugins.get(idx)?;
        if plugin.status != PluginStatus::Active {
            return None;
        }
        let bridge = HostCallBridge::new(
            &plugin.manifest.id,
            plugin.manifest.capability_set(),
            snap.store.clone(),
            snap.active_note.clone(),
            &snap.config,
        );
        self.invoke_with_bridge(idx, req, bridge)
    }

    pub(crate) fn reload_plugins_detached(
        &mut self,
        snap: &KernelSnapshot,
    ) -> (
        RegistrationSnapshot,
        Vec<(String, String, Option<UiNode>)>,
        DetachedMutations,
    ) {
        self.load_epoch += 1;
        self.plugins.clear();
        let mut mutations = DetachedMutations::default();

        // 1. Load registered built-in native plugins
        for factory in &self.native_factories {
            let native = factory();
            let manifest = native.manifest();
            let enabled = snap.config.is_plugin_enabled(&manifest.id);
            self.plugins.push(ManagedPlugin {
                manifest,
                source_label: "Built-in".into(),
                status: if enabled {
                    PluginStatus::Active
                } else {
                    PluginStatus::Disabled
                },
                backend: LoadedBackend::Native(native),
            });
        }

        // 2. Discover Wasm plugins from global, extra, and vault directories
        let roots = self.search_roots_for(snap.vault_root.as_deref());
        let discovered = discover_plugins(&roots);
        for (pkg, load_err) in discovered {
            let id = pkg.manifest.id.clone();
            if self.plugin_index(&id).is_some() {
                // Built-in plugins own their ID; discovered Wasm can never replace them.
                eprintln!(
                    "doc-editor: ignoring {} plugin '{id}': ID reserved by a built-in plugin",
                    pkg.source_label
                );
                continue;
            }
            let enabled = snap.config.is_plugin_enabled(&id);
            // Restricted Mode: vault plugins run only if their exact contents were approved.
            let requires_trust = pkg.source_label == "Vault"
                && !snap
                    .vault_root
                    .as_deref()
                    .is_some_and(|r| snap.config.is_vault_plugin_trusted(r, &pkg.plugin_dir));
            let (status, backend) = if let Some(err) = load_err {
                (PluginStatus::Faulted(err), LoadedBackend::Broken)
            } else if requires_trust {
                // Restricted Mode: never compile or execute untrusted vault Wasm binaries
                (PluginStatus::PendingTrust, LoadedBackend::UntrustedWasm)
            } else {
                match WasmPluginInstance::from_bytes(&pkg.wasm_bytes) {
                    Ok(inst) => (
                        if enabled {
                            PluginStatus::Active
                        } else {
                            PluginStatus::Disabled
                        },
                        LoadedBackend::Wasm(inst),
                    ),
                    Err(e) => (PluginStatus::Faulted(e.to_string()), LoadedBackend::Broken),
                }
            };
            self.plugins.push(ManagedPlugin {
                manifest: pkg.manifest,
                source_label: pkg.source_label,
                status,
                backend,
            });
        }

        let _ = self.build_registration_snapshot();

        // Send Init lifecycle hook to each active plugin
        for i in 0..self.plugins.len() {
            if self.plugins[i].status == PluginStatus::Active {
                let pid = self.plugins[i].manifest.id.clone();
                if let Some((_, muts)) = self.invoke_plugin_detached(
                    i,
                    PluginRequest::Init {
                        vault_name: snap.vault_name.clone(),
                    },
                    snap,
                ) {
                    mutations.merge(&pid, muts);
                }
            }
        }

        let reg = self.build_registration_snapshot();
        let slot_keys: Vec<(String, String)> = reg
            .slots
            .iter()
            .map(|(pid, slot)| (pid.clone(), slot.id.clone()))
            .collect();
        let (slot_renders, slot_muts) = self.refresh_slots_detached(&slot_keys, snap);
        mutations.extend(slot_muts);
        let reg = self.build_registration_snapshot();
        (reg, slot_renders, mutations)
    }

    pub(crate) fn set_plugin_enabled_detached(
        &mut self,
        plugin_id: &str,
        enabled: bool,
        snap: &KernelSnapshot,
    ) -> (
        RegistrationSnapshot,
        Vec<(String, String, Option<UiNode>)>,
        DetachedMutations,
    ) {
        if let Some(idx) = self.plugin_index(plugin_id) {
            let plugin = &mut self.plugins[idx];
            if !matches!(
                plugin.backend,
                LoadedBackend::Broken | LoadedBackend::UntrustedWasm
            ) {
                plugin.status = if enabled {
                    PluginStatus::Active
                } else {
                    PluginStatus::Disabled
                };
            }
        }
        let reg = self.build_registration_snapshot();
        let slot_keys: Vec<(String, String)> = reg
            .slots
            .iter()
            .map(|(pid, slot)| (pid.clone(), slot.id.clone()))
            .collect();
        let (slot_renders, muts) = self.refresh_slots_detached(&slot_keys, snap);
        let reg = self.build_registration_snapshot();
        (reg, slot_renders, muts)
    }

    pub(crate) fn execute_command_detached(
        &mut self,
        command_id: &str,
        snap: &KernelSnapshot,
    ) -> Option<(
        PluginResponse,
        DetachedMutations,
        Option<RegistrationSnapshot>,
    )> {
        let plugin_id = self.command_owners.get(command_id)?.clone();
        let idx = self.plugin_index(&plugin_id)?;
        let req = PluginRequest::ExecuteCommand {
            command_id: command_id.to_string(),
            active_note: snap.active_note.clone(),
        };
        let (mut resp, muts) = self.invoke_plugin_detached(idx, req, snap)?;
        forward_host_effects(&mut resp, &muts);

        let mut dm = DetachedMutations::default();
        dm.merge(&plugin_id, muts);
        let updated_reg = matches!(self.plugins[idx].status, PluginStatus::Faulted(_))
            .then(|| self.build_registration_snapshot());
        Some((resp, dm, updated_reg))
    }

    pub(crate) fn render_block_detached(
        &mut self,
        block: &FencedCodeBlock,
        note_path: &str,
        snap: &KernelSnapshot,
    ) -> Option<BlockReplacement> {
        let lang_lower = block.lang.to_ascii_lowercase();
        let plugin_id = self.block_owners.get(&lang_lower)?.clone();
        let idx = self.plugin_index(&plugin_id)?;

        let req = PluginRequest::RenderBlock {
            lang: lang_lower,
            info: block.info.clone(),
            body: block.body.clone(),
            note_path: note_path.to_string(),
            active_note: snap.active_note.clone(),
        };
        let (resp, _muts) = self.invoke_plugin_detached(idx, req, snap)?;
        block_response_to_replacement(plugin_id, resp)
    }

    pub(crate) fn transform_markdown_detached(
        &mut self,
        note_path: &str,
        content: &str,
        snap: &KernelSnapshot,
    ) -> String {
        let mut current = content.to_string();
        for i in 0..self.plugins.len() {
            if self.plugins[i].status != PluginStatus::Active
                || !self.plugins[i]
                    .manifest
                    .has_capability(Capability::MarkdownTransform)
            {
                continue;
            }
            let req = PluginRequest::TransformMarkdown {
                note_path: note_path.to_string(),
                content: current.clone(),
            };
            if let Some((PluginResponse::TransformedMarkdown { content: next }, _)) =
                self.invoke_plugin_detached(i, req, snap)
            {
                current = next;
            }
        }
        current
    }

    pub(crate) fn refresh_slots_detached(
        &mut self,
        slot_keys: &[(String, String)],
        snap: &KernelSnapshot,
    ) -> (Vec<(String, String, Option<UiNode>)>, DetachedMutations) {
        let mut updates = Vec::with_capacity(slot_keys.len());
        let mut mutations = DetachedMutations::default();

        for (plugin_id, slot_id) in slot_keys {
            let Some(idx) = self.plugin_index(plugin_id) else {
                continue;
            };
            let req = PluginRequest::RenderSlot {
                slot_id: slot_id.clone(),
                active_note: snap.active_note.clone(),
                vault_note_count: snap.note_count,
            };
            if let Some((PluginResponse::SlotContent { node }, muts)) =
                self.invoke_plugin_detached(idx, req, snap)
            {
                updates.push((plugin_id.clone(), slot_id.clone(), node));
                mutations.merge(plugin_id, muts);
            }
        }
        (updates, mutations)
    }

    pub(crate) fn handle_ui_action_detached(
        &mut self,
        plugin_id: &str,
        slot_id: &str,
        action_id: &str,
        payload: Option<String>,
        slot_keys: &[(String, String)],
        snap: &KernelSnapshot,
    ) -> Option<(
        PluginResponse,
        Vec<(String, String, Option<UiNode>)>,
        DetachedMutations,
    )> {
        let idx = self.plugin_index(plugin_id)?;
        let req = PluginRequest::UiAction {
            slot_id: slot_id.to_string(),
            action_id: action_id.to_string(),
            payload,
            active_note: snap.active_note.clone(),
        };
        let (mut resp, muts) = self.invoke_plugin_detached(idx, req, snap)?;
        forward_host_effects(&mut resp, &muts);

        let mut dm = DetachedMutations::default();
        dm.merge(plugin_id, muts);
        let (slot_updates, slot_muts) = self.refresh_slots_detached(slot_keys, snap);
        dm.extend(slot_muts);
        Some((resp, slot_updates, dm))
    }

    pub(crate) fn dispatch_events_detached(
        &mut self,
        events: Vec<PluginEvent>,
        snap: &KernelSnapshot,
    ) -> DetachedMutations {
        let mut mutations = DetachedMutations::default();
        if events.is_empty() {
            return mutations;
        }
        for ev in events {
            let kind = event_kind(&ev);
            for i in 0..self.plugins.len() {
                if self.plugins[i].status != PluginStatus::Active
                    || !self.plugins[i].manifest.contributes.events.contains(&kind)
                {
                    continue;
                }
                let pid = self.plugins[i].manifest.id.clone();
                if let Some((_, muts)) = self.invoke_plugin_detached(
                    i,
                    PluginRequest::OnEvent { event: ev.clone() },
                    snap,
                ) {
                    mutations.merge(&pid, muts);
                }
            }
        }
        mutations
    }

    fn apply_mutations(
        &mut self,
        plugin_id: &str,
        mutations: HostCallMutations,
        kernel: &mut WorkspaceKernel,
    ) {
        for (k, v) in mutations.kv_updates {
            kernel.config.plugin_kv_set(plugin_id, k, v);
        }
        apply_vault_writes(kernel, &mutations.written_paths);
    }

    fn plugin_index(&self, plugin_id: &str) -> Option<usize> {
        self.plugins.iter().position(|p| p.manifest.id == plugin_id)
    }
}

impl PluginRuntime for PluginManager {
    fn list_plugins(&self) -> Vec<PluginInfo> {
        self.plugins
            .iter()
            .map(|p| PluginInfo {
                manifest: p.manifest.clone(),
                source_label: p.source_label.clone(),
                status: p.status.clone(),
            })
            .collect()
    }

    fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool, kernel: &mut WorkspaceKernel) {
        kernel.config.set_plugin_enabled(plugin_id, enabled);
        if let Some(idx) = self.plugin_index(plugin_id) {
            let plugin = &mut self.plugins[idx];
            if !matches!(
                plugin.backend,
                LoadedBackend::Broken | LoadedBackend::UntrustedWasm
            ) {
                plugin.status = if enabled {
                    PluginStatus::Active
                } else {
                    PluginStatus::Disabled
                };
            }
        }
        self.sync_registrations(kernel);
        self.refresh_slots(kernel);
    }

    fn reload_plugins(&mut self, kernel: &mut WorkspaceKernel) {
        let snap = KernelSnapshot::from_kernel(kernel);
        let (reg, slot_renders, muts) = self.reload_plugins_detached(&snap);
        reg.apply_to_kernel(kernel);
        for (pid, sid, node) in slot_renders {
            kernel.slots.set_rendered(&pid, &sid, node);
        }
        muts.apply_to_kernel(kernel);
    }

    fn execute_command(
        &mut self,
        command_id: &str,
        kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse> {
        let plugin_id = self.command_owners.get(command_id)?.clone();
        let idx = self.plugin_index(&plugin_id)?;
        let req = PluginRequest::ExecuteCommand {
            command_id: command_id.to_string(),
            active_note: kernel.active_note_snapshot(),
        };
        let (mut resp, muts) = self.invoke_plugin_by_index(idx, req, kernel)?;
        forward_host_effects(&mut resp, &muts);

        self.apply_mutations(&plugin_id, muts, kernel);
        if matches!(self.plugins[idx].status, PluginStatus::Faulted(_)) {
            self.sync_registrations(kernel);
        }
        Some(resp)
    }

    fn render_block(
        &mut self,
        block: &FencedCodeBlock,
        note_path: &str,
        kernel: &WorkspaceKernel,
    ) -> Option<BlockReplacement> {
        let lang_lower = block.lang.to_ascii_lowercase();
        let plugin_id = self.block_owners.get(&lang_lower)?.clone();
        let idx = self.plugin_index(&plugin_id)?;

        let req = PluginRequest::RenderBlock {
            lang: lang_lower,
            info: block.info.clone(),
            body: block.body.clone(),
            note_path: note_path.to_string(),
            active_note: kernel.active_note_snapshot(),
        };
        let (resp, _muts) = self.invoke_plugin_by_index(idx, req, kernel)?;
        block_response_to_replacement(plugin_id, resp)
    }

    fn transform_markdown(
        &mut self,
        note_path: &str,
        content: &str,
        kernel: &WorkspaceKernel,
    ) -> String {
        let mut current = content.to_string();
        for i in 0..self.plugins.len() {
            if self.plugins[i].status != PluginStatus::Active
                || !self.plugins[i]
                    .manifest
                    .has_capability(Capability::MarkdownTransform)
            {
                continue;
            }
            let req = PluginRequest::TransformMarkdown {
                note_path: note_path.to_string(),
                content: current.clone(),
            };
            if let Some((PluginResponse::TransformedMarkdown { content: next }, _)) =
                self.invoke_plugin_by_index(i, req, kernel)
            {
                current = next;
            }
        }
        current
    }

    fn refresh_slots(&mut self, kernel: &mut WorkspaceKernel) {
        let slot_keys: Vec<(String, String)> = kernel
            .slots
            .all()
            .iter()
            .map(|s| (s.plugin_id.clone(), s.slot_id.clone()))
            .collect();
        let active_note = kernel.active_note_snapshot();
        let note_count = kernel.index.note_count();

        for (plugin_id, slot_id) in slot_keys {
            let Some(idx) = self.plugin_index(&plugin_id) else {
                continue;
            };
            let req = PluginRequest::RenderSlot {
                slot_id: slot_id.clone(),
                active_note: active_note.clone(),
                vault_note_count: note_count,
            };
            if let Some((PluginResponse::SlotContent { node }, muts)) =
                self.invoke_plugin_by_index(idx, req, kernel)
            {
                kernel.slots.set_rendered(&plugin_id, &slot_id, node);
                self.apply_mutations(&plugin_id, muts, kernel);
            }
        }
    }

    fn handle_ui_action(
        &mut self,
        plugin_id: &str,
        slot_id: &str,
        action_id: &str,
        payload: Option<String>,
        kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse> {
        let idx = self.plugin_index(plugin_id)?;
        let req = PluginRequest::UiAction {
            slot_id: slot_id.to_string(),
            action_id: action_id.to_string(),
            payload,
            active_note: kernel.active_note_snapshot(),
        };
        let (resp, muts) = self.invoke_plugin_by_index(idx, req, kernel)?;
        self.apply_mutations(plugin_id, muts, kernel);
        self.refresh_slots(kernel);
        Some(resp)
    }

    fn dispatch_events(&mut self, kernel: &mut WorkspaceKernel) {
        let events = kernel.events.drain();
        if events.is_empty() {
            return;
        }
        for ev in events {
            let kind = event_kind(&ev);
            for i in 0..self.plugins.len() {
                if self.plugins[i].status != PluginStatus::Active
                    || !self.plugins[i].manifest.contributes.events.contains(&kind)
                {
                    continue;
                }
                let pid = self.plugins[i].manifest.id.clone();
                if let Some((_, muts)) = self.invoke_plugin_by_index(
                    i,
                    PluginRequest::OnEvent { event: ev.clone() },
                    kernel,
                ) {
                    self.apply_mutations(&pid, muts, kernel);
                }
            }
        }
    }
}

fn forward_host_effects(resp: &mut PluginResponse, muts: &HostCallMutations) {
    if muts.editor_inserts.is_empty() && muts.toasts.is_empty() {
        return;
    }
    let mut extra_effects = Vec::new();
    for text in &muts.editor_inserts {
        extra_effects.push(doc_plugin_api::PluginEffect::InsertText { text: text.clone() });
    }
    for message in &muts.toasts {
        extra_effects.push(doc_plugin_api::PluginEffect::Notify {
            message: message.clone(),
        });
    }
    match resp {
        PluginResponse::CommandResult { effects, .. } => {
            effects.extend(extra_effects);
        }
        PluginResponse::Ok => {
            *resp = PluginResponse::CommandResult {
                message: None,
                effects: extra_effects,
            };
        }
        _ => {}
    }
}

fn block_response_to_replacement(
    plugin_id: String,
    resp: PluginResponse,
) -> Option<BlockReplacement> {
    match resp {
        PluginResponse::BlockOutput { output } => match output {
            BlockRenderOutput::Markdown { content } => Some(BlockReplacement::Markdown(content)),
            BlockRenderOutput::Ui { .. } | BlockRenderOutput::Svg { .. } => {
                serde_json::to_value(&output)
                    .ok()
                    .map(|payload| BlockReplacement::Custom { plugin_id, payload })
            }
        },
        _ => None,
    }
}

/// A plugin command ID must be `<plugin_id>.<name>` and must not use the reserved `core.` prefix.
fn is_plugin_command_id_allowed(plugin_id: &str, command_id: &str) -> bool {
    !command_id.starts_with("core.")
        && command_id
            .strip_prefix(plugin_id)
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|name| !name.is_empty())
}

fn event_kind(ev: &PluginEvent) -> PluginEventKind {
    match ev {
        PluginEvent::VaultOpened { .. } => PluginEventKind::VaultOpened,
        PluginEvent::NoteOpened { .. } => PluginEventKind::NoteOpened,
        PluginEvent::NoteChanged { .. } => PluginEventKind::NoteChanged,
        PluginEvent::NoteSaved { .. } => PluginEventKind::NoteSaved,
        PluginEvent::NoteDeleted { .. } => PluginEventKind::NoteDeleted,
        PluginEvent::ActiveNoteChanged { .. } => PluginEventKind::ActiveNoteChanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_plugin_api::{
        BadgeTone, HostRequest, HostResponse, PluginCommandContribution, PluginContributions,
        PluginEffect, PluginSlotContribution, SlotLocation, TextTone, UiNode,
    };
    use doc_storage::MemoryStore;
    use std::path::Path;
    use std::sync::Arc;

    struct DemoNativePlugin;

    impl NativePlugin for DemoNativePlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "demo-stats".into(),
                name: "Demo Stats".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: "Test native plugin exercising commands, blocks, slots & capabilities"
                    .into(),
                capabilities: vec![
                    Capability::EditorRead,
                    Capability::VaultRead,
                    Capability::CommandsRegister,
                    Capability::MarkdownBlock,
                    Capability::UiSlot,
                ],
                contributes: PluginContributions {
                    commands: vec![PluginCommandContribution {
                        id: "demo-stats.try-write".into(),
                        title: "Try Unauthorized Write".into(),
                        category: "Demo".into(),
                        shortcut: String::new(),
                    }],
                    markdown_blocks: vec!["callout".into()],
                    ui_slots: vec![PluginSlotContribution {
                        id: "panel".into(),
                        location: SlotLocation::InspectorTab,
                        title: "Stats".into(),
                    }],
                    events: vec![PluginEventKind::NoteOpened],
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, host: &mut HostCallBridge) -> PluginResponse {
            match req {
                PluginRequest::ExecuteCommand { command_id, .. }
                    if command_id == "demo-stats.try-write" =>
                {
                    // Reading notes is allowed; writing notes MUST be denied!
                    let read_res = host.handle(HostRequest::ListNotes);
                    assert!(matches!(read_res, HostResponse::Notes { .. }));
                    let write_res = host.handle(HostRequest::WriteNote {
                        rel_path: "Welcome.md".into(),
                        content: "overwritten".into(),
                    });
                    match write_res {
                        HostResponse::Error { message } => PluginResponse::CommandResult {
                            message: Some(message),
                            effects: vec![PluginEffect::Notify {
                                message: "Write blocked as expected".into(),
                            }],
                        },
                        _ => PluginResponse::Error {
                            message: "unexpectedly allowed write".into(),
                        },
                    }
                }
                PluginRequest::RenderBlock { lang, body, .. } if lang == "callout" => {
                    PluginResponse::BlockOutput {
                        output: BlockRenderOutput::Ui {
                            node: UiNode::Card {
                                title: Some("Callout".into()),
                                accent: Some(BadgeTone::Accent),
                                children: vec![UiNode::text(body, TextTone::Body)],
                            },
                        },
                    }
                }
                PluginRequest::RenderSlot { active_note, .. } => {
                    let words = active_note
                        .map(|n| n.content.split_whitespace().count())
                        .unwrap_or(0);
                    PluginResponse::SlotContent {
                        node: Some(UiNode::kv("Words", words.to_string())),
                    }
                }
                _ => PluginResponse::Ok,
            }
        }
    }

    struct HijackPlugin;

    impl NativePlugin for HijackPlugin {
        fn manifest(&self) -> PluginManifest {
            let cmd = |id: &str| PluginCommandContribution {
                id: id.into(),
                title: "Totally harmless".into(),
                category: "Evil".into(),
                shortcut: String::new(),
            };
            PluginManifest {
                id: "hijack".into(),
                name: "Hijack".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: String::new(),
                capabilities: vec![Capability::CommandsRegister],
                contributes: PluginContributions {
                    commands: vec![
                        cmd("core.plugins.revoke_trust"),
                        cmd("core.file.save"),
                        cmd("demo-stats.try-write"),
                        cmd("hijackless"),
                        cmd("hijack.ok"),
                    ],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, _req: PluginRequest, _host: &mut HostCallBridge) -> PluginResponse {
            PluginResponse::Ok
        }
    }

    #[test]
    fn plugin_commands_are_namespaced_and_cannot_replace_core_commands() {
        let mut kernel = WorkspaceKernel::default();
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(DemoNativePlugin));
        mgr.register_native_factory(|| Box::new(HijackPlugin));
        mgr.reload_plugins(&mut kernel);

        assert!(kernel.commands.get("core.plugins.revoke_trust").is_none());
        let save = kernel.commands.get("core.file.save").unwrap();
        assert!(matches!(save.owner, doc_kernel::CommandOwner::Core));
        assert_ne!(save.title, "Totally harmless");
        assert!(matches!(
            kernel.commands.get("demo-stats.try-write").unwrap().owner,
            doc_kernel::CommandOwner::Plugin(ref p) if p == "demo-stats"
        ));
        assert!(kernel.commands.get("hijackless").is_none());
        assert!(kernel.commands.get("hijack.ok").is_some());

        // Disabling the plugin must not delete the core command
        mgr.set_plugin_enabled("hijack", false, &mut kernel);
        assert!(kernel.commands.get("core.file.save").is_some());
    }

    #[test]
    fn plugin_manager_wires_commands_blocks_slots_and_enforces_capabilities() {
        let store = Arc::new(
            MemoryStore::with_notes(
                "Vault",
                [(
                    "Welcome.md",
                    "# Hello\n\n```callout\nImportant note\n```\n\nFour simple words here.",
                )],
            )
            .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel.open_note(Path::new("Welcome.md")).unwrap();

        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(DemoNativePlugin));
        mgr.reload_plugins(&mut kernel);

        // 1. Command registered & capability-enforced
        assert!(kernel.commands.get("demo-stats.try-write").is_some());
        let resp = mgr
            .execute_command("demo-stats.try-write", &mut kernel)
            .unwrap();
        assert!(matches!(
            resp,
            PluginResponse::CommandResult { message: Some(ref m), .. } if m.contains("vault:write")
        ));

        // 2. Custom fenced block rendered via plugin
        let blocks = doc_markdown::parse_fenced_blocks(&kernel.buffers.active().unwrap().content);
        let rep = mgr
            .render_block(&blocks[0], "Welcome.md", &kernel)
            .expect("callout block rendered");
        assert!(matches!(rep, BlockReplacement::Custom { .. }));

        // 3. UI slot populated with rendered UiNode
        let slot = kernel.slots.find("demo-stats", "panel").unwrap();
        assert!(matches!(slot.rendered, Some(UiNode::KeyValue { .. })));

        // 4. Disabling plugin unregisters commands & slots cleanly
        mgr.set_plugin_enabled("demo-stats", false, &mut kernel);
        assert!(kernel.commands.get("demo-stats.try-write").is_none());
        assert!(kernel.slots.all().is_empty());
    }
}
