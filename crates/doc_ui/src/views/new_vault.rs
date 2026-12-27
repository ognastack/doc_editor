//! The "New Vault…" dialog (state in `state::new_vault`).

use doc_storage::VaultTemplate;
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, SegmentedControl, TextInput};

use crate::icons;
use crate::state::AppState;
use crate::style::Styled;
use crate::theme::EditorTheme;
use crate::views::overlays::{backdrop_padding, fit_height};
use crate::views::welcome::vault_display_path;

/// Key of the name field, focused when the dialog opens.
pub const NAME_INPUT_KEY: &str = "new-vault-name";

pub fn new_vault_modal(s: &AppState, theme: &EditorTheme, window_h: f32) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let Some(dialog) = &s.dialogs.new_vault else {
        return col();
    };

    let label = |t: &str| {
        text(t.to_owned())
            .font(k.ty.text_xsmall_medium)
            .color(c.text_muted)
    };

    let name_input = TextInput::new(&dialog.name)
        .placeholder("e.g. Thesis or Client Work")
        .on_edit_opt(|s: &mut AppState| {
            s.dialogs.new_vault.as_mut().map(|d| {
                d.error = None;
                &mut d.name
            })
        })
        .on_key_preview(|s: &mut AppState, ev: &KeyEvent, _| match ev.key {
            Key::Enter => {
                s.submit_new_vault_dialog();
                true
            }
            Key::Escape => {
                s.dialogs.new_vault = None;
                true
            }
            _ => false,
        })
        .build(k)
        .key(NAME_INPUT_KEY);

    let location = row()
        .w_full()
        .gap(t.dialog.actions_gap)
        .center_y()
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .surface(&t.dialog.location)
                .center_y()
                .child(icon(&icons::FOLDER_OPEN, t.row.icon).color(c.icon_muted))
                .child(
                    text(vault_display_path(&dialog.parent))
                        .font(k.ty.small)
                        .color(c.text_base)
                        .truncate(),
                ),
        )
        .child(
            Button::new("Choose…")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut AppState, tx: &mut Tx| s.choose_new_vault_location(tx))
                .build(k)
                .key("new-vault-choose"),
        );

    let template_idx = match dialog.template {
        VaultTemplate::Starter => 0,
        VaultTemplate::Empty => 1,
    };
    let template = SegmentedControl::new(&["Welcome note", "Empty"], Some(template_idx))
        .key("new-vault-template")
        .width(None)
        .on_pick(|s: &mut AppState, idx, _| {
            s.set_new_vault_template(if idx == 0 {
                VaultTemplate::Starter
            } else {
                VaultTemplate::Empty
            });
        })
        .build(k);

    // Live check of name and location; nothing is shown until a name is typed.
    let preview = match (&dialog.error, s.new_vault_target()) {
        (Some(err), _) => Some(text(err.clone()).font(k.ty.small).color(c.danger.fg)),
        (None, _) if dialog.name.text.trim().is_empty() => None,
        (None, Ok(target)) => Some(
            text(format!("Creates {}", vault_display_path(&target)))
                .font(k.ty.small)
                .color(c.text_faint)
                .truncate(),
        ),
        (None, Err(problem)) => Some(text(problem).font(k.ty.small).color(c.danger.fg)),
    };

    let mut name_section = col()
        .w_full()
        .gap(t.dialog.label_gap)
        .child(label("Name"))
        .child(name_input);
    if let Some(preview) = preview {
        name_section = name_section.child(preview);
    }

    let pad = backdrop_padding(theme, window_h);
    let body = col()
        .w_full()
        .padding(t.dialog.body_padding)
        .gap(t.dialog.fields_gap)
        .child(
            col()
                .gap(t.dialog.title_gap)
                .child(text("New Vault").font(k.ty.body_medium).color(c.text_base))
                .child(
                    text("A vault is a folder of Markdown notes, one for each project.")
                        .font(k.ty.small)
                        .color(c.text_muted),
                ),
        )
        .child(name_section)
        .child(
            col()
                .w_full()
                .gap(t.dialog.label_gap)
                .child(label("Location"))
                .child(location),
        )
        .child(
            col()
                .w_full()
                .gap(t.dialog.label_gap)
                .child(label("Start with"))
                .child(template),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(t.dialog.actions_gap)
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut AppState| s.dialogs.new_vault = None)
                        .build(k)
                        .key("new-vault-cancel"),
                )
                .child(
                    Button::new("Create Vault")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut AppState| s.submit_new_vault_dialog())
                        .build(k)
                        .key("new-vault-submit"),
                ),
        );
    // In a window too short for the whole dialog (a small extra window), it scrolls.
    let card = col()
        .key("new-vault-card")
        .w(t.dialog.form_width)
        .max_w_full()
        .max_h(fit_height(
            f32::MAX,
            window_h,
            2.0 * pad,
            t.dialog.min_height,
        ))
        .min_h(0.0)
        .boxed(&t.dialog.surface)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(body)
        .on_press(|_: &mut AppState| {});

    let card = k.elevate(card, &k.elevation.overlay);

    col()
        .key("new-vault-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .padding(pad)
        .fill(c.scrim)
        .modal_trap()
        .on_press(|s: &mut AppState| s.dialogs.new_vault = None)
        .child(card)
}
