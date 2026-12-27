//! Native menu entries: notes from templates, today's note and vaults in the File menu (New
//! Vault…, Open Vault…, Switch Vault…, Open Recent ▸, Close Vault) and the open windows in
//! the Window menu.
//!
//! The menu is rebuilt from `poll` whenever the recent-vault list, the open vault or the
//! open windows change.
//! Noticing a change only compares lists in memory; folders are checked on disk (to hide
//! vaults that are gone) only while rebuilding, so a vault on an offline share cannot stall
//! every frame.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use doc_kernel::core_commands;
use doc_ui::AppState;
use doc_ui::MAIN_WINDOW;
use rune::{AppHandle, MenuItem, Shortcut, Tx};

/// Most recent vaults listed under File ▸ Open Recent.
const MENU_RECENT_VAULTS: usize = 10;

static HANDLE: OnceLock<AppHandle<AppState>> = OnceLock::new();
/// What the installed menu was built from; rebuild when it changes.
static INSTALLED: Mutex<Option<MenuInputs>> = Mutex::new(None);

/// The menu's inputs as stored in config: comparing them never touches the disk.
#[derive(Clone, PartialEq, Eq)]
struct MenuInputs {
    recent: Vec<PathBuf>,
    open_vault: Option<PathBuf>,
    /// Extra windows as (key, title).
    windows: Vec<(String, String)>,
}

impl MenuInputs {
    fn from_state(s: &AppState) -> Self {
        Self {
            recent: s.kernel.config.recent_vaults.clone(),
            open_vault: s.kernel.vault_root().map(PathBuf::from),
            // macOS lists windows in its Window menu itself (see `window_items`); skipping them
            // there keeps a title change from rebuilding the whole menu.
            windows: if cfg!(target_os = "macos") {
                Vec::new()
            } else {
                s.windows
                    .registry
                    .entries()
                    .iter()
                    .map(|e| (e.key.clone(), s.window_title(&e.key)))
                    .collect()
            },
        }
    }
}

/// Remember the app's handle; call before `App::run`.
pub fn install(handle: AppHandle<AppState>) {
    let _ = HANDLE.set(handle);
}

/// Rebuild the native menu if what it shows has changed. Cheap when nothing changed.
pub fn sync(s: &AppState) {
    let Some(handle) = HANDLE.get() else {
        return;
    };
    let inputs = MenuInputs::from_state(s);
    let Ok(mut installed) = INSTALLED.lock() else {
        return;
    };
    if installed.as_ref() == Some(&inputs) {
        return;
    }
    // Platforms without a native menu bar (for example Linux without a global menu host)
    // answer Unsupported; the in-window switcher covers them, so there is nothing to report.
    if let Err(e) = handle.set_menu(menu_items(&inputs)) {
        eprintln!("doc-editor: native menu not updated: {e:?}");
    }
    for e in handle.take_menu_errors() {
        eprintln!("doc-editor: native menu: {e:?}");
    }
    // Recorded even on failure: retrying the same inputs every frame would fail the same way.
    *installed = Some(inputs);
}

/// Menu titles for recent vaults: the folder name, plus its parent folder when two recent
/// vaults share a name (two `notes` folders).
fn recent_titles(roots: &[PathBuf]) -> Vec<String> {
    let name = |root: &PathBuf| {
        root.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| root.display().to_string())
    };
    let names: Vec<String> = roots.iter().map(name).collect();
    roots
        .iter()
        .zip(&names)
        .map(|(root, n)| {
            let shared = names.iter().filter(|m| *m == n).count() > 1;
            match root.parent().and_then(|p| p.file_name()) {
                Some(parent) if shared => format!("{n} — {}", parent.to_string_lossy()),
                _ => n.clone(),
            }
        })
        .collect()
}

