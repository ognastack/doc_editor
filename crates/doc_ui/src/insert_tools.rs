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
}

/// Every insert tool, in toolbar and slash menu order. On the toolbar, the tools that edit in
/// place come first, then a gap, then those that open a window.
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

    /// Every kernel command that inserts something is an insert tool, and every insert tool
    /// is a kernel command: one can't be added without the other.
    #[test]
    fn every_insert_command_is_a_tool_and_back() {
        let registry = doc_kernel::CommandRegistry::with_core_commands();
        let mut kernel: Vec<&str> = registry
            .all()
            .iter()
            .filter(|c| c.title.contains("Insert"))
            .map(|c| c.id.as_str())
            .collect();
        let mut tools: Vec<&str> = INSERT_TOOLS.iter().map(|t| t.command).collect();
        kernel.sort();
        tools.sort();
        assert_eq!(kernel, tools);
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
    }
}
