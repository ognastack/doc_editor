use doc_plugin_api::{Capability, HostRequest, HostResponse, NoteSnapshot, PluginRequest};
use doc_storage::config::AppConfig;
use doc_storage::{ScopedVaultStore, VaultStore, normalize_slash_path};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Enforces a plugin's granted capability set on every host boundary call.
#[derive(Debug, Clone)]
pub struct CapabilityGuard {
    plugin_id: String,
    granted: HashSet<Capability>,
}

impl CapabilityGuard {
    pub fn new(plugin_id: impl Into<String>, granted: HashSet<Capability>) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            granted,
        }
    }

    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    pub fn has(&self, cap: Capability) -> bool {
        self.granted.contains(&cap)
    }

    pub fn require(&self, cap: Capability) -> std::result::Result<(), String> {
        if self.has(cap) {
            Ok(())
        } else {
            Err(format!(
                "plugin '{}' lacks required capability '{}'",
                self.plugin_id,
                cap.as_str()
            ))
        }
    }
}

/// Per-invocation caps on host-side effects a plugin can queue (bounded host memory).
pub const MAX_TOASTS_PER_CALL: usize = 16;
pub const MAX_TOAST_CHARS: usize = 500;
pub const MAX_EDITOR_INSERT_BYTES: usize = 1024 * 1024;
/// Per-plugin persistent key-value limits (stored in the app config file).
pub const MAX_KV_KEY_BYTES: usize = 256;
pub const MAX_KV_VALUE_BYTES: usize = 64 * 1024;
pub const MAX_KV_KEYS: usize = 256;
pub const MAX_KV_TOTAL_BYTES: usize = 1024 * 1024;

/// Captures side effects produced by a plugin's synchronous `host_call` invocations
/// so the host can apply them cleanly after the Wasm call returns.
#[derive(Debug, Default)]
pub struct HostCallMutations {
    pub editor_inserts: Vec<String>,
    pub toasts: Vec<String>,
    pub kv_updates: HashMap<String, serde_json::Value>,
    /// Vault-relative notes written or created during the call (for incremental re-indexing).
    pub written_paths: Vec<PathBuf>,
    /// Key under which `kv_updates` are stored in the config (see
    /// [`HostCallBridge::new_with_kv_scope`]). Set by the plugin manager.
    pub kv_scope: String,
    /// Order of this call's KV writes among all calls on one runtime, so writes applied out of
    /// order (a late background result) never replace newer values. Set by the plugin manager.
    pub kv_seq: u64,
}

impl HostCallMutations {
    pub fn vault_mutated(&self) -> bool {
        !self.written_paths.is_empty()
    }
}

/// What a plugin may do from inside a given request.
///
/// Render-type requests (`RenderBlock`, `TransformMarkdown`, `RenderSlot`) run speculatively
/// on every keystroke, and their side effects could not be applied consistently, so they are
/// pure: vault/KV reads and the active note are available, but every mutating host call
/// (`WriteNote`, `CreateNote`, `InsertEditorText`, `ShowToast`, `KvSet`) is refused.
/// Side effects belong in commands, UI actions, events and `Init`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CallScope {
    #[default]
    Interactive,
    Render,
}

impl CallScope {
    pub fn for_request(req: &PluginRequest) -> Self {
        match req {
            PluginRequest::RenderBlock { .. }
            | PluginRequest::TransformMarkdown { .. }
            | PluginRequest::RenderSlot { .. } => CallScope::Render,
            _ => CallScope::Interactive,
        }
    }
}

/// Sandboxed execution context passed to `doc_host::host_call` during one plugin call.
pub struct HostCallBridge {
    pub guard: CapabilityGuard,
    pub store: Option<ScopedVaultStore>,
    pub active_note: Option<NoteSnapshot>,
    pub kv_snapshot: HashMap<String, serde_json::Value>,
    pub mutations: HostCallMutations,
    /// Number of `host_call`s made during the current invocation (enforced by the Wasm runtime).
    pub host_calls: u32,
    /// Side-effect policy for the current request.
    pub scope: CallScope,
    /// The drawn theme's values, for `get_theme_tokens` (none before the app first draws).
    pub theme_tokens: Option<Arc<doc_plugin_api::ThemeTokens>>,
}

