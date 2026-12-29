//! The insert tools: blocks and links put into a note at the cursor (a table, an image, a
//! drawing…). Each is described once, in [`INSERT_TOOLS`], and the formatting toolbar, the
//! slash menu and the format commands are built from that description. The command's id and
//! its palette entry stay in `doc_kernel`; what it does and how it looks live here.
//!
//! To add one: a command in `doc_kernel` (titled "Insert …", which a test checks), a line
//! here, and its button or slash entry if it has them.

use doc_kernel::core_commands;
use doc_markdown::block_format::{InsertBlock, insert_block, insert_image};
use rune::Icon;

use crate::icons;
use crate::shortcuts::primary;
use crate::state::AppState;

/// One insert tool.
pub struct InsertTool {
    /// The kernel command that runs it, from the palette, the toolbar or the slash menu.
    pub command: &'static str,
    /// Insert it into the note being edited (or open its window).
    pub run: fn(&mut AppState),
    /// It edits the text at the cursor, so it waits while the editor is hidden (Preview).
    /// Tools that open their own window don't need the editor in view.
    pub edits_in_place: bool,
    /// Its formatting toolbar button, if it has one.
    pub toolbar: Option<ToolbarButton>,
    /// Its slash menu entry, if it has one.
    pub slash: Option<SlashEntry>,
}

/// An insert tool's toolbar button.
pub struct ToolbarButton {
    pub icon: &'static Icon,
    pub label: &'static str,
    pub help: &'static str,
}

/// An insert tool's slash menu entry.
pub struct SlashEntry {
    pub name: &'static str,
    /// Shown beside the name: what it inserts.
    pub hint: &'static str,
    /// Other words that find it.
    pub aliases: &'static [&'static str],
    /// Picked from the menu, the `/query` is taken out as its own step before it runs. Tools
    /// that edit the text in one step take it out in that same step instead, so one undo
    /// brings it back.
    pub clears_query_first: bool,
}

/// Every insert tool, in slash menu order. The toolbar shows those with a button in the same
/// order, but grouped: the tools that edit in place, a gap, then those that open a window.
pub static INSERT_TOOLS: &[InsertTool] = &[
    InsertTool {
        command: core_commands::FORMAT_LINK,
        run: AppState::apply_insert_link,
        edits_in_place: true,
        toolbar: Some(ToolbarButton {
            icon: &icons::LINK,
            label: "Link",
            help: primary!("Link (", "K", ")"),
        }),
        slash: None,
    },
    InsertTool {
        command: core_commands::INSERT_IMAGE,
        run: |s| s.apply_block_edit(insert_image),
        edits_in_place: true,
        toolbar: Some(ToolbarButton {
            icon: &icons::IMAGE,
            label: "Image",
            help: "Image",
        }),
        slash: Some(SlashEntry {
            name: "Image",
            hint: "![]()",
            aliases: &["img", "picture", "photo"],
            clears_query_first: false,
        }),
    },
    InsertTool {
        command: core_commands::INSERT_MARKDOWN_TABLE,
        run: |s| s.apply_block_edit(|t, sel| insert_block(t, sel, InsertBlock::Table)),
        edits_in_place: true,
        toolbar: Some(ToolbarButton {
            icon: &icons::TABLE,
            label: "Table",
            help: "Table",
        }),
        slash: Some(SlashEntry {
            name: "Table",
            hint: "| | |",
            aliases: &["grid", "columns"],
            clears_query_first: false,
        }),
    },
    InsertTool {
        command: core_commands::INSERT_DIVIDER,
        run: |s| s.apply_block_edit(|t, sel| insert_block(t, sel, InsertBlock::Divider)),
        edits_in_place: true,
        toolbar: Some(ToolbarButton {
            icon: &icons::DIVIDER,
            label: "Divider",
            help: "Divider",
        }),
        slash: Some(SlashEntry {
            name: "Divider",
            hint: "---",
            aliases: &["hr", "rule", "line", "separator"],
            clears_query_first: false,
        }),
    },
    InsertTool {
        command: core_commands::INSERT_CALLOUT,
        run: |s| s.apply_block_edit(doc_markdown::callout::insert_callout),
        edits_in_place: true,
        toolbar: None,
        slash: Some(SlashEntry {
            name: "Callout",
            hint: "> [!note]",
            aliases: &["note", "tip", "warning", "admonition", "alert", "info"],
            clears_query_first: false,
        }),
    },
    InsertTool {
        command: core_commands::INSERT_FOOTNOTE,
        run: |s| s.apply_block_edit(|t, sel| doc_markdown::callout::insert_footnote(t, sel, None)),
        edits_in_place: true,
        toolbar: None,
        slash: Some(SlashEntry {
            name: "Footnote",
            hint: "[^1]",
            aliases: &["reference", "cite", "endnote"],
            clears_query_first: false,
        }),
    },
    InsertTool {
        command: core_commands::EDIT_DIAGRAM,
        run: AppState::edit_or_insert_diagram,
        edits_in_place: false,
        toolbar: Some(ToolbarButton {
            icon: &icons::DIAGRAM,
            label: "Diagram",
            help: "Diagram: edit the one at the cursor, or insert one, in a live editor window",
        }),
        slash: Some(SlashEntry {
            name: "Diagram",
            hint: "Mermaid, in its window",
            aliases: &["mermaid", "flowchart", "chart", "graph"],
            clears_query_first: true,
        }),
    },
    InsertTool {
        command: core_commands::EDIT_DRAWING,
        run: AppState::edit_or_insert_drawing,
        edits_in_place: false,
        toolbar: Some(ToolbarButton {
            icon: &icons::DRAWING,
            label: "Drawing",
            help: "Drawing: edit the one at the cursor, or draw a new one, in its own window",
        }),
        slash: Some(SlashEntry {
            name: "Drawing",
            hint: "lines, shapes, colours",
            aliases: &["draw", "sketch", "doodle", "pen", "whiteboard", "paint"],
            clears_query_first: false,
        }),
    },
    InsertTool {
        command: core_commands::INSERT_PROPERTY_TABLE,
        run: AppState::insert_property_table,
        edits_in_place: true,
        toolbar: None,
        slash: Some(SlashEntry {
            name: "Property Table",
            hint: "notes and their properties",
            aliases: &["query", "properties", "database", "notes"],
            clears_query_first: true,
        }),
    },
    InsertTool {
        command: core_commands::INSERT_CHART,
        run: AppState::insert_chart,
        edits_in_place: true,
        toolbar: None,
        slash: Some(SlashEntry {
            name: "Chart",
            hint: "from notes or a CSV file",
            aliases: &["plot", "bar", "pie", "csv", "data"],
            clears_query_first: true,
        }),
    },
    InsertTool {
        command: core_commands::INSERT_EMBED,
        run: AppState::open_embed_picker_here,
        // It opens a picker; what is picked goes in then (refused in Preview there).
        edits_in_place: false,
        toolbar: None,
        slash: Some(SlashEntry {
            name: "Embed",
            hint: "![[note#heading]]",
            aliases: &["transclude", "include", "block", "section", "embed note"],
            clears_query_first: true,
        }),
    },
];

