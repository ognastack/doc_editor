use doc_kernel::{QuickSwitchItem, core_commands};
use doc_markdown::editor_ops::Selection;
use doc_storage::config::{ApiAccess, AppearanceMode, ViewMode};
use rune::{TextEdit, Tx};

use super::windows::{CommandTarget, PendingMain, command_target, tx_window};
use super::{AppState, InspectorTab, NewItemKind, PaletteMode, SidebarMode};
use crate::windows::MAIN_WINDOW;

impl AppState {
    pub fn open_palette(&mut self, mode: PaletteMode, tx: &mut Tx) {
        self.palette.mode = Some(mode);
        self.palette.query = TextEdit::new("");
        self.palette.query.focused = true;
        self.palette.selected = 0;
        tx.focus("palette-input", false);
    }

    pub fn close_palette(&mut self) {
        self.palette.mode = None;
        self.palette.embed_target = None;
        self.palette.embed_outline.replace(None);
        self.look.picker_highlight = None;
        self.dialogs.sources.replace(None);
        self.palette.selected = 0;
    }

    pub fn quick_switcher_items(&self) -> Vec<QuickSwitchItem> {
        self.kernel.quick_switch(&self.palette.query.text)
    }

    /// Run a command in the window whose `Tx` this is.
    ///
    /// In an extra window the window's content may handle the command itself; otherwise it
    /// runs here if it only changes app state, or is handed to the main window (which is
    /// focused, then runs it) if it needs the main window's UI.
    pub fn execute_command(&mut self, command_id: &str, tx: &mut Tx) {
        let window = tx_window(tx).to_owned();
        if window != MAIN_WINDOW {
            if self.window_command(&window, command_id, tx) {
                return;
            }
            // Formatting acts on the editor of the window it's run in; a window without one
            // (quick capture, a plugin's, a file viewer) mustn't send it to the main window.
            if super::formatting::is_format_command(command_id) {
                return;
            }
            // Plugin commands run where they were asked for: their effects (inserting text,
            // opening a note or a plugin window) already reach the right window.
            if command_target(command_id) == CommandTarget::MainWindow
                && self.command_plugin(command_id).is_none()
            {
                self.run_in_main_window(PendingMain::Command(command_id.to_owned()), tx);
                return;
            }
        }
        self.run_command(command_id, tx);
    }

