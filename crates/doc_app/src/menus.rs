//! Native File menu entries for vaults: Open Vault…, Switch Vault…, Open Recent ▸ and
//! Close Vault.
//!
//! The menu is rebuilt from `poll` whenever the recent-vault list or the open vault change.
//! Noticing a change only compares lists in memory; folders are checked on disk (to hide
//! vaults that are gone) only while rebuilding, so a vault on an offline share cannot stall
//! every frame.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use doc_kernel::core_commands;
use doc_ui::AppState;
use rune::{AppHandle, MenuItem, Shortcut};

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
}

impl MenuInputs {
    fn from_state(s: &AppState) -> Self {
        Self {
            recent: s.kernel.config.recent_vaults.clone(),
            open_vault: s.kernel.vault_root().map(PathBuf::from),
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

    vec![
        MenuItem::new("Open Vault…", |s: &mut AppState, tx| {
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
    ]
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
