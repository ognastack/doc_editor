use std::path::{Path, PathBuf};

use doc_kernel::CommandOwner;
use doc_markdown::{PreparedDocument, prepare_document_transformed};
use doc_plugin_api::{PluginEffect, PluginResponse, SlotLocation};
use doc_storage::normalize_slash_path;
use rune::Tx;

use super::windows::tx_window;
use super::{AppState, NoteJump};
use crate::windows::{MAIN_WINDOW, WindowContent};

impl AppState {
    pub fn sync_plugins_after_change(&mut self) {
        self.plugins.dispatch_events(&mut self.kernel);
        self.plugins.refresh_slots(&mut self.kernel);
        self.close_plugin_windows_without_slot();
    }

    /// Whether `plugin_id` currently provides `slot_id` as a window slot. Only plugins with
    /// the `ui:slot` capability get their slots registered, so this is also the permission
    /// check for opening one.
    pub(crate) fn plugin_window_slot_exists(&self, plugin_id: &str, slot_id: &str) -> bool {
        self.kernel
            .slots
            .find(plugin_id, slot_id)
            .is_some_and(|slot| slot.location == SlotLocation::Window)
    }

    /// Open (or focus) the window for one of `plugin_id`'s window slots. Returns its key, or
    /// `None` (with a status message) if the plugin provides no such slot.
    pub fn open_plugin_window(&mut self, plugin_id: &str, slot_id: &str) -> Option<String> {
        if !self.plugin_window_slot_exists(plugin_id, slot_id) {
            self.set_status(format!(
                "Plugin {plugin_id} has no window slot named {slot_id}"
            ));
            return None;
        }
        Some(self.open_window(WindowContent::PluginSlot {
            plugin_id: plugin_id.to_owned(),
            slot_id: slot_id.to_owned(),
        }))
    }

    /// Close plugin windows whose slot is gone: the plugin was disabled, removed, reloaded
    /// without it, or its vault lost trust. Cheap enough to run on every plugin change.
    pub(crate) fn close_plugin_windows_without_slot(&mut self) {
        let orphans: Vec<String> = self
            .windows
            .entries()
            .iter()
            .filter(|entry| match &entry.content {
                WindowContent::PluginSlot { plugin_id, slot_id } => {
                    !self.plugin_window_slot_exists(plugin_id, slot_id)
                }
                _ => false,
            })
            .map(|entry| entry.key.clone())
            .collect();
        for key in orphans {
            self.close_window(&key);
        }
    }

    /// Debounced, non-blocking plugin sync used on the hot typing path.
    /// Falls back to synchronous sync when running with a synchronous test/headless runtime.
    pub fn schedule_plugins_after_edit(&mut self) {
        if !self.plugins.schedule_background_sync(&mut self.kernel) {
            self.sync_plugins_after_change();
        }
    }

    pub fn prepare_document_for(&mut self, rel_path: &Path, content: &str) -> PreparedDocument {
        let slash = normalize_slash_path(rel_path);
        let transformed = self
            .plugins
            .transform_markdown(&slash, content, &self.kernel);
        let root_buf = self
            .kernel
            .vault_root()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let note_dir = rel_path
            .parent()
            .map(|p| root_buf.join(p))
            .unwrap_or_else(|| root_buf.clone());

        let kernel_ref = &self.kernel;
        let plugins_mut = &mut *self.plugins;
        prepare_document_transformed(
            content,
            &transformed,
            &note_dir,
            &root_buf,
            |target| kernel_ref.index.resolve_wikilink(target),
            |block| plugins_mut.render_block(block, &slash, kernel_ref),
        )
    }

    /// Re-run the Markdown preparation pipeline for buffer `idx` by borrowing its content
    /// directly via disjoint field borrows (`&self.kernel` + `&mut self.plugins`) with zero
    /// extra document text clones.
    pub fn prepare_buffer_at(&mut self, idx: usize) {
        let Some(prepared) = ({
            let kernel_ref = &self.kernel;
            let plugins_mut = &mut *self.plugins;
            kernel_ref.buffers.buffers.get(idx).map(|buf| {
                let slash = &buf.id;
                let transformed = plugins_mut.transform_markdown(slash, &buf.content, kernel_ref);
                let root_buf = kernel_ref
                    .vault_root()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                let note_dir = buf
                    .rel_path
                    .parent()
                    .map(|p| root_buf.join(p))
                    .unwrap_or_else(|| root_buf.clone());

                prepare_document_transformed(
                    &buf.content,
                    &transformed,
                    &note_dir,
                    &root_buf,
                    |target| kernel_ref.index.resolve_wikilink(target),
                    |block| plugins_mut.render_block(block, slash, kernel_ref),
                )
            })
        }) else {
            return;
        };
        if let Some(buf) = self.kernel.buffers.buffers.get_mut(idx) {
            buf.prepared = prepared;
        }
    }

