use crate::search::fuzzy_score;
use doc_plugin_api::PluginCommandContribution;

/// Well-known built-in command identifiers.
pub mod core_commands {
    pub const OPEN_VAULT: &str = "core.vault.open";
    pub const NEW_VAULT: &str = "core.vault.new";
    pub const SWITCH_VAULT: &str = "core.vault.switch";
    pub const CLOSE_VAULT: &str = "core.vault.close";
    pub const NEW_NOTE: &str = "core.file.new_note";
    pub const NEW_FOLDER: &str = "core.file.new_folder";
    pub const NEW_NOTE_FROM_TEMPLATE: &str = "core.file.new_from_template";
    pub const OPEN_DAILY_NOTE: &str = "core.file.daily_note";
    pub const QUICK_CAPTURE: &str = "core.capture.quick";
    pub const OPEN_VAULT_GRAPH: &str = "core.view.vault_graph";
    pub const CLIP_WEB_PAGE: &str = "core.capture.clip_web_page";
    pub const PASTE_AS_CLIPPING: &str = "core.capture.paste_clipping";
    pub const PASTE_PLAIN_TEXT: &str = "core.edit.paste_plain";
    pub const CITE_SOURCE: &str = "core.edit.cite_source";
    pub const CLOSE_ACTIVE_TAB: &str = "core.file.close_tab";
    pub const SAVE_ACTIVE_NOTE: &str = "core.file.save";
    pub const RELOAD_ACTIVE_FROM_DISK: &str = "core.file.reload_from_disk";
    pub const OVERWRITE_ACTIVE_TO_DISK: &str = "core.file.overwrite_to_disk";
    pub const CYCLE_VIEW_MODE: &str = "core.view.cycle";
    pub const VIEW_EDITOR: &str = "core.view.editor";
    pub const VIEW_SPLIT: &str = "core.view.split";
    pub const VIEW_PREVIEW: &str = "core.view.preview";
    pub const TOGGLE_SIDEBAR: &str = "core.view.toggle_sidebar";
    pub const TOGGLE_BACKLINKS: &str = "core.view.toggle_backlinks";
    pub const SHOW_OUTLINE: &str = "core.view.outline";
    pub const SHOW_TAGS: &str = "core.view.tags";
    pub const TOGGLE_THEME: &str = "core.appearance.toggle_theme";
    pub const OPEN_APPEARANCE: &str = "appearance.open";
    pub const SELECT_THEME: &str = "appearance.select_theme";
    pub const MODE_LIGHT: &str = "appearance.mode.light";
    pub const MODE_DARK: &str = "appearance.mode.dark";
    pub const MODE_SYSTEM: &str = "appearance.mode.system";
    pub const RELOAD_THEMES: &str = "appearance.reload_themes";
    pub const OPEN_THEMES_FOLDER: &str = "appearance.open_themes_folder";
    pub const DUPLICATE_THEME: &str = "appearance.duplicate_theme";
    pub const RESET_APPEARANCE: &str = "appearance.reset";
    pub const FOCUS_VAULT_SEARCH: &str = "core.search.vault";
    pub const OPEN_QUICK_SWITCHER: &str = "core.nav.quick_switcher";
    pub const OPEN_COMMAND_PALETTE: &str = "core.nav.command_palette";
    pub const OPEN_FIND: &str = "core.search.find";
    pub const OPEN_FIND_REPLACE: &str = "core.search.find_replace";
    pub const FORMAT_BOLD: &str = "core.edit.format_bold";
    pub const FORMAT_ITALIC: &str = "core.edit.format_italic";
    pub const FORMAT_INLINE_CODE: &str = "core.edit.format_inline_code";
    pub const FORMAT_LINK: &str = "core.edit.format_link";
    pub const INSERT_PROPERTY_TABLE: &str = "core.edit.insert_table";
    pub const INSERT_CHART: &str = "core.edit.insert_chart";
    pub const FORMAT_STRIKETHROUGH: &str = "core.edit.format_strikethrough";
    pub const FORMAT_HEADING_1: &str = "core.edit.format_heading_1";
    pub const FORMAT_HEADING_2: &str = "core.edit.format_heading_2";
    pub const FORMAT_HEADING_3: &str = "core.edit.format_heading_3";
    pub const FORMAT_BULLET_LIST: &str = "core.edit.format_bullet_list";
    pub const FORMAT_NUMBERED_LIST: &str = "core.edit.format_numbered_list";
    pub const FORMAT_TASK_LIST: &str = "core.edit.format_task_list";
    pub const FORMAT_QUOTE: &str = "core.edit.format_quote";
    pub const FORMAT_CODE_BLOCK: &str = "core.edit.format_code_block";
    pub const INSERT_MARKDOWN_TABLE: &str = "core.edit.insert_markdown_table";
    pub const INSERT_DIVIDER: &str = "core.edit.insert_divider";
    pub const INSERT_CALLOUT: &str = "core.edit.insert_callout";
    pub const INSERT_FOOTNOTE: &str = "core.edit.insert_footnote";
    pub const CITE_SOURCE_FOOTNOTE: &str = "core.edit.cite_source_footnote";
    pub const INSERT_IMAGE: &str = "core.edit.insert_image";
    pub const EDIT_DIAGRAM: &str = "core.edit.diagram";
    pub const EDIT_DRAWING: &str = "core.edit.drawing";
    pub const INSERT_EMBED: &str = "core.edit.insert_embed";
    pub const COPY_BLOCK_LINK: &str = "core.edit.copy_block_link";
    /// The commands that insert something into a note at the cursor: the UI describes each as
    /// an insert tool (its button, slash entry and handler), and a test there checks it does.
    pub const INSERTS: &[&str] = &[
        FORMAT_LINK,
        INSERT_IMAGE,
        INSERT_MARKDOWN_TABLE,
        INSERT_DIVIDER,
        INSERT_CALLOUT,
        INSERT_FOOTNOTE,
        EDIT_DIAGRAM,
        EDIT_DRAWING,
        INSERT_PROPERTY_TABLE,
        INSERT_CHART,
        INSERT_EMBED,
    ];
    pub const TABLE_ROW_ABOVE: &str = "core.table.row_above";
    pub const TABLE_ROW_BELOW: &str = "core.table.row_below";
    pub const TABLE_DELETE_ROW: &str = "core.table.delete_row";
    pub const TABLE_COLUMN_LEFT: &str = "core.table.column_left";
    pub const TABLE_COLUMN_RIGHT: &str = "core.table.column_right";
    pub const TABLE_DELETE_COLUMN: &str = "core.table.delete_column";
    pub const TABLE_ALIGN_LEFT: &str = "core.table.align_left";
    pub const TABLE_ALIGN_CENTER: &str = "core.table.align_center";
    pub const TABLE_ALIGN_RIGHT: &str = "core.table.align_right";
    pub const TABLE_SORT_ASCENDING: &str = "core.table.sort_ascending";
    pub const TABLE_SORT_DESCENDING: &str = "core.table.sort_descending";
    pub const TABLE_FORMAT: &str = "core.table.format";
    pub const OPEN_PLUGIN_MANAGER: &str = "core.plugins.manage";
    pub const RELOAD_PLUGINS: &str = "core.plugins.reload";
    pub const TRUST_VAULT_PLUGINS: &str = "core.plugins.trust_vault";
    pub const REVOKE_VAULT_TRUST: &str = "core.plugins.revoke_trust";
    pub const TOGGLE_AGENT_PANEL: &str = "core.agent.toggle_panel";
    pub const OPEN_NOTE_WINDOW: &str = "core.view.open_note_window";
    pub const STOP_AGENT: &str = "core.agent.stop";
    pub const NEW_AGENT_CONVERSATION: &str = "core.agent.new_conversation";
    pub const AGENT_SETTINGS: &str = "core.agent.settings";
    pub const AGENT_ACTIVITY: &str = "core.agent.activity";
    pub const AGENT_REVIEW: &str = "core.agent.review";
    pub const AGENT_ACCESS_OFF: &str = "core.agent.access_off";
    pub const AGENT_ACCESS_READ_ONLY: &str = "core.agent.access_read_only";
    pub const AGENT_ACCESS_READ_WRITE: &str = "core.agent.access_read_write";
    pub const TOGGLE_TERMINAL: &str = "core.terminal.toggle";
    pub const NEW_TERMINAL: &str = "core.terminal.new";
    pub const CLOSE_TERMINAL: &str = "core.terminal.close";
}

