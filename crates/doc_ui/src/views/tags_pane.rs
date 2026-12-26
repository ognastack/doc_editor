//! The Tags panel (left sidebar) and the inspector's Outline tab.

use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::TextInput;

use crate::icons;
use crate::state::AppState;
use crate::state::tags::{TAG_NOTES_SHOWN, TAGS_FILTER_KEY, current_heading, filter_tag_rows};
use crate::theme::EditorTheme;

/// Every tag in the vault, nested tags under their parents. A click lists a tag's notes under
/// it; a click on a note opens it.
pub fn tags_panel(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;

    let filter = TextInput::new(&s.tags_panel.filter)
        .placeholder("Filter tags…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .on_edit(|s: &mut AppState| &mut s.tags_panel.filter)
        .build(k)
        .key(TAGS_FILTER_KEY);

    let rows = filter_tag_rows(&s.tags_panel.rows, &s.tags_panel.filter.text);
    let mut list = col().key("tags-list").w_full().gap(1.0).pb(12.0);
    if s.tags_panel.rows.is_empty() {
        list = list.child(
            text("No tags yet. Add #tags to notes, or tags: in their front matter.")
                .font(k.ty.text_small)
                .color(c.text_faint)
                .wrap(),
        );
    } else if rows.is_empty() {
        list = list.child(
            text("No tag matches.")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    }
    for r in rows {
        let open = s.tags_panel.open.contains(&r.tag);
        let tag = r.tag.clone();
        let indent = 8.0 + 14.0 * r.depth as f32;
        let tag_row = k.interactive(
            row()
                .key(format!("tag:{}", r.tag))
                .w_full()
                .pl(indent)
                .pr(8.0)
                .py(5.0)
                .gap(6.0)
                .radius(6.0)
                .center_y()
                .fill(if open {
                    theme.accent.alpha(0.12)
                } else {
                    c.layer_01.alpha(0.0)
                })
                .child(icon(&icons::HASH, 12.0).color(if open {
                    theme.accent
                } else {
                    c.icon_muted
                }))
                .child(
                    text(if r.depth == 0 {
                        r.tag.clone()
                    } else {
                        r.name.clone()
                    })
                    .font(k.ty.ui)
                    .color(c.text_base)
                    .truncate()
                    .grow(1.0),
                )
                .child(
                    text(r.count.to_string())
                        .font(k.ty.small)
                        .color(c.text_faint),
                )
                .on_press(move |s: &mut AppState| s.toggle_tag(&tag)),
        );
        list = list.child(tag_row);
        if open {
            let notes = s.tag_notes(&r.tag);
            let more = notes.len().saturating_sub(TAG_NOTES_SHOWN);
            for (i, rel) in notes.into_iter().take(TAG_NOTES_SHOWN).enumerate() {
                let title = doc_storage::note_title(&rel);
                let folder = rel
                    .parent()
                    .map(doc_storage::normalize_slash_path)
                    .unwrap_or_default();
                let active = s.active_buffer().is_some_and(|b| b.rel_path == rel);
                let mut item = row()
                    .key(format!("tag-note:{i}:{}", r.tag))
                    .w_full()
                    .pl(indent + 18.0)
                    .pr(8.0)
                    .py(4.0)
                    .gap(6.0)
                    .radius(6.0)
                    .center_y()
                    .child(icon(&icons::FILE_TEXT, 12.0).color(theme.accent))
                    .child(
                        text(title)
                            .font(k.ty.text_small)
                            .color(if active { theme.accent } else { c.text_base })
                            .truncate(),
                    );
                if !folder.is_empty() {
                    item = item.child(text(folder).font(k.ty.small).color(c.text_faint).truncate());
                }
                list = list.child(k.interactive(item.on_press(
                    move |s: &mut AppState, tx: &mut Tx| {
                        s.open_note_and_scroll(&rel, None, tx);
                    },
                )));
            }
            if more > 0 {
                list = list.child(
                    row().w_full().pl(indent + 18.0).py(4.0).child(
                        text(format!("{more} more"))
                            .font(k.ty.small)
                            .color(c.text_faint),
                    ),
                );
            }
        }
    }

    col()
        .key("tags-panel")
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .pb(8.0)
        .gap(8.0)
        .child(filter)
        .child(
            col()
                .key("tags-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

/// The open note's headings, indented by level, the one the cursor is under marked. A click
/// jumps there.
pub fn outline_content(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let Some(buf) = s.active_buffer() else {
        return col().w_full().padding(16.0).child(
            text("Open a note to see its outline")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    };
    let headings = s.outline();
    let mut content = col()
        .key("outline-list")
        .w_full()
        .padding(12.0)
        .gap(1.0)
        .child(
            text(format!("HEADINGS ({})", headings.len()))
                .font(k.ty.small_medium)
                .color(c.text_faint),
        );
    if headings.is_empty() {
        return content.gap(6.0).child(
            text("This note has no headings. Lines starting with # are headings.")
                .font(k.ty.text_small)
                .color(c.text_faint)
                .wrap(),
        );
    }
    let cursor = s.active_edit().map(|e| e.focus).unwrap_or(buf.cursor_byte);
    let here = current_heading(&headings, cursor);
    let top = headings.iter().map(|h| h.level).min().unwrap_or(1);
    content = content.child(col().h(4.0));
    for (i, h) in headings.iter().enumerate() {
        let line = h.line;
        let is_here = here == Some(i);
        let depth = h.level.saturating_sub(top) as f32;
        content = content.child(
            k.interactive(
                row()
                    .key(format!("outline-item-{i}"))
                    .w_full()
                    .pl(8.0 + 14.0 * depth)
                    .pr(8.0)
                    .py(5.0)
                    .radius(6.0)
                    .center_y()
                    .fill(if is_here {
                        theme.accent.alpha(0.18)
                    } else {
                        c.layer_01.alpha(0.0)
                    })
                    .child(
                        text(h.title.clone())
                            .font(if h.level <= top {
                                k.ty.ui_medium
                            } else {
                                k.ty.ui
                            })
                            .color(if is_here {
                                theme.accent
                            } else if h.level <= top + 1 {
                                c.text_base
                            } else {
                                c.text_muted
                            })
                            .truncate(),
                    )
                    .on_press(move |s: &mut AppState, tx: &mut Tx| s.jump_to_heading(line, tx)),
            ),
        );
    }
    content
}