fn menu_items(inputs: &MenuInputs) -> Vec<MenuItem<AppState>> {
    let existing: Vec<PathBuf> = inputs
        .recent
        .iter()
        .filter(|p| p.is_dir())
        .take(MENU_RECENT_VAULTS)
        .cloned()
        .collect();
    let titles = recent_titles(&existing);
    let recent: Vec<MenuItem<AppState>> = existing
        .into_iter()
        .zip(titles)
        .enumerate()
        .map(|(idx, (root, title))| {
            let is_open = inputs.open_vault.as_ref() == Some(&root);
            let item = MenuItem::with_action(title, move |s: &mut AppState, _| {
                s.request_open_vault(root.clone())
            })
            .id(format!("vault-recent-{idx}"));
            if is_open { item.checked(true) } else { item }
        })
        .collect();
    let has_recent = !recent.is_empty();
    let recent = if has_recent {
        recent
    } else {
        vec![
            MenuItem::new("No Recent Vaults", |_: &mut AppState, _| {})
                .id("vault-recent-none")
                .enabled(false),
        ]
    };

    let mut switch = MenuItem::new("Switch Vault…", |s: &mut AppState, tx| {
        s.execute_command(core_commands::SWITCH_VAULT, tx)
    })
    .id("vault-switch")
    // The window's own shortcut handling runs Cmd/Ctrl+Shift+O; the menu only shows it.
    .keys_first();
    if let Ok(shortcut) = "mod+shift+o".parse::<Shortcut>() {
        switch = switch.key_equivalent(shortcut);
    }

    let mut clip = MenuItem::new("Clip Web Page…", |s: &mut AppState, tx| {
        tx.focus_window(MAIN_WINDOW);
        s.execute_command(core_commands::CLIP_WEB_PAGE, tx)
    })
    .id("clip-web-page")
    .enabled(inputs.open_vault.is_some())
    .keys_first();
    if let Ok(shortcut) = "mod+shift+l".parse::<Shortcut>() {
        clip = clip.key_equivalent(shortcut);
    }

    let mut terminal = MenuItem::new("Terminal", |s: &mut AppState, tx| {
        tx.focus_window(MAIN_WINDOW);
        s.execute_command(core_commands::TOGGLE_TERMINAL, tx)
    })
    .id("terminal-toggle")
    // The window's own shortcut handling runs Cmd/Ctrl+`; the menu only shows it.
    .keys_first();
    if let Ok(shortcut) = "mod+`".parse::<Shortcut>() {
        terminal = terminal.key_equivalent(shortcut);
    }

    // The app menu on macOS (beside Settings, where it is looked for); View elsewhere.
    let mut appearance = MenuItem::new("Appearance…", |s: &mut AppState, tx| {
        s.execute_command(core_commands::OPEN_APPEARANCE, tx)
    })
    .id("appearance-open")
    // The window's own shortcut handling runs Cmd/Ctrl+,; the menu only shows it.
    .keys_first();
    if let Ok(shortcut) = "mod+,".parse::<Shortcut>() {
        appearance = appearance.key_equivalent(shortcut);
    }
    let mut reset = MenuItem::new("Reset Appearance to Classic", |s: &mut AppState, tx| {
        s.execute_command(core_commands::RESET_APPEARANCE, tx)
    })
    .id("appearance-reset")
    .keys_first();
    if let Ok(shortcut) = "mod+alt+0".parse::<Shortcut>() {
        reset = reset.key_equivalent(shortcut);
    }
    let (appearance, reset) = if cfg!(target_os = "macos") {
        (appearance, reset)
    } else {
        (appearance.menu("View"), reset.menu("View"))
    };

    let mut items = vec![
        appearance,
        reset,
        terminal.menu("View"),
        MenuItem::new("New Terminal", |s: &mut AppState, tx| {
            tx.focus_window(MAIN_WINDOW);
            s.execute_command(core_commands::NEW_TERMINAL, tx)
        })
        .id("terminal-new")
        .menu("View"),
        MenuItem::new("New Note from Template…", |s: &mut AppState, tx| {
            tx.focus_window(MAIN_WINDOW);
            s.execute_command(core_commands::NEW_NOTE_FROM_TEMPLATE, tx)
        })
        .id("note-from-template")
        .enabled(inputs.open_vault.is_some())
        .menu("File"),
        MenuItem::new("Open Today's Note", |s: &mut AppState, tx| {
            tx.focus_window(MAIN_WINDOW);
            s.execute_command(core_commands::OPEN_DAILY_NOTE, tx)
        })
        .id("daily-note")
        .enabled(inputs.open_vault.is_some())
        .menu("File"),
        MenuItem::separator().menu("File"),
        clip.menu("File"),
        MenuItem::new("Paste as Clipping", |s: &mut AppState, tx| {
            tx.focus_window(MAIN_WINDOW);
            s.execute_command(core_commands::PASTE_AS_CLIPPING, tx)
        })
        .id("paste-clipping")
        .enabled(inputs.open_vault.is_some())
        .menu("File"),
        MenuItem::new("Cite Source…", |s: &mut AppState, tx| {
            tx.focus_window(MAIN_WINDOW);
            s.execute_command(core_commands::CITE_SOURCE, tx)
        })
        .id("cite-source")
        .enabled(inputs.open_vault.is_some())
        .menu("Edit"),
        MenuItem::separator().menu("File"),
        MenuItem::new("New Vault…", |s: &mut AppState, tx| {
            s.execute_command(core_commands::NEW_VAULT, tx)
        })
        .id("vault-new")
        .menu("File"),
        MenuItem::new("Open Vault…", |s: &mut AppState, tx| {
            // Menu actions get the main window's Tx, so the folder dialog attaches to the
            // main window: bring it forward, or the dialog may open behind an extra window.
            tx.focus_window(MAIN_WINDOW);
            s.execute_command(core_commands::OPEN_VAULT, tx)
        })
        .id("vault-open")
        .menu("File"),
        switch.menu("File"),
        MenuItem::submenu("Open Recent", recent)
            .id("vault-open-recent")
            .enabled(has_recent)
            .menu("File"),
        MenuItem::separator().menu("File"),
        MenuItem::new("Close Vault", |s: &mut AppState, _| s.request_close_vault())
            .id("vault-close")
            .enabled(inputs.open_vault.is_some())
            .menu("File"),
    ];
    items.extend(window_items(&inputs.windows));
    items
}

