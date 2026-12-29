//! The diagram window: a Mermaid block's source beside its live drawing, with templates to
//! start from (see [`crate::state::diagrams`]).

use std::path::Path;

use rune::{El, ScrollPos, ScrollSpec, Tx, col, row, text};
use rune_kit::CodeEditor;
use rune_kit::{Button, ButtonVariant, ControlSize, SplitPane};

use doc_markdown::diagram::{DIAGRAM_TEMPLATES, diagram_items, diagram_kind};

use crate::state::AppState;
use crate::state::diagrams::DiagramDraft;
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use doc_theme::Space;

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
    let Some(draft) = s.windows.diagram_drafts.get(key) else {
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

    let mut title = row()
        .items_center()
        .gap(theme.sp(Space::S3))
        .min_w(0.0)
        .shrink()
        .child(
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
        .gap(theme.sp(Space::S4))
        .px(theme.sp(Space::S6))
        .py(theme.sp(Space::S3))
        .fill(theme.t.toolbar.window_header.fill)
        .child(title)
        .child(col().grow(1.0))
        .child(save);

    let mut templates = row()
        .key(format!("diagram-templates-{key}"))
        .items_center()
        .gap(theme.t.diagram.chip_gap)
        .min_w(0.0)
        .shrink()
        .clip_fade_x_edges(0.0, 12.0)
        .child(bar_label("Start from", theme));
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
        .bar(&theme.t.diagram.template_bar)
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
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
    let body = theme
        .inner_split(SplitPane::horizontal(
            draft.split_ratio,
            source_editor(key, draft, theme),
            // The drawing fits its pane: its share of the window, less its padding and the room
            // the pane keeps on each side.
            drawing(
                &draft.edit.text,
                (window_width * (1.0 - draft.split_ratio)
                    - 2.0 * (theme.t.diagram.padding + theme.t.diagram.fit_margin))
                    .max(200.0),
                theme,
            ),
        ))
        .key(format!("diagram-split-{key}"))
        .min_sizes(220.0, 220.0)
        .label("Resize source and diagram")
        .on_change(move |s: &mut AppState, r| s.set_diagram_split(&ratio_key, r))
        .on_double_press(move |s: &mut AppState| s.set_diagram_split(&reset_key, 0.4))
        .build(k);
    root.child(col().w_full().grow(1.0).min_h(0.0).child(body))
}

/// A bar's name ("Add", "Start from") before its buttons.
fn bar_label(name: &'static str, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let font = if theme.t.diagram.labels_medium {
        k.ty.small_medium
    } else {
        k.ty.text_small
    };
    text(name)
        .font(font)
        .color(k.c.text_muted)
        .px(theme.sp(Space::S2))
}

