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
}
