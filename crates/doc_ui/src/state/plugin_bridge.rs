use std::path::{Path, PathBuf};

use doc_kernel::CommandOwner;
use doc_markdown::{PreparedDocument, prepare_document_transformed};
use doc_plugin_api::{PluginEffect, PluginResponse};
use doc_storage::normalize_slash_path;
use rune::Tx;

use super::windows::{PendingMain, tx_window};
use super::{AppState, NoteJump};
use crate::windows::MAIN_WINDOW;

impl AppState {
    pub fn sync_plugins_after_change(&mut self) {
        self.plugins.dispatch_events(&mut self.kernel);
        self.plugins.refresh_slots(&mut self.kernel);
        self.sync_plugin_windows();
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
        // The action may have faulted the plugin (with or without a
        // response): its status changed, so windows it owned must close.
        self.sync_plugin_windows();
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
                                // From another window: the note opens in the main window's
                                // editor. Scrolling needs the main window's own Tx, so the
                                // jump runs there once it has focus.
                                // If the note did not open, there is nothing to scroll.
                                let opened = self.open_note(Path::new(&rel_path), jump);
                                match line {
                                    Some(line) if opened => {
                                        self.run_in_main_window(PendingMain::ScrollToLine(line), tx)
                                    }
                                    _ => tx.focus_window(MAIN_WINDOW),
                                }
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
        // A command may have changed the plugin's registrations, or faulted it.
        self.sync_plugin_windows();
    }
}