/// The items this kind of diagram can add at the cursor, one click each.
fn item_bar(key: &str, source: &str, theme: &EditorTheme) -> Option<El> {
    let k = &theme.kit;
    let c = &k.c;
    let kind = diagram_kind(source)?;
    let mut items = row()
        .key(format!("diagram-items-{key}"))
        .items_center()
        .gap(theme.t.diagram.chip_gap)
        .min_w(0.0)
        .shrink()
        .clip_fade_x_edges(0.0, 12.0)
        .child(bar_label("Add", theme));
    for (i, item) in diagram_items(kind).iter().enumerate() {
        let ikey = key.to_owned();
        let editor = diagram_editor_key(key);
        items = items.child(
            Button::new(item.name)
                .variant(if theme.t.diagram.plain_items {
                    ButtonVariant::Ghost
                } else {
                    ButtonVariant::Neutral
                })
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
            .bar(&theme.t.diagram.item_bar)
            .center_y()
            .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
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
        .gap(theme.sp(Space::S4))
        .px(theme.sp(Space::S6))
        .py(theme.sp(Space::S3))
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
        .on_change(move |s: &mut AppState, _tx: &mut Tx| s.on_diagram_typed(&k2));
    // As in a note's editor: the line numbers' strip can run the pane's full height.
    let gutter = crate::views::editor_pane::full_gutter_width(theme, &draft.edit.text, k.ty.mono);
    let editor = match gutter {
        Some(w) => editor.gutter_width(w),
        None => editor,
    }
    .build(k);
    let viewport = theme.scroll_bar(
        col()
            .key(format!("diagram-editor-scroll-{key}"))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .on_scroll_offset_state(move |s: &mut AppState, pos: ScrollPos, tx: &mut Tx| {
                tx.live_only();
                if let Some(d) = s.windows.diagram_drafts.get_mut(&k3) {
                    d.layout_handle.set_scroll_offset(pos.offset);
                }
            })
            .child(editor),
    );
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.editor_bg)
        .child(crate::views::editor_pane::with_full_gutter(
            theme, viewport, gutter,
        ))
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
        Ok(el) => col()
            .w_full()
            .items_center()
            .padding(theme.t.diagram.padding)
            .child(el),
        Err(e) => {
            let reason = e.to_string();
            let reason = capitalize(&reason);
            col()
                .w_full()
                .padding(theme.t.diagram.message_padding)
                .gap(theme.sp(Space::S3))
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
    theme.scroll_bar(
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .fill(theme.preview_bg)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(content),
    )
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Instant;

    use doc_kernel::core_commands;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::state::AppState;
    use crate::state::diagrams::DIAGRAM_WRITE_DELAY;
    use crate::views::shell::app_view;
    use crate::views::window::secondary_window_view;

    fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
        for _ in 0..2 {
            *t += 0.016;
            rt.frame(*t);
        }
    }

    fn type_keys(rt: &mut Runtime<AppState>, text: &str, t: &mut f64) {
        for ch in text.chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
            *t += 0.016;
            rt.frame(*t);
        }
    }

    fn drawn_texts(rt: &Runtime<AppState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    /// The whole flow, through the real views: the toolbar button inserts a diagram and opens
    /// its window; clicking an Add item and typing its label draws it; the edit reaches the
    /// note, its tab and, on Save, the disk.
    #[test]
    fn clicking_through_the_diagram_window_edits_the_note() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Plan.md"), "# Plan\n\nintro\n").unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Split;
        s.open_note(Path::new("Plan.md"), None);
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 3;
        edit.focus = 3;

        // Main window: the toolbar's Diagram button.
        let mut t = 0.0;
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        frames(&mut rt, &mut t);
        rt.click(&format!("fmt-main-{}", core_commands::EDIT_DIAGRAM));
        frames(&mut rt, &mut t);
        let mut s = rt.state;
        let (key, _, index) = s
            .diagram_windows()
            .into_iter()
            .next()
            .expect("a window opened");
        assert_eq!(index, 0);
        let note = s.active_buffer().unwrap().content.clone();
        assert!(note.contains("```mermaid\nflowchart TD\n"), "{note}");

        // The diagram window, as its own window draws it.
        let edit = s.diagram_edit_mut(&key).unwrap();
        edit.focus = edit.text.len();
        edit.anchor = edit.focus;
        let mut rt = Runtime::new(s, secondary_window_view, (1100.0, 720.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt, &mut t);
        assert!(
            drawn_texts(&rt).iter().any(|t| t == "Decision"),
            "the template is drawn"
        );

        // Add ▸ Next Step, then type its label over the selected text.
        rt.click(&format!("diagram-item-{key}-5"));
        frames(&mut rt, &mut t);
        type_keys(&mut rt, "Ship it", &mut t);
        let draft = rt.state.windows.diagram_drafts[&key].edit.text.clone();
        assert!(draft.ends_with("    E --> N1[Ship it]"), "{draft}");
        assert!(
            drawn_texts(&rt).iter().any(|t| t == "Ship it"),
            "the new step is drawn: {:?}",
            drawn_texts(&rt)
        );

        // Once typing pauses, the note has it, and its tab too.
        rt.update(|s, _| {
            s.windows
                .diagram_drafts
                .get_mut(&key)
                .unwrap()
                .pending_since = Some(Instant::now() - DIAGRAM_WRITE_DELAY * 2);
            s.poll();
        });
        frames(&mut rt, &mut t);
        let buffer = rt.state.active_buffer().unwrap().content.clone();
        assert!(buffer.contains("E --> N1[Ship it]\n```"), "{buffer}");
        assert_eq!(rt.state.tab_views["Plan.md"].edit.text, buffer);

        // A template, then Save: it reaches the disk.
        rt.click(&format!("diagram-template-{key}-1"));
        frames(&mut rt, &mut t);
        assert!(
            drawn_texts(&rt).iter().any(|t| t == "Request"),
            "the sequence is drawn"
        );
        rt.click(&format!("diagram-save-{key}"));
        frames(&mut rt, &mut t);
        let on_disk = std::fs::read_to_string(dir.path().join("Plan.md")).unwrap();
        assert!(
            on_disk.contains("```mermaid\nsequenceDiagram\n"),
            "{on_disk}"
        );
        assert!(on_disk.ends_with("```\n\nintro\n"), "{on_disk}");

        // A source that can't be drawn says why.
        rt.update(|s, _| {
            s.diagram_edit_mut(&key).unwrap().text = "kanban\n  Todo".into();
        });
        frames(&mut rt, &mut t);
        let texts = drawn_texts(&rt);
        assert!(
            texts.iter().any(|t| t == "Nothing to draw yet"),
            "{texts:?}"
        );
        assert!(texts.iter().any(|t| t.contains("kanban")), "{texts:?}");
    }

    /// Mermaid diagrams are drawn natively: an image label or a click link to an address
    /// makes no network request (a remote image could carry note text off in its URL).
    #[test]
    fn mermaid_diagrams_never_reach_the_network() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let theme = crate::theme::EditorTheme::build(doc_storage::config::ThemeMode::Dark);
        let style = theme.markdown_style(1.0, None);
        let at = format!("http://127.0.0.1:{port}");
        for src in [
            format!(
                "flowchart LR\n  A[\"<img src='{at}/a.png?secret=1'>\"] --> B\n  click A \"{at}/click\""
            ),
            format!(
                "flowchart TD\n  A[\"![x]({at}/b.png)\"] --> B[<img src={at}/c.png>]\n  click B href \"{at}/d\""
            ),
            format!("sequenceDiagram\n  A->>B: <img src=\"{at}/e.png\">"),
        ] {
            let _ = rune_kit::mermaid::try_render(&src, &style);
            let _ = rune_kit::mermaid::try_prepare(&src, &style, 600.0);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(
            listener.accept().is_err(),
            "drawing a diagram connected to its image or link"
        );
    }

    /// Every template draws, and still draws after each of its kind's items is added.
    #[test]
    fn every_template_and_item_draws() {
        use doc_markdown::diagram::{diagram_items, diagram_kind, insert_diagram_item};
        let theme = crate::theme::EditorTheme::build(doc_storage::config::ThemeMode::Dark);
        let style = theme.markdown_style(1.0, None);
        for t in doc_markdown::diagram::DIAGRAM_TEMPLATES {
            if let Err(e) = rune_kit::mermaid::try_render(t.source, &style) {
                panic!("the {} template doesn't draw: {e}", t.name);
            }
            let kind = diagram_kind(t.source)
                .unwrap_or_else(|| panic!("the {} template has no kind", t.name));
            for item in diagram_items(kind) {
                let (src, _) = insert_diagram_item(t.source, t.source.len(), kind, item);
                if let Err(e) = rune_kit::mermaid::try_render(&src, &style) {
                    panic!("{} + {} doesn't draw: {e}\n{src}", t.name, item.name);
                }
            }
        }
    }

    /// Charts through the window's views: the Bar Chart template, then Add ▸ Line Series
    /// with its values typed in.
    #[test]
    fn a_chart_from_its_template_and_an_added_series() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("Plan.md"),
            "# Plan\n\n```mermaid\npie\n\"a\" : 1\n```\n",
        )
        .unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        let key = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        let mut t = 0.0;
        let mut rt = Runtime::new(s, secondary_window_view, (1100.0, 720.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt, &mut t);

        let bar = doc_markdown::diagram::DIAGRAM_TEMPLATES
            .iter()
            .position(|t| t.name == "Bar Chart")
            .unwrap();
        rt.click(&format!("diagram-template-{key}-{bar}"));
        frames(&mut rt, &mut t);
        assert!(
            drawn_texts(&rt)
                .iter()
                .any(|t| t.contains("Revenue by quarter")),
            "{:?}",
            drawn_texts(&rt)
        );
        // The Add row now has the chart's items.
        rt.update(|s, _| {
            let edit = s.diagram_edit_mut(&key).unwrap();
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
        });
        frames(&mut rt, &mut t);
        rt.click(&format!("diagram-item-{key}-1"));
        frames(&mut rt, &mut t);
        type_keys(&mut rt, "40, 58, 85, 104", &mut t);
        let draft = rt.state.windows.diagram_drafts[&key].edit.text.clone();
        assert!(draft.ends_with("\n    line [40, 58, 85, 104]"), "{draft}");
        assert!(!drawn_texts(&rt).iter().any(|t| t == "Nothing to draw yet"));

        rt.click(&format!("diagram-save-{key}"));
        frames(&mut rt, &mut t);
        let on_disk = std::fs::read_to_string(dir.path().join("Plan.md")).unwrap();
        assert!(on_disk.contains("```mermaid\nxychart-beta\n"), "{on_disk}");
        assert!(
            on_disk.contains("    line [40, 58, 85, 104]\n```"),
            "{on_disk}"
        );
    }
}
