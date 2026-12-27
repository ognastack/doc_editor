//! The Tags panel (left sidebar) and the inspector's Outline tab.

use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::TextInput;

use crate::icons;
use crate::state::AppState;
use crate::state::tags::{TAG_NOTES_SHOWN, TAGS_FILTER_KEY, current_heading, filter_tag_rows};
use crate::theme::EditorTheme;
use doc_theme::Space;

/// Every tag in the vault, nested tags under their parents. A click lists a tag's notes under
/// it; a click on a note opens it.
pub fn tags_panel(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let filter = TextInput::new(&s.tags_panel.filter)
        .placeholder("Filter tags…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .on_edit(|s: &mut AppState| &mut s.tags_panel.filter)
        .build(k)
        .key(TAGS_FILTER_KEY);

    let rows = filter_tag_rows(&s.tags_panel.rows, &s.tags_panel.filter.text);
    let mut list = col()
        .key("tags-list")
        .w_full()
        .gap(t.tree_row.spacing)
        .pb(t.panel.padding);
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
        let indent = t.tree_row.padding_left + t.tree_row.indent * r.depth as f32;
        let tag_row = k.interactive(
            row()
                .key(format!("tag:{}", r.tag))
                .w_full()
                .pl(indent)
                .pr(t.tree_row.padding_right)
                .py(t.tree_row.padding_y)
                .gap(t.tree_row.gap)
                .radius(t.tree_row.radius)
                .center_y()
                .fill(if open {
                    t.tree_row.open_fill
                } else {
                    t.tree_row.rest_fill
                })
                .child(icon(&icons::HASH, t.tree_row.icon).color(if open {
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
                    .pl(indent + t.tree_row.child_indent)
                    .pr(t.tree_row.padding_right)
                    .py(t.tree_row.child_padding_y)
                    .gap(t.tree_row.gap)
                    .radius(t.tree_row.radius)
                    .center_y()
                    .child(icon(&icons::FILE_TEXT, t.tree_row.icon).color(theme.accent))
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
                    row()
                        .w_full()
                        .pl(indent + t.tree_row.child_indent)
                        .py(t.tree_row.child_padding_y)
                        .child(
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
        .px(t.sidebar.body_padding)
        .pb(t.sidebar.body_padding)
        .gap(t.sidebar.body_gap)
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
    let t = &theme.t;
    let c = &k.c;
    let Some(buf) = s.active_buffer() else {
        return col().w_full().padding(theme.t.panel.empty_padding).child(
            text("Open a note to see its outline")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    };
    let headings = s.outline();
    let mut content = col()
        .key("outline-list")
        .w_full()
        .padding(t.panel.padding)
        .gap(t.tree_row.spacing)
        .child(
            text(format!("HEADINGS ({})", headings.len()))
                .font(k.ty.small_medium)
                .color(c.text_faint),
        );
    if headings.is_empty() {
        return content.gap(theme.sp(Space::S3)).child(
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
                    .pl(t.tree_row.padding_left + t.tree_row.indent * depth)
                    .pr(t.tree_row.padding_right)
                    .py(t.tree_row.padding_y)
                    .radius(t.tree_row.radius)
                    .center_y()
                    .fill(if is_here {
                        t.tree_row.current_fill
                    } else {
                        t.tree_row.rest_fill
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