    pub fn dispatch_plugin_ui_action(
        &mut self,
        plugin_id: &str,
        slot_id: &str,
        action_id: &str,
        payload: Option<String>,
        tx: &mut Tx,
    ) {
        if let Some(resp) =
            self.plugins
                .handle_ui_action(plugin_id, slot_id, action_id, payload, &mut self.kernel)
        {
            self.apply_plugin_response(Some(plugin_id), resp, tx);
        }
    }

    /// The plugin that owns command `command_id`, if a plugin does.
    pub(super) fn command_plugin(&self, command_id: &str) -> Option<String> {
        match &self.kernel.commands.get(command_id)?.owner {
            CommandOwner::Plugin(id) => Some(id.clone()),
            CommandOwner::Core => None,
        }
    }

    pub fn toggle_plugin_enabled(&mut self, plugin_id: &str, enabled: bool) {
        self.plugins
            .set_plugin_enabled(plugin_id, enabled, &mut self.kernel);
        self.refresh_all_previews();
        self.sync_plugins_after_change();
        self.persist_config();
    }

    pub fn set_current_vault_trusted(&mut self, trusted: bool) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.kernel.config.set_vault_trusted(&root, trusted);
        self.plugins.reload_plugins(&mut self.kernel);
        self.refresh_all_previews();
        self.sync_plugins_after_change();
        self.persist_config();
        self.set_status(if trusted {
            "Trusted vault plugins"
        } else {
            "Vault plugins restricted"
        });
    }

    pub fn is_current_vault_trusted(&self) -> bool {
        self.kernel
            .vault_root()
            .map(|r| self.kernel.config.is_vault_trusted(r))
            .unwrap_or(false)
    }

    /// Apply what a plugin asked for. `plugin_id` is the plugin that answered; effects that
    /// act on a plugin's own contributions (`OpenWindow`) are ignored without it.
    pub(super) fn apply_plugin_response(
        &mut self,
        plugin_id: Option<&str>,
        resp: PluginResponse,
        tx: &mut Tx,
    ) {
        match resp {
            PluginResponse::CommandResult { message, effects } => {
                if let Some(msg) = message {
                    self.set_status(msg);
                }
                for effect in effects {
                    match effect {
                        PluginEffect::OpenNote { rel_path, line } => {
                            let jump = line.map(NoteJump::Line);
                            if tx_window(tx) == MAIN_WINDOW {
                                self.open_note_and_scroll(Path::new(&rel_path), jump, tx);
                            } else {
                                // From a plugin window: notes open in the main window's
                                // editor. Scrolling needs the main window's own Tx, so the
                                // note opens at its saved position.
                                self.open_note(Path::new(&rel_path), jump);
                                tx.focus_window(MAIN_WINDOW);
                            }
                        }
                        PluginEffect::InsertText { text } => {
                            self.insert_text_in_active(&text);
                        }
                        PluginEffect::Notify { message } => {
                            self.set_status(message);
                        }
                        PluginEffect::RefreshSlots => {
                            self.plugins.refresh_slots(&mut self.kernel);
                        }
                        PluginEffect::OpenWindow { slot_id } => match plugin_id {
                            Some(pid) => {
                                self.open_plugin_window(pid, &slot_id);
                            }
                            None => {
                                self.set_status("Plugin error: window request without a plugin")
                            }
                        },
                    }
                }
            }
            PluginResponse::Error { message } => {
                self.set_status(format!("Plugin error: {message}"));
            }
            _ => {}
        }
        // Sync active buffer if a plugin host call mutated it
        if let Some(buf) = self.active_buffer() {
            let id = buf.id.clone();
            let content = buf.content.clone();
            if let Some(view) = self.tab_views.get_mut(&id)
                && view.edit.text != content
            {
                view.edit.replace_text_recorded(&content);
            }
        }
        self.plugins.refresh_slots(&mut self.kernel);
        // A command may have changed the plugin's registrations.
        self.close_plugin_windows_without_slot();
    }
}