impl HostCallBridge {
    pub fn new(
        plugin_id: &str,
        capabilities: HashSet<Capability>,
        raw_store: Option<Arc<dyn VaultStore>>,
        active_note: Option<NoteSnapshot>,
        config: &AppConfig,
    ) -> Self {
        Self::new_with_kv_scope(
            plugin_id,
            plugin_id,
            capabilities,
            raw_store,
            active_note,
            config,
        )
    }

    /// Like [`Self::new`], but the plugin's key-value store lives under `kv_scope` in the
    /// config instead of under its bare ID (vault plugins get a per-vault scope).
    pub fn new_with_kv_scope(
        plugin_id: &str,
        kv_scope: &str,
        capabilities: HashSet<Capability>,
        raw_store: Option<Arc<dyn VaultStore>>,
        active_note: Option<NoteSnapshot>,
        config: &AppConfig,
    ) -> Self {
        let guard = CapabilityGuard::new(plugin_id, capabilities);
        let store = raw_store.map(|s| {
            ScopedVaultStore::new(
                s,
                guard.has(Capability::VaultRead),
                guard.has(Capability::VaultWrite),
            )
        });
        let kv_snapshot = config
            .plugins
            .kv_store
            .get(kv_scope)
            .cloned()
            .unwrap_or_default();

        Self {
            guard,
            store,
            active_note,
            kv_snapshot,
            mutations: HostCallMutations {
                kv_scope: kv_scope.to_string(),
                ..Default::default()
            },
            host_calls: 0,
            scope: CallScope::Interactive,
            theme_tokens: None,
        }
    }

    /// Enforce per-plugin KV quotas against the merged (persisted + pending) view.
    fn check_kv_limits(&self, key: &str, value: &serde_json::Value) -> Result<(), String> {
        if key.is_empty() || key.len() > MAX_KV_KEY_BYTES {
            return Err(format!("kv key must be 1..={MAX_KV_KEY_BYTES} bytes"));
        }
        let size = |v: &serde_json::Value| serde_json::to_vec(v).map(|b| b.len()).unwrap_or(0);
        if size(value) > MAX_KV_VALUE_BYTES {
            return Err(format!("kv value exceeds {MAX_KV_VALUE_BYTES} bytes"));
        }
        let mut merged: HashMap<&str, &serde_json::Value> = self
            .kv_snapshot
            .iter()
            .map(|(k, v)| (k.as_str(), v))
            .collect();
        for (k, v) in &self.mutations.kv_updates {
            merged.insert(k.as_str(), v);
        }
        merged.insert(key, value);
        if merged.len() > MAX_KV_KEYS {
            return Err(format!("plugin kv store exceeds {MAX_KV_KEYS} keys"));
        }
        let total: usize = merged.iter().map(|(k, v)| k.len() + size(v)).sum();
        if total > MAX_KV_TOTAL_BYTES {
            return Err(format!(
                "plugin kv store exceeds {MAX_KV_TOTAL_BYTES} bytes"
            ));
        }
        Ok(())
    }