/// The insert tool command `id` runs, if it's one.
pub fn insert_tool(id: &str) -> Option<&'static InsertTool> {
    INSERT_TOOLS.iter().find(|t| t.command == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel's insert commands and the tools are the same set: one can't be added
    /// without the other.
    #[test]
    fn every_insert_command_is_a_tool_and_back() {
        let registry = doc_kernel::CommandRegistry::with_core_commands();
        let mut kernel: Vec<&str> = core_commands::INSERTS.to_vec();
        let mut tools: Vec<&str> = INSERT_TOOLS.iter().map(|t| t.command).collect();
        kernel.sort();
        tools.sort();
        assert_eq!(kernel, tools);
        for id in tools {
            assert!(registry.get(id).is_some(), "{id} is in the palette");
        }
    }

    #[test]
    fn tools_are_listed_once() {
        let mut ids: Vec<&str> = INSERT_TOOLS.iter().map(|t| t.command).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), INSERT_TOOLS.len());
        for id in ids {
            assert!(
                !crate::state::formatting::FORMAT_COMMANDS.contains(&id),
                "{id} is a tool, not in FORMAT_COMMANDS too"
            );
        }
        let slash: Vec<&str> = crate::state::slash::slash_items()
            .iter()
            .map(|i| i.command)
            .collect();
        for (i, id) in slash.iter().enumerate() {
            assert!(!slash[..i].contains(id), "{id} is in the slash menu once");
        }
    }

    /// Every tool, run as its command on a note: in Split each one inserts (or opens its
    /// window); in Preview the in-place ones wait and say why, and the text is untouched.
    #[test]
    fn every_tool_inserts_in_split_and_waits_in_preview() {
        use doc_storage::config::ViewMode;
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("a.md"), "Hello\n").unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(std::path::Path::new("a.md"), None);
        let reset = |s: &mut AppState| {
            let edit = s.active_edit_mut().unwrap();
            edit.replace_text_recorded("Hello\n");
            edit.anchor = 6;
            edit.focus = 6;
            s.on_active_buffer_changed();
            s.status_message = None;
        };
        for tool in INSERT_TOOLS {
            s.kernel.config.view_mode = ViewMode::Split;
            reset(&mut s);
            let windows = s.windows.registry.entries().len();
            assert!(s.run_format_command(tool.command), "{}", tool.command);
            let text = s.active_edit().unwrap().text.clone();
            if tool.edits_in_place {
                assert_ne!(text, "Hello\n", "{} inserted", tool.command);
            } else {
                // A window, or a picker (Insert Embed…).
                let opened =
                    s.windows.registry.entries().len() > windows || s.palette.mode.is_some();
                assert!(opened, "{} opened its window", tool.command);
                s.close_palette();
            }

            s.kernel.config.view_mode = ViewMode::Preview;
            reset(&mut s);
            s.run_format_command(tool.command);
            if tool.edits_in_place {
                assert_eq!(s.active_edit().unwrap().text, "Hello\n", "{}", tool.command);
                let status = s.status_message.as_ref().map(|(m, _)| m.as_str());
                assert_eq!(status, Some("Switch to Editor or Split to format text"));
            }
        }
    }
}
