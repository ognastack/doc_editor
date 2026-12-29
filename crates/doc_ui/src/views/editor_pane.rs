use doc_kernel::core_commands;
use rune::{
    ClipboardContent, El, Key, KeyEvent, ScrollPos, ScrollSpec, Span, TextHighlight, Tx, col, row,
    text,
};
use rune_kit::{
    Button, ButtonVariant, CodeEditor, ControlSize, IconButton, IconButtonVariant, TextInput,
    glyphs,
};

use crate::icons;
use crate::shortcuts::primary;
use crate::state::{AppState, TabViewState};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use doc_kernel::DocumentBuffer;

pub fn editor_pane_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;

    let (Some(buf), Some(view)) = (s.active_buffer(), s.active_tab_view()) else {
        return col()
            .key("editor-empty")
            .w_full()
            .h_full()
            .center()
            .fill(theme.editor_bg)
            .child(text("No note open").font(k.ty.ui).color(c.text_faint));
    };

    let find_highlights: Vec<TextHighlight> = if s.find.open && !s.find.matches.is_empty() {
        s.find
            .matches
            .iter()
            .enumerate()
            .map(|(i, r)| {
                if i == s.find.current && s.find.past_last.is_none() {
                    let mut h = TextHighlight::new(r.clone(), theme.find_current_bg);
                    h.ring = Some((theme.find_current_ring, 1.0));
                    h
                } else {
                    TextHighlight::new(r.clone(), theme.find_match_bg)
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let editor = note_code_editor(s, theme, buf, view, find_highlights, None);
    let mut root = col()
        .key("editor-pane")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.editor_bg);

    if s.find.open {
        root = root.child(find_replace_bar(s, theme));
    }
    if s.view_mode() != doc_storage::config::ViewMode::Preview
        && let Some(bar) = crate::views::format_toolbar::table_bar(
            theme,
            &view.edit.text,
            view.edit.focus,
            "main",
            "doc-editor",
        )
    {
        root = root.child(bar);
    }

    root.child(editor)
}

/// The editor pane's scroll viewport (see [`AppState::scroll_active_to_line`]).
pub const EDITOR_SCROLL_KEY: &str = "doc-editor-scroll";

/// A note's Markdown source editor, for the main window's active tab (`window` `None`) or an
/// editor window: its edits, keys and selection go to that place.
pub fn note_code_editor(
    s: &AppState,
    theme: &EditorTheme,
    buf: &DocumentBuffer,
    view: &TabViewState,
    highlights: Vec<TextHighlight>,
    window: Option<&str>,
) -> El {
    let k = &theme.kit;
    let wikilink_spans: Vec<Span> = buf
        .prepared
        .wikilinks
        .iter()
        .map(|wl| {
            let color = if s.kernel.index.resolve_wikilink(&wl.target).is_some() {
                theme.wikilink_resolved
            } else {
                theme.wikilink_missing
            };
            Span::new(wl.byte_range.start, wl.byte_range.end)
                .color(color)
                .weight(520.0)
        })
        .collect();

    let editor = CodeEditor::new(&view.edit)
        .key(match window {
            None => "doc-editor".to_owned(),
            Some(key) => format!("window-editor-{key}"),
        })
        .language("markdown")
        .style(theme.editor_style)
        .wrap(true)
        .tab_width(2)
        // The editor only makes its own scroll viewport when given a fixed height; the pane's
        // height is not known here, so the viewport below owns scrolling instead.
        .internal_scroll(false)
        .plain()
        .placeholder("Start writing Markdown… Use [[Note Name]] to link notes.")
        .spans(wikilink_spans)
        .text_highlights(highlights)
        .selection_color(theme.t.selection.bg)
        .layout_handle(&view.layout_handle);
    let editor = match theme.t.selection.caret {
        Some(caret) => editor.caret_color(caret),
        None => editor,
    };

    let editor = match window {
        None => editor
            .on_edit_opt(|s: &mut AppState| s.active_edit_mut())
            .on_change(|s: &mut AppState, tx: &mut Tx| {
                s.on_active_buffer_typed(tx);
                s.update_slash_menu();
                s.sync_preview_from_editor(tx);
            })
            .on_input_selection(|s: &mut AppState, tx: &mut Tx| {
                s.on_active_selection_changed();
                s.check_slash_menu();
                s.sync_preview_from_editor(tx);
            })
            .on_key(|s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| handle_editor_key(s, ev, tx))
            .on_input_paste(|s: &mut AppState, content: &ClipboardContent, _: &mut Tx| {
                s.smart_paste(content)
            }),
        Some(key) => {
            let (k1, k2, k3, k4) = (
                key.to_owned(),
                key.to_owned(),
                key.to_owned(),
                key.to_owned(),
            );
            editor
                .on_edit_opt(move |s: &mut AppState| s.window_edit_mut(&k1))
                .on_change(move |s: &mut AppState, tx: &mut Tx| {
                    s.on_window_editor_typed(&k2, tx);
                    let k = k2.clone();
                    s.in_window_editor(&k, |s| s.update_slash_menu());
                })
                .on_key(move |s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| {
                    s.in_window_editor(&k3, |s| handle_editor_key(s, ev, tx))
                })
                .on_input_paste(
                    move |s: &mut AppState, content: &ClipboardContent, _: &mut Tx| {
                        s.in_window_editor(&k4, |s| s.smart_paste(content))
                    },
                )
        }
    };
    let gutter = full_gutter_width(theme, &view.edit.text, theme.editor_style);
    let editor = match gutter {
        Some(w) => editor.gutter_width(w),
        None => editor,
    };
    let editor = editor.build(k);

    // Fills the pane and scrolls the editor inside it. Its offset feeds the editor's layout
    // handle (which line is at the top); the main window's also keeps its preview in step.
    let viewport = col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec {
        stick_bottom: false,
    });
    let viewport = match window {
        None => viewport.key(EDITOR_SCROLL_KEY).on_scroll_offset_state(
            |s: &mut AppState, pos: ScrollPos, tx: &mut Tx| {
                // Only bookkeeping the view doesn't read: skip rebuilding the view on every
                // scrolled frame (the preview follows through a scroll request, which still runs).
                tx.live_only();
                s.editor_scrolled(pos.offset, tx);
            },
        ),
        Some(key) => {
            let k4 = key.to_owned();
            viewport
                .key(format!("window-editor-scroll-{key}"))
                .on_scroll_offset_state(move |s: &mut AppState, pos: ScrollPos, tx: &mut Tx| {
                    // Bookkeeping only, as in the main window: no view rebuild per frame.
                    tx.live_only();
                    s.window_editor_scrolled(&k4, pos.offset);
                })
        }
    };
    with_full_gutter(theme, theme.scroll_bar(viewport.child(editor)), gutter)
}

/// The width of an editor's line numbers when the theme runs their strip the pane's full
/// height ([`with_full_gutter`] draws it), for the editor to be given so the two line up.
pub(crate) fn full_gutter_width(
    theme: &EditorTheme,
    text: &str,
    style: rune::TextStyle,
) -> Option<f32> {
    theme.t.editor.gutter_full_height.then(|| {
        let lines = text.split('\n').count();
        rune_kit::code_editor::gutter_width_for_lines(lines, style)
    })
}

/// An editor's scrolling `viewport` over the line numbers' strip, `width` wide, running the
/// pane's full height under the editor's own (which stops at the last line).
pub(crate) fn with_full_gutter(theme: &EditorTheme, viewport: El, width: Option<f32>) -> El {
    let Some(width) = width else {
        return viewport;
    };
    let c = &theme.kit.c;
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            rune::el()
                .pin(Some(0.0), Some(0.0), None, Some(0.0))
                .w(width)
                .fill(c.layer_01)
                .border_sides([0.0, 1.0, 0.0, 0.0], c.border_muted), // style-ok: the kit gutter's edge
        )
        .child(viewport)
}

