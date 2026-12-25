//! The diagram window: a Mermaid block's source beside its live drawing, with templates to
//! start from (see [`crate::state::diagrams`]).

use std::path::Path;

use rune::{El, ScrollPos, ScrollSpec, Tx, col, row, text};
use rune_kit::CodeEditor;
use rune_kit::{Button, ButtonVariant, ControlSize, ScrollBar, SplitPane};

use doc_markdown::diagram::{DIAGRAM_TEMPLATES, diagram_items, diagram_kind};

use crate::state::AppState;
use crate::state::diagrams::DiagramDraft;
use crate::theme::EditorTheme;

/// Key of window `key`'s source editor.
pub fn diagram_editor_key(key: &str) -> String {
    format!("diagram-editor-{key}")
}

pub fn diagram_window_view(
    s: &AppState,
    key: &str,
    note: &Path,
    window_width: f32,
    theme: &EditorTheme,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let Some(draft) = s.diagram_drafts.get(key) else {
        // The next poll opens the note.
        return col()
            .w_full()
            .h_full()
            .center()
            .fill(theme.editor_bg)
            .child(
                text(format!("Opening {}…", doc_storage::note_title(note)))
                    .font(k.ty.text_small)
                    .color(c.text_muted),
            );
    };
    let buf = s
        .kernel
        .buffers
        .position_by_path(note)
        .map(|i| &s.kernel.buffers.buffers[i]);

    let mut title = row().items_center().gap(6.0).min_w(0.0).shrink().child(
        text(format!("Diagram {}", draft.index + 1))
            .font(k.ty.body_medium)
            .color(c.text_base),
    );
    title = title.child(
        text(format!("in {}", doc_storage::note_title(note)))
            .font(k.ty.text_small)
            .color(c.text_muted)
            .truncate(),
    );
    let state = if draft.has_unwritten() {
        "Editing…"
    } else if buf.is_some_and(|b| b.dirty) {
        "Not saved yet"
    } else {
        "Saved"
    };
    title = title.child(text(state).font(k.ty.text_small).color(c.text_faint));

    let save_key = key.to_owned();
    let save = Button::new("Save")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .help("Write the diagram into the note and save it")
        .on_press(move |s: &mut AppState, _tx: &mut Tx| s.save_diagram_window(&save_key))
        .build(k)
        .key(format!("diagram-save-{key}"));
    let header = row()
        .key(format!("diagram-header-{key}"))
        .w_full()
        .items_center()
        .gap(8.0)
        .px(12.0)
        .py(6.0)
        .fill(theme.chrome_bg)
        .child(title)
        .child(col().grow(1.0))
        .child(save);

    let mut templates = row()
        .key(format!("diagram-templates-{key}"))
        .items_center()
        .gap(2.0)
        .min_w(0.0)
        .shrink()
        .clip_fade_x_edges(0.0, 12.0)
        .child(
            text("Start from")
                .font(k.ty.text_small)
                .color(c.text_muted)
                .px(4.0),
        );
    for (i, t) in DIAGRAM_TEMPLATES.iter().enumerate() {
        let tkey = key.to_owned();
        let editor = diagram_editor_key(key);
        templates = templates.child(
            Button::new(t.name)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .help(format!(
                    "Replace the source with a {} example (undo with Cmd/Ctrl+Z)",
                    t.name.to_lowercase()
                ))
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.apply_diagram_template(&tkey, i);
                    tx.focus(editor.clone(), false);
                })
                .build(k)
                .key(format!("diagram-template-{key}-{i}")),
        );
    }
    let template_bar = row()
        .w_full()
        .h(34.0)
        .px(10.0)
        .center_y()
        .fill(theme.editor_bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_muted)
        .child(templates);

    let mut root = col()
        .key(format!("diagram-window-{key}-root"))
        .w_full()
        .h_full()
        .child(header);
    if let Some(items) = item_bar(key, &draft.edit.text, theme) {
        root = root.child(items);
    }
    root = root.child(template_bar);
    if let Some(banner) = banner(key, draft, theme) {
        root = root.child(banner);
    }

    let ratio_key = key.to_owned();
    let reset_key = key.to_owned();
    let body = SplitPane::horizontal(
        draft.split_ratio,
        source_editor(key, draft, theme),
        // The drawing fits its pane: its share of the window, less the card's margins.
        drawing(
            &draft.edit.text,
            (window_width * (1.0 - draft.split_ratio) - 48.0).max(200.0),
            theme,
        ),
    )
    .key(format!("diagram-split-{key}"))
    .min_sizes(220.0, 220.0)
    .label("Resize source and diagram")
    .on_change(move |s: &mut AppState, r| s.set_diagram_split(&ratio_key, r))
    .on_double_press(move |s: &mut AppState| s.set_diagram_split(&reset_key, 0.4))
    .build(k);
    root.child(col().w_full().grow(1.0).min_h(0.0).child(body))
}

