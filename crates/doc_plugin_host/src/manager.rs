use crate::capability::{CallScope, HostCallBridge, HostCallMutations};
use crate::loader::discover_plugins_with;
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
    /// The drawn theme's values, for `get_theme_tokens`.
    pub theme_tokens: Option<Arc<doc_plugin_api::ThemeTokens>>,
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
            theme_tokens: kernel.plugin_look.tokens.clone(),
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
    /// The themes of every active plugin.
    pub themes: Vec<doc_kernel::themes::PluginThemes>,
}

impl RegistrationSnapshot {
    pub(crate) fn apply_to_kernel(&self, kernel: &mut WorkspaceKernel) {
        kernel.plugin_look.set_themes(self.themes.clone());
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

/// One plugin call's KV writes: `(kv scope, values, sequence number)`.
pub(crate) type KvUpdate = (String, HashMap<String, serde_json::Value>, u64);

/// Aggregated host-side mutations returned from off-thread plugin calls.
#[derive(Debug, Default, Clone)]
pub(crate) struct DetachedMutations {
    pub kv_updates: Vec<KvUpdate>,
    pub written_paths: Vec<PathBuf>,
}

/// Sequence number of the newest write applied to each `(kv scope, key)`.
pub(crate) type KvApplied = HashMap<(String, String), u64>;

impl DetachedMutations {
    pub(crate) fn merge(&mut self, muts: HostCallMutations) {
        if !muts.kv_updates.is_empty() {
            self.kv_updates
                .push((muts.kv_scope, muts.kv_updates, muts.kv_seq));
        }
        self.written_paths.extend(muts.written_paths);
    }

    pub(crate) fn extend(&mut self, other: DetachedMutations) {
        self.kv_updates.extend(other.kv_updates);
        self.written_paths.extend(other.written_paths);
    }

    /// Apply to the kernel. A KV write older than one already applied to the same key (a
    /// background result that arrived after a later command's) is skipped.
    pub(crate) fn apply_to_kernel(
        &self,
        kernel: &mut WorkspaceKernel,
        kv_applied: &mut KvApplied,
    ) -> bool {
        let mut changed = false;
        for (scope, updates, seq) in &self.kv_updates {
            for (k, v) in updates {
                let last = kv_applied.entry((scope.clone(), k.clone())).or_insert(0);
                if *seq < *last {
                    continue;
                }
                *last = *seq;
                kernel.config.plugin_kv_set(scope, k.clone(), v.clone());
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
    /// Where the plugin's KV store lives in the config (see [`kv_scope_for`]).
    kv_scope: String,
    status: PluginStatus,
    backend: LoadedBackend,
    /// The themes it ships, `(theme id, file text)`, offered while it is active (the texts
    /// shared with every registration snapshot, not copied).
    themes: Vec<(String, std::sync::Arc<str>)>,
}

impl ManagedPlugin {
    /// Mark the plugin enabled or disabled. A Wasm plugin is instantiated as it is enabled
    /// (a disabled one is only compiled), so a module that cannot start shows as Faulted
    /// rather than Active. Broken and untrusted plugins keep their status.
    fn set_enabled(&mut self, enabled: bool) {
        self.status = match &mut self.backend {
            LoadedBackend::Broken | LoadedBackend::UntrustedWasm => return,
            _ if !enabled => PluginStatus::Disabled,
            LoadedBackend::Wasm(wasm) => match wasm.ensure_instance() {
                Ok(()) => PluginStatus::Active,
                Err(err) => PluginStatus::Faulted(err.to_string()),
            },
            LoadedBackend::Native(_) => PluginStatus::Active,
        };
    }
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
    /// Stamps each call's KV writes in the order they happened (see
    /// [`HostCallMutations::kv_seq`]).
    kv_seq: u64,
    /// The newest KV write applied per key on the synchronous path.
    kv_applied: KvApplied,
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
            kv_seq: 0,
            kv_applied: KvApplied::new(),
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
        let loaded = if enabled {
            WasmPluginInstance::from_bytes(wasm_bytes)
        } else {
            WasmPluginInstance::compile(wasm_bytes)
        };
        let (status, backend) = match loaded {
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
        let source_label = source_label.into();
        self.plugins.retain(|p| p.manifest.id != id);
        self.plugins.push(ManagedPlugin {
            kv_scope: kv_scope_for(&id, &source_label, kernel.vault_root()),
            manifest,
            source_label,
            status,
            backend,
            themes: Vec::new(),
        });
        self.sync_registrations(kernel);
    }

    /// Gives an in-memory plugin (see [`Self::load_wasm_in_memory`]) the themes its manifest
    /// would ship, `(theme id, file text)` (tests and scenes).
    pub fn set_plugin_themes_in_memory(
        &mut self,
        plugin_id: &str,
        themes: Vec<(String, String)>,
        kernel: &mut WorkspaceKernel,
    ) {
        if let Some(idx) = self.plugin_index(plugin_id) {
            self.plugins[idx].themes = themes.into_iter().map(|(id, t)| (id, t.into())).collect();
        }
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
                    // First wins: built-in plugins come first, then installed, then vault
                    // plugins, so a vault plugin can never take over an installed one's block.
                    let lower = lang.to_ascii_lowercase();
                    self.block_owners
                        .entry(lower.clone())
                        .or_insert_with(|| pid.clone());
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

            if !plugin.themes.is_empty() {
                snap.themes.push(doc_kernel::themes::PluginThemes {
                    plugin_id: pid.clone(),
                    plugin_name: plugin.manifest.name.clone(),
                    themes: plugin.themes.clone(),
                });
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
        mut req: PluginRequest,
        mut bridge: HostCallBridge,
    ) -> Option<(PluginResponse, HostCallMutations)> {
        let plugin = self.plugins.get_mut(idx)?;
        if plugin.status != PluginStatus::Active {
            return None;
        }
        let caps = plugin.manifest.capability_set();
        if !caps.contains(&Capability::EditorRead) {
            // The open note's text is what `editor:read` grants, however it is delivered.
            redact_active_note(&mut req);
            bridge.active_note = None;
        }
        bridge.scope = CallScope::for_request(&req);
        let kv_scope = plugin.kv_scope.clone();
        if let Some(overlay) = self.kv_overlay.get(&kv_scope) {
            bridge
                .kv_snapshot
                .extend(overlay.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let mut faulted = false;
        let mut result = match &mut plugin.backend {
            LoadedBackend::Wasm(wasm) => match wasm.invoke_collecting(&req, bridge) {
                (Ok(resp), muts) => Some((resp, muts)),
                (Err(err), muts) => {
                    // `muts` keeps only the notes the plugin wrote before it failed.
                    plugin.status = PluginStatus::Faulted(err.to_string());
                    faulted = true;
                    Some((
                        PluginResponse::Error {
                            message: err.to_string(),
                        },
                        muts,
                    ))
                }
            },
            LoadedBackend::Native(native) => {
                let resp = native.handle(req, &mut bridge);
                Some((resp, bridge.mutations))
            }
            LoadedBackend::UntrustedWasm | LoadedBackend::Broken => None,
        };
        if faulted {
            // Rebuild the owner maps at once, whichever path made the call (a detached
            // render on the worker included), so another plugin claiming the same block or
            // command takes over instead of it routing to a plugin that no longer runs.
            let _ = self.build_registration_snapshot();
        }
        if let Some((resp, _)) = &mut result {
            sanitize_response(resp, &caps);
        }
        if let Some((_, muts)) = &mut result
            && !muts.kv_updates.is_empty()
        {
            self.kv_seq += 1;
            muts.kv_seq = self.kv_seq;
            self.kv_overlay
                .entry(kv_scope)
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
        let mut bridge = HostCallBridge::new_with_kv_scope(
            &plugin.manifest.id,
            &plugin.kv_scope,
            plugin.manifest.capability_set(),
            kernel.store.clone(),
            kernel.active_note_snapshot(),
            &kernel.config,
        );
        bridge.theme_tokens = kernel.plugin_look.tokens.clone();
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
        let mut bridge = HostCallBridge::new_with_kv_scope(
            &plugin.manifest.id,
            &plugin.kv_scope,
            plugin.manifest.capability_set(),
            snap.store.clone(),
            snap.active_note.clone(),
            &snap.config,
        );
        bridge.theme_tokens = snap.theme_tokens.clone();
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
                kv_scope: manifest.id.clone(),
                manifest,
                source_label: "Built-in".into(),
                status: if enabled {
                    PluginStatus::Active
                } else {
                    PluginStatus::Disabled
                },
                backend: LoadedBackend::Native(native),
                themes: Vec::new(),
            });
        }

        // 2. Discover Wasm plugins from global, extra, and vault directories
        let roots = self.search_roots_for(snap.vault_root.as_deref());
        // An unapproved vault plugin's module is never read, let alone compiled. An approved
        // one is checked against the exact bytes read (manifest and module), so a file swapped
        // after the check cannot run. Each verdict is remembered for the status below.
        let verdicts = std::cell::RefCell::new(HashMap::<PathBuf, bool>::new());
        let may_read = |label: &str, dir: &Path| {
            label != "Vault"
                || snap
                    .vault_root
                    .as_deref()
                    .is_some_and(|r| snap.config.has_vault_plugin_approval(r, dir))
        };
        let accept = |label: &str, dir: &Path, loaded: &[(&str, &[u8])]| {
            if label != "Vault" {
                return true;
            }
            let ok = snap
                .vault_root
                .as_deref()
                .is_some_and(|r| snap.config.is_vault_plugin_trusted_with(r, dir, loaded));
            verdicts.borrow_mut().insert(dir.to_path_buf(), ok);
            ok
        };
        let discovered = discover_plugins_with(&roots, may_read, accept);
        let vault_trusted = |label: &str, dir: &Path| {
            label != "Vault" || verdicts.borrow().get(dir).copied().unwrap_or(false)
        };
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
            let requires_trust = !vault_trusted(&pkg.source_label, &pkg.plugin_dir);
            let (status, backend) = if requires_trust && pkg.wasm_bytes.is_empty() {
                // Restricted Mode: a broken manifest still shows as an error.
                match load_err {
                    Some(err) => (PluginStatus::Faulted(err), LoadedBackend::Broken),
                    None => (PluginStatus::PendingTrust, LoadedBackend::UntrustedWasm),
                }
            } else if let Some(err) = load_err {
                (PluginStatus::Faulted(err), LoadedBackend::Broken)
            } else if requires_trust {
                // Restricted Mode: never compile or execute untrusted vault Wasm binaries
                (PluginStatus::PendingTrust, LoadedBackend::UntrustedWasm)
            } else {
                // A disabled plugin is only compiled: its guest code (a `start` function) must
                // not run until it is enabled.
                let loaded = if enabled {
                    WasmPluginInstance::from_bytes(&pkg.wasm_bytes)
                } else {
                    WasmPluginInstance::compile(&pkg.wasm_bytes)
                };
                match loaded {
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
            // Only a plugin whose module may load offers its themes.
            let themes = if matches!(backend, LoadedBackend::Wasm(_)) {
                pkg.themes
            } else {
                Vec::new()
            };
            self.plugins.push(ManagedPlugin {
                kv_scope: kv_scope_for(&id, &pkg.source_label, snap.vault_root.as_deref()),
                manifest: pkg.manifest,
                source_label: pkg.source_label,
                status,
                backend,
                themes,
            });
        }

        let _ = self.build_registration_snapshot();

        // Send Init lifecycle hook to each active plugin
        for i in 0..self.plugins.len() {
            if self.plugins[i].status == PluginStatus::Active {
                if let Some((_, muts)) = self.invoke_plugin_detached(
                    i,
                    PluginRequest::Init {
                        vault_name: snap.vault_name.clone(),
                    },
                    snap,
                ) {
                    mutations.merge(muts);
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
            self.plugins[idx].set_enabled(enabled);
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
        forward_host_effects(
            &mut resp,
            &muts,
            &self.plugins[idx].manifest.capability_set(),
        );

        let mut dm = DetachedMutations::default();
        dm.merge(muts);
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
                mutations.merge(muts);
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
        forward_host_effects(
            &mut resp,
            &muts,
            &self.plugins[idx].manifest.capability_set(),
        );

        let mut dm = DetachedMutations::default();
        dm.merge(muts);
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
                if let Some((_, muts)) = self.invoke_plugin_detached(
                    i,
                    PluginRequest::OnEvent { event: ev.clone() },
                    snap,
                ) {
                    mutations.merge(muts);
                }
            }
        }
        mutations
    }

    fn apply_mutations(
        &mut self,
        _plugin_id: &str,
        mutations: HostCallMutations,
        kernel: &mut WorkspaceKernel,
    ) {
        let mut dm = DetachedMutations::default();
        dm.merge(mutations);
        dm.apply_to_kernel(kernel, &mut self.kv_applied);
    }

    /// Take the commands and slots of plugins that are no longer active (one faulted during a
    /// call) out of the kernel, leaving every other registration, and its rendered slot
    /// content, as it is.
    fn drop_inactive_registrations(&mut self, kernel: &mut WorkspaceKernel) {
        let inactive: Vec<String> = self
            .plugins
            .iter()
            .filter(|p| p.status != PluginStatus::Active)
            .map(|p| p.manifest.id.clone())
            .collect();
        let registered =
            |pid: &String| {
                kernel.slots.all().iter().any(|s| &s.plugin_id == pid)
                    || kernel.commands.all().iter().any(
                        |c| matches!(&c.owner, doc_kernel::CommandOwner::Plugin(p) if p == pid),
                    )
            };
        if !inactive.iter().any(registered) {
            return;
        }
        drop_registrations_of(kernel, &inactive);
        // Rebuild the owner maps, so another plugin claiming the same block can take over.
        let _ = self.build_registration_snapshot();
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
            self.plugins[idx].set_enabled(enabled);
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
        muts.apply_to_kernel(kernel, &mut self.kv_applied);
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
        forward_host_effects(
            &mut resp,
            &muts,
            &self.plugins[idx].manifest.capability_set(),
        );

        self.apply_mutations(&plugin_id, muts, kernel);
        self.drop_inactive_registrations(kernel);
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
        self.drop_inactive_registrations(kernel);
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
        let (mut resp, muts) = self.invoke_plugin_by_index(idx, req, kernel)?;
        forward_host_effects(
            &mut resp,
            &muts,
            &self.plugins[idx].manifest.capability_set(),
        );
        self.apply_mutations(plugin_id, muts, kernel);
        self.drop_inactive_registrations(kernel);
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
        self.drop_inactive_registrations(kernel);
    }
}

/// Remove `plugin_ids`' commands and slots from the kernel.
pub(crate) fn drop_registrations_of(kernel: &mut WorkspaceKernel, plugin_ids: &[String]) {
    kernel.plugin_look.drop_themes_of(plugin_ids);
    for pid in plugin_ids {
        kernel.commands.unregister_plugin_commands(pid);
        kernel.slots.unregister_plugin(pid);
    }
}

fn redact_active_note(req: &mut PluginRequest) {
    match req {
        PluginRequest::ExecuteCommand { active_note, .. }
        | PluginRequest::RenderBlock { active_note, .. }
        | PluginRequest::RenderSlot { active_note, .. }
        | PluginRequest::UiAction { active_note, .. } => *active_note = None,
        PluginRequest::Init { .. }
        | PluginRequest::TransformMarkdown { .. }
        | PluginRequest::OnEvent { .. } => {}
    }
}

/// Most effects one response may carry.
pub const MAX_EFFECTS_PER_RESPONSE: usize = 64;

/// Hold a plugin's returned effects to the same rules as its host calls: inserting text needs
/// `editor:write`, opening a note needs `vault:read` (an opened note becomes the active note,
/// readable with `editor:read`), and inserts, notifications and slot refreshes are bounded.
fn sanitize_response(resp: &mut PluginResponse, caps: &HashSet<Capability>) {
    use crate::capability::{MAX_EDITOR_INSERT_BYTES, MAX_TOAST_CHARS, MAX_TOASTS_PER_CALL};
    use doc_plugin_api::PluginEffect;
    let PluginResponse::CommandResult { message, effects } = resp else {
        return;
    };
    if let Some(msg) = message
        && msg.chars().count() > MAX_TOAST_CHARS
    {
        *msg = msg.chars().take(MAX_TOAST_CHARS).collect();
    }
    let mut inserted = 0usize;
    let mut notices = 0usize;
    let mut refresh = false;
    let mut kept = Vec::new();
    for mut effect in std::mem::take(effects) {
        if kept.len() >= MAX_EFFECTS_PER_RESPONSE {
            break;
        }
        let keep = match &mut effect {
            PluginEffect::InsertText { text } => {
                inserted += text.len();
                caps.contains(&Capability::EditorWrite) && inserted <= MAX_EDITOR_INSERT_BYTES
            }
            PluginEffect::OpenNote { .. } => caps.contains(&Capability::VaultRead),
            PluginEffect::Notify { message } => {
                notices += 1;
                if message.chars().count() > MAX_TOAST_CHARS {
                    *message = message.chars().take(MAX_TOAST_CHARS).collect();
                }
                notices <= MAX_TOASTS_PER_CALL
            }
            PluginEffect::RefreshSlots => !std::mem::replace(&mut refresh, true),
            PluginEffect::OpenWindow { .. } => true,
        };
        if keep {
            kept.push(effect);
        }
    }
    *effects = kept;
}

/// Where a plugin's KV store lives in the config. Installed and built-in plugins keep their
/// bare ID; a vault plugin's store is per vault, so a plugin in one vault can never read or
/// overwrite what a same-ID plugin stored for another vault (or an installed plugin).
fn kv_scope_for(plugin_id: &str, source_label: &str, vault_root: Option<&Path>) -> String {
    match (source_label, vault_root) {
        ("Vault", Some(root)) => format!("{plugin_id}@vault:{}", root.to_string_lossy()),
        ("Vault", None) => format!("{plugin_id}@vault:"),
        _ => plugin_id.to_string(),
    }
}

/// Add the editor inserts and toasts the plugin made through host calls to its response's
/// effects, then hold the combined list to the same caps as returned effects alone, so host
/// calls and returned effects together cannot exceed them.
fn forward_host_effects(
    resp: &mut PluginResponse,
    muts: &HostCallMutations,
    caps: &HashSet<Capability>,
) {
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
    sanitize_response(resp, caps);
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
        PluginEvent::ThemeChanged { .. } => PluginEventKind::ThemeChanged,
    }
}

#[cfg(test)]
pub(crate) mod tests {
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
                    ..Default::default()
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

    /// Write `<vault>/.doc-editor/plugins/<id>/` with the given manifest parts and module.
    pub(crate) fn write_vault_plugin(
        vault: &Path,
        id: &str,
        caps: &str,
        contributes: &str,
        wasm: &[u8],
    ) -> PathBuf {
        let dir = AppConfig::vault_plugins_dir(vault).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            format!(
                r#"{{"id":"{id}","name":"{id}","version":"0.1.0","api_version":1,
                    "entry":"plugin.wasm","capabilities":[{caps}],"contributes":{{{contributes}}}}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("plugin.wasm"), wasm).unwrap();
        dir
    }

    fn trusted_vault_kernel(vault: &Path) -> WorkspaceKernel {
        std::fs::write(vault.join("Note.md"), "# Note\n").unwrap();
        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(vault, None).unwrap();
        let root = kernel.vault_root().unwrap().to_path_buf();
        kernel.config.set_vault_trusted(&root, true);
        kernel
    }

    #[test]
    fn same_id_vault_plugins_get_separate_kv_stores_per_vault() {
        let kv_set = crate::wasm_runtime::tests::wasm_host_call_once_module(
            br#"{"call":"kv_set","key":"k","value":1}"#,
            false,
            None,
        );
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        write_vault_plugin(a.path(), "helper", r#""storage:kv""#, "", &kv_set);
        let mut kernel = trusted_vault_kernel(a.path());
        let mut mgr = PluginManager::new();
        mgr.reload_plugins(&mut kernel); // Init writes k=1

        let root_a = kernel.vault_root().unwrap().to_path_buf();
        let scope_a = kv_scope_for("helper", "Vault", Some(&root_a));
        assert_eq!(
            kernel.config.plugin_kv_get(&scope_a, "k"),
            Some(&serde_json::json!(1))
        );
        assert!(
            kernel.config.plugin_kv_get("helper", "k").is_none(),
            "a vault plugin must not write the store an installed plugin with its ID would use"
        );

        // The same plugin ID in another vault starts with an empty store.
        let mut config = kernel.config.clone();
        let root_b = std::fs::canonicalize(b.path()).unwrap();
        config.set_vault_trusted(&root_b, true);
        let bridge = HostCallBridge::new_with_kv_scope(
            "helper",
            &kv_scope_for("helper", "Vault", Some(&root_b)),
            HashSet::from([Capability::StorageKv]),
            None,
            None,
            &config,
        );
        assert!(bridge.kv_snapshot.is_empty());
    }

    #[test]
    fn notes_written_before_a_plugin_faults_are_still_indexed() {
        let write_then_trap = crate::wasm_runtime::tests::wasm_host_call_once_module(
            br#"{"call":"write_note","rel_path":"Late.md","content":"x"}"#,
            true,
            Some(b'e'),
        );
        let vault = tempfile::tempdir().unwrap();
        write_vault_plugin(
            vault.path(),
            "writer",
            r#""vault:write","commands:register""#,
            r#""commands":[{"id":"writer.go","title":"Go","category":"T"}]"#,
            &write_then_trap,
        );
        let mut kernel = trusted_vault_kernel(vault.path());
        let mut mgr = PluginManager::new();
        mgr.reload_plugins(&mut kernel);
        let resp = mgr.execute_command("writer.go", &mut kernel);
        assert!(matches!(resp, Some(PluginResponse::Error { .. })));
        assert!(vault.path().join("Late.md").is_file());
        assert!(kernel.vault_files.contains(&PathBuf::from("Late.md")));
    }

    #[test]
    fn notes_written_before_an_invalid_response_are_still_indexed() {
        let write_then_garbage = crate::wasm_runtime::tests::wasm_host_call_once_module_responding(
            br#"{"call":"write_note","rel_path":"Late.md","content":"x"}"#,
            false,
            Some(b'e'),
            b"not json",
        );
        let vault = tempfile::tempdir().unwrap();
        write_vault_plugin(
            vault.path(),
            "writer",
            r#""vault:write","commands:register""#,
            r#""commands":[{"id":"writer.go","title":"Go","category":"T"}]"#,
            &write_then_garbage,
        );
        let mut kernel = trusted_vault_kernel(vault.path());
        let mut mgr = PluginManager::new();
        mgr.reload_plugins(&mut kernel);
        let resp = mgr.execute_command("writer.go", &mut kernel);
        assert!(matches!(resp, Some(PluginResponse::Error { .. })));
        assert!(vault.path().join("Late.md").is_file());
        assert!(kernel.vault_files.contains(&PathBuf::from("Late.md")));
    }

    /// Has no `editor:*` or `vault:read`, yet returns effects that would need them.
    struct OverreachPlugin {
        saw_note: Arc<std::sync::atomic::AtomicBool>,
    }

    impl NativePlugin for OverreachPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "over".into(),
                name: "Over".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: String::new(),
                capabilities: vec![Capability::CommandsRegister],
                contributes: PluginContributions {
                    commands: vec![PluginCommandContribution {
                        id: "over.go".into(),
                        title: "Go".into(),
                        category: "T".into(),
                        shortcut: String::new(),
                    }],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, _host: &mut HostCallBridge) -> PluginResponse {
            if let PluginRequest::ExecuteCommand { active_note, .. } = req {
                self.saw_note
                    .store(active_note.is_some(), std::sync::atomic::Ordering::SeqCst);
            }
            let mut effects = vec![
                PluginEffect::InsertText { text: "x".into() },
                PluginEffect::OpenNote {
                    rel_path: "Secret.md".into(),
                    line: None,
                },
                PluginEffect::Notify {
                    message: "n".repeat(10_000),
                },
            ];
            effects.extend(std::iter::repeat_n(PluginEffect::RefreshSlots, 50_000));
            PluginResponse::CommandResult {
                message: None,
                effects,
            }
        }
    }

    #[test]
    fn plugins_only_see_and_do_what_their_capabilities_allow() {
        let store = Arc::new(
            MemoryStore::with_notes("V", [("Welcome.md", "private text"), ("Secret.md", "s")])
                .unwrap(),
        );
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel.open_note(Path::new("Welcome.md")).unwrap();
        let saw_note = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let saw = Arc::clone(&saw_note);
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(move || {
            Box::new(OverreachPlugin {
                saw_note: Arc::clone(&saw),
            })
        });
        mgr.reload_plugins(&mut kernel);

        let resp = mgr.execute_command("over.go", &mut kernel).unwrap();
        assert!(!saw_note.load(std::sync::atomic::Ordering::SeqCst));
        let PluginResponse::CommandResult { effects, .. } = resp else {
            panic!("unexpected {resp:?}");
        };
        assert_eq!(effects.len(), 2, "{effects:?}");
        assert!(matches!(&effects[0], PluginEffect::Notify { message } if message.len() == 500));
        assert_eq!(effects[1], PluginEffect::RefreshSlots);
    }

    #[test]
    fn a_disabled_wasm_plugin_runs_no_code_until_enabled() {
        let manifest = PluginManifest {
            id: "starter".into(),
            name: "Starter".into(),
            version: "0.1.0".into(),
            api_version: doc_plugin_api::API_VERSION,
            entry: "plugin.wasm".into(),
            description: String::new(),
            capabilities: Vec::new(),
            contributes: Default::default(),
        };
        let wasm = crate::wasm_runtime::tests::wasm_start_trap_module();
        let mut kernel = WorkspaceKernel::default();
        kernel.config.set_plugin_enabled("starter", false);
        let mut mgr = PluginManager::new();
        mgr.load_wasm_in_memory(manifest, "User", &wasm, &mut kernel);
        let status = |mgr: &PluginManager| mgr.list_plugins()[0].status.clone();
        // Disabled: the trapping `start` function has not run, or it would show as Faulted.
        assert_eq!(status(&mgr), PluginStatus::Disabled);
        mgr.set_plugin_enabled("starter", true, &mut kernel);
        // Enabling instantiates it, so the trap shows at once rather than an Active plugin.
        assert!(
            matches!(status(&mgr), PluginStatus::Faulted(_)),
            "got {:?}",
            status(&mgr)
        );
        // Disabling again runs nothing and reads as Disabled.
        mgr.set_plugin_enabled("starter", false, &mut kernel);
        assert_eq!(status(&mgr), PluginStatus::Disabled);
    }

    #[test]
    fn a_vault_plugin_cannot_take_over_an_installed_plugins_block() {
        let ok = crate::wasm_runtime::tests::wasm_ok_module();
        let user = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        let blocks = r#""markdown_blocks":["callout","chart2"]"#;
        // One vault plugin sorts after the installed one by ID, one before it.
        for (root, id) in [
            (user.path(), "mmm-user"),
            (vault.path(), "zzz-vault"),
            (vault.path(), "aaa-vault"),
        ] {
            let dir = if root == user.path() {
                let d = root.join(id);
                std::fs::create_dir_all(&d).unwrap();
                d
            } else {
                AppConfig::vault_plugins_dir(root).join(id)
            };
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("plugin.json"),
                format!(
                    r#"{{"id":"{id}","name":"{id}","version":"0.1.0","api_version":1,
                        "capabilities":["markdown:block"],"contributes":{{{blocks}}}}}"#
                ),
            )
            .unwrap();
            std::fs::write(dir.join("plugin.wasm"), &ok).unwrap();
        }
        let mut kernel = trusted_vault_kernel(vault.path());
        let mut mgr = PluginManager::new();
        mgr.add_search_dir("Extra", user.path().to_path_buf());
        mgr.reload_plugins(&mut kernel);
        assert!(
            mgr.list_plugins()
                .iter()
                .all(|p| p.status == PluginStatus::Active)
        );
        assert_eq!(mgr.block_owners.get("callout").unwrap(), "mmm-user");
        assert_eq!(mgr.block_owners.get("chart2").unwrap(), "mmm-user");
    }

    /// Inserts editor text through a host call while handling a UI action.
    struct HostInsertPlugin;

    impl NativePlugin for HostInsertPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "ins".into(),
                name: "Ins".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: String::new(),
                capabilities: vec![Capability::UiSlot, Capability::EditorWrite],
                contributes: PluginContributions {
                    ui_slots: vec![PluginSlotContribution {
                        id: "panel".into(),
                        location: SlotLocation::InspectorTab,
                        title: "Panel".into(),
                    }],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, host: &mut HostCallBridge) -> PluginResponse {
            if let PluginRequest::UiAction { .. } = req {
                host.handle(HostRequest::InsertEditorText { text: "hi".into() });
            }
            PluginResponse::Ok
        }
    }

    #[test]
    fn host_call_inserts_from_a_ui_action_reach_the_response() {
        let mut kernel = WorkspaceKernel::default();
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(HostInsertPlugin));
        mgr.reload_plugins(&mut kernel);
        let resp = mgr
            .handle_ui_action("ins", "panel", "click", None, &mut kernel)
            .unwrap();
        assert!(matches!(
            resp,
            PluginResponse::CommandResult { ref effects, .. }
                if effects == &vec![PluginEffect::InsertText { text: "hi".into() }]
        ));
    }

    /// Fills every cap through host calls, then returns as many effects again.
    struct DoubleDipPlugin;

    impl NativePlugin for DoubleDipPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "dip".into(),
                capabilities: vec![Capability::UiSlot, Capability::EditorWrite],
                ..HostInsertPlugin.manifest()
            }
        }

        fn handle(&mut self, req: PluginRequest, host: &mut HostCallBridge) -> PluginResponse {
            use crate::capability::{MAX_EDITOR_INSERT_BYTES, MAX_TOASTS_PER_CALL};
            if !matches!(req, PluginRequest::UiAction { .. }) {
                return PluginResponse::Ok;
            }
            let big = "x".repeat(MAX_EDITOR_INSERT_BYTES);
            host.handle(HostRequest::InsertEditorText { text: big.clone() });
            let mut effects = vec![PluginEffect::InsertText { text: big }];
            for i in 0..MAX_TOASTS_PER_CALL {
                host.handle(HostRequest::ShowToast {
                    message: format!("host {i}"),
                });
                effects.push(PluginEffect::Notify {
                    message: format!("returned {i}"),
                });
            }
            PluginResponse::CommandResult {
                message: None,
                effects,
            }
        }
    }

    #[test]
    fn host_call_effects_count_against_the_response_caps() {
        use crate::capability::{MAX_EDITOR_INSERT_BYTES, MAX_TOASTS_PER_CALL};
        let mut kernel = WorkspaceKernel::default();
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(DoubleDipPlugin));
        mgr.reload_plugins(&mut kernel);
        let resp = mgr
            .handle_ui_action("dip", "panel", "click", None, &mut kernel)
            .unwrap();
        let PluginResponse::CommandResult { effects, .. } = resp else {
            panic!("expected effects, got {resp:?}");
        };
        let inserted: usize = effects
            .iter()
            .map(|e| match e {
                PluginEffect::InsertText { text } => text.len(),
                _ => 0,
            })
            .sum();
        let notices = effects
            .iter()
            .filter(|e| matches!(e, PluginEffect::Notify { .. }))
            .count();
        assert!(
            inserted > 0 && inserted <= MAX_EDITOR_INSERT_BYTES,
            "{inserted}"
        );
        assert_eq!(notices, MAX_TOASTS_PER_CALL);
    }

    fn write_theme_files(dir: &Path) {
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(dir.join("themes/dusk.toml"), "name = \"Dusk\"\n").unwrap();
    }

    #[test]
    fn a_plugins_themes_come_and_go_with_it() {
        let module = crate::wasm_runtime::tests::wasm_host_call_once_module(
            br#"{"call":"get_theme_tokens"}"#,
            false,
            None,
        );
        let vault = tempfile::tempdir().unwrap();
        let dir = write_vault_plugin(
            vault.path(),
            "looks",
            "",
            r#""themes":[{"id":"dusk","path":"themes/dusk.toml"}]"#,
            &module,
        );
        write_theme_files(&dir);
        let mut kernel = trusted_vault_kernel(vault.path());
        let mut mgr = PluginManager::new();
        mgr.reload_plugins(&mut kernel);
        let themes = kernel.plugin_look.themes();
        assert_eq!(themes.len(), 1, "{:?}", mgr.list_plugins());
        assert_eq!(themes[0].plugin_id, "looks");
        assert_eq!(themes[0].themes[0].0, "dusk");
        let rev = kernel.plugin_look.themes_revision;

        // Disabled: its themes go.
        mgr.set_plugin_enabled("looks", false, &mut kernel);
        assert!(kernel.plugin_look.themes().is_empty());
        assert!(kernel.plugin_look.themes_revision > rev);
        mgr.set_plugin_enabled("looks", true, &mut kernel);
        assert_eq!(kernel.plugin_look.themes().len(), 1);

        // The vault no longer trusted: they go at the next reload.
        let root = kernel.vault_root().unwrap().to_path_buf();
        kernel.config.set_vault_trusted(&root, false);
        mgr.reload_plugins(&mut kernel);
        assert!(kernel.plugin_look.themes().is_empty());
    }

    #[test]
    fn theme_tokens_are_given_in_any_scope_and_their_schema_is_checked() {
        use doc_plugin_api::{THEME_TOKENS_SCHEMA, ThemeTokens};
        let config = AppConfig::default();
        let mut bridge = HostCallBridge::new("p", HashSet::new(), None, None, &config);
        bridge.scope = crate::capability::CallScope::Render;
        assert!(matches!(
            bridge.handle(HostRequest::GetThemeTokens { schema: None }),
            HostResponse::Error { .. }
        ));
        let tokens = ThemeTokens {
            schema: THEME_TOKENS_SCHEMA,
            revision: 3,
            theme_name: "Classic".into(),
            ..Default::default()
        };
        bridge.theme_tokens = Some(Arc::new(tokens.clone()));
        let HostResponse::ThemeTokens { tokens: got } =
            bridge.handle(HostRequest::GetThemeTokens { schema: None })
        else {
            panic!("no tokens");
        };
        assert_eq!(got, tokens);
        assert!(matches!(
            bridge.handle(HostRequest::GetThemeTokens {
                schema: Some(THEME_TOKENS_SCHEMA)
            }),
            HostResponse::ThemeTokens { .. }
        ));
        let HostResponse::Error { message } = bridge.handle(HostRequest::GetThemeTokens {
            schema: Some(THEME_TOKENS_SCHEMA + 1),
        }) else {
            panic!("a schema from the future");
        };
        assert!(message.contains("schema"), "{message}");
    }
}
