//! The formatting toolbar: headings, inline styles, lists and blocks, and inserts. The main
//! window and every note window show it above their editor. Each button runs a formatting
//! command, which acts on the editor of the window it's pressed in.

use doc_kernel::core_commands;
use doc_markdown::block_format::LineStyle;
use rune::{El, Icon, Tx, col, row};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant};

use crate::icons;
use crate::shortcuts::{alt_primary, primary, shift_primary};
use crate::state::AppState;
use crate::state::formatting::toolbar_state;
use crate::theme::EditorTheme;

/// The toolbar's buttons, for a note whose text is `text` with the cursor at `cursor`.
/// `key` keeps element keys apart between windows; `editor` is the key of the editor the
/// buttons act on, which gets the keyboard back after a press.
pub fn format_toolbar(
    theme: &EditorTheme,
    text: &str,
    cursor: usize,
    key: &str,
    editor: &str,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let (style, quoted) = toolbar_state(text, cursor);
    let run = |cmd: &'static str| {
        let editor = editor.to_owned();
        move |s: &mut AppState, tx: &mut Tx| {
            s.execute_command(cmd, tx);
            tx.focus(&editor, false);
        }
    };

    let label_btn = |label: &'static str, help: &'static str, cmd: &'static str, on: bool| {
        Button::new(label)
            .variant(if on {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .control_size(ControlSize::Small)
            .help(help)
            .on_press(run(cmd))
            .build(k)
            .key(format!("fmt-{key}-{cmd}"))
    };
    let icon_btn = |glyph: &'static Icon,
                    name: &'static str,
                    help: &'static str,
                    cmd: &'static str,
                    on: bool| {
        IconButton::new(glyph)
            .variant(if on {
                IconButtonVariant::Neutral
            } else {
                IconButtonVariant::GhostMuted
            })
            .control_size(ControlSize::Small)
            .label(name)
            .help(help)
            .on_press(run(cmd))
            .build(k)
            .key(format!("fmt-{key}-{cmd}"))
    };
    let gap = || col().w(1.0).h(16.0).mx(4.0).fill(c.border_muted);

    row()
        .key(format!("format-toolbar-{key}"))
        .gap(2.0)
        .center_y()
        // In a narrow window the toolbar gives way and fades out at its right edge.
        .shrink()
        .min_w(0.0)
        .clip_fade_x_edges(0.0, 16.0)
        .child(label_btn(
            "H1",
            alt_primary!("Heading 1 (", "1", ")"),
            core_commands::FORMAT_HEADING_1,
            style == LineStyle::Heading(1),
        ))
        .child(label_btn(
            "H2",
            alt_primary!("Heading 2 (", "2", ")"),
            core_commands::FORMAT_HEADING_2,
            style == LineStyle::Heading(2),
        ))
        .child(label_btn(
            "H3",
            alt_primary!("Heading 3 (", "3", ")"),
            core_commands::FORMAT_HEADING_3,
            style == LineStyle::Heading(3),
        ))
        .child(gap())
        .child(label_btn(
            "B",
            primary!("Bold (", "B", ")"),
            core_commands::FORMAT_BOLD,
            false,
        ))
        .child(label_btn(
            "I",
            primary!("Italic (", "I", ")"),
            core_commands::FORMAT_ITALIC,
            false,
        ))
        .child(label_btn(
            "S",
            shift_primary!("Strikethrough (", "X", ")"),
            core_commands::FORMAT_STRIKETHROUGH,
            false,
        ))
        .child(label_btn(
            "</>",
            shift_primary!("Inline Code (", "C", ")"),
            core_commands::FORMAT_INLINE_CODE,
            false,
        ))
        .child(gap())
        .child(icon_btn(
            &icons::LIST_BULLET,
            "Bulleted List",
            shift_primary!("Bulleted List (", "8", ")"),
            core_commands::FORMAT_BULLET_LIST,
            style == LineStyle::Bullet,
        ))
        .child(icon_btn(
            &icons::LIST_NUMBERED,
            "Numbered List",
            shift_primary!("Numbered List (", "7", ")"),
            core_commands::FORMAT_NUMBERED_LIST,
            style == LineStyle::Numbered,
        ))
        .child(icon_btn(
            &icons::LIST_TASK,
            "Checklist",
            shift_primary!("Checklist (", "9", ")"),
            core_commands::FORMAT_TASK_LIST,
            style == LineStyle::Task,
        ))
        .child(icon_btn(
            &icons::QUOTE,
            "Quote",
            "Quote",
            core_commands::FORMAT_QUOTE,
            quoted,
        ))
        .child(icon_btn(
            &icons::CODE_BLOCK,
            "Code Block",
            "Code Block",
            core_commands::FORMAT_CODE_BLOCK,
            false,
        ))
        .child(gap())
        .child(icon_btn(
            &icons::LINK,
            "Link",
            primary!("Link (", "K", ")"),
            core_commands::FORMAT_LINK,
            false,
        ))
        .child(icon_btn(
            &icons::IMAGE,
            "Image",
            "Image",
            core_commands::INSERT_IMAGE,
            false,
        ))
        .child(icon_btn(
            &icons::TABLE,
            "Table",
            "Table",
            core_commands::INSERT_MARKDOWN_TABLE,
            false,
        ))
        .child(icon_btn(
            &icons::DIVIDER,
            "Divider",
            "Divider",
            core_commands::INSERT_DIVIDER,
            false,
        ))
        .child(gap())
        .child(
            // Opens a window, so the editor isn't refocused.
            IconButton::new(&icons::DIAGRAM)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Diagram")
                .help("Diagram: edit the one at the cursor, or insert one, in a live editor window")
                .on_press(|s: &mut AppState, tx: &mut Tx| {
                    s.execute_command(core_commands::EDIT_DIAGRAM, tx)
                })
                .build(k)
                .key(format!("fmt-{key}-{}", core_commands::EDIT_DIAGRAM)),
        )
        .child(
            IconButton::new(&icons::DRAWING)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Drawing")
                .help("Drawing: edit the one at the cursor, or draw a new one, in its own window")
                .on_press(|s: &mut AppState, tx: &mut Tx| {
                    s.execute_command(core_commands::EDIT_DRAWING, tx)
                })
                .build(k)
                .key(format!("fmt-{key}-{}", core_commands::EDIT_DRAWING)),
        )
}

