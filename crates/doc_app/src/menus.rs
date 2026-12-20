//! Native File menu entries for vaults: Open Vault…, Switch Vault…, Open Recent ▸ and
//! Close Vault.
//!
//! The menu is rebuilt from `poll` whenever the recent vaults or the open vault change, so
//! Open Recent never lists a folder that is gone and Close Vault is only enabled with a vault.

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

#[derive(Clone, PartialEq, Eq)]
struct MenuInputs {
    recent: Vec<PathBuf>,
    open_vault: Option<PathBuf>,
}

impl MenuInputs {
    fn from_state(s: &AppState) -> Self {
        Self {
            recent: s
                .kernel
                .config
                .existing_recent_vaults()
                .into_iter()
                .take(MENU_RECENT_VAULTS)
                .collect(),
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
    let _ = handle.set_menu(menu_items(&inputs));
    *installed = Some(inputs);
}

fn menu_items(inputs: &MenuInputs) -> Vec<MenuItem<AppState>> {
    let recent: Vec<MenuItem<AppState>> = inputs
        .recent
        .iter()
        .enumerate()
        .map(|(idx, root)| {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| root.display().to_string());
            let target = root.clone();
            MenuItem::with_action(name, move |s: &mut AppState, _| {
                s.request_open_vault(target.clone())
            })
            .id(format!("vault-recent-{idx}"))
            .checked(inputs.open_vault.as_ref() == Some(root))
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
