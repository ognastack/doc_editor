//! Plugin windows: [`WindowContent::PluginSlot`] windows showing a plugin's `window` slot.
//!
//! What a plugin window does follows its plugin's state:
//! - the plugin is active and provides the slot: the window is shown;
//! - the plugin is installed and declares the slot but is not active right now (its vault
//!   is not trusted yet, it failed to load or faulted): the window is held back. It stays in
//!   the vault session and reopens once the plugin is active again;
//! - otherwise (the plugin is disabled, removed, or no longer declares the slot) the window
//!   closes for good.

use doc_plugin_api::{Capability, PluginInfo, PluginStatus, SlotLocation};

use super::AppState;
use crate::windows::{SavedWindow, WindowContent};

/// Most windows one plugin may have open (or held back) at once.
pub const MAX_PLUGIN_WINDOWS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PluginWindowState {
    Shown,
    Held,
    Gone,
}

impl AppState {
    /// Whether `plugin_id` currently provides `slot_id` as a window slot. Only plugins with
    /// the `ui:slot` capability get their slots registered, so this is also the permission
    /// check for opening one.
    fn plugin_window_slot_registered(&self, plugin_id: &str, slot_id: &str) -> bool {
        self.kernel
            .slots
            .find(plugin_id, slot_id)
            .is_some_and(|slot| slot.location == SlotLocation::Window)
    }

    fn plugin_window_state(
        &self,
        plugins: &[PluginInfo],
        plugin_id: &str,
        slot_id: &str,
    ) -> PluginWindowState {
        let Some(info) = plugins.iter().find(|p| p.manifest.id == plugin_id) else {
            return PluginWindowState::Gone;
        };
        match info.status {
            PluginStatus::Active if self.plugin_window_slot_registered(plugin_id, slot_id) => {
                PluginWindowState::Shown
            }
            PluginStatus::PendingTrust | PluginStatus::Faulted(_)
                if info.manifest.has_capability(Capability::UiSlot)
                    && info
                        .manifest
                        .contributes
                        .ui_slots
                        .iter()
                        .any(|s| s.id == slot_id && s.location == SlotLocation::Window) =>
            {
                PluginWindowState::Held
            }
            _ => PluginWindowState::Gone,
        }
    }

    /// Windows `plugin_id` has open or held back.
    fn plugin_window_count(&self, plugin_id: &str) -> usize {
        let is_ours = |content: &WindowContent| matches!(content, WindowContent::PluginSlot { plugin_id: p, .. } if p == plugin_id);
        let open = self
            .windows
            .registry
            .entries()
            .iter()
            .filter(|e| is_ours(&e.content))
            .count();
        let held = self
            .windows
            .held_plugin
            .iter()
            .filter(|w| is_ours(&w.content))
            .count();
        open + held
    }

    /// Open (or focus) the window for one of `plugin_id`'s window slots. Returns its key, or
    /// `None` (with a status message) if the plugin can't show it.
    pub fn open_plugin_window(&mut self, plugin_id: &str, slot_id: &str) -> Option<String> {
        let plugins = self.plugins.list_plugins();
        if self.plugin_window_state(&plugins, plugin_id, slot_id) != PluginWindowState::Shown {
            self.set_status(format!(
                "Plugin {plugin_id} has no window slot named {slot_id}"
            ));
            return None;
        }
        let content = WindowContent::PluginSlot {
            plugin_id: plugin_id.to_owned(),
            slot_id: slot_id.to_owned(),
        };
        let already_open = self
            .windows
            .registry
            .entries()
            .iter()
            .any(|e| e.content.shows_same_as(&content));
        if !already_open && self.plugin_window_count(plugin_id) >= MAX_PLUGIN_WINDOWS {
            self.set_status(format!(
                "Plugin {plugin_id} already has {MAX_PLUGIN_WINDOWS} windows open"
            ));
            return None;
        }
        Some(self.open_window(content))
    }