/// The items this kind of diagram can add at the cursor, one click each.
fn item_bar(key: &str, source: &str, theme: &EditorTheme) -> Option<El> {
    let k = &theme.kit;
    let c = &k.c;
    let kind = diagram_kind(source)?;
    let mut items = row()
        .key(format!("diagram-items-{key}"))
        .items_center()
        .gap(2.0)
        .min_w(0.0)
        .shrink()
        .clip_fade_x_edges(0.0, 12.0)
        .child(
            text("Add")
                .font(k.ty.text_small)
                .color(c.text_muted)
                .px(4.0),
        );
    for (i, item) in diagram_items(kind).iter().enumerate() {
        let ikey = key.to_owned();
        let editor = diagram_editor_key(key);
        items = items.child(
            Button::new(item.name)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .help(format!("{} — added below the cursor's line", item.help))
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.add_diagram_item(&ikey, i);
                    tx.focus(editor.clone(), false);
                })
                .build(k)
                .key(format!("diagram-item-{key}-{i}")),
        );
    }
    Some(
        row()
            .w_full()
            .h(36.0)
            .px(10.0)
            .center_y()
            .fill(theme.editor_bg)
            .border_sides([0.0, 0.0, 1.0, 0.0], c.border_muted)
            .child(items),
    )
}

/// What the window says when its block changed in the note too, or is gone.
fn banner(key: &str, draft: &DiagramDraft, theme: &EditorTheme) -> Option<El> {
    let k = &theme.kit;
    let c = &k.c;
    let (message, actions): (&str, Vec<El>) = if draft.conflict.is_some() {
        let (k1, k2) = (key.to_owned(), key.to_owned());
        (
            "This diagram was also changed in the note. Your edits aren't written until you choose.",
            vec![
                Button::new("Use the Note's Version")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState, _tx: &mut Tx| s.diagram_use_note(&k1))
                    .build(k)
                    .key(format!("diagram-use-note-{key}")),
                Button::new("Keep Mine")
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState, _tx: &mut Tx| s.diagram_keep_mine(&k2))
                    .build(k)
                    .key(format!("diagram-keep-mine-{key}")),
            ],
        )
    } else if draft.missing {
        let k1 = key.to_owned();
        (
            "This diagram's block is no longer in the note.",
            vec![
                Button::new("Insert It Again")
                    .control_size(ControlSize::Small)
                    .help("Add the diagram as a new block at the end of the note")
                    .on_press(move |s: &mut AppState, _tx: &mut Tx| s.diagram_insert_again(&k1))
                    .build(k)
                    .key(format!("diagram-insert-again-{key}")),
            ],
        )
    } else {
        return None;
    };
    let mut bar = row()
        .key(format!("diagram-banner-{key}"))
        .w_full()
        .items_center()
        .gap(8.0)
        .px(12.0)
        .py(6.0)
        .fill(c.warning.bg)
        .child(
            text(message)
                .font(k.ty.text_small)
                .color(c.text_base)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
        .child(col().grow(1.0));
    for a in actions {
        bar = bar.child(a);
    }
    Some(bar)
}

fn source_editor(key: &str, draft: &DiagramDraft, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let (k1, k2, k3) = (key.to_owned(), key.to_owned(), key.to_owned());
    let editor = CodeEditor::new(&draft.edit)
        .key(diagram_editor_key(key))
        .language("mermaid")
        .wrap(false)
        .tab_width(4)
        .internal_scroll(false)
        .plain()
        .placeholder("Write Mermaid here, or start from a template above.")
        .layout_handle(&draft.layout_handle)
        .on_edit_opt(move |s: &mut AppState| s.diagram_edit_mut(&k1))
        .on_change(move |s: &mut AppState, _tx: &mut Tx| s.on_diagram_typed(&k2))
        .build(k);
    let viewport = col()
        .key(format!("diagram-editor-scroll-{key}"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset_state(move |s: &mut AppState, pos: ScrollPos, tx: &mut Tx| {
            tx.live_only();
            if let Some(d) = s.diagram_drafts.get_mut(&k3) {
                d.layout_handle.set_scroll_offset(pos.offset);
            }
        })
        .child(editor)
        .scroll_bar(k);
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.editor_bg)
        .child(viewport)
}

/// The source drawn, or why it can't be.
fn drawing(source: &str, max_width: f32, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let style = theme
        .markdown_style(1.0, None)
        .diagram_max_width(max_width)
        .diagram_min_scale(0.3);
    let content = match rune_kit::mermaid::try_render(source, &style) {
        Ok(el) => col().w_full().items_center().padding(20.0).child(el),
        Err(e) => {
            let reason = e.to_string();
            let reason = capitalize(&reason);
            col()
                .w_full()
                .padding(24.0)
                .gap(6.0)
                .child(
                    text("Nothing to draw yet")
                        .font(k.ty.body_medium)
                        .color(c.text_base),
                )
                .child(text(reason).font(k.ty.text_small).color(c.text_muted))
                .child(
                    text("Start the source with a diagram type, such as `flowchart TD`, or pick a template.")
                        .font(k.ty.text_small)
                        .color(c.text_faint),
                )
        }
    };
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.preview_bg)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
        .scroll_bar(k)
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