fn handle_editor_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(handled) = s.slash_menu_key(ev) {
        // A pick that opens a picker (Embed) hands it the keyboard.
        if s.palette.mode.is_some() {
            tx.focus("palette-input", false);
        }
        return handled;
    }
    match &ev.key {
        Key::Enter if ev.mods.is_empty() => s.try_smart_enter(),
        Key::Tab if !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => {
            if !s.try_table_tab(ev.mods.shift) {
                s.apply_indent(ev.mods.shift);
            }
            true
        }
        Key::Command('b') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::FORMAT_BOLD, tx);
            true
        }
        Key::Command('i') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::FORMAT_ITALIC, tx);
            true
        }
        Key::Command('k') if !ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::FORMAT_LINK, tx);
            true
        }
        Key::Command('c') if ev.mods.shift && !ev.mods.alt => {
            s.execute_command(core_commands::FORMAT_INLINE_CODE, tx);
            true
        }
        Key::Command(ch) => {
            // Digits by where the key sits: with Shift or Option held, the character it types
            // depends on the keyboard layout (⌘⇧7 is '&' on a US layout, '/' on a German one).
            // Without a physical code (scripts, tests), the character itself.
            use rune::PhysicalKeyCode as P;
            let digit = match tx.physical_key() {
                Some(P::Digit1) => Some(1),
                Some(P::Digit2) => Some(2),
                Some(P::Digit3) => Some(3),
                Some(P::Digit7) => Some(7),
                Some(P::Digit8) => Some(8),
                Some(P::Digit9) => Some(9),
                Some(_) => None,
                None => ch.to_digit(10),
            };
            let cmd = match (digit, *ch, ev.mods.shift, ev.mods.alt) {
                (_, 'x', true, false) => core_commands::FORMAT_STRIKETHROUGH,
                (Some(1), _, false, true) => core_commands::FORMAT_HEADING_1,
                (Some(2), _, false, true) => core_commands::FORMAT_HEADING_2,
                (Some(3), _, false, true) => core_commands::FORMAT_HEADING_3,
                (Some(7), _, true, false) => core_commands::FORMAT_NUMBERED_LIST,
                (Some(8), _, true, false) => core_commands::FORMAT_BULLET_LIST,
                (Some(9), _, true, false) => core_commands::FORMAT_TASK_LIST,
                _ => return false,
            };
            s.execute_command(cmd, tx);
            true
        }
        _ => false,
    }
}