    /// Reopen a saved plugin window with its vault, hold it back, or drop it (see the module
    /// docs). Plugins must have been loaded first.
    pub(super) fn restore_plugin_window(&mut self, window: SavedWindow) {
        let WindowContent::PluginSlot { plugin_id, slot_id } = &window.content else {
            return;
        };
        if self.plugin_window_count(plugin_id) >= MAX_PLUGIN_WINDOWS {
            return;
        }
        let plugins = self.plugins.list_plugins();
        match self.plugin_window_state(&plugins, plugin_id, slot_id) {
            PluginWindowState::Shown => {
                self.windows
                    .registry
                    .restore_inactive(window.content, window.placement);
            }
            PluginWindowState::Held => {
                if !self
                    .windows
                    .held_plugin
                    .iter()
                    .any(|held| held.content.shows_same_as(&window.content))
                {
                    self.windows.held_plugin.push(window);
                }
            }
            PluginWindowState::Gone => {}
        }
    }

    /// Bring plugin windows in line with their plugins after plugins changed: hold back or
    /// close windows whose plugin can't show them, reopen held windows whose plugin is
    /// active again. Cheap enough to run after every plugin change.
    pub(crate) fn sync_plugin_windows(&mut self) {
        let has_open = self
            .windows
            .registry
            .entries()
            .iter()
            .any(|e| matches!(e.content, WindowContent::PluginSlot { .. }));
        if !has_open && self.windows.held_plugin.is_empty() {
            return;
        }
        let plugins = self.plugins.list_plugins();
        let mut changed = false;

        let open: Vec<(String, WindowContent)> = self
            .windows
            .registry
            .entries()
            .iter()
            .filter(|e| matches!(e.content, WindowContent::PluginSlot { .. }))
            .map(|e| (e.key.clone(), e.content.clone()))
            .collect();
        for (key, content) in open {
            let WindowContent::PluginSlot { plugin_id, slot_id } = &content else {
                continue;
            };
            match self.plugin_window_state(&plugins, plugin_id, slot_id) {
                PluginWindowState::Shown => {}
                PluginWindowState::Held => {
                    if let Some(entry) = self.close_window_quietly(&key) {
                        self.windows.held_plugin.push(SavedWindow {
                            content: entry.content,
                            placement: entry.placement,
                        });
                    }
                    changed = true;
                }
                PluginWindowState::Gone => {
                    self.close_window_quietly(&key);
                    changed = true;
                }
            }
        }

        for window in std::mem::take(&mut self.windows.held_plugin) {
            let WindowContent::PluginSlot { plugin_id, slot_id } = &window.content else {
                continue;
            };
            match self.plugin_window_state(&plugins, plugin_id, slot_id) {
                PluginWindowState::Shown => {
                    let key = self.windows.registry.open(window.content, window.placement);
                    if let Some(entry) = self.windows.registry.get_mut(&key) {
                        entry.open_inactive = true;
                    }
                    changed = true;
                }
                PluginWindowState::Held => self.windows.held_plugin.push(window),
                PluginWindowState::Gone => changed = true,
            }
        }

        if changed {
            self.save_current_session();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    use doc_kernel::{PluginRuntime, WorkspaceKernel};
    use doc_markdown::{BlockReplacement, FencedCodeBlock};
    use doc_plugin_api::{
        PluginContributions, PluginEffect, PluginManifest, PluginResponse, PluginSlotContribution,
        TextTone, UiNode,
    };
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, Tx, el};
    use tempfile::TempDir;

    use super::*;
    use crate::windows::MAIN_WINDOW;

    /// What the fake runtime's plugins look like; shared with the test so it can change
    /// them between reloads.
    #[derive(Default)]
    struct World {
        /// (plugin id, status, window slot ids)
        plugins: Vec<(String, PluginStatus, Vec<String>)>,
        /// Effects a UI action answers with.
        ui_effects: Vec<PluginEffect>,
        /// How many times the UI asked for a slot refresh.
        slot_refreshes: usize,
    }

    struct FakeRuntime(Rc<RefCell<World>>);

    impl FakeRuntime {
        fn register(&self, kernel: &mut WorkspaceKernel) {
            kernel.slots.clear();
            for (pid, status, slots) in &self.0.borrow().plugins {
                if *status != PluginStatus::Active {
                    continue;
                }
                for sid in slots {
                    kernel.slots.register(
                        pid,
                        &PluginSlotContribution {
                            id: sid.clone(),
                            location: SlotLocation::Window,
                            title: format!("{pid} {sid}"),
                        },
                    );
                    kernel
                        .slots
                        .set_rendered(pid, sid, Some(UiNode::text("hi", TextTone::Muted)));
                }
            }
        }
    }

    impl PluginRuntime for FakeRuntime {
        fn list_plugins(&self) -> Vec<PluginInfo> {
            self.0
                .borrow()
                .plugins
                .iter()
                .map(|(pid, status, slots)| PluginInfo {
                    manifest: PluginManifest {
                        id: pid.clone(),
                        name: pid.clone(),
                        version: "0.1.0".into(),
                        api_version: doc_plugin_api::API_VERSION,
                        entry: "plugin.wasm".into(),
                        description: String::new(),
                        capabilities: vec![Capability::UiSlot],
                        contributes: PluginContributions {
                            ui_slots: slots
                                .iter()
                                .map(|sid| PluginSlotContribution {
                                    id: sid.clone(),
                                    location: SlotLocation::Window,
                                    title: sid.clone(),
                                })
                                .collect(),
                            ..Default::default()
                        },
                    },
                    source_label: "Vault".into(),
                    status: status.clone(),
                })
                .collect()
        }
        fn set_plugin_enabled(&mut self, _: &str, _: bool, kernel: &mut WorkspaceKernel) {
            self.register(kernel);
        }
        fn reload_plugins(&mut self, kernel: &mut WorkspaceKernel) {
            self.register(kernel);
        }
        fn execute_command(&mut self, _: &str, _: &mut WorkspaceKernel) -> Option<PluginResponse> {
            None
        }
        fn render_block(
            &mut self,
            _: &FencedCodeBlock,
            _: &str,
            _: &WorkspaceKernel,
        ) -> Option<BlockReplacement> {
            None
        }
        fn refresh_slots(&mut self, _: &mut WorkspaceKernel) {
            self.0.borrow_mut().slot_refreshes += 1;
        }
        fn handle_ui_action(
            &mut self,
            _: &str,
            _: &str,
            _: &str,
            _: Option<String>,
            _: &mut WorkspaceKernel,
        ) -> Option<PluginResponse> {
            Some(PluginResponse::CommandResult {
                message: None,
                effects: self.0.borrow().ui_effects.clone(),
            })
        }
        fn dispatch_events(&mut self, _: &mut WorkspaceKernel) {}
    }

    fn slots(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn world(plugins: &[(&str, PluginStatus, &[&str])]) -> Rc<RefCell<World>> {
        Rc::new(RefCell::new(World {
            plugins: plugins
                .iter()
                .map(|(pid, status, ids)| (pid.to_string(), status.clone(), slots(ids)))
                .collect(),
            ui_effects: Vec::new(),
            slot_refreshes: 0,
        }))
    }

    fn set_status(world: &Rc<RefCell<World>>, plugin: &str, status: PluginStatus) {
        for p in &mut world.borrow_mut().plugins {
            if p.0 == plugin {
                p.1 = status.clone();
            }
        }
    }

    fn state(world: &Rc<RefCell<World>>) -> AppState {
        let mut s =
            AppState::with_config(AppConfig::default(), Box::new(FakeRuntime(world.clone())));
        s.persist_enabled = false;
        s.plugins.reload_plugins(&mut s.kernel);
        s
    }

    fn vault() -> TempDir {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Welcome.md"), "# Welcome").unwrap();
        dir
    }

    fn plugin_window(plugin: &str, slot: &str) -> WindowContent {
        WindowContent::PluginSlot {
            plugin_id: plugin.into(),
            slot_id: slot.into(),
        }
    }

    fn open_contents(s: &AppState) -> Vec<WindowContent> {
        s.windows
            .registry
            .entries()
            .iter()
            .map(|e| e.content.clone())
            .collect()
    }

    fn saved_count(s: &AppState, root: &Path) -> usize {
        let canonical = std::fs::canonicalize(root).unwrap();
        s.kernel.config.session_for(&canonical).windows.len()
    }

    /// Run `f` as a handler in window `key`.
    fn in_window(s: &mut AppState, key: &str, f: impl FnOnce(&mut AppState, &mut Tx)) {
        let taken = std::mem::replace(
            s,
            AppState::with_config(
                AppConfig::default(),
                Box::new(doc_kernel::NoopPluginRuntime),
            ),
        );
        let mut rt = Runtime::new(taken, |_, _| el(), (200.0, 100.0), Env::default());
        rt.set_window_key(Some(key));
        rt.update(f);
        *s = rt.state;
    }

    fn open_window_effect(slot: &str) -> PluginResponse {
        PluginResponse::CommandResult {
            message: None,
            effects: vec![PluginEffect::OpenWindow {
                slot_id: slot.into(),
            }],
        }
    }

    #[test]
    fn a_plugin_opens_its_window_slot_once() {
        let w = world(&[("stats", PluginStatus::Active, &["win"])]);
        let mut s = state(&w);
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.apply_plugin_response(Some("stats"), open_window_effect("win"), tx);
            s.apply_plugin_response(Some("stats"), open_window_effect("win"), tx);
        });
        assert_eq!(open_contents(&s), vec![plugin_window("stats", "win")]);
        let key = s.windows.registry.entries()[0].key.clone();
        assert_eq!(s.window_title(&key), "stats win");
    }