    fn run_command(&mut self, command_id: &str, tx: &mut Tx) {
        if self.files.main.is_some() {
            match command_id {
                // A shown file sits in place of the editor: closing closes it, not the note
                // behind it.
                core_commands::CLOSE_ACTIVE_TAB => {
                    self.close_main_file();
                    return;
                }
                // These act on the editor: bring it back first, so their effect is seen.
                core_commands::OPEN_FIND
                | core_commands::OPEN_FIND_REPLACE
                | core_commands::CYCLE_VIEW_MODE
                | core_commands::VIEW_EDITOR
                | core_commands::VIEW_SPLIT
                | core_commands::VIEW_PREVIEW
                | core_commands::CITE_SOURCE
                | core_commands::CITE_SOURCE_FOOTNOTE
                | core_commands::COPY_BLOCK_LINK
                | core_commands::PASTE_AS_CLIPPING
                | core_commands::PASTE_PLAIN_TEXT
                | core_commands::RELOAD_ACTIVE_FROM_DISK
                | core_commands::OVERWRITE_ACTIVE_TO_DISK => self.close_main_file(),
                id if super::formatting::is_format_command(id) => self.close_main_file(),
                _ => {}
            }
        }
        match command_id {
            core_commands::OPEN_VAULT => {
                let options = rune::FileDialogOptions {
                    title: "Open Vault Folder".into(),
                    ..Default::default()
                };
                self.vault_menu_open = false;
                tx.open_folder(options, |s: &mut AppState, result, _| match result {
                    Ok(Some(path)) => s.request_open_vault(path),
                    Ok(None) => {}
                    Err(e) => s.set_status(format!("Folder dialog error: {e}")),
                });
            }
            core_commands::NEW_VAULT => {
                self.open_new_vault_dialog();
                tx.focus(crate::views::new_vault::NAME_INPUT_KEY, false);
            }
            core_commands::SWITCH_VAULT => {
                self.vault_menu_open = false;
                self.refresh_recent_vaults();
                self.open_palette(PaletteMode::VaultSwitcher, tx);
                // The open vault is listed first; start on the next one so Enter switches.
                if self.recent_vaults.len() > 1
                    && self
                        .recent_vaults
                        .first()
                        .is_some_and(|r| self.is_current_vault(r))
                {
                    self.palette.selected = 1;
                }
            }
            core_commands::CLOSE_VAULT => self.request_close_vault(),
            core_commands::OPEN_NOTE_WINDOW => self.open_active_note_window(),
            core_commands::NEW_NOTE => {
                if self.has_vault() {
                    self.open_new_item_dialog(NewItemKind::Note, None);
                    tx.focus("new-item-input", false);
                }
            }
            core_commands::NEW_NOTE_FROM_TEMPLATE => self.open_template_picker(None, tx),
            core_commands::OPEN_DAILY_NOTE => self.open_daily_note(),
            core_commands::QUICK_CAPTURE => self.open_quick_capture(),
            core_commands::OPEN_APPEARANCE => self.open_appearance(),
            core_commands::SELECT_THEME => self.open_theme_picker(tx),
            core_commands::RESET_APPEARANCE => self.reset_appearance(),
            core_commands::MODE_LIGHT => self.set_appearance_mode(AppearanceMode::Light),
            core_commands::MODE_DARK => self.set_appearance_mode(AppearanceMode::Dark),
            core_commands::MODE_SYSTEM => self.set_appearance_mode(AppearanceMode::System),
            core_commands::RELOAD_THEMES => self.reload_themes(),
            core_commands::OPEN_THEMES_FOLDER => self.open_theme_folder(false, tx),
            core_commands::DUPLICATE_THEME => {
                if let Err(e) = self.duplicate_current_theme() {
                    self.set_status(e);
                }
            }
            core_commands::OPEN_VAULT_GRAPH => self.open_vault_graph(),
            core_commands::CLIP_WEB_PAGE => self.open_clip_dialog(tx),
            core_commands::PASTE_AS_CLIPPING => self.paste_as_clipping(tx),
            core_commands::PASTE_PLAIN_TEXT => self.paste_plain_text(tx),
            core_commands::CITE_SOURCE => self.open_source_picker(tx),
            core_commands::CITE_SOURCE_FOOTNOTE => self.open_source_footnote_picker(tx),
            core_commands::NEW_FOLDER => {
                if self.has_vault() {
                    self.open_new_item_dialog(NewItemKind::Folder, None);
                    tx.focus("new-item-input", false);
                }
            }
            core_commands::CLOSE_ACTIVE_TAB => {
                if let Some(id) = self.active_buffer().map(|b| b.id.clone()) {
                    self.close_tab(&id);
                }
            }
            core_commands::SAVE_ACTIVE_NOTE => self.save_active_note(),
            core_commands::OVERWRITE_ACTIVE_TO_DISK => self.force_save_active(),
            core_commands::RELOAD_ACTIVE_FROM_DISK => {
                self.reload_active_from_disk();
            }
            core_commands::CYCLE_VIEW_MODE => {
                self.kernel.config.view_mode = self.kernel.config.view_mode.cycle();
                self.persist_config();
            }
            core_commands::VIEW_EDITOR => {
                self.kernel.config.view_mode = ViewMode::Editor;
                self.persist_config();
            }
            core_commands::VIEW_SPLIT => {
                self.kernel.config.view_mode = ViewMode::Split;
                self.persist_config();
            }
            core_commands::VIEW_PREVIEW => {
                self.kernel.config.view_mode = ViewMode::Preview;
                self.persist_config();
            }
            core_commands::TOGGLE_SIDEBAR => {
                self.layout.sidebar_open = !self.layout.sidebar_open;
                self.save_current_session();
            }
            core_commands::TOGGLE_AGENT_PANEL => {
                if self.layout.backlinks_open && self.layout.inspector_tab == InspectorTab::Agent {
                    self.layout.backlinks_open = false;
                    self.save_current_session();
                } else {
                    self.open_agent_panel();
                    tx.focus("agent-input", false);
                }
            }
            core_commands::STOP_AGENT => self.agent_stop(),
            core_commands::TOGGLE_TERMINAL => self.toggle_terminal(tx),
            core_commands::NEW_TERMINAL if !self.has_vault() => {
                self.set_status("Open a vault to use the terminal");
            }
            core_commands::NEW_TERMINAL => {
                self.new_terminal();
                tx.focus(super::terminal::TERMINAL_SCREEN_KEY, false);
            }
            core_commands::CLOSE_TERMINAL => self.close_active_terminal(),
            core_commands::NEW_AGENT_CONVERSATION => {
                self.agent_reset();
                self.open_agent_panel();
            }
            core_commands::AGENT_SETTINGS if !self.has_vault() => {
                self.set_status("Open a vault to change what agents can do in it");
            }
            core_commands::AGENT_SETTINGS => self.open_agent_settings(),
            core_commands::AGENT_ACTIVITY => self.open_agent_activity(),
            core_commands::AGENT_REVIEW => self.open_review_window(None),
            core_commands::AGENT_ACCESS_OFF => self.set_api_access(ApiAccess::Off),
            core_commands::AGENT_ACCESS_READ_ONLY => self.set_api_access(ApiAccess::ReadOnly),
            core_commands::AGENT_ACCESS_READ_WRITE => self.set_api_access(ApiAccess::ReadWrite),
            core_commands::SHOW_OUTLINE => self.show_outline(),
            core_commands::SHOW_TAGS => self.show_tags_panel(tx),
            core_commands::TOGGLE_BACKLINKS => {
                self.layout.backlinks_open = !self.layout.backlinks_open;
                self.save_current_session();
            }
            core_commands::FOCUS_VAULT_SEARCH => {
                self.layout.sidebar_open = true;
                self.layout.sidebar_mode = SidebarMode::Search;
                self.vault_search.query.focused = true;
                tx.focus("vault-search-input", false);
                self.save_current_session();
            }
            core_commands::OPEN_QUICK_SWITCHER => {
                if self.has_vault() {
                    self.open_palette(PaletteMode::QuickSwitcher, tx);
                }
            }
            core_commands::OPEN_COMMAND_PALETTE => {
                self.open_palette(PaletteMode::CommandPalette, tx);
            }
            core_commands::OPEN_FIND => {
                self.find.open = true;
                self.find.replace_open = false;
                if let Some(view) = self.active_tab_view() {
                    let sel = Selection {
                        start: view.edit.anchor,
                        end: view.edit.focus,
                    }
                    .normalized(&view.edit.text);
                    if !sel.is_empty() && !view.edit.text[sel.start..sel.end].contains('\n') {
                        self.find.query = TextEdit::new(&view.edit.text[sel.start..sel.end]);
                    }
                }
                self.find.query.focused = true;
                self.recompute_find_matches();
                tx.focus("find-query-input", false);
            }
            core_commands::OPEN_FIND_REPLACE => {
                self.find.open = true;
                self.find.replace_open = true;
                self.find.query.focused = true;
                self.recompute_find_matches();
                tx.focus("find-query-input", false);
            }
            core_commands::TOGGLE_THEME => {
                self.cycle_appearance_mode();
            }
            core_commands::INSERT_EMBED => self.open_embed_picker(tx),
            core_commands::COPY_BLOCK_LINK => self.copy_block_link(tx),
            id if super::formatting::is_format_command(id) => {
                self.run_format_command(id);
            }
            core_commands::OPEN_PLUGIN_MANAGER => {
                self.plugin_manager_open = true;
            }
            core_commands::RELOAD_PLUGINS => {
                self.plugins.reload_plugins(&mut self.kernel);
                self.refresh_all_previews();
                self.sync_plugins_after_change();
                self.set_status("Reloaded plugins");
            }
            core_commands::TRUST_VAULT_PLUGINS => {
                self.set_current_vault_trusted(true);
            }
            core_commands::REVOKE_VAULT_TRUST => {
                self.set_current_vault_trusted(false);
            }
            other => {
                let owner = self.command_plugin(other);
                if let Some(resp) = self.plugins.execute_command(other, &mut self.kernel) {
                    self.apply_plugin_response(owner.as_deref(), resp, tx);
                }
            }
        }
    }
}

/// The command palette and its other modes (quick switcher, template picker...), while open.
pub struct PaletteState {
    pub mode: Option<PaletteMode>,
    pub query: TextEdit,
    pub selected: usize,
    /// The embed picker's note window, when it inserts into one (`None`: the main window).
    pub embed_target: Option<String>,
    /// The headings and blocks the embed picker last listed (see `state::embed_picker`).
    pub embed_outline: std::cell::RefCell<Option<super::embed_picker::EmbedOutline>>,
}

impl Default for PaletteState {
    fn default() -> Self {
        Self {
            mode: None,
            query: TextEdit::new(""),
            selected: 0,
            embed_target: None,
            embed_outline: Default::default(),
        }
    }
}
