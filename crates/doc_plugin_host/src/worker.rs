use crate::manager::{
    DetachedMutations, KernelSnapshot, KvApplied, PluginManager, RegistrationSnapshot,
};
use doc_kernel::{PluginRuntime, WorkspaceKernel};
use doc_markdown::{BlockReplacement, FencedCodeBlock};
use doc_plugin_api::{PluginEvent, PluginInfo, PluginResponse, UiNode};
use std::collections::{HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Default debounce window for coalescing rapid typing updates before running background
/// Wasm slot renders & lifecycle events.
pub const DEFAULT_BACKGROUND_DEBOUNCE: Duration = Duration::from_millis(80);

/// Upper bound on how long continuous typing can postpone a background sync: the debounce
/// deadline slides with each keystroke but never past `first scheduled + this`.
pub const MAX_BACKGROUND_WAIT: Duration = Duration::from_millis(400);

/// Longest the UI thread waits for a plugin block render / markdown transform on the typing
/// path before falling back to the unrendered block or untransformed source.
pub const TYPING_PATH_TIMEOUT: Duration = Duration::from_millis(150);

struct PendingBackgroundSync {
    generation: u64,
    first_scheduled: Instant,
    deadline: Instant,
    events: Vec<PluginEvent>,
    slot_keys: Vec<(String, String)>,
    snap: KernelSnapshot,
}

enum SyncJob {
    Reload {
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<(
            RegistrationSnapshot,
            Vec<(String, String, Option<UiNode>)>,
            DetachedMutations,
        )>,
    },
    SetEnabled {
        plugin_id: String,
        enabled: bool,
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<(
            RegistrationSnapshot,
            Vec<(String, String, Option<UiNode>)>,
            DetachedMutations,
        )>,
    },
    ExecuteCommand {
        command_id: String,
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<
            Option<(
                PluginResponse,
                DetachedMutations,
                Option<RegistrationSnapshot>,
            )>,
        >,
    },
    RenderBlock {
        block: FencedCodeBlock,
        note_path: String,
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<Option<BlockReplacement>>,
    },
    TransformMarkdown {
        note_path: String,
        content: String,
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<String>,
    },
    RefreshSlots {
        slot_keys: Vec<(String, String)>,
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<(Vec<(String, String, Option<UiNode>)>, DetachedMutations)>,
    },
    HandleUiAction {
        plugin_id: String,
        slot_id: String,
        action_id: String,
        payload: Option<String>,
        slot_keys: Vec<(String, String)>,
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<
            Option<(
                PluginResponse,
                Vec<(String, String, Option<UiNode>)>,
                DetachedMutations,
            )>,
        >,
    },
    DispatchEvents {
        events: Vec<PluginEvent>,
        snap: KernelSnapshot,
        reply: mpsc::SyncSender<DetachedMutations>,
    },
}

struct AsyncSyncResult {
    generation: u64,
    /// Vault the batch's snapshot came from. Results from another vault (the user switched
    /// vaults while the batch ran) must not touch the current vault's index or slots.
    vault_root: Option<PathBuf>,
    slot_updates: Vec<(String, String, Option<UiNode>)>,
    mutations: DetachedMutations,
}

/// The worker's current plugin list, republished after every job that changed it (a load, a
/// toggle, a fault in any call). `revision` only grows, so the UI thread can tell a newer list
/// from one it has seen, whatever order replies and background results arrive in.
struct StatusBoard {
    revision: u64,
    plugins: Vec<PluginInfo>,
}

struct SharedState {
    sync_queue: VecDeque<SyncJob>,
    pending_bg: Option<PendingBackgroundSync>,
    completed_bg: Vec<AsyncSyncResult>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    shutdown: bool,
    /// Set once the worker thread has exited (normally or by panic). Jobs enqueued afterwards are
    /// dropped immediately so their reply channels disconnect instead of blocking the UI forever.
    worker_dead: bool,
    status: StatusBoard,
}

/// Publish the manager's plugin list if it changed. Called before every reply, so a UI call
/// that returns always sees the list as that job left it. `wake` asks the UI to look even
/// though no reply may be awaited (a call the UI already gave up on after its timeout).
fn publish_status(manager: &PluginManager, lock: &Mutex<SharedState>, wake: bool) {
    let plugins = manager.list_plugins();
    let wake = {
        let mut guard = lock_shared(lock);
        if guard.status.plugins == plugins {
            return;
        }
        guard.status.revision += 1;
        guard.status.plugins = plugins;
        guard.wake.clone().filter(|_| wake)
    };
    if let Some(wake_fn) = wake {
        wake_fn();
    }
}

fn lock_shared(lock: &Mutex<SharedState>) -> MutexGuard<'_, SharedState> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Off-thread [`PluginRuntime`] wrapper that runs [`PluginManager`] (and all Wasm execution)
/// on a dedicated `plugin-worker` OS thread so typing never stalls the UI frame budget.
///
/// - Rapid edits coalesce in a latest-wins debounced mailbox (`schedule_background_sync`).
/// - Completed slot `UiNode` updates wake the UI immediately via the attached wake callback
///   and are applied on the next `poll_async_updates` call.
/// - Non-plugin code fences and empty markdown transform hooks short-circuit in `O(1)` on the
///   UI thread using cached capability metadata without touching the worker thread.
pub struct ThreadedPluginRuntime {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
    debounce: Duration,
    /// Monotonic stamp for every snapshot sent to the worker (sync jobs and background batches).
    generation: u64,
    /// Generation of the newest snapshot whose slot renders were applied. Older results never
    /// overwrite newer UI state; their side effects (KV/vault writes) are still applied.
    applied_generation: u64,
    /// The last [`StatusBoard::revision`] `poll_async_updates` reported.
    seen_status_revision: u64,
    cached_block_langs: HashSet<String>,
    has_markdown_transformers: bool,
    /// The newest KV write applied per key, so a late background result never reverts a
    /// newer write.
    kv_applied: KvApplied,
}

impl ThreadedPluginRuntime {
    pub fn new(manager: PluginManager) -> Self {
        Self::with_debounce(manager, DEFAULT_BACKGROUND_DEBOUNCE)
    }

    pub fn with_debounce(manager: PluginManager, debounce: Duration) -> Self {
        let initial_plugins = manager.list_plugins();
        let shared = Arc::new((
            Mutex::new(SharedState {
                sync_queue: VecDeque::new(),
                pending_bg: None,
                completed_bg: Vec::new(),
                wake: None,
                shutdown: false,
                worker_dead: false,
                status: StatusBoard {
                    revision: 0,
                    plugins: initial_plugins,
                },
            }),
            Condvar::new(),
        ));

        let shared_bg = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("doc-plugin-worker".into())
            .spawn(move || worker_loop(manager, shared_bg))
            .expect("spawn doc-plugin-worker thread");

        Self {
            shared,
            worker: Some(worker),
            debounce,
            generation: 0,
            applied_generation: 0,
            seen_status_revision: 0,
            cached_block_langs: HashSet::new(),
            has_markdown_transformers: false,
            kv_applied: KvApplied::new(),
        }
    }

    fn apply_registration_cache(&mut self, reg: &RegistrationSnapshot) {
        self.cached_block_langs = reg.block_langs.clone();
        self.has_markdown_transformers = reg.has_markdown_transformers;
    }

    /// A call that waited for its reply has seen the plugin list as the worker left it; only
    /// changes nobody waited for are reported by `poll_async_updates`.
    fn mark_status_seen(&mut self, kernel: &mut WorkspaceKernel) {
        let (revision, plugins) = {
            let (lock, _) = &*self.shared;
            let guard = lock_shared(lock);
            (guard.status.revision, guard.status.plugins.clone())
        };
        if revision != self.seen_status_revision {
            self.drop_inactive_registrations(&plugins, kernel);
        }
        self.seen_status_revision = revision;
    }

    /// A plugin that faulted during any call stops being active on the worker. Take its
    /// commands and slots out of the kernel, and its blocks and transforms out of the UI
    /// thread's fast-path caches, leaving the other plugins' registrations as they are.
    fn drop_inactive_registrations(
        &mut self,
        plugins: &[PluginInfo],
        kernel: &mut WorkspaceKernel,
    ) {
        use doc_plugin_api::{Capability, PluginStatus};
        let inactive: Vec<String> = plugins
            .iter()
            .filter(|p| p.status != PluginStatus::Active)
            .map(|p| p.manifest.id.clone())
            .collect();
        crate::manager::drop_registrations_of(kernel, &inactive);
        let active = || plugins.iter().filter(|p| p.status == PluginStatus::Active);
        let active_langs: HashSet<String> = active()
            .filter(|p| p.manifest.has_capability(Capability::MarkdownBlock))
            .flat_map(|p| p.manifest.contributes.markdown_blocks.iter())
            .map(|l| l.to_ascii_lowercase())
            .collect();
        self.cached_block_langs.retain(|l| active_langs.contains(l));
        self.has_markdown_transformers &=
            active().any(|p| p.manifest.has_capability(Capability::MarkdownTransform));
    }

    fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    fn enqueue_sync(&self, job: SyncJob) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock_shared(lock);
        if guard.worker_dead {
            // Dropping the job drops its reply sender, so the caller's `recv` returns `Err`.
            return;
        }
        guard.sync_queue.push_back(job);
        cv.notify_one();
    }
}