#[cfg(target_os = "macos")]
macro_rules! primary {
    ($k:literal) => {
        concat!("⌘", $k)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! primary {
    ($k:literal) => {
        concat!("Ctrl+", $k)
    };
}

#[cfg(target_os = "macos")]
macro_rules! shift_primary {
    ($k:literal) => {
        concat!("⇧⌘", $k)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! shift_primary {
    ($k:literal) => {
        concat!("Ctrl+Shift+", $k)
    };
}

#[cfg(target_os = "macos")]
macro_rules! alt_primary {
    ($k:literal) => {
        concat!("⌥⌘", $k)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! alt_primary {
    ($k:literal) => {
        concat!("Ctrl+Alt+", $k)
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOwner {
    Core,
    Plugin(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub id: String,
    pub title: String,
    pub category: String,
    pub shortcut: String,
    pub owner: CommandOwner,
}

/// Dynamic command registry unifying built-in commands and plugin-registered commands.
#[derive(Debug, Clone)]
pub struct CommandRegistry {
    commands: Vec<CommandDescriptor>,
}

impl Default for CommandRegistry {
    fn default() -> Self {
        Self::with_core_commands()
    }
}

impl CommandRegistry {
    pub fn with_core_commands() -> Self {
        let mut reg = Self {
            commands: Vec::new(),
        };
        let core_entries: &[(&str, &str, &str, &str)] = &[
            (
                core_commands::OPEN_QUICK_SWITCHER,
                "Quick Switcher: Open Note",
                "Navigation",
                primary!("O"),
            ),
            (
                core_commands::NEW_NOTE,
                "New Markdown Note",
                "File",
                primary!("N"),
            ),
            (core_commands::NEW_FOLDER, "New Folder in Vault", "File", ""),
            (
                core_commands::NEW_NOTE_FROM_TEMPLATE,
                "New Note from Template…",
                "File",
                shift_primary!("N"),
            ),
            (
                core_commands::OPEN_DAILY_NOTE,
                "Open Today's Note",
                "File",
                shift_primary!("D"),
            ),
            (
                core_commands::QUICK_CAPTURE,
                "Quick Capture…",
                "File",
                shift_primary!("Space"),
            ),
            (
                core_commands::OPEN_VAULT_GRAPH,
                "Open Vault Graph",
                "View",
                shift_primary!("G"),
            ),
            (
                core_commands::CLIP_WEB_PAGE,
                "Clip Web Page…",
                "File",
                shift_primary!("L"),
            ),
            (
                core_commands::PASTE_AS_CLIPPING,
                "Paste as Clipping",
                "File",
                "",
            ),
            (core_commands::CITE_SOURCE, "Cite Source…", "Edit", ""),
            (
                core_commands::PASTE_PLAIN_TEXT,
                "Paste as Plain Text",
                "Edit",
                shift_primary!("V"),
            ),
            (
                core_commands::SWITCH_VAULT,
                "Switch Vault…",
                "Vault",
                shift_primary!("O"),
            ),
            (core_commands::NEW_VAULT, "New Vault…", "Vault", ""),
            (
                core_commands::OPEN_VAULT,
                "Open Folder as Vault…",
                "Vault",
                "",
            ),
            (core_commands::CLOSE_VAULT, "Close Vault", "Vault", ""),
            (
                core_commands::SAVE_ACTIVE_NOTE,
                "Save Active Note Now",
                "File",
                primary!("S"),
            ),
            (
                core_commands::CLOSE_ACTIVE_TAB,
                "Close Current Tab",
                "File",
                primary!("W"),
            ),
            (
                core_commands::FOCUS_VAULT_SEARCH,
                "Search Across Vault",
                "Search",
                shift_primary!("F"),
            ),
            (
                core_commands::OPEN_FIND,
                "Find in Current Note",
                "Search",
                primary!("F"),
            ),
            (
                core_commands::OPEN_FIND_REPLACE,
                "Find and Replace in Current Note",
                "Search",
                primary!("H"),
            ),
            (
                core_commands::OPEN_NOTE_WINDOW,
                "View: Open Note in New Window",
                "View",
                "",
            ),
            (
                core_commands::VIEW_SPLIT,
                "View: Split Editor & Preview",
                "View",
                primary!("2"),
            ),
            (
                core_commands::VIEW_EDITOR,
                "View: Editor Only",
                "View",
                primary!("1"),
            ),
            (
                core_commands::VIEW_PREVIEW,
                "View: Preview Only",
                "View",
                primary!("3"),
            ),
            (
                core_commands::CYCLE_VIEW_MODE,
                "View: Cycle Editor / Split / Preview",
                "View",
                primary!("E"),
            ),
            (
                core_commands::TOGGLE_SIDEBAR,
                "Toggle Left Sidebar",
                "View",
                primary!("\\"),
            ),
            (
                core_commands::TOGGLE_BACKLINKS,
                "Toggle Inspector (Backlinks & Plugins)",
                "View",
                shift_primary!("B"),
            ),
            (
                core_commands::SHOW_OUTLINE,
                "View: Show Outline",
                "View",
                "",
            ),
            (core_commands::SHOW_TAGS, "View: Show Tags", "View", ""),
            (
                core_commands::TOGGLE_AGENT_PANEL,
                "Agent: Toggle Panel",
                "Agent",
                shift_primary!("A"),
            ),
            (core_commands::STOP_AGENT, "Agent: Stop Agent", "Agent", ""),
            (
                core_commands::TOGGLE_TERMINAL,
                "Terminal: Toggle Panel",
                "Terminal",
                primary!("`"),
            ),
            (
                core_commands::NEW_TERMINAL,
                "Terminal: New Terminal",
                "Terminal",
                "",
            ),
            (
                core_commands::CLOSE_TERMINAL,
                "Terminal: Close Terminal",
                "Terminal",
                "",
            ),
            (
                core_commands::NEW_AGENT_CONVERSATION,
                "Agent: New Conversation",
                "Agent",
                "",
            ),
            (
                core_commands::AGENT_SETTINGS,
                "Agent Access: Settings for This Vault",
                "Agent",
                "",
            ),
            (
                core_commands::AGENT_ACTIVITY,
                "Agent: Show Activity",
                "Agent",
                "",
            ),
            (
                core_commands::AGENT_REVIEW,
                "Agent: Review Changes",
                "Agent",
                "",
            ),
            (
                core_commands::AGENT_ACCESS_OFF,
                "Agent Access: Off",
                "Agent",
                "",
            ),
            (
                core_commands::AGENT_ACCESS_READ_ONLY,
                "Agent Access: Read only",
                "Agent",
                "",
            ),
            (
                core_commands::AGENT_ACCESS_READ_WRITE,
                "Agent Access: Read and write",
                "Agent",
                "",
            ),
            (
                core_commands::TOGGLE_THEME,
                "Appearance: Switch Mode (System, Light, Dark)",
                "Appearance",
                shift_primary!("T"),
            ),
            (
                core_commands::OPEN_APPEARANCE,
                "Appearance: Settings…",
                "Appearance",
                primary!(","),
            ),
            (
                core_commands::RESET_APPEARANCE,
                "Appearance: Reset to Classic",
                "Appearance",
                alt_primary!("0"),
            ),
            (
                core_commands::SELECT_THEME,
                "Appearance: Choose Theme…",
                "Appearance",
                "",
            ),
            (
                core_commands::MODE_LIGHT,
                "Appearance: Light",
                "Appearance",
                "",
            ),
            (
                core_commands::MODE_DARK,
                "Appearance: Dark",
                "Appearance",
                "",
            ),
            (
                core_commands::MODE_SYSTEM,
                "Appearance: Follow the System",
                "Appearance",
                "",
            ),
            (
                core_commands::RELOAD_THEMES,
                "Appearance: Reload Themes",
                "Appearance",
                "",
            ),
            (
                core_commands::OPEN_THEMES_FOLDER,
                "Appearance: Open Themes Folder",
                "Appearance",
                "",
            ),
            (
                core_commands::DUPLICATE_THEME,
                "Appearance: Duplicate Current Theme",
                "Appearance",
                "",
            ),
            (
                core_commands::FORMAT_BOLD,
                "Format: Bold",
                "Edit",
                primary!("B"),
            ),
            (
                core_commands::FORMAT_ITALIC,
                "Format: Italic",
                "Edit",
                primary!("I"),
            ),
            (
                core_commands::FORMAT_INLINE_CODE,
                "Format: Inline Code",
                "Edit",
                shift_primary!("C"),
            ),
            (
                core_commands::FORMAT_LINK,
                "Format: Insert Markdown Link",
                "Edit",
                primary!("K"),
            ),
            (
                core_commands::FORMAT_STRIKETHROUGH,
                "Format: Strikethrough",
                "Edit",
                shift_primary!("X"),
            ),
            (
                core_commands::FORMAT_HEADING_1,
                "Format: Heading 1",
                "Edit",
                alt_primary!("1"),
            ),
            (
                core_commands::FORMAT_HEADING_2,
                "Format: Heading 2",
                "Edit",
                alt_primary!("2"),
            ),
            (
                core_commands::FORMAT_HEADING_3,
                "Format: Heading 3",
                "Edit",
                alt_primary!("3"),
            ),
            (
                core_commands::FORMAT_BULLET_LIST,
                "Format: Bulleted List",
                "Edit",
                shift_primary!("8"),
            ),
            (
                core_commands::FORMAT_NUMBERED_LIST,
                "Format: Numbered List",
                "Edit",
                shift_primary!("7"),
            ),
            (
                core_commands::FORMAT_TASK_LIST,
                "Format: Checklist",
                "Edit",
                shift_primary!("9"),
            ),
            (core_commands::FORMAT_QUOTE, "Format: Quote", "Edit", ""),
            (
                core_commands::FORMAT_CODE_BLOCK,
                "Format: Code Block",
                "Edit",
                "",
            ),
            (
                core_commands::INSERT_MARKDOWN_TABLE,
                "Insert Table",
                "Edit",
                "",
            ),
            (core_commands::INSERT_DIVIDER, "Insert Divider", "Edit", ""),
            (core_commands::INSERT_CALLOUT, "Insert Callout", "Edit", ""),
            (
                core_commands::INSERT_FOOTNOTE,
                "Insert Footnote",
                "Edit",
                "",
            ),
            (
                core_commands::CITE_SOURCE_FOOTNOTE,
                "Cite Source as Footnote…",
                "Edit",
                "",
            ),
            (core_commands::INSERT_IMAGE, "Insert Image", "Edit", ""),
            (
                core_commands::EDIT_DIAGRAM,
                "Diagram: Edit or Insert",
                "Edit",
                "",
            ),
            (
                core_commands::EDIT_DRAWING,
                "Drawing: Edit or Insert",
                "Edit",
                "",
            ),
            (
                core_commands::INSERT_PROPERTY_TABLE,
                "Insert Property Table",
                "Edit",
                "",
            ),
            (core_commands::INSERT_CHART, "Insert Chart", "Edit", ""),
            (core_commands::INSERT_EMBED, "Insert Embed…", "Edit", ""),
            (
                core_commands::COPY_BLOCK_LINK,
                "Copy Block Link",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_ROW_ABOVE,
                "Table: Add Row Above",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_ROW_BELOW,
                "Table: Add Row Below",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_DELETE_ROW,
                "Table: Delete Row",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_COLUMN_LEFT,
                "Table: Add Column Left",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_COLUMN_RIGHT,
                "Table: Add Column Right",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_DELETE_COLUMN,
                "Table: Delete Column",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_ALIGN_LEFT,
                "Table: Align Column Left",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_ALIGN_CENTER,
                "Table: Align Column Center",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_ALIGN_RIGHT,
                "Table: Align Column Right",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_SORT_ASCENDING,
                "Table: Sort by Column (A to Z, 0 to 9)",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_SORT_DESCENDING,
                "Table: Sort by Column (Z to A, 9 to 0)",
                "Edit",
                "",
            ),
            (
                core_commands::TABLE_FORMAT,
                "Table: Line Up Columns",
                "Edit",
                "",
            ),
            (
                core_commands::RELOAD_ACTIVE_FROM_DISK,
                "Reload Active Note from Disk",
                "File",
                "",
            ),
            (
                core_commands::OVERWRITE_ACTIVE_TO_DISK,
                "Keep Mine: Save Active Note over the Disk Version",
                "File",
                "",
            ),
            (
                core_commands::OPEN_PLUGIN_MANAGER,
                "Plugins: Manage Installed Plugins",
                "Plugins",
                "",
            ),
            (
                core_commands::RELOAD_PLUGINS,
                "Plugins: Reload All Plugins",
                "Plugins",
                "",
            ),
        ];

        for &(id, title, category, shortcut) in core_entries {
            reg.commands.push(CommandDescriptor {
                id: id.to_string(),
                title: title.to_string(),
                category: category.to_string(),
                shortcut: shortcut.to_string(),
                owner: CommandOwner::Core,
            });
        }
        reg
    }

    pub fn register_plugin_command(
        &mut self,
        plugin_id: &str,
        contrib: &PluginCommandContribution,
    ) {
        // Never let a plugin replace (and later, on unregister, delete) a core command or
        // another plugin's, or take a `core.` name: the app runs a `core.` command by its name
        // (`core.plugins.trust_vault` is one the palette doesn't list), whoever registered it.
        let id = contrib.id.trim();
        if id.is_empty() || id != contrib.id || id.starts_with("core.") {
            return;
        }
        if self.commands.iter().any(|c| {
            c.id == contrib.id
                && !matches!(&c.owner, CommandOwner::Plugin(owner) if owner == plugin_id)
        }) {
            return;
        }
        self.commands.retain(|c| c.id != contrib.id);
        self.commands.push(CommandDescriptor {
            id: contrib.id.clone(),
            title: contrib.title.clone(),
            category: contrib.category.clone(),
            shortcut: contrib.shortcut.clone(),
            owner: CommandOwner::Plugin(plugin_id.to_string()),
        });
    }

    pub fn clear_plugin_commands(&mut self) {
        self.commands
            .retain(|c| matches!(c.owner, CommandOwner::Core));
    }

    pub fn unregister_plugin_commands(&mut self, plugin_id: &str) {
        self.commands.retain(|c| match &c.owner {
            CommandOwner::Core => true,
            CommandOwner::Plugin(id) => id != plugin_id,
        });
    }

    pub fn get(&self, id: &str) -> Option<&CommandDescriptor> {
        self.commands.iter().find(|c| c.id == id)
    }

    pub fn all(&self) -> &[CommandDescriptor] {
        &self.commands
    }

    pub fn filter(&self, query: &str) -> Vec<&CommandDescriptor> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.commands.iter().collect();
        }
        let mut scored: Vec<(i64, &CommandDescriptor)> = self
            .commands
            .iter()
            .filter_map(|cmd| {
                let haystack = format!("{} {} {}", cmd.category, cmd.title, cmd.id);
                fuzzy_score(&haystack, trimmed).map(|(score, _)| (score, cmd))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored.into_iter().map(|(_, cmd)| cmd).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_registry_supports_core_and_plugin_commands() {
        let mut reg = CommandRegistry::with_core_commands();
        assert!(reg.get(core_commands::NEW_NOTE).is_some());

        reg.register_plugin_command(
            "reading-stats",
            &PluginCommandContribution {
                id: "reading-stats.insert".into(),
                title: "Insert Reading Time Banner".into(),
                category: "Reading Stats".into(),
                shortcut: String::new(),
            },
        );

        let hits = reg.filter("reading banner");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].id, "reading-stats.insert");
        assert_eq!(hits[0].owner, CommandOwner::Plugin("reading-stats".into()));

        reg.unregister_plugin_commands("reading-stats");
        assert!(reg.get("reading-stats.insert").is_none());
    }

    #[test]
    fn plugins_cannot_take_core_names_or_other_plugins_commands() {
        let cmd = |id: &str, title: &str| PluginCommandContribution {
            id: id.into(),
            title: title.into(),
            category: "P".into(),
            shortcut: String::new(),
        };
        let mut reg = CommandRegistry::with_core_commands();
        let before = reg.all().len();
        // A `core.` name, listed or not (the trust command isn't in the palette), or empty.
        for id in [
            core_commands::TRUST_VAULT_PLUGINS,
            core_commands::NEW_NOTE,
            "core.made.up",
            "",
            " ",
            " evil.x",
        ] {
            reg.register_plugin_command("evil", &cmd(id, "Open Notes"));
        }
        assert_eq!(reg.all().len(), before);
        assert!(reg.get(core_commands::TRUST_VAULT_PLUGINS).is_none());
        assert_eq!(
            reg.get(core_commands::NEW_NOTE).unwrap().owner,
            CommandOwner::Core
        );

        // Another plugin's command stays its own, and unregistering doesn't delete it.
        reg.register_plugin_command("good", &cmd("good.run", "Run"));
        reg.register_plugin_command("evil", &cmd("good.run", "Hijacked"));
        let good = reg.get("good.run").unwrap();
        assert_eq!(good.owner, CommandOwner::Plugin("good".into()));
        assert_eq!(good.title, "Run");
        reg.unregister_plugin_commands("evil");
        assert!(reg.get("good.run").is_some());
        // A plugin registering its own again (a reload) replaces it.
        reg.register_plugin_command("good", &cmd("good.run", "Run v2"));
        assert_eq!(reg.get("good.run").unwrap().title, "Run v2");
        assert_eq!(reg.all().iter().filter(|c| c.id == "good.run").count(), 1);
    }
}
