use std::path::{Path, PathBuf};

use doc_kernel::core_commands;
use rune::{El, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::icons;
use crate::state::AppState;
use crate::theme::EditorTheme;

pub fn welcome_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;

    let new_btn = Button::new("New Vault…")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Large)
        .leading(icon(&icons::FOLDER_PLUS, 15.0).color(c.icon_contrast))
        .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::NEW_VAULT, tx))
        .build(k)
        .key("welcome-new-vault");

    let open_btn = Button::new("Open Folder as Vault…")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Large)
        .leading(icon(&icons::FOLDER_OPEN, 15.0).color(c.icon_base))
        .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::OPEN_VAULT, tx))
        .build(k)
        .key("welcome-open-vault");

    let mut actions = col()
        .w_full()
        .gap(10.0)
        .child(row().gap(10.0).center_y().child(new_btn).child(open_btn));

    if let Some(demo_dir) = find_demo_vault_dir() {
        let demo_path = demo_dir.clone();
        let demo_btn = Button::new("Open Demo Vault")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .leading(icon(&icons::FILE_TEXT, 14.0).color(c.icon_muted))
            .on_press(move |s: &mut AppState| s.open_vault_path(demo_path.clone()))
            .build(k)
            .key("welcome-open-demo");
        actions = actions.child(row().child(demo_btn));
    }

    let mut card = col()
        .key("welcome-card")
        .w(520.0)
        .max_w_full()
        .padding(32.0)
        .gap(20.0)
        .radius(14.0)
        .fill(c.bg_base)
        .border(1.0, c.border_muted)
        .child(
            row()
                .gap(12.0)
                .center_y()
                .child(
                    row()
                        .size(40.0, 40.0)
                        .radius(10.0)
                        .center()
                        .fill(theme.accent.alpha(0.16))
                        .border(1.0, theme.accent.alpha(0.35))
                        .child(icon(&icons::FILE_TEXT, 20.0).color(theme.accent)),
                )
                .child(
                    col()
                        .gap(2.0)
                        .child(text("Doc Editor").font(k.ty.body_medium).color(c.text_base))
                        .child(
                            text("Plain .md vaults with live native GPU preview powered by Rune")
                                .font(k.ty.text_small)
                                .color(c.text_muted),
                        ),
                ),
        )
        .child(actions);

    let recent = &s.recent_vaults;
    if !recent.is_empty() {
        let mut recent_list = col().w_full().gap(6.0).child(
            text("Recent Vaults")
                .font(k.ty.text_xsmall_medium)
                .color(c.text_muted),
        );
        for (idx, path) in recent.iter().take(5).enumerate() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            let full = vault_display_path(path);
            let open_path = path.clone();

            let item = k.interactive(
                row()
                    .key(format!("recent-vault-{idx}"))
                    .w_full()
                    .px(12.0)
                    .py(9.0)
                    .radius(8.0)
                    .fill(c.layer_01)
                    .border(1.0, c.border_muted.alpha(0.6))
                    .gap(10.0)
                    .center_y()
                    .child(icon(&icons::FOLDER_OPEN, 15.0).color(c.icon_muted))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(1.0)
                            .child(
                                text(name)
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base)
                                    .truncate(),
                            )
                            .child(text(full).font(k.ty.small).color(c.text_faint).truncate()),
                    )
                    .on_press(move |s: &mut AppState| s.request_open_vault(open_path.clone())),
            );
            recent_list = recent_list.child(item);
        }
        card = card.child(recent_list);
    }

    col()
        .key("welcome-screen")
        .w_full()
        .h_full()
        .center()
        .padding(24.0)
        .fill(theme.preview_bg)
        .child(card)
}

/// A vault path for display, with the home folder shortened to `~`.
pub fn vault_display_path(path: &Path) -> String {
    if let Some(home) = doc_storage::user_home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
        };
    }
    path.display().to_string()
}

pub fn find_demo_vault_dir() -> Option<PathBuf> {
    let manifest_rel = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/demo_vault");
    if manifest_rel.is_dir() {
        return Some(manifest_rel);
    }
    let cwd_rel = PathBuf::from("fixtures/demo_vault");
    if cwd_rel.is_dir() {
        return Some(cwd_rel);
    }
    None
}
