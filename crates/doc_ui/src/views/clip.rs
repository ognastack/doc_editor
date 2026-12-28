//! The "Clip Web Page…" / "Paste as Clipping" dialog (state in `state::clip`).

use rune::{El, Key, KeyEvent, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, TextInput};

use crate::state::AppState;
use crate::state::clip::{CLIP_URL_INPUT_KEY, ClipMode};
use crate::style::Styled;
use crate::theme::EditorTheme;

pub fn clip_modal(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let Some(dialog) = &s.dialogs.clip else {
        return col();
    };
    let selection = matches!(dialog.mode, ClipMode::Selection { .. });
    let busy = dialog.downloading.is_some();
    let folder = s.kernel.config.notes.sources_folder.display().to_string();

    let (title, subtitle, placeholder, action) = if selection {
        (
            "Paste as Clipping",
            format!("Saves the copied text as a source note in {folder}/."),
            "Page address (optional)",
            "Save Clipping",
        )
    } else {
        (
            "Clip Web Page",
            format!("Downloads the article and saves it as a source note in {folder}/."),
            "https://…",
            "Clip",
        )
    };

    let input = TextInput::new(&dialog.url)
        .placeholder(placeholder)
        .disabled(busy)
        .on_edit_opt(|s: &mut AppState| s.dialogs.clip.as_mut().map(|d| &mut d.url))
        // Typing clears the last error (the edit hook above also runs on focus).
        .on_change(|s: &mut AppState, _| {
            if let Some(d) = &mut s.dialogs.clip {
                d.error = None;
            }
        })
        .on_key_preview(|s: &mut AppState, ev: &KeyEvent, _| match ev.key {
            Key::Enter => {
                s.submit_clip_dialog();
                true
            }
            Key::Escape => {
                s.close_clip_dialog();
                true
            }
            _ => false,
        })
        .build(k)
        .key(CLIP_URL_INPUT_KEY);

    let note = match (&dialog.error, &dialog.downloading) {
        (Some(err), _) => Some(text(err.clone()).wrap().font(k.ty.small).color(c.danger.fg)),
        (None, Some(url)) => Some(
            text(format!("Clipping {url}…"))
                .font(k.ty.small)
                .color(c.text_muted)
                .truncate(),
        ),
        (None, None) => None,
    };

    let mut field = col()
        .w_full()
        .gap(t.dialog.label_gap)
        .child(
            text(if selection { "Copied from" } else { "Address" })
                .font(k.ty.text_xsmall_medium)
                .color(c.text_muted),
        )
        .child(input);
    if let Some(note) = note {
        field = field.child(note);
    }

    let card = col()
        .key("clip-card")
        .w(t.dialog.clip_width)
        .max_w_full()
        .surface(&t.dialog.surface)
        .gap(t.dialog.fields_gap)
        .child(
            col()
                .gap(t.dialog.title_gap)
                .child(text(title).font(k.ty.body_medium).color(c.text_base))
                .child(text(subtitle).font(k.ty.small).color(c.text_muted)),
        )
        .child(field)
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(t.dialog.actions_gap)
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut AppState| s.close_clip_dialog())
                        .build(k)
                        .key("clip-cancel"),
                )
                .child(
                    Button::new(if busy { "Clipping…" } else { action })
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Regular)
                        .disabled(busy)
                        .on_press(|s: &mut AppState| s.submit_clip_dialog())
                        .build(k)
                        .key("clip-submit"),
                ),
        )
        .on_press(|_: &mut AppState| {});

    let card = k.elevate(card, &k.elevation.overlay);

    col()
        .key("clip-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .padding(t.dialog.margin)
        .fill(c.scrim)
        .modal_trap()
        .on_press(|s: &mut AppState| {
            // A click outside doesn't throw away a download in progress.
            if s.dialogs
                .clip
                .as_ref()
                .is_some_and(|d| d.downloading.is_none())
            {
                s.close_clip_dialog();
            }
        })
        .child(card)
}
