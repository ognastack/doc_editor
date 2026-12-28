use std::path::{Path, PathBuf};

use doc_kernel::core_commands;
use rune::{El, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::icons;
use crate::state::AppState;
use crate::style::Styled;
use crate::theme::EditorTheme;

pub fn welcome_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let new_btn = Button::new("New Vault…")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Large)
        .leading(icon(&icons::FOLDER_PLUS, t.welcome.action_icon).color(c.icon_contrast))
        .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::NEW_VAULT, tx))
        .build(k)
        .key("welcome-new-vault");

    let open_btn = Button::new("Open Folder as Vault…")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Large)
        .leading(icon(&icons::FOLDER_OPEN, t.welcome.action_icon).color(c.icon_base))
        .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::OPEN_VAULT, tx))
        .build(k)
        .key("welcome-open-vault");

    let mut buttons = row()
        .gap(t.welcome.actions_gap)
        .center_y()
        .child(new_btn)
        .child(open_btn);
    let mut demo_line = None;
    if let Some(demo_dir) = find_demo_vault_dir() {
        let demo_path = demo_dir.clone();
        // In the row of the others, it is as large as they are.
        let in_row = t.welcome.actions_in_row;
        let demo_btn = Button::new("Open Demo Vault")
            .variant(ButtonVariant::Ghost)
            .control_size(if in_row {
                ControlSize::Large
            } else {
                ControlSize::Regular
            })
            .leading(
                icon(
                    &icons::FILE_TEXT,
                    if in_row {
                        t.welcome.action_icon
                    } else {
                        t.row.icon
                    },
                )
                .color(c.icon_muted),
            )
            .on_press(move |s: &mut AppState| s.open_vault_path(demo_path.clone()))
            .build(k)
            .key("welcome-open-demo");
        if in_row {
            buttons = buttons.child(demo_btn);
        } else {
            demo_line = Some(row().child(demo_btn));
        }
    }
    let actions = col()
        .w_full()
        .gap(t.welcome.actions_gap)
        .child(buttons)
        .children(demo_line);

    let mut card = col()
        .key("welcome-card")
        .w(t.welcome.width)
        .max_w_full()
        .surface(&t.welcome.card)
        .child(
            row()
                .gap(t.welcome.header_gap)
                .center_y()
                .child(
                    row()
                        .size(t.welcome.logo, t.welcome.logo)
                        .radius(t.welcome.logo_radius)
                        .center()
                        .fill(t.welcome.logo_fill)
                        .border(t.border_width, t.welcome.logo_border)
                        .child(icon(&icons::FILE_TEXT, t.welcome.logo_icon).color(theme.accent)),
                )
                .child(
                    col()
                        .gap(t.welcome.title_gap)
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
        let mut recent_list = col().w_full().gap(t.welcome.recent_gap).child(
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
                    .surface(&t.welcome.recent_row)
                    .center_y()
                    .child(icon(&icons::FOLDER_OPEN, t.welcome.recent_icon).color(c.icon_muted))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(t.row.line_gap)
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
        .padding(t.welcome.padding)
        .fill(theme.backdrop(theme.preview_bg))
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