#[cfg(test)]
mod window_tests {
    use doc_plugin_api::PluginSlotContribution;
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, el};

    use super::*;
    use crate::windows::SavedWindow;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn register(s: &mut AppState, plugin: &str, slot: &str, location: SlotLocation) {
        s.kernel.slots.register(
            plugin,
            &PluginSlotContribution {
                id: slot.into(),
                location,
                title: "Reading Stats".into(),
            },
        );
    }

    fn plugin_window(plugin: &str, slot: &str) -> WindowContent {
        WindowContent::PluginSlot {
            plugin_id: plugin.into(),
            slot_id: slot.into(),
        }
    }

    fn open_window_effect(slot: &str) -> PluginResponse {
        PluginResponse::CommandResult {
            message: None,
            effects: vec![PluginEffect::OpenWindow {
                slot_id: slot.into(),
            }],
        }
    }

    /// Run `f` as a handler in window `key`.
    fn in_window(s: &mut AppState, key: &str, f: impl FnOnce(&mut AppState, &mut Tx)) {
        let taken = std::mem::replace(s, state());
        let mut rt = Runtime::new(taken, |_, _| el(), (200.0, 100.0), Env::default());
        rt.set_window_key(Some(key));
        rt.update(f);
        *s = rt.state;
    }

    #[test]
    fn a_plugin_opens_its_window_slot_once() {
        let mut s = state();
        register(&mut s, "stats", "stats-window", SlotLocation::Window);
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            s.apply_plugin_response(Some("stats"), open_window_effect("stats-window"), tx);
            s.apply_plugin_response(Some("stats"), open_window_effect("stats-window"), tx);
        });
        let entries = s.windows.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].content, plugin_window("stats", "stats-window"));
        assert_eq!(s.window_title(&entries[0].key), "Reading Stats");
    }

    #[test]
    fn a_plugin_only_opens_its_own_window_slots() {
        let mut s = state();
        register(&mut s, "stats", "stats-window", SlotLocation::Window);
        register(
            &mut s,
            "stats",
            "stats-inspector",
            SlotLocation::InspectorTab,
        );
        in_window(&mut s, MAIN_WINDOW, |s, tx| {
            // Another plugin's window, a slot that is not a window, a missing slot, and a
            // response with no plugin behind it.
            s.apply_plugin_response(Some("other"), open_window_effect("stats-window"), tx);
            s.apply_plugin_response(Some("stats"), open_window_effect("stats-inspector"), tx);
            s.apply_plugin_response(Some("stats"), open_window_effect("missing"), tx);
            s.apply_plugin_response(None, open_window_effect("stats-window"), tx);
        });
        assert!(s.windows.is_empty());
    }

    #[test]
    fn plugin_windows_close_when_their_slot_goes() {
        let mut s = state();
        register(&mut s, "stats", "stats-window", SlotLocation::Window);
        register(&mut s, "other", "other-window", SlotLocation::Window);
        s.open_plugin_window("stats", "stats-window").unwrap();
        s.open_plugin_window("other", "other-window").unwrap();
        // "stats" is disabled or reloaded without its slot.
        s.kernel.slots.clear();
        register(&mut s, "other", "other-window", SlotLocation::Window);
        s.sync_plugins_after_change();
        let left: Vec<_> = s.windows.entries().iter().map(|e| &e.content).collect();
        assert_eq!(left, vec![&plugin_window("other", "other-window")]);
    }

    #[test]
    fn restoring_skips_windows_of_plugins_that_are_gone() {
        let mut s = state();
        register(&mut s, "stats", "stats-window", SlotLocation::Window);
        let saved: Vec<_> = [
            plugin_window("stats", "stats-window"),
            plugin_window("removed", "its-window"),
        ]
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
        let restored: Vec<_> = s.windows.entries().iter().map(|e| &e.content).collect();
        assert_eq!(restored, vec![&plugin_window("stats", "stats-window")]);
    }

    #[test]
    fn plugin_windows_are_saved_with_the_vault() {
        let mut s = state();
        register(&mut s, "stats", "stats-window", SlotLocation::Window);
        s.open_plugin_window("stats", "stats-window").unwrap();
        let saved = s.saved_windows_json();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0]["content"]["kind"], "plugin_slot");
        assert_eq!(saved[0]["content"]["plugin_id"], "stats");
    }
}