    #[test]
    fn a_plugin_only_opens_its_own_window_slots() {
        let w = world(&[("stats", PluginStatus::Active, &["win"])]);
        let mut s = state(&w);
        s.kernel.slots.register(
            "stats",
            &PluginSlotContribution {
                id: "inspector".into(),
                location: SlotLocation::InspectorTab,
                title: "Stats".into(),
            },
        );
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            // Another plugin's window, a slot that is not a window, a missing slot, and a
            // response with no plugin behind it.
            s.apply_plugin_response(Some("other"), open_window_effect("win"), tx);
            s.apply_plugin_response(Some("stats"), open_window_effect("inspector"), tx);
            s.apply_plugin_response(Some("stats"), open_window_effect("missing"), tx);
            s.apply_plugin_response(None, open_window_effect("win"), tx);
        });
        assert!(s.windows.registry.is_empty());
    }

    #[test]
    fn a_plugin_cannot_open_unbounded_windows() {
        let ids: Vec<String> = (0..20).map(|i| format!("w{i}")).collect();
        let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let w = world(&[("p", PluginStatus::Active, &id_refs)]);
        w.borrow_mut().ui_effects = ids
            .iter()
            .map(|id| PluginEffect::OpenWindow {
                slot_id: id.clone(),
            })
            .collect();
        let mut s = state(&w);
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.dispatch_plugin_ui_action("p", "w0", "click", None, tx);
        });
        assert_eq!(s.windows.registry.entries().len(), MAX_PLUGIN_WINDOWS);
        // Focusing one that is already open still works at the cap.
        assert!(s.open_plugin_window("p", "w0").is_some());
        assert_eq!(s.windows.registry.entries().len(), MAX_PLUGIN_WINDOWS);
    }

    #[test]
    fn plugin_windows_close_when_the_plugin_is_disabled_or_drops_the_slot() {
        let w = world(&[
            ("a", PluginStatus::Active, &["win"]),
            ("b", PluginStatus::Active, &["win", "other"]),
        ]);
        let mut s = state(&w);
        s.open_plugin_window("a", "win").unwrap();
        s.open_plugin_window("b", "win").unwrap();
        s.open_plugin_window("b", "other").unwrap();
        set_status(&w, "a", PluginStatus::Disabled);
        w.borrow_mut().plugins[1].2 = slots(&["win"]);
        s.plugins.reload_plugins(&mut s.kernel);
        s.sync_plugins_after_change();
        assert_eq!(open_contents(&s), vec![plugin_window("b", "win")]);
        assert!(s.windows.held_plugin.is_empty());
    }

    #[test]
    fn a_faulted_plugin_window_is_held_back_and_returns_after_a_reload() {
        let w = world(&[("p", PluginStatus::Active, &["win"])]);
        let mut s = state(&w);
        s.open_plugin_window("p", "win").unwrap();
        // The plugin traps while rendering: its slots stay registered, its status changes.
        set_status(&w, "p", PluginStatus::Faulted("trap".into()));
        s.sync_plugins_after_change();
        assert!(s.windows.registry.is_empty());
        assert_eq!(
            s.saved_windows_json().len(),
            1,
            "still saved with the vault"
        );
        set_status(&w, "p", PluginStatus::Active);
        s.plugins.reload_plugins(&mut s.kernel);
        s.sync_plugins_after_change();
        assert_eq!(open_contents(&s), vec![plugin_window("p", "win")]);
        assert!(
            s.windows.registry.entries()[0].open_inactive,
            "does not steal focus"
        );
    }

    #[test]
    fn windows_of_an_untrusted_plugin_wait_for_trust_across_vault_opens() {
        let a = vault();
        let b = vault();
        let w = world(&[("p", PluginStatus::Active, &["win"])]);
        let mut s = state(&w);
        s.open_vault_path(a.path().to_path_buf());
        s.open_plugin_window("p", "win").unwrap();
        assert_eq!(saved_count(&s, a.path()), 1);

        // Leave, and come back while the plugin can't load yet (vault not trusted, or the
        // plugin failing to load).
        s.open_vault_path(b.path().to_path_buf());
        set_status(&w, "p", PluginStatus::PendingTrust);
        s.open_vault_path(a.path().to_path_buf());
        assert!(s.windows.registry.is_empty());
        assert_eq!(saved_count(&s, a.path()), 1, "kept in the session");

        // Trusting the vault brings it back.
        set_status(&w, "p", PluginStatus::Active);
        s.plugins.reload_plugins(&mut s.kernel);
        s.sync_plugins_after_change();
        assert_eq!(open_contents(&s), vec![plugin_window("p", "win")]);
    }

    #[test]
    fn restoring_drops_windows_of_plugins_that_are_gone() {
        let w = world(&[("p", PluginStatus::Active, &["win"])]);
        let mut s = state(&w);
        let saved: Vec<_> = [plugin_window("p", "win"), plugin_window("removed", "win")]
            .into_iter()
            .map(|content| {
                serde_json::to_value(SavedWindow {
                    content,
                    placement: None,
                })
                .unwrap()
            })
            .collect();
        s.restore_vault_windows(&saved);
        assert_eq!(open_contents(&s), vec![plugin_window("p", "win")]);
        assert!(s.windows.held_plugin.is_empty());
        let saved = s.saved_windows_json();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0]["content"]["kind"], "plugin_slot");
    }

    #[test]
    fn opening_a_note_with_a_line_from_a_plugin_window_scrolls_in_the_main_window() {
        let dir = vault();
        let w = world(&[("p", PluginStatus::Active, &["win"])]);
        let mut s = state(&w);
        s.open_vault_path(dir.path().to_path_buf());
        let key = s.open_plugin_window("p", "win").unwrap();
        let resp = PluginResponse::CommandResult {
            message: None,
            effects: vec![PluginEffect::OpenNote {
                rel_path: "Welcome.md".into(),
                line: Some(1),
            }],
        };
        in_window(&mut s, &key, |s, tx| {
            s.apply_plugin_response(Some("p"), resp, tx)
        });
        assert_eq!(
            s.windows
                .pending_main_command
                .as_ref()
                .map(|(work, _)| work),
            Some(&crate::state::PendingMain::ScrollToLine(1))
        );
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.window_focus_changed(true, tx)
        });
        assert!(s.windows.pending_main_command.is_none());
    }

    #[test]
    fn a_response_full_of_refresh_requests_refreshes_slots_once() {
        let w = world(&[("p", PluginStatus::Active, &["win"])]);
        let mut s = state(&w);
        let resp = PluginResponse::CommandResult {
            message: None,
            effects: vec![PluginEffect::RefreshSlots; 1000],
        };
        let before = w.borrow().slot_refreshes;
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.apply_plugin_response(Some("p"), resp, tx)
        });
        assert_eq!(w.borrow().slot_refreshes - before, 1);
    }
}