/// Window menu entries that bring a window to the front. macOS lists the app's windows in
/// its Window menu itself, so there they would only repeat it.
fn window_items(windows: &[(String, String)]) -> Vec<MenuItem<AppState>> {
    if cfg!(target_os = "macos") || windows.is_empty() {
        return Vec::new();
    }
    let mut items = vec![
        MenuItem::separator().menu("Window"),
        MenuItem::new("Main Window", |_: &mut AppState, tx: &mut Tx| {
            tx.focus_window(MAIN_WINDOW)
        })
        .id("window-main")
        .menu("Window"),
    ];
    for (key, title) in windows {
        let target = key.clone();
        items.push(
            MenuItem::with_action(title.clone(), move |_: &mut AppState, tx: &mut Tx| {
                tx.focus_window(target.clone())
            })
            .id(format!("window-{key}"))
            .menu("Window"),
        );
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_titles_add_the_parent_only_for_shared_names() {
        let roots: Vec<PathBuf> = ["/a/work/notes", "/b/home/notes", "/c/journal"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(
            recent_titles(&roots),
            vec!["notes — work", "notes — home", "journal"]
        );
    }
}

/// Ask the system to draw every window's title bar in the app's mode (or the system's, when
/// the app follows it). Cheap when nothing changed.
pub fn sync_color_scheme(s: &mut AppState) {
    if let Some(handle) = HANDLE.get()
        && let Some(scheme) = s.color_scheme_change()
    {
        handle.set_color_scheme(scheme);
    }
}