fn find_replace_bar(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;

    let count_label = if s.find.query.text.is_empty() {
        String::new()
    } else if s.find.matches.is_empty() {
        "0 matches".to_string()
    } else if s.find.past_last.is_some() {
        format!("{} found", s.find.matches.len())
    } else {
        format!("{} of {}", s.find.current + 1, s.find.matches.len())
    };

    let find_input = TextInput::new(&s.find.query)
        .placeholder("Find in note…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .width(Some(theme.t.editor.find_input_width))
        .on_edit(|s: &mut AppState| &mut s.find.query)
        .on_change(|s: &mut AppState, tx: &mut Tx| {
            s.recompute_find_matches();
            s.jump_to_current_find_match(tx);
        })
        .on_key_preview(
            |s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
                Key::Enter => {
                    s.step_find_match(!ev.mods.shift, tx);
                    true
                }
                Key::Escape => {
                    s.find.open = false;
                    true
                }
                _ => false,
            },
        )
        .build(k)
        .key("find-query-input");

    let toggle_replace = IconButton::new(&icons::REPLACE)
        .variant(if s.find.replace_open {
            IconButtonVariant::Neutral
        } else {
            IconButtonVariant::GhostMuted
        })
        .control_size(ControlSize::Small)
        .label("Toggle Replace")
        .help(primary!("Toggle Replace (", "H", ")"))
        .on_press(|s: &mut AppState| s.find.replace_open = !s.find.replace_open)
        .build(k)
        .key("find-toggle-replace");

    let case_btn = Button::new("Aa")
        .variant(if s.find.case_sensitive {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .help("Match Case")
        .on_press(|s: &mut AppState| {
            s.find.case_sensitive = !s.find.case_sensitive;
            s.recompute_find_matches();
        })
        .build(k)
        .key("find-case");

    let word_btn = Button::new("W")
        .variant(if s.find.whole_word {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .help("Whole Word")
        .on_press(|s: &mut AppState| {
            s.find.whole_word = !s.find.whole_word;
            s.recompute_find_matches();
        })
        .build(k)
        .key("find-word");

    let prev_btn = IconButton::new(&glyphs::CHEVRON_UP)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("Previous Match")
        .help("Previous Match (⇧Enter)")
        .on_press(|s: &mut AppState, tx: &mut Tx| s.step_find_match(false, tx))
        .build(k)
        .key("find-prev");

    let next_btn = IconButton::new(&glyphs::CHEVRON_DOWN)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("Next Match")
        .help("Next Match (Enter)")
        .on_press(|s: &mut AppState, tx: &mut Tx| s.step_find_match(true, tx))
        .build(k)
        .key("find-next");

    let close_btn = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("Close Find")
        .help("Close (Esc)")
        .on_press(|s: &mut AppState| s.find.open = false)
        .build(k)
        .key("find-close");

    let find_row = row()
        .w_full()
        .gap(theme.t.editor.find_gap)
        .center_y()
        .child(toggle_replace)
        .child(find_input)
        .child(case_btn)
        .child(word_btn)
        .child(
            text(count_label)
                .font(k.ty.small)
                .color(
                    if s.find.matches.is_empty() && !s.find.query.text.is_empty() {
                        c.danger.fg
                    } else {
                        c.text_muted
                    },
                )
                .min_w(theme.t.editor.find_count_width),
        )
        .child(prev_btn)
        .child(next_btn)
        .child(close_btn);

    let mut bar = col()
        .key("find-replace-bar")
        .w_full()
        .px(theme.t.editor.find_padding_x)
        .py(theme.t.editor.find_padding_y)
        .gap(theme.t.editor.find_gap)
        .fill(c.layer_01)
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(find_row);

    if s.find.replace_open {
        let replace_input = TextInput::new(&s.find.replacement)
            .placeholder("Replace with…")
            .width(Some(theme.t.editor.find_input_width))
            .on_edit(|s: &mut AppState| &mut s.find.replacement)
            .on_key_preview(
                |s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| match ev.key {
                    Key::Enter => {
                        s.replace_current_match(tx);
                        true
                    }
                    Key::Escape => {
                        s.find.open = false;
                        true
                    }
                    _ => false,
                },
            )
            .build(k)
            .key("replace-query-input");

        let replace_btn = Button::new("Replace")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut AppState, tx: &mut Tx| s.replace_current_match(tx))
            .build(k)
            .key("find-replace-one");

        let replace_all_btn = Button::new("All")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut AppState| s.replace_all_in_active())
            .build(k)
            .key("find-replace-all");

        let replace_row = row()
            .w_full()
            .pl(theme.t.editor.replace_indent)
            .gap(theme.t.editor.find_gap)
            .center_y()
            .child(replace_input)
            .child(replace_btn)
            .child(replace_all_btn);

        bar = bar.child(replace_row);
    }

    bar
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::EDITOR_SCROLL_KEY;
    use crate::state::AppState;
    use crate::views::shell::app_view;

    fn rect(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element {key}"))
            .rect
    }

    #[test]
    fn a_long_note_scrolls_inside_the_editor_pane() {
        let dir = tempfile::TempDir::new().unwrap();
        let long: String = (1..=400).map(|i| format!("Line {i}\n")).collect();
        std::fs::write(dir.path().join("Long.md"), long).unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(std::path::Path::new("Long.md"), None);

        let (w, h) = (1000.0, 700.0);
        let mut rt = Runtime::new(s, app_view, (w, h), Env::default());
        rt.frame(0.0);
        rt.frame(0.016);

        // The viewport fits in the window; the text inside it is far taller.
        let viewport = rect(&rt, EDITOR_SCROLL_KEY);
        assert!(viewport[1] + viewport[3] <= h + 0.5, "{viewport:?}");
        let editor = rect(&rt, "doc-editor");
        assert!(editor[3] > viewport[3] * 3.0, "{editor:?} {viewport:?}");

        // Going to a line far down scrolls the editor there.
        rt.update(|s, tx| s.scroll_active_to_line(300, tx));
        for i in 0..5 {
            rt.frame(0.1 + i as f64 * 0.016);
        }
        let moved = rect(&rt, "doc-editor");
        assert!(moved[1] < editor[1] - 1000.0, "{moved:?} {editor:?}");
    }
}