    pub fn handle(&mut self, req: HostRequest) -> HostResponse {
        if self.scope == CallScope::Render
            && matches!(
                req,
                HostRequest::WriteNote { .. }
                    | HostRequest::CreateNote { .. }
                    | HostRequest::InsertEditorText { .. }
                    | HostRequest::ShowToast { .. }
                    | HostRequest::KvSet { .. }
            )
        {
            return HostResponse::Error {
                message:
                    "side effects are not allowed while rendering (render calls are read-only)"
                        .into(),
            };
        }
        match req {
            HostRequest::ListNotes => {
                if let Err(msg) = self.guard.require(Capability::VaultRead) {
                    return HostResponse::Error { message: msg };
                }
                let Some(store) = &self.store else {
                    return HostResponse::Notes { paths: Vec::new() };
                };
                match store.list_markdown_files() {
                    Ok(files) => HostResponse::Notes {
                        paths: files.iter().map(|p| normalize_slash_path(p)).collect(),
                    },
                    Err(e) => HostResponse::Error {
                        message: e.to_string(),
                    },
                }
            }
            HostRequest::ReadNote { rel_path } => {
                if let Err(msg) = self.guard.require(Capability::VaultRead) {
                    return HostResponse::Error { message: msg };
                }
                let Some(store) = &self.store else {
                    return HostResponse::Error {
                        message: "no vault open".into(),
                    };
                };
                match store.read_note(Path::new(&rel_path)) {
                    Ok((content, _)) => HostResponse::NoteContent { rel_path, content },
                    Err(e) => HostResponse::Error {
                        message: e.to_string(),
                    },
                }
            }
            HostRequest::WriteNote { rel_path, content } => {
                if let Err(msg) = self.guard.require(Capability::VaultWrite) {
                    return HostResponse::Error { message: msg };
                }
                let Some(store) = &self.store else {
                    return HostResponse::Error {
                        message: "no vault open".into(),
                    };
                };
                match store.write_note(Path::new(&rel_path), &content) {
                    Ok(_) => {
                        if let Ok(clean) =
                            doc_storage::vault::normalize_safe_rel_path(Path::new(&rel_path))
                        {
                            self.mutations.written_paths.push(clean);
                        }
                        HostResponse::Ack
                    }
                    Err(e) => HostResponse::Error {
                        message: e.to_string(),
                    },
                }
            }
            HostRequest::CreateNote {
                rel_path,
                initial_content,
            } => {
                if let Err(msg) = self.guard.require(Capability::VaultWrite) {
                    return HostResponse::Error { message: msg };
                }
                let Some(store) = &self.store else {
                    return HostResponse::Error {
                        message: "no vault open".into(),
                    };
                };
                match store.create_note(Path::new(&rel_path), &initial_content) {
                    Ok(created) => {
                        self.mutations.written_paths.push(created);
                        HostResponse::Ack
                    }
                    Err(e) => HostResponse::Error {
                        message: e.to_string(),
                    },
                }
            }
            HostRequest::GetActiveNote => {
                if let Err(msg) = self.guard.require(Capability::EditorRead) {
                    return HostResponse::Error { message: msg };
                }
                HostResponse::ActiveNote {
                    note: self.active_note.clone(),
                }
            }
            HostRequest::InsertEditorText { text } => {
                if let Err(msg) = self.guard.require(Capability::EditorWrite) {
                    return HostResponse::Error { message: msg };
                }
                let queued: usize = self.mutations.editor_inserts.iter().map(String::len).sum();
                if queued + text.len() > MAX_EDITOR_INSERT_BYTES {
                    return HostResponse::Error {
                        message: format!(
                            "editor inserts exceed {MAX_EDITOR_INSERT_BYTES} bytes per call"
                        ),
                    };
                }
                self.mutations.editor_inserts.push(text);
                HostResponse::Ack
            }
            HostRequest::ShowToast { message } => {
                if self.mutations.toasts.len() >= MAX_TOASTS_PER_CALL {
                    return HostResponse::Error {
                        message: format!("at most {MAX_TOASTS_PER_CALL} toasts per call"),
                    };
                }
                self.mutations
                    .toasts
                    .push(message.chars().take(MAX_TOAST_CHARS).collect());
                HostResponse::Ack
            }
            HostRequest::KvGet { key } => {
                if let Err(msg) = self.guard.require(Capability::StorageKv) {
                    return HostResponse::Error { message: msg };
                }
                let value = self
                    .mutations
                    .kv_updates
                    .get(&key)
                    .or_else(|| self.kv_snapshot.get(&key))
                    .cloned();
                HostResponse::KvValue { value }
            }
            HostRequest::GetThemeTokens { schema } => {
                let have = doc_plugin_api::THEME_TOKENS_SCHEMA;
                if let Some(want) = schema
                    && want != have
                {
                    return HostResponse::Error {
                        message: format!(
                            "theme tokens schema {want} isn't available; this app gives schema \
                             {have}"
                        ),
                    };
                }
                match &self.theme_tokens {
                    Some(t) => HostResponse::ThemeTokens {
                        tokens: (**t).clone(),
                    },
                    None => HostResponse::Error {
                        message: "the app hasn't drawn a theme yet".into(),
                    },
                }
            }
            HostRequest::KvSet { key, value } => {
                if let Err(msg) = self.guard.require(Capability::StorageKv) {
                    return HostResponse::Error { message: msg };
                }
                if let Err(message) = self.check_kv_limits(&key, &value) {
                    return HostResponse::Error { message };
                }
                self.mutations.kv_updates.insert(key, value);
                HostResponse::Ack
            }
        }
    }
}