impl Drop for ThreadedPluginRuntime {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.shared;
            let mut guard = lock_shared(lock);
            guard.shutdown = true;
            cv.notify_all();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl PluginRuntime for ThreadedPluginRuntime {
    fn list_plugins(&self) -> Vec<PluginInfo> {
        let (lock, _) = &*self.shared;
        lock_shared(lock).status.plugins.clone()
    }

    fn attach_wake(&mut self, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
        let (lock, _) = &*self.shared;
        lock_shared(lock).wake = wake;
    }

    fn set_plugin_enabled(&mut self, plugin_id: &str, enabled: bool, kernel: &mut WorkspaceKernel) {
        kernel.config.set_plugin_enabled(plugin_id, enabled);
        let generation = self.next_generation();

        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::SetEnabled {
            plugin_id: plugin_id.to_string(),
            enabled,
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        if let Ok((reg, slot_renders, muts)) = rx.recv() {
            self.apply_registration_cache(&reg);
            reg.apply_to_kernel(kernel);
            for (pid, sid, node) in slot_renders {
                kernel.slots.set_rendered(&pid, &sid, node);
            }
            self.applied_generation = self.applied_generation.max(generation);
            muts.apply_to_kernel(kernel, &mut self.kv_applied);
        }
        self.mark_status_seen(kernel);
    }

    fn reload_plugins(&mut self, kernel: &mut WorkspaceKernel) {
        // A reload replaces the plugin set (often for another vault). A background batch still
        // waiting for its debounce carries the old vault's store and active note, so it must
        // never reach the new plugins: drop it. A batch already running stops at its next
        // plugin call (see `run_background_batch`). Completed results keep their side effects;
        // generations alone keep their (older) slot renders from being shown.
        let generation = self.next_generation();
        {
            let (lock, _) = &*self.shared;
            lock_shared(lock).pending_bg = None;
        }

        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::Reload {
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        if let Ok((reg, slot_renders, muts)) = rx.recv() {
            self.apply_registration_cache(&reg);
            reg.apply_to_kernel(kernel);
            for (pid, sid, node) in slot_renders {
                kernel.slots.set_rendered(&pid, &sid, node);
            }
            self.applied_generation = self.applied_generation.max(generation);
            muts.apply_to_kernel(kernel, &mut self.kv_applied);
        }
        self.mark_status_seen(kernel);
    }

    fn execute_command(
        &mut self,
        command_id: &str,
        kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::ExecuteCommand {
            command_id: command_id.to_string(),
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        let reply = rx.recv().ok();
        self.mark_status_seen(kernel);
        let (resp, muts, updated_reg) = reply??;
        muts.apply_to_kernel(kernel, &mut self.kv_applied);
        if let Some(reg) = updated_reg {
            self.apply_registration_cache(&reg);
            reg.apply_to_kernel(kernel);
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
        // Fast O(1) UI-thread short-circuit: never wake the worker for normal code blocks
        if !self.cached_block_langs.contains(&lang_lower) {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::RenderBlock {
            block: block.clone(),
            note_path: note_path.to_string(),
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        // Typing path: never wait longer than TYPING_PATH_TIMEOUT for a plugin block.
        rx.recv_timeout(TYPING_PATH_TIMEOUT).ok()?
    }

    fn transform_markdown(
        &mut self,
        note_path: &str,
        content: &str,
        kernel: &WorkspaceKernel,
    ) -> String {
        if !self.has_markdown_transformers {
            return content.to_string();
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::TransformMarkdown {
            note_path: note_path.to_string(),
            content: content.to_string(),
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        rx.recv_timeout(TYPING_PATH_TIMEOUT)
            .unwrap_or_else(|_| content.to_string())
    }

    fn refresh_slots(&mut self, kernel: &mut WorkspaceKernel) {
        let slot_keys: Vec<(String, String)> = kernel
            .slots
            .all()
            .iter()
            .map(|s| (s.plugin_id.clone(), s.slot_id.clone()))
            .collect();
        if slot_keys.is_empty() {
            return;
        }
        let generation = self.next_generation();
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::RefreshSlots {
            slot_keys,
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        if let Ok((updates, muts)) = rx.recv() {
            for (pid, sid, node) in updates {
                kernel.slots.set_rendered(&pid, &sid, node);
            }
            self.applied_generation = self.applied_generation.max(generation);
            muts.apply_to_kernel(kernel, &mut self.kv_applied);
        }
        self.mark_status_seen(kernel);
    }

    fn handle_ui_action(
        &mut self,
        plugin_id: &str,
        slot_id: &str,
        action_id: &str,
        payload: Option<String>,
        kernel: &mut WorkspaceKernel,
    ) -> Option<PluginResponse> {
        let slot_keys: Vec<(String, String)> = kernel
            .slots
            .all()
            .iter()
            .map(|s| (s.plugin_id.clone(), s.slot_id.clone()))
            .collect();
        let generation = self.next_generation();
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::HandleUiAction {
            plugin_id: plugin_id.to_string(),
            slot_id: slot_id.to_string(),
            action_id: action_id.to_string(),
            payload,
            slot_keys,
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        let reply = rx.recv().ok();
        self.mark_status_seen(kernel);
        let (resp, updates, muts) = reply??;
        for (pid, sid, node) in updates {
            kernel.slots.set_rendered(&pid, &sid, node);
        }
        self.applied_generation = self.applied_generation.max(generation);
        muts.apply_to_kernel(kernel, &mut self.kv_applied);
        Some(resp)
    }

    fn dispatch_events(&mut self, kernel: &mut WorkspaceKernel) {
        let events = kernel.events.drain();
        if events.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.enqueue_sync(SyncJob::DispatchEvents {
            events,
            snap: KernelSnapshot::from_kernel(kernel),
            reply: tx,
        });
        if let Ok(muts) = rx.recv() {
            muts.apply_to_kernel(kernel, &mut self.kv_applied);
        }
        self.mark_status_seen(kernel);
    }

    fn schedule_background_sync(&mut self, kernel: &mut WorkspaceKernel) -> bool {
        let new_events = kernel.events.drain();
        let slot_keys: Vec<(String, String)> = kernel
            .slots
            .all()
            .iter()
            .map(|s| (s.plugin_id.clone(), s.slot_id.clone()))
            .collect();

        if new_events.is_empty() && slot_keys.is_empty() {
            return true;
        }

        let generation = self.next_generation();
        let snap = KernelSnapshot::from_kernel(kernel);
        let now = Instant::now();

        let (lock, cv) = &*self.shared;
        let mut guard = lock_shared(lock);
        let (mut merged_events, first_scheduled) = match guard.pending_bg.take() {
            Some(prev) => (prev.events, prev.first_scheduled),
            None => (Vec::new(), now),
        };
        coalesce_events(&mut merged_events, new_events);
        let deadline = (now + self.debounce).min(first_scheduled + MAX_BACKGROUND_WAIT);

        guard.pending_bg = Some(PendingBackgroundSync {
            generation,
            first_scheduled,
            deadline,
            events: merged_events,
            slot_keys,
            snap,
        });
        cv.notify_one();
        true
    }

    fn poll_async_updates(&mut self, kernel: &mut WorkspaceKernel) -> bool {
        let (results, status_revision) = {
            let (lock, _) = &*self.shared;
            let mut guard = lock_shared(lock);
            (
                std::mem::take(&mut guard.completed_bg),
                guard.status.revision,
            )
        };

        // A plugin's status changed on the worker (a fault in any call): callers must look.
        let mut changed = status_revision != self.seen_status_revision;
        self.mark_status_seen(kernel);
        for mut res in results {
            let same_vault = res.vault_root.as_deref() == kernel.vault_root();
            if !same_vault {
                // The notes were written to another vault: nothing here to re-index.
                res.mutations.written_paths.clear();
            }
            // Plugin side effects already happened on the worker: always reflect them.
            if res.mutations.apply_to_kernel(kernel, &mut self.kv_applied) {
                changed = true;
            }
            // UI state only moves forward: a render from an older snapshot than one already
            // applied (e.g. a background batch overtaken by a sync refresh or reload) is stale.
            if !same_vault || res.generation <= self.applied_generation {
                continue;
            }
            self.applied_generation = res.generation;
            for (pid, sid, node) in res.slot_updates {
                if let Some(existing) = kernel.slots.find(&pid, &sid)
                    && existing.rendered == node
                {
                    continue;
                }
                kernel.slots.set_rendered(&pid, &sid, node);
                changed = true;
            }
        }
        changed
    }
}

/// Merge incoming lifecycle events while collapsing redundant consecutive `NoteChanged` events
/// for the same note into the latest snapshot so rapid typing never queues hundreds of Wasm calls,
/// and `ThemeChanged` events into the latest.
fn coalesce_events(acc: &mut Vec<PluginEvent>, incoming: Vec<PluginEvent>) {
    for ev in incoming {
        if let PluginEvent::NoteChanged { ref rel_path, .. } = ev {
            acc.retain(|prev| {
                !matches!(prev, PluginEvent::NoteChanged { rel_path: p, .. } if p == rel_path)
            });
        }
        // Only the latest look matters (dragging a colour sends many).
        if let PluginEvent::ThemeChanged { .. } = ev {
            acc.retain(|prev| !matches!(prev, PluginEvent::ThemeChanged { .. }));
        }
        acc.push(ev);
    }
}

/// Marks the worker dead and disconnects every queued sync job when the worker thread exits,
/// including by panic, so no UI-thread `recv` can block on a thread that will never reply.
struct WorkerExitGuard(Arc<(Mutex<SharedState>, Condvar)>);

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        let (lock, cv) = &*self.0;
        let mut guard = lock_shared(lock);
        guard.worker_dead = true;
        guard.sync_queue.clear();
        guard.pending_bg = None;
        cv.notify_all();
    }
}

fn run_sync_job(manager: &mut PluginManager, lock: &Mutex<SharedState>, job: SyncJob) {
    // A panicking plugin (or host bug) must not kill the worker. The job's reply sender is
    // dropped during unwinding, so the waiting UI call returns its fallback.
    let result = catch_unwind(AssertUnwindSafe(|| match job {
        SyncJob::Reload { snap, reply } => {
            let out = manager.reload_plugins_detached(&snap);
            publish_status(manager, lock, false);
            let _ = reply.send(out);
        }
        SyncJob::SetEnabled {
            plugin_id,
            enabled,
            snap,
            reply,
        } => {
            let out = manager.set_plugin_enabled_detached(&plugin_id, enabled, &snap);
            publish_status(manager, lock, false);
            let _ = reply.send(out);
        }
        SyncJob::ExecuteCommand {
            command_id,
            snap,
            reply,
        } => {
            let out = manager.execute_command_detached(&command_id, &snap);
            publish_status(manager, lock, false);
            let _ = reply.send(out);
        }
        SyncJob::RenderBlock {
            block,
            note_path,
            snap,
            reply,
        } => {
            let out = manager.render_block_detached(&block, &note_path, &snap);
            publish_status(manager, lock, true);
            let _ = reply.send(out);
        }
        SyncJob::TransformMarkdown {
            note_path,
            content,
            snap,
            reply,
        } => {
            let out = manager.transform_markdown_detached(&note_path, &content, &snap);
            publish_status(manager, lock, true);
            let _ = reply.send(out);
        }
        SyncJob::RefreshSlots {
            slot_keys,
            snap,
            reply,
        } => {
            let out = manager.refresh_slots_detached(&slot_keys, &snap);
            publish_status(manager, lock, false);
            let _ = reply.send(out);
        }
        SyncJob::HandleUiAction {
            plugin_id,
            slot_id,
            action_id,
            payload,
            slot_keys,
            snap,
            reply,
        } => {
            let out = manager.handle_ui_action_detached(
                &plugin_id, &slot_id, &action_id, payload, &slot_keys, &snap,
            );
            publish_status(manager, lock, false);
            let _ = reply.send(out);
        }
        SyncJob::DispatchEvents {
            events,
            snap,
            reply,
        } => {
            let out = manager.dispatch_events_detached(events, &snap);
            publish_status(manager, lock, false);
            let _ = reply.send(out);
        }
    }));
    if result.is_err() {
        eprintln!("doc-editor: plugin worker recovered from a panic while handling a request");
    }
}

/// Run any queued synchronous (UI-blocking) jobs before continuing background work, so a
/// keystroke never waits for a whole background batch — at most for one plugin call.
fn service_sync_jobs(manager: &mut PluginManager, lock: &Mutex<SharedState>) {
    loop {
        let job = {
            let mut guard = lock_shared(lock);
            if guard.shutdown {
                return;
            }
            guard.sync_queue.pop_front()
        };
        match job {
            Some(job) => run_sync_job(manager, lock, job),
            None => return,
        }
    }
}

fn run_background_batch(
    manager: &mut PluginManager,
    lock: &Mutex<SharedState>,
    bg: PendingBackgroundSync,
) -> (Vec<(String, String, Option<UiNode>)>, DetachedMutations) {
    let mut mutations = DetachedMutations::default();
    let mut slot_updates = Vec::with_capacity(bg.slot_keys.len());
    let epoch = manager.load_epoch();
    // A sync job run between two plugin calls may have reloaded the plugins (possibly for
    // another vault): the rest of this batch's snapshot then belongs to plugins that are gone,
    // and must not be handed to the new ones.
    let reloaded = |manager: &mut PluginManager| {
        service_sync_jobs(manager, lock);
        manager.load_epoch() != epoch || lock_shared(lock).shutdown
    };
    for ev in bg.events {
        if reloaded(manager) {
            return (Vec::new(), mutations);
        }
        mutations.extend(manager.dispatch_events_detached(vec![ev], &bg.snap));
    }
    for key in &bg.slot_keys {
        if reloaded(manager) {
            return (Vec::new(), mutations);
        }
        let (updates, muts) = manager.refresh_slots_detached(std::slice::from_ref(key), &bg.snap);
        slot_updates.extend(updates);
        mutations.extend(muts);
    }
    (slot_updates, mutations)
}

fn worker_loop(mut manager: PluginManager, shared: Arc<(Mutex<SharedState>, Condvar)>) {
    let _exit_guard = WorkerExitGuard(Arc::clone(&shared));
    let (lock, cv) = &*shared;

    loop {
        enum Action {
            Sync(SyncJob),
            Bg(PendingBackgroundSync),
            Exit,
        }

        let action = {
            let mut guard = lock_shared(lock);
            loop {
                // Shutdown first: queued jobs are dropped (their callers get no reply) instead
                // of keeping the app waiting on exit until every one of them has run.
                if guard.shutdown {
                    break Action::Exit;
                }
                if let Some(job) = guard.sync_queue.pop_front() {
                    break Action::Sync(job);
                }
                if let Some(bg) = guard.pending_bg.as_ref() {
                    let now = Instant::now();
                    if now >= bg.deadline {
                        break Action::Bg(guard.pending_bg.take().unwrap());
                    }
                    let wait_for = bg.deadline.saturating_duration_since(now);
                    let (next_guard, _) = cv
                        .wait_timeout(guard, wait_for)
                        .unwrap_or_else(PoisonError::into_inner);
                    guard = next_guard;
                } else {
                    guard = cv.wait(guard).unwrap_or_else(PoisonError::into_inner);
                }
            }
        };

        match action {
            Action::Exit => break,
            Action::Sync(job) => run_sync_job(&mut manager, lock, job),
            Action::Bg(bg) => {
                let generation = bg.generation;
                let vault_root = bg.snap.vault_root.clone();
                let batch = catch_unwind(AssertUnwindSafe(|| {
                    run_background_batch(&mut manager, lock, bg)
                }));
                let Ok((slot_updates, mutations)) = batch else {
                    eprintln!(
                        "doc-editor: plugin worker recovered from a panic in background sync"
                    );
                    continue;
                };
                publish_status(&manager, lock, false);

                let wake = {
                    let mut guard = lock_shared(lock);
                    guard.completed_bg.push(AsyncSyncResult {
                        generation,
                        vault_root,
                        slot_updates,
                        mutations,
                    });
                    guard.wake.clone()
                };
                if let Some(wake_fn) = wake {
                    wake_fn();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::HostCallBridge;
    use crate::native::NativePlugin;
    use doc_plugin_api::{
        Capability, PluginContributions, PluginEventKind, PluginManifest, PluginRequest,
        PluginSlotContribution, PluginStatus, SlotLocation,
    };
    use doc_storage::{MemoryStore, VaultStore};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CounterNativePlugin {
        render_calls: Arc<AtomicUsize>,
    }

    impl NativePlugin for CounterNativePlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "bg-counter".into(),
                name: "BG Counter".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: "Counts words asynchronously".into(),
                capabilities: vec![Capability::EditorRead, Capability::UiSlot],
                contributes: PluginContributions {
                    ui_slots: vec![PluginSlotContribution {
                        id: "counter".into(),
                        location: SlotLocation::InspectorTab,
                        title: "Counter".into(),
                    }],
                    events: vec![PluginEventKind::NoteChanged],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, _host: &mut HostCallBridge) -> PluginResponse {
            match req {
                PluginRequest::RenderSlot { active_note, .. } => {
                    self.render_calls.fetch_add(1, Ordering::SeqCst);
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

    struct PanickyNativePlugin;

    impl NativePlugin for PanickyNativePlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "panicky".into(),
                name: "Panicky".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: String::new(),
                capabilities: vec![Capability::CommandsRegister],
                contributes: PluginContributions {
                    commands: vec![
                        doc_plugin_api::PluginCommandContribution {
                            id: "panicky.boom".into(),
                            title: "Boom".into(),
                            category: "Test".into(),
                            shortcut: String::new(),
                        },
                        doc_plugin_api::PluginCommandContribution {
                            id: "panicky.ok".into(),
                            title: "Ok".into(),
                            category: "Test".into(),
                            shortcut: String::new(),
                        },
                    ],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, _host: &mut HostCallBridge) -> PluginResponse {
            match req {
                PluginRequest::ExecuteCommand { command_id, .. }
                    if command_id == "panicky.boom" =>
                {
                    panic!("plugin bug")
                }
                PluginRequest::ExecuteCommand { .. } => PluginResponse::CommandResult {
                    message: Some("still alive".into()),
                    effects: Vec::new(),
                },
                _ => PluginResponse::Ok,
            }
        }
    }

    #[test]
    fn worker_survives_plugin_panics_without_hanging_the_ui() {
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(PanickyNativePlugin));
        let mut runtime = ThreadedPluginRuntime::new(mgr);
        let mut kernel = WorkspaceKernel::default();
        runtime.reload_plugins(&mut kernel);

        // Panicking request returns a fallback instead of blocking forever...
        assert!(
            runtime
                .execute_command("panicky.boom", &mut kernel)
                .is_none()
        );
        // ...and the worker keeps serving later requests.
        let resp = runtime.execute_command("panicky.ok", &mut kernel);
        assert!(matches!(
            resp,
            Some(PluginResponse::CommandResult { message: Some(ref m), .. }) if m == "still alive"
        ));
    }

    #[test]
    fn requests_after_worker_death_return_immediately() {
        let mut runtime = ThreadedPluginRuntime::new(PluginManager::new());
        // Simulate the worker thread having exited unexpectedly.
        {
            let (lock, cv) = &*runtime.shared;
            lock_shared(lock).shutdown = true;
            cv.notify_all();
        }
        runtime.worker.take().unwrap().join().unwrap();
        assert!(lock_shared(&runtime.shared.0).worker_dead);
        let mut kernel = WorkspaceKernel::default();
        let start = Instant::now();
        assert!(runtime.execute_command("anything", &mut kernel).is_none());
        runtime.reload_plugins(&mut kernel);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    /// Counts `NoteChanged` events in KV, renders the count, and probes the host policy.
    struct KvCounterPlugin;

    impl NativePlugin for KvCounterPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "kvcount".into(),
                name: "KV Count".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: String::new(),
                capabilities: vec![
                    Capability::StorageKv,
                    Capability::UiSlot,
                    Capability::VaultRead,
                    Capability::VaultWrite,
                    Capability::CommandsRegister,
                ],
                contributes: PluginContributions {
                    commands: vec![doc_plugin_api::PluginCommandContribution {
                        id: "kvcount.write".into(),
                        title: "Write".into(),
                        category: "Test".into(),
                        shortcut: String::new(),
                    }],
                    ui_slots: vec![PluginSlotContribution {
                        id: "count".into(),
                        location: SlotLocation::InspectorTab,
                        title: "Count".into(),
                    }],
                    events: vec![PluginEventKind::NoteChanged],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, host: &mut HostCallBridge) -> PluginResponse {
            use doc_plugin_api::{HostRequest, HostResponse};
            let count = |host: &mut HostCallBridge| match host.handle(HostRequest::KvGet {
                key: "count".into(),
            }) {
                HostResponse::KvValue { value: Some(v) } => v.as_u64().unwrap_or(0),
                _ => 0,
            };
            match req {
                PluginRequest::OnEvent { .. } => {
                    let next = count(host) + 1;
                    host.handle(HostRequest::KvSet {
                        key: "count".into(),
                        value: serde_json::json!(next),
                    });
                    PluginResponse::Ok
                }
                PluginRequest::RenderSlot { .. } => {
                    let write = host.handle(HostRequest::WriteNote {
                        rel_path: "FromRender.md".into(),
                        content: "x".into(),
                    });
                    let blocked = matches!(write, HostResponse::Error { .. });
                    PluginResponse::SlotContent {
                        node: Some(UiNode::kv(
                            "count",
                            format!("{} render_write_blocked={blocked}", count(host)),
                        )),
                    }
                }
                PluginRequest::ExecuteCommand { .. } => {
                    host.handle(HostRequest::WriteNote {
                        rel_path: "Created By Plugin.md".into(),
                        content: "links to [[Note]]".into(),
                    });
                    PluginResponse::Ok
                }
                _ => PluginResponse::Ok,
            }
        }
    }

    fn slot_text(kernel: &WorkspaceKernel) -> String {
        match &kernel.slots.find("kvcount", "count").unwrap().rendered {
            Some(UiNode::KeyValue { value, .. }) => value.clone(),
            other => panic!("unexpected slot {other:?}"),
        }
    }

    fn wait_for_bg(runtime: &mut ThreadedPluginRuntime, kernel: &mut WorkspaceKernel) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if runtime.poll_async_updates(kernel) {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("background sync did not complete");
    }

    #[test]
    fn kv_writes_are_visible_within_a_batch_and_renders_are_read_only() {
        let store = Arc::new(MemoryStore::with_notes("V", [("Note.md", "one")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        kernel.open_note(Path::new("Note.md")).unwrap();
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(KvCounterPlugin));
        let mut runtime = ThreadedPluginRuntime::with_debounce(mgr, Duration::from_millis(10));
        runtime.reload_plugins(&mut kernel);
        let _ = kernel.events.drain();

        for expected in 1..=2u64 {
            kernel.update_active_content_with(format!("edit {expected}"), 0, 0, |_| None);
            assert!(runtime.schedule_background_sync(&mut kernel));
            wait_for_bg(&mut runtime, &mut kernel);
            // M2: the slot rendered in the same batch sees the KvSet from the event handler
            assert_eq!(
                slot_text(&kernel),
                format!("{expected} render_write_blocked=true")
            );
            assert_eq!(
                kernel.config.plugin_kv_get("kvcount", "count"),
                Some(&serde_json::json!(expected))
            );
        }
        // M4: render-time write was refused
        assert!(store.read_note(Path::new("FromRender.md")).is_err());

        // M3: command-time write is applied and indexed incrementally
        runtime.execute_command("kvcount.write", &mut kernel);
        assert!(
            kernel
                .vault_files
                .contains(&PathBuf::from("Created By Plugin.md"))
        );
        assert_eq!(kernel.index.backlink_count(Path::new("Note.md")), 1);
    }

    #[test]
    fn stale_background_results_keep_side_effects_but_not_slot_renders() {
        let store = Arc::new(MemoryStore::with_notes("V", [("Note.md", "one")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(KvCounterPlugin));
        let mut runtime = ThreadedPluginRuntime::with_debounce(mgr, Duration::from_millis(10));
        runtime.reload_plugins(&mut kernel);
        let fresh = slot_text(&kernel);

        // A background result computed from a snapshot older than the reload arrives late.
        let mut stale_muts = DetachedMutations::default();
        stale_muts.kv_updates.push((
            "kvcount".into(),
            HashMap::from([("late".to_string(), serde_json::json!(true))]),
            0,
        ));
        lock_shared(&runtime.shared.0)
            .completed_bg
            .push(AsyncSyncResult {
                generation: 0,
                vault_root: kernel.vault_root().map(Path::to_path_buf),
                slot_updates: vec![(
                    "kvcount".into(),
                    "count".into(),
                    Some(UiNode::kv("count", "STALE")),
                )],
                mutations: stale_muts,
            });

        assert!(runtime.poll_async_updates(&mut kernel));
        assert_eq!(slot_text(&kernel), fresh, "stale render must not overwrite");
        assert_eq!(
            kernel.config.plugin_kv_get("kvcount", "late"),
            Some(&serde_json::json!(true)),
            "side effects of stale results are still applied"
        );
        assert!(!runtime.list_plugins().is_empty());
    }

    #[test]
    fn background_worker_coalesces_typing_updates_and_wakes_ui() {
        let render_calls = Arc::new(AtomicUsize::new(0));
        let calls_for_plugin = Arc::clone(&render_calls);

        let mut mgr = PluginManager::new();
        mgr.register_native_factory(move || {
            Box::new(CounterNativePlugin {
                render_calls: Arc::clone(&calls_for_plugin),
            })
        });

        let mut runtime = ThreadedPluginRuntime::with_debounce(mgr, Duration::from_millis(25));
        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake_clone = Arc::clone(&wake_count);
        runtime.attach_wake(Some(Arc::new(move || {
            wake_clone.fetch_add(1, Ordering::SeqCst);
        })));

        let store = Arc::new(MemoryStore::with_notes("V", [("Note.md", "one")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel.open_note(Path::new("Note.md")).unwrap();
        runtime.reload_plugins(&mut kernel);

        let initial_calls = render_calls.load(Ordering::SeqCst);

        // Simulate 15 rapid keystrokes: schedule_background_sync must coalesce them
        for i in 1..=15usize {
            let text = std::iter::repeat_n("word", i).collect::<Vec<_>>().join(" ");
            kernel.update_active_content_with(text, 0, 0, |_| None);
            assert!(runtime.schedule_background_sync(&mut kernel));
        }

        // Wait for the debounced background worker to wake UI
        let deadline = Instant::now() + Duration::from_secs(2);
        while wake_count.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            wake_count.load(Ordering::SeqCst) >= 1,
            "background worker should invoke wake callback"
        );
        assert!(runtime.poll_async_updates(&mut kernel));

        let slot = kernel.slots.find("bg-counter", "counter").unwrap();
        assert_eq!(slot.rendered, Some(UiNode::kv("Words", "15")));

        // Coalescing ensured far fewer than 15 slot renders executed
        let delta_calls = render_calls.load(Ordering::SeqCst) - initial_calls;
        assert!(
            delta_calls <= 3,
            "expected rapid edits to coalesce, got {delta_calls} renders"
        );
    }

    #[test]
    fn threaded_runtime_executes_real_wasm_plugin_off_thread() {
        let vault_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/demo_vault");
        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(&vault_path, None).unwrap();
        let root = kernel.vault_root().unwrap().to_path_buf();
        kernel.config.set_vault_trusted(&root, true);
        kernel.open_note(Path::new("Welcome.md")).unwrap();

        let mut runtime =
            ThreadedPluginRuntime::with_debounce(PluginManager::new(), Duration::from_millis(15));
        let woken = Arc::new(AtomicUsize::new(0));
        let woken_bg = Arc::clone(&woken);
        runtime.attach_wake(Some(Arc::new(move || {
            woken_bg.fetch_add(1, Ordering::SeqCst);
        })));

        runtime.reload_plugins(&mut kernel);
        assert!(
            kernel
                .commands
                .get("reading-stats.insert-summary")
                .is_some()
        );

        // Edit note and verify background Wasm slot update arrives asynchronously
        let long_note = format!(
            "# Async Wasm Test\n\n{}",
            std::iter::repeat_n("rust", 420)
                .collect::<Vec<_>>()
                .join(" ")
        );
        kernel.update_active_content_with(long_note, 0, 0, |_| None);
        assert!(runtime.schedule_background_sync(&mut kernel));

        let deadline = Instant::now() + Duration::from_secs(2);
        while woken.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(runtime.poll_async_updates(&mut kernel));

        let pill = kernel.slots.find("reading-stats", "reading-pill").unwrap();
        assert!(matches!(
            pill.rendered,
            Some(UiNode::Badge { ref label, .. }) if label.contains("3 min read")
        ));
    }

    #[test]
    fn a_block_falls_to_the_next_owner_when_its_plugin_faults_on_the_worker() {
        use crate::manager::tests::write_vault_plugin;
        use crate::wasm_runtime::tests::{
            wasm_host_call_once_module, wasm_host_call_once_module_responding,
        };
        let vault = tempfile::tempdir().unwrap();
        std::fs::write(vault.path().join("Note.md"), "# Note\n").unwrap();
        let caps = r#""markdown:block""#;
        let blocks = r#""markdown_blocks":["x"]"#;
        // `aaa` owns the block (it sorts first) but traps when asked to render it.
        let trap = wasm_host_call_once_module(br#"{"call":"list_notes"}"#, true, Some(b'r'));
        write_vault_plugin(vault.path(), "aaa", caps, blocks, &trap);
        let render = wasm_host_call_once_module_responding(
            br#"{"call":"list_notes"}"#,
            false,
            Some(b'r'),
            br#"{"status":"block_output","output":{"kind":"markdown","content":"B"}}"#,
        );
        write_vault_plugin(vault.path(), "bbb", caps, blocks, &render);
        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(vault.path(), None).unwrap();
        let root = kernel.vault_root().unwrap().to_path_buf();
        kernel.config.set_vault_trusted(&root, true);

        let mut runtime = ThreadedPluginRuntime::new(PluginManager::new());
        runtime.reload_plugins(&mut kernel);
        let block = doc_markdown::parse_fenced_blocks("```x\nhi\n```\n").remove(0);
        // Wait out the typing-path timeout on a slow machine: the render is what matters.
        let render_once = |runtime: &mut ThreadedPluginRuntime, kernel: &WorkspaceKernel| {
            let out = runtime.render_block(&block, "Note.md", kernel);
            thread::sleep(Duration::from_millis(50));
            out
        };
        assert_eq!(render_once(&mut runtime, &kernel), None);
        let aaa = runtime
            .list_plugins()
            .into_iter()
            .find(|p| p.manifest.id == "aaa")
            .unwrap();
        assert!(matches!(aaa.status, PluginStatus::Faulted(_)));
        assert_eq!(
            render_once(&mut runtime, &kernel),
            Some(BlockReplacement::Markdown("B".into())),
            "the worker kept routing the block to the faulted plugin"
        );
    }

    #[test]
    fn a_wasm_fault_during_a_ui_action_reaches_the_plugin_list() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join(".doc-editor/plugins/trap-ui");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(dir.path().join("Note.md"), "# Note\n").unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"id":"trap-ui","name":"Trap UI","version":"0.1.0","api_version":1,
                "entry":"plugin.wasm","description":"Traps on ui actions",
                "capabilities":["ui:slot"],
                "contributes":{"ui_slots":[{"id":"panel","location":"window","title":"Panel"}]}}"#,
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join("plugin.wasm"),
            crate::wasm_runtime::tests::wasm_ui_action_trap_module(),
        )
        .unwrap();

        let mut kernel = WorkspaceKernel::default();
        kernel.open_local_vault(dir.path(), None).unwrap();
        let root = kernel.vault_root().unwrap().to_path_buf();
        kernel.config.set_vault_trusted(&root, true);

        let mut runtime = ThreadedPluginRuntime::new(PluginManager::new());
        runtime.reload_plugins(&mut kernel);
        let status = |rt: &ThreadedPluginRuntime| {
            rt.list_plugins()
                .into_iter()
                .find(|p| p.manifest.id == "trap-ui")
                .map(|p| p.status)
        };
        assert_eq!(status(&runtime), Some(PluginStatus::Active));

        assert!(kernel.slots.find("trap-ui", "panel").is_some());
        let resp = runtime.handle_ui_action("trap-ui", "panel", "click", None, &mut kernel);
        assert!(matches!(resp, Some(PluginResponse::Error { .. })));
        assert!(matches!(status(&runtime), Some(PluginStatus::Faulted(_))));
        assert!(
            kernel.slots.find("trap-ui", "panel").is_none(),
            "a faulted plugin's slots are unregistered"
        );

        // A later background batch must not report the plugin as active again.
        kernel.open_note(Path::new("Note.md")).unwrap();
        runtime.schedule_background_sync(&mut kernel);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            runtime.poll_async_updates(&mut kernel);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(status(&runtime), Some(PluginStatus::Faulted(_))));
    }

    /// Records which vault's notes it sees from every event, optionally stalling first.
    struct VaultSpyPlugin {
        seen: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
        stall: Arc<std::sync::atomic::AtomicBool>,
    }

    impl NativePlugin for VaultSpyPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "spy".into(),
                name: "Spy".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: String::new(),
                capabilities: vec![Capability::VaultRead],
                contributes: PluginContributions {
                    events: vec![PluginEventKind::NoteChanged, PluginEventKind::NoteOpened],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, host: &mut HostCallBridge) -> PluginResponse {
            use doc_plugin_api::{HostRequest, HostResponse};
            if let PluginRequest::OnEvent { .. } = req {
                if self.stall.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(200));
                }
                if let HostResponse::Notes { paths } = host.handle(HostRequest::ListNotes) {
                    self.seen.lock().unwrap().push(paths);
                }
            }
            PluginResponse::Ok
        }
    }

    fn spy_runtime(
        debounce: Duration,
    ) -> (
        ThreadedPluginRuntime,
        Arc<std::sync::Mutex<Vec<Vec<String>>>>,
        Arc<std::sync::atomic::AtomicBool>,
    ) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let stall = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut mgr = PluginManager::new();
        let (seen_f, stall_f) = (Arc::clone(&seen), Arc::clone(&stall));
        mgr.register_native_factory(move || {
            Box::new(VaultSpyPlugin {
                seen: Arc::clone(&seen_f),
                stall: Arc::clone(&stall_f),
            })
        });
        (
            ThreadedPluginRuntime::with_debounce(mgr, debounce),
            seen,
            stall,
        )
    }

    fn open_vault(kernel: &mut WorkspaceKernel, note: &str) {
        let store = Arc::new(MemoryStore::with_notes(note, [(note, "text")]).unwrap());
        kernel.open_store(store, None).unwrap();
        kernel.open_note(Path::new(note)).unwrap();
    }

    #[test]
    fn a_pending_background_batch_never_reaches_the_next_vaults_plugins() {
        let (mut runtime, seen, _) = spy_runtime(Duration::from_millis(150));
        let mut kernel = WorkspaceKernel::default();
        open_vault(&mut kernel, "A.md");
        runtime.reload_plugins(&mut kernel);
        let _ = kernel.events.drain();

        // Type in vault A, then switch to vault B within the debounce window.
        kernel.update_active_content_with("edited".into(), 0, 0, |_| None);
        assert!(runtime.schedule_background_sync(&mut kernel));
        open_vault(&mut kernel, "B.md");
        let _ = kernel.events.drain();
        runtime.reload_plugins(&mut kernel);

        thread::sleep(Duration::from_millis(400));
        runtime.poll_async_updates(&mut kernel);
        let seen = seen.lock().unwrap();
        assert!(
            !seen.iter().any(|paths| paths.contains(&"A.md".to_string())),
            "vault A's snapshot reached the reloaded plugins: {seen:?}"
        );
    }

    #[test]
    fn a_running_background_batch_stops_when_plugins_reload() {
        let (mut runtime, seen, stall) = spy_runtime(Duration::from_millis(5));
        let mut kernel = WorkspaceKernel::default();
        open_vault(&mut kernel, "A.md");
        runtime.reload_plugins(&mut kernel);
        let _ = kernel.events.drain();

        // Two events: the first stalls inside the plugin while the vault switches.
        stall.store(true, Ordering::SeqCst);
        kernel.update_active_content_with("edited".into(), 0, 0, |_| None);
        kernel.open_note(Path::new("A.md")).unwrap();
        kernel.events.emit(PluginEvent::NoteOpened {
            rel_path: "A.md".into(),
            title: "A".into(),
        });
        assert!(runtime.schedule_background_sync(&mut kernel));
        thread::sleep(Duration::from_millis(60));
        stall.store(false, Ordering::SeqCst);
        open_vault(&mut kernel, "B.md");
        let _ = kernel.events.drain();
        runtime.reload_plugins(&mut kernel);

        thread::sleep(Duration::from_millis(300));
        runtime.poll_async_updates(&mut kernel);
        let seen = seen.lock().unwrap();
        let a_calls = seen
            .iter()
            .filter(|paths| paths.contains(&"A.md".to_string()))
            .count();
        assert_eq!(
            a_calls, 1,
            "only the call already running sees vault A: {seen:?}"
        );
    }

    #[test]
    fn a_late_background_kv_write_never_reverts_a_newer_one() {
        let store = Arc::new(MemoryStore::with_notes("V", [("Note.md", "one")]).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel.open_note(Path::new("Note.md")).unwrap();
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(KvCounterPlugin));
        let mut runtime = ThreadedPluginRuntime::with_debounce(mgr, Duration::from_millis(5));
        runtime.reload_plugins(&mut kernel);
        let _ = kernel.events.drain();

        // Background event handler writes count=1; its result waits to be polled...
        kernel.update_active_content_with("edit".into(), 0, 0, |_| None);
        assert!(runtime.schedule_background_sync(&mut kernel));
        let deadline = Instant::now() + Duration::from_secs(2);
        while lock_shared(&runtime.shared.0).completed_bg.is_empty() {
            assert!(Instant::now() < deadline, "background batch did not run");
            thread::sleep(Duration::from_millis(5));
        }
        // ...while a synchronous dispatch writes count=2 and is applied at once.
        kernel.events.emit(PluginEvent::NoteChanged {
            rel_path: "Note.md".into(),
            word_count: 1,
            char_count: 4,
        });
        runtime.dispatch_events(&mut kernel);
        assert_eq!(
            kernel.config.plugin_kv_get("kvcount", "count"),
            Some(&serde_json::json!(2))
        );

        runtime.poll_async_updates(&mut kernel);
        assert_eq!(
            kernel.config.plugin_kv_get("kvcount", "count"),
            Some(&serde_json::json!(2)),
            "the older background write must not win"
        );
    }

    struct SlowBlockPlugin;

    impl NativePlugin for SlowBlockPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest {
                id: "slow".into(),
                name: "Slow".into(),
                version: "0.1.0".into(),
                api_version: doc_plugin_api::API_VERSION,
                entry: "builtin".into(),
                description: String::new(),
                capabilities: vec![Capability::MarkdownBlock],
                contributes: PluginContributions {
                    markdown_blocks: vec!["slow".into()],
                    ..Default::default()
                },
            }
        }

        fn handle(&mut self, req: PluginRequest, _host: &mut HostCallBridge) -> PluginResponse {
            if let PluginRequest::RenderBlock { .. } = req {
                thread::sleep(Duration::from_millis(100));
            }
            PluginResponse::Ok
        }
    }

    #[test]
    fn dropping_the_runtime_does_not_wait_for_queued_jobs() {
        let mut mgr = PluginManager::new();
        mgr.register_native_factory(|| Box::new(SlowBlockPlugin));
        let mut runtime = ThreadedPluginRuntime::new(mgr);
        let mut kernel = WorkspaceKernel::default();
        runtime.reload_plugins(&mut kernel);
        let block = doc_markdown::parse_fenced_blocks("```slow\nx\n```\n").remove(0);
        let mut replies = Vec::new();
        for _ in 0..20 {
            let (tx, rx) = mpsc::sync_channel(1);
            runtime.enqueue_sync(SyncJob::RenderBlock {
                block: block.clone(),
                note_path: "N.md".into(),
                snap: KernelSnapshot::from_kernel(&kernel),
                reply: tx,
            });
            replies.push(rx);
        }
        thread::sleep(Duration::from_millis(30));
        let start = Instant::now();
        drop(runtime);
        assert!(
            start.elapsed() < Duration::from_millis(800),
            "drop waited {:?}",
            start.elapsed()
        );
    }
}