/// The table row: shown under the formatting toolbar while the cursor is in a table. It says
/// which cell the cursor is in and has menus to add and remove rows and columns, and to align
/// and sort the cursor's column. Few buttons, so it fits a narrow pane. `None` outside a
/// table. `key` and `editor` as for [`format_toolbar`].
pub fn table_bar(
    theme: &EditorTheme,
    text: &str,
    cursor: usize,
    key: &str,
    editor: &str,
) -> Option<El> {
    use doc_markdown::table_edit::{Align, table_cursor};
    use rune::{PopupItem, PopupMenu};
    let (table, cell) = table_cursor(text, cursor)?;
    let k = &theme.kit;
    let c = &k.c;
    let align = table.align[cell.col];
    let header = cell.row == 0;

    let item = |cmd: &str, title: &str| PopupItem::new(cmd, title);
    let rows = PopupMenu::new()
        .item(item(core_commands::TABLE_ROW_ABOVE, "Add Row Above"))
        .item(item(core_commands::TABLE_ROW_BELOW, "Add Row Below"))
        .separator()
        .item(
            item(core_commands::TABLE_DELETE_ROW, "Delete Row")
                .enabled(!header)
                .destructive(true),
        );
    let columns = PopupMenu::new()
        .item(item(core_commands::TABLE_COLUMN_LEFT, "Add Column Left"))
        .item(item(core_commands::TABLE_COLUMN_RIGHT, "Add Column Right"))
        .separator()
        .item(
            item(core_commands::TABLE_DELETE_COLUMN, "Delete Column")
                .enabled(table.cols() > 1)
                .destructive(true),
        );
    let aligns = PopupMenu::new()
        .item(item(core_commands::TABLE_ALIGN_LEFT, "Left").checked(align == Align::Left))
        .item(item(core_commands::TABLE_ALIGN_CENTER, "Center").checked(align == Align::Center))
        .item(item(core_commands::TABLE_ALIGN_RIGHT, "Right").checked(align == Align::Right));
    let sorts = PopupMenu::new()
        .item(item(core_commands::TABLE_SORT_ASCENDING, "A to Z, 0 to 9"))
        .item(item(core_commands::TABLE_SORT_DESCENDING, "Z to A, 9 to 0"));

    let menu_btn = |label: &'static str,
                    help: &'static str,
                    name: &'static str,
                    menu: PopupMenu,
                    enabled: bool| {
        let anchor = format!("table-{key}-{name}");
        let editor = editor.to_owned();
        let a = anchor.clone();
        Button::new(label)
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help(help)
            .disabled(!enabled)
            .on_press(move |_: &mut AppState, tx: &mut Tx| {
                let editor = editor.clone();
                tx.popup_menu(
                    menu.clone(),
                    a.clone(),
                    move |s: &mut AppState, picked: Option<&str>, tx: &mut Tx| {
                        if let Some(cmd) = picked {
                            s.execute_command(cmd, tx);
                        }
                        tx.focus(&editor, false);
                    },
                );
            })
            .build(k)
            .key(anchor)
    };
    let line_up = {
        let editor = editor.to_owned();
        Button::new("Line Up")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help("Line the columns up. Tab does too, moving to the next cell; Shift+Tab goes back")
            .on_press(move |s: &mut AppState, tx: &mut Tx| {
                s.execute_command(core_commands::TABLE_FORMAT, tx);
                tx.focus(&editor, false);
            })
            .build(k)
            .key(format!("table-{key}-{}", core_commands::TABLE_FORMAT))
    };
    let where_ = if header {
        format!("Header · column {} of {}", cell.col + 1, table.cols())
    } else {
        format!(
            "Row {} of {} · column {} of {}",
            cell.row,
            table.body_rows(),
            cell.col + 1,
            table.cols()
        )
    };
    Some(
        row()
            .key(format!("table-bar-{key}"))
            .w_full()
            .h(32.0)
            .px(10.0)
            .gap(2.0)
            .center_y()
            .fill(theme.chrome_bg)
            .border_sides([0.0, 0.0, 1.0, 0.0], c.border_muted)
            .clip_fade_x_edges(0.0, 16.0)
            .child(menu_btn("Row ▾", "Add or delete rows", "rows", rows, true))
            .child(menu_btn(
                "Column ▾",
                "Add or delete columns",
                "columns",
                columns,
                true,
            ))
            .child(menu_btn(
                "Align ▾",
                "Align this column",
                "align",
                aligns,
                true,
            ))
            .child(menu_btn(
                "Sort ▾",
                "Sort the rows by this column: numbers by value, text A to Z",
                "sort",
                sorts,
                table.body_rows() > 1,
            ))
            .child(line_up)
            .child(col().grow(1.0).min_w(8.0))
            .child(
                rune::text(where_)
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .truncate()
                    .shrink()
                    .min_w(0.0)
                    .key(format!("table-{key}-where")),
            ),
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use doc_kernel::core_commands;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::state::AppState;
    use crate::views::shell::app_view;
    use crate::views::window::secondary_window_view;

    fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
        for _ in 0..2 {
            *t += 0.016;
            rt.frame(*t);
        }
    }

    fn press(rt: &mut Runtime<AppState>, key: Key, shift: bool, t: &mut f64) {
        rt.key(KeyEvent {
            key,
            mods: Mods {
                shift,
                ..Mods::default()
            },
        });
        frames(rt, t);
    }

    fn type_keys(rt: &mut Runtime<AppState>, text: &str, t: &mut f64) {
        for ch in text.chars() {
            press(rt, Key::Text(ch.to_string()), false, t);
        }
    }

    /// Open the Table row's menu `name` and pick `cmd` from it.
    fn pick(rt: &mut Runtime<AppState>, key: &str, name: &str, cmd: &str, t: &mut f64) {
        rt.click(&format!("table-{key}-{name}"));
        frames(rt, t);
        let menu = rt.popup_menu().expect("the menu opened").clone();
        let item = menu
            .entries
            .iter()
            .find_map(|e| match e {
                rune::PopupEntry::Item(i) if i.id() == cmd => Some(i.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{cmd} is in the {name} menu"));
        assert!(item.is_enabled(), "{cmd} is enabled");
        rt.resolve_popup(Some(cmd)).unwrap();
        frames(rt, t);
    }

    fn texts(rt: &Runtime<AppState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    fn note(rt: &Runtime<AppState>) -> String {
        rt.state.active_buffer().unwrap().content.clone()
    }

    fn state_with(text: &str) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Plan.md"), text).unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Split;
        s.open_note(Path::new("Plan.md"), None);
        (dir, s)
    }

    const NOTE: &str = "# Plan\n\n| Name | Price |\n|---|---|\n| Acme | 10 |\n\nAfter\n";

    /// Through the main window's views: the Table row shows in a table, its buttons and Tab
    /// edit the note, and it goes away outside the table.
    #[test]
    fn editing_a_table_through_the_table_row_and_tab() {
        let (_dir, mut s) = state_with(NOTE);
        let at = NOTE.find("Acme").unwrap();
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = at;
        edit.focus = at;
        let mut t = 0.0;
        let mut rt = Runtime::new(s, app_view, (1400.0, 800.0), Env::default());
        frames(&mut rt, &mut t);
        assert!(
            texts(&rt).iter().any(|x| x == "Row 1 of 1 · column 1 of 2"),
            "{:?}",
            texts(&rt)
        );

        // Row Below, then type into the new row, Tab to the next cell, type again.
        pick(
            &mut rt,
            "main",
            "rows",
            core_commands::TABLE_ROW_BELOW,
            &mut t,
        );
        type_keys(&mut rt, "Beta", &mut t);
        press(&mut rt, Key::Tab, false, &mut t);
        type_keys(&mut rt, "2", &mut t);
        assert!(
            note(&rt).contains("| Name | Price |\n| ---- | ----- |\n| Acme | 10    |\n| Beta | 2"),
            "{}",
            note(&rt)
        );
        // Shift+Tab goes back and selects the cell's text: typing replaces it.
        press(&mut rt, Key::Tab, true, &mut t);
        type_keys(&mut rt, "Bolt", &mut t);
        assert!(note(&rt).contains("| Bolt | 2"), "{}", note(&rt));

        // Sort by Price, numbers by value: 2 before 10. Then align it right.
        rt.update(|s, _| {
            let edit = s.active_edit_mut().unwrap();
            let p = edit.text.find("| 2").unwrap() + 2;
            edit.anchor = p;
            edit.focus = p;
        });
        frames(&mut rt, &mut t);
        pick(
            &mut rt,
            "main",
            "sort",
            core_commands::TABLE_SORT_ASCENDING,
            &mut t,
        );
        pick(
            &mut rt,
            "main",
            "align",
            core_commands::TABLE_ALIGN_RIGHT,
            &mut t,
        );
        assert!(
            note(&rt).contains(
                "| Name | Price |\n| ---- | ----: |\n| Bolt |     2 |\n| Acme |    10 |\n\nAfter"
            ),
            "{}",
            note(&rt)
        );
        // One undo step per button.
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        frames(&mut rt, &mut t);
        assert!(note(&rt).contains("| ---- | ----- |"), "{}", note(&rt));

        // Outside the table: no Table row, and Tab indents as before.
        rt.update(|s, _| {
            let edit = s.active_edit_mut().unwrap();
            let p = edit.text.find("After").unwrap();
            edit.anchor = p;
            edit.focus = p;
        });
        frames(&mut rt, &mut t);
        assert!(
            !texts(&rt)
                .iter()
                .any(|x| x.starts_with("Row ") || x.starts_with("Header ·"))
        );
        press(&mut rt, Key::Tab, false, &mut t);
        assert!(note(&rt).contains("\n  After"), "{}", note(&rt));
    }

    /// The Table row is in note windows too, and acts on the window's editor.
    #[test]
    fn a_note_window_has_the_table_row() {
        let (_dir, mut s) = state_with(NOTE);
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        s.sync_window_editors();
        let at = NOTE.find("Price").unwrap();
        let edit = s.window_edit_mut(&key).unwrap();
        edit.anchor = at;
        edit.focus = at;
        let mut t = 0.0;
        let mut rt = Runtime::new(s, secondary_window_view, (1300.0, 700.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt, &mut t);
        assert!(
            texts(&rt).iter().any(|x| x == "Header · column 2 of 2"),
            "{:?}",
            texts(&rt)
        );
        pick(
            &mut rt,
            &key,
            "columns",
            core_commands::TABLE_COLUMN_RIGHT,
            &mut t,
        );
        type_keys(&mut rt, "Notes", &mut t);
        // The cell grows as it's typed in; Tab lines the columns up again.
        press(&mut rt, Key::Tab, false, &mut t);
        assert!(
            rt.state.window_edit_mut(&key).unwrap().text.contains(
                "| Name | Price | Notes |\n| ---- | ----- | ----- |\n| Acme | 10    |       |"
            ),
            "{}",
            rt.state.window_edit_mut(&key).unwrap().text
        );
    }
}
