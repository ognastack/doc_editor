use std::path::PathBuf;

use doc_kernel::core_commands;
use rune::{Key, KeyEvent, Tx};

use crate::state::AppState;
use crate::state::terminal::TERMINAL_SCREEN_KEY;
use crate::windows::MAIN_WINDOW;

#[cfg(target_os = "macos")]
macro_rules! primary {
    ($k:literal) => {
        concat!("⌘", $k)
    };
    ($prefix:literal, $k:literal, $suffix:literal) => {
        concat!($prefix, "⌘", $k, $suffix)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! primary {
    ($k:literal) => {
        concat!("Ctrl+", $k)
    };
    ($prefix:literal, $k:literal, $suffix:literal) => {
        concat!($prefix, "Ctrl+", $k, $suffix)
    };
}

#[cfg(target_os = "macos")]
macro_rules! shift_primary {
    ($k:literal) => {
        concat!("⇧⌘", $k)
    };
    ($prefix:literal, $k:literal, $suffix:literal) => {
        concat!($prefix, "⇧⌘", $k, $suffix)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! shift_primary {
    ($k:literal) => {
        concat!("Ctrl+Shift+", $k)
    };
    ($prefix:literal, $k:literal, $suffix:literal) => {
        concat!($prefix, "Ctrl+Shift+", $k, $suffix)
    };
}

#[cfg(target_os = "macos")]
macro_rules! alt_primary {
    ($prefix:literal, $k:literal, $suffix:literal) => {
        concat!($prefix, "⌥⌘", $k, $suffix)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! alt_primary {
    ($prefix:literal, $k:literal, $suffix:literal) => {
        concat!($prefix, "Ctrl+Alt+", $k, $suffix)
    };
}

pub(crate) use {alt_primary, primary, shift_primary};

/// Whether a dialog or palette that owns the keyboard is open over the window.
fn app_overlay_open(s: &AppState) -> bool {
    s.plugin_manager_open
        || s.palette.is_some()
        || s.delete_confirm.is_some()
        || s.vault_change_confirm.is_some()
}

pub fn on_key_capture(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // A form dialog (New Vault, New Note) owns the keyboard while it is open: app shortcuts
    // would open other UI under it and take its field's focus. Escape closes it (New Vault
    // first: it is drawn on top); every other key goes to the dialog.
    if s.new_vault_dialog.is_some() || s.new_item_dialog.is_some() || s.clip_dialog.is_some() {
        if ev.key == Key::Escape && ev.mods.is_empty() {
            // The clip dialog is drawn above New Vault, so it closes first.
            if s.clip_dialog.is_some() {
                s.close_clip_dialog();
            } else if s.new_vault_dialog.is_some() {
                s.new_vault_dialog = None;
            } else {
                s.new_item_dialog = None;
            }
            return true;
        }
        return false;
    }
    if tx.focused() == Some(TERMINAL_SCREEN_KEY) && !app_overlay_open(s) {
        match &ev.key {
            Key::Command('`') if !ev.mods.shift && !ev.mods.alt => {
                s.execute_command(core_commands::TOGGLE_TERMINAL, tx);
                return true;
            }
            // Escape is the program's (vi, less, an agent's prompt).
            Key::Escape => return false,
            // Off macOS, Ctrl+letter is a control character for the program (Ctrl+E, Ctrl+P,
            // Ctrl+W…), and Ctrl+Shift+C/V copy and paste. Other Ctrl+Shift shortcuts stay
            // the app's. On macOS app shortcuts use Cmd, which a terminal leaves alone.
            Key::Command(c) if !cfg!(target_os = "macos") => {
                if !ev.mods.shift || matches!(c, 'c' | 'v') {
                    return false;
                }
            }
            _ => {}
        }
    }
    // A drawing window's Undo and Redo go over its strokes (it has no text to undo).
    if let Some(window) = tx.window_key().map(str::to_owned)
        && s.drawing_pads.contains_key(&window)
        && !app_overlay_open(s)
        && !ev.mods.alt
    {
        match ev.key {
            Key::Command('z') if !ev.mods.shift => {
                s.drawing_undo(&window);
                return true;
            }
            Key::Command('z' | 'Z' | 'y') => {
                s.drawing_redo(&window);
                return true;
            }
            _ => {}
        }
    }
    if ev.key == Key::Escape && ev.mods.is_empty() {
        if s.plugin_manager_open {
            s.plugin_manager_open = false;
            return true;
        }
        if s.palette.is_some() {
            s.close_palette();
            return true;
        }
        if s.new_item_dialog.is_some() {
            s.new_item_dialog = None;
            return true;
        }
        if s.new_vault_dialog.is_some() {
            s.new_vault_dialog = None;
            return true;
        }
        if s.delete_confirm.is_some() {
            s.delete_confirm = None;
            return true;
        }
        if s.vault_change_confirm.is_some() {
            s.vault_change_confirm = None;
            return true;
        }
        // The vault menu and the find bar are main-window UI: Escape in an extra window
        // leaves them alone.
        let in_main = tx.window_key().is_none_or(|k| k == MAIN_WINDOW);
        if in_main && s.vault_menu_open {
            s.vault_menu_open = false;
            return true;
        }
        if in_main && s.find_open {
            s.find_open = false;
            return true;
        }
        return false;
    }

    // Cmd+Space can arrive as `Key::Text(" ")`; `is_command` matches either form.
    if ev.is_command(' ') && ev.mods.shift && !ev.mods.alt {
        s.execute_command(core_commands::QUICK_CAPTURE, tx);
        return true;
    }

    match &ev.key {
        Key::Command('o') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::OPEN_QUICK_SWITCHER, tx);
            true
        }
        Key::Command('o') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::SWITCH_VAULT, tx);
            true
        }
        Key::Command('g') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::OPEN_VAULT_GRAPH, tx);
            true
        }
        Key::Command('l') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::CLIP_WEB_PAGE, tx);
            true
        }
        // Paste as Plain Text, in a note's editor only (fields and the terminal paste as
        // they do).
        Key::Command('v') if ev.mods.shift && !ev.mods.alt => {
            let window = tx
                .window_key()
                .filter(|k| *k != MAIN_WINDOW)
                .map(str::to_owned);
            match window {
                None if tx.focus_within("doc-editor") => s.paste_plain_text(tx),
                Some(w) if tx.focus_within(&format!("window-editor-{w}")) => {
                    s.in_window_editor(&w, |s| s.paste_plain_text(tx))
                }
                _ => return false,
            }
            true
        }
        Key::Command('p') if !ev.mods.alt => {
            s.execute_command(core_commands::OPEN_COMMAND_PALETTE, tx);
            true
        }
        Key::Command('f') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::FOCUS_VAULT_SEARCH, tx);
            true
        }
        Key::Command('f') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::OPEN_FIND, tx);
            true
        }
        Key::Command('h') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::OPEN_FIND_REPLACE, tx);
            true
        }
        Key::Command('n') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::NEW_NOTE, tx);
            true
        }
        Key::Command('n') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::NEW_NOTE_FROM_TEMPLATE, tx);
            true
        }
        Key::Command('d') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::OPEN_DAILY_NOTE, tx);
            true
        }
        Key::Command('w') if !ev.mods.shift && !ev.mods.alt => {
            // In an extra window Cmd/Ctrl+W closes the window.
            let extra_window = tx.window_key().is_some_and(|k| k != MAIN_WINDOW);
            if extra_window || s.kernel.buffers.tab_count() > 0 {
                s.execute_command(core_commands::CLOSE_ACTIVE_TAB, tx);
                true
            } else {
                false
            }
        }
        Key::Command('s') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::SAVE_ACTIVE_NOTE, tx);
            true
        }
        Key::Command('e') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::CYCLE_VIEW_MODE, tx);
            true
        }
        Key::Command('1') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::VIEW_EDITOR, tx);
            true
        }
        Key::Command('2') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::VIEW_SPLIT, tx);
            true
        }
        Key::Command('3') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::VIEW_PREVIEW, tx);
            true
        }
        Key::Command('`') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::TOGGLE_TERMINAL, tx);
            true
        }
        Key::Command('\\') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::TOGGLE_SIDEBAR, tx);
            true
        }
        Key::Command('b') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::TOGGLE_BACKLINKS, tx);
            true
        }
        Key::Command('a') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::TOGGLE_AGENT_PANEL, tx);
            true
        }
        Key::Command('t') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::TOGGLE_THEME, tx);
            true
        }
        _ => false,
    }
}

pub fn on_open_files(s: &mut AppState, paths: &[PathBuf], _tx: &mut Tx) {
    s.open_paths(paths);
}
