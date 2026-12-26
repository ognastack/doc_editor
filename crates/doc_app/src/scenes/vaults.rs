//! Opening, switching, closing and making vaults.

use super::*;

pub fn scene_vault_menu(s: &mut AppState) {
    vault_scene_base(s);
    s.vault_menu_open = true;
}

pub fn scene_vault_switcher(s: &mut AppState) {
    vault_scene_base(s);
    s.palette.mode = Some(PaletteMode::VaultSwitcher);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 1;
}

pub fn scene_vault_switcher_filtered(s: &mut AppState) {
    vault_scene_base(s);
    s.palette.mode = Some(PaletteMode::VaultSwitcher);
    s.palette.query = TextEdit::new("ex");
    s.palette.selected = 0;
}

pub fn scene_vault_change_confirm(s: &mut AppState) {
    vault_scene_base(s);
    let target = s.kernel.config.recent_vaults.get(1).cloned();
    s.dialogs.vault_change = target.map(|root| VaultChange::Open { root, note: None });
}

pub fn scene_vault_closed(s: &mut AppState) {
    vault_scene_base(s);
    s.close_vault();
}

/// The "New Vault…" dialog over the welcome screen, with a name typed in. The location is
/// fixed so the scene looks the same on every machine.
pub fn scene_new_vault(s: &mut AppState) {
    vault_scene_base(s);
    s.close_vault();
    s.open_new_vault_dialog();
    s.set_new_vault_parent(std::path::PathBuf::from("/Users/you/Documents/Doc Editor"));
    if let Some(dialog) = &mut s.dialogs.new_vault {
        dialog.name = TextEdit::new("Thesis");
    }
}

/// The "New Vault…" dialog explaining why a name can't be used.
pub fn scene_new_vault_error(s: &mut AppState) {
    scene_new_vault(s);
    if let Some(dialog) = &mut s.dialogs.new_vault {
        dialog.name = TextEdit::new("Thesis/Draft");
    }
}

pub(super) const SCENES: &[Scene] = &[
    ("vault-menu", scene_vault_menu),
    ("vault-switcher", scene_vault_switcher),
    ("vault-switcher-filtered", scene_vault_switcher_filtered),
    ("vault-change-confirm", scene_vault_change_confirm),
    ("vault-closed", scene_vault_closed),
    ("new-vault", scene_new_vault),
    ("new-vault-error", scene_new_vault_error),
];
