//! The slash menu: typing `/` at the start of a line opens a short menu of blocks to insert,
//! filtered by what's typed after the slash. Picking one removes the `/query` and runs the
//! block's formatting command, so it inserts exactly what the toolbar's button would.

use doc_kernel::core_commands;
use rune::{Key, KeyEvent};

use super::AppState;

/// One block the menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashItem {
    pub name: &'static str,
    /// Shown beside the name: what it inserts.
    pub hint: &'static str,
    /// Other words that find it (`/todo` finds Checklist).
    pub aliases: &'static [&'static str],
    pub command: &'static str,
}

const fn item(
    name: &'static str,
    hint: &'static str,
    aliases: &'static [&'static str],
    command: &'static str,
) -> SlashItem {
    SlashItem {
        name,
        hint,
        aliases,
        command,
    }
}

pub const SLASH_ITEMS: &[SlashItem] = &[
    item(
        "Heading 1",
        "# ",
        &["h1", "title"],
        core_commands::FORMAT_HEADING_1,
    ),
    item(
        "Heading 2",
        "## ",
        &["h2", "subtitle"],
        core_commands::FORMAT_HEADING_2,
    ),
    item(
        "Heading 3",
        "### ",
        &["h3"],
        core_commands::FORMAT_HEADING_3,
    ),
    item(
        "Bulleted List",
        "- ",
        &["bullet", "ul", "unordered"],
        core_commands::FORMAT_BULLET_LIST,
    ),
    item(
        "Numbered List",
        "1. ",
        &["ol", "ordered", "number"],
        core_commands::FORMAT_NUMBERED_LIST,
    ),
    item(
        "Checklist",
        "- [ ] ",
        &["todo", "task", "checkbox"],
        core_commands::FORMAT_TASK_LIST,
    ),
    item(
        "Quote",
        "> ",
        &["blockquote", "citation"],
        core_commands::FORMAT_QUOTE,
    ),
    item(
        "Code Block",
        "```",
        &["fence", "snippet", "pre"],
        core_commands::FORMAT_CODE_BLOCK,
    ),
    item(
        "Table",
        "| | |",
        &["grid", "columns"],
        core_commands::INSERT_MARKDOWN_TABLE,
    ),
    item(
        "Divider",
        "---",
        &["hr", "rule", "line", "separator"],
        core_commands::INSERT_DIVIDER,
    ),
    item(
        "Callout",
        "> [!note]",
        &["note", "tip", "warning", "admonition", "alert", "info"],
        core_commands::INSERT_CALLOUT,
    ),
    item(
        "Footnote",
        "[^1]",
        &["reference", "cite", "endnote"],
        core_commands::INSERT_FOOTNOTE,
    ),
    item(
        "Image",
        "![]()",
        &["img", "picture", "photo"],
        core_commands::INSERT_IMAGE,
    ),
    item(
        "Diagram",
        "Mermaid, in its window",
        &["mermaid", "flowchart", "chart", "graph"],
        core_commands::EDIT_DIAGRAM,
    ),
    item(
        "Drawing",
        "lines, shapes, colours",
        &["draw", "sketch", "doodle", "pen", "whiteboard", "paint"],
        core_commands::EDIT_DRAWING,
    ),
    item(
        "Property Table",
        "notes and their properties",
        &["query", "properties", "database", "notes"],
        core_commands::INSERT_PROPERTY_TABLE,
    ),
    item(
        "Chart",
        "from notes or a CSV file",
        &["plot", "bar", "pie", "csv", "data"],
        core_commands::INSERT_CHART,
    ),
];

/// The items `query` finds, best first: names starting with it, then names with a word
/// starting with it, then aliases starting with it, then names containing it. Case is ignored.
pub fn slash_matches(query: &str) -> Vec<&'static SlashItem> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return SLASH_ITEMS.iter().collect();
    }
    let rank = |it: &SlashItem| -> Option<u8> {
        let name = it.name.to_lowercase();
        if name.starts_with(&q) {
            Some(0)
        } else if name.split_whitespace().any(|w| w.starts_with(&q)) {
            Some(1)
        } else if it.aliases.iter().any(|a| a.starts_with(&q)) {
            Some(2)
        } else if name.replace(' ', "").contains(&q) {
            Some(3)
        } else {
            None
        }
    };
    let mut hits: Vec<(u8, usize, &SlashItem)> = SLASH_ITEMS
        .iter()
        .enumerate()
        .filter_map(|(i, it)| rank(it).map(|r| (r, i, it)))
        .collect();
    hits.sort_by_key(|&(r, i, _)| (r, i));
    hits.into_iter().map(|(_, _, it)| it).collect()
}

/// Where the slash that opens the menu is, if the cursor `focus` is right after one typed at
/// the start of a line (only spaces before it).
pub fn slash_trigger(text: &str, focus: usize) -> Option<usize> {
    let slash = focus.checked_sub(1)?;
    if text.as_bytes().get(slash) != Some(&b'/') {
        return None;
    }
    let line_start = text[..slash].rfind('\n').map_or(0, |i| i + 1);
    text[line_start..slash]
        .bytes()
        .all(|b| b == b' ' || b == b'\t')
        .then_some(slash)
}

/// The open slash menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashMenu {
    /// The editor it's for: a note window's key, or `None` for the main window's tab.
    pub window: Option<String>,
    /// The note it was opened in, so switching tabs doesn't carry it over.
    pub note: Option<String>,
    /// Byte offset of the `/`.
    pub slash: usize,
    /// The highlighted row in the filtered list.
    pub selected: usize,
}

impl AppState {
    fn slash_note_id(&self, window: Option<&str>) -> Option<String> {
        match window {
            Some(key) => Some(format!("window:{key}")),
            None => self.kernel.buffers.active().map(|b| b.id.clone()),
        }
    }

    fn edit_in(&self, window: Option<&str>) -> Option<&rune::TextEdit> {
        match window {
            Some(key) => self.windows.editors.get(key).map(|w| &w.view.edit),
            None => {
                let id = &self.kernel.buffers.active()?.id;
                self.tab_views.get(id).map(|v| &v.edit)
            }
        }
    }

    /// The query typed after the slash, while the menu is open for the editor being edited
    /// and still valid there: the slash is where it was, and the cursor is after it on the
    /// same line with no space typed.
    pub fn slash_query(&self) -> Option<String> {
        self.slash_query_in(self.windows.editing.as_deref())
    }

    fn slash_query_in(&self, window: Option<&str>) -> Option<String> {
        let menu = self.slash.menu.as_ref()?;
        if menu.window.as_deref() != window || menu.note != self.slash_note_id(window) {
            return None;
        }
        let mode = match window {
            Some(key) => self.window_mode(key),
            None => self.view_mode(),
        };
        if mode == doc_storage::config::ViewMode::Preview {
            return None;
        }
        let edit = self.edit_in(window)?;
        let (text, focus) = (&edit.text, edit.focus);
        if edit.anchor != focus
            || focus <= menu.slash
            || text.as_bytes().get(menu.slash) != Some(&b'/')
        {
            return None;
        }
        let query = text.get(menu.slash + 1..focus)?;
        if query.contains(char::is_whitespace) || query.chars().count() > 24 {
            return None;
        }
        Some(query.to_owned())
    }

    /// After a change in the editor being edited: open the menu on a slash typed at a line's
    /// start, keep it open while the query is typed, close it otherwise.
    pub fn update_slash_menu(&mut self) {
        if self.slash_query().is_some() {
            if let Some(menu) = &mut self.slash.menu {
                menu.selected = 0;
            }
            return;
        }
        self.slash.menu = None;
        let Some(edit) = self.active_edit() else {
            return;
        };
        if edit.anchor != edit.focus {
            return;
        }
        // Only a slash at the end of what's on the line (nothing typed after it yet), and not
        // in code or front matter, where `/list` is text.
        let rest_of_line = edit.text[edit.focus..].split('\n').next().unwrap_or("");
        if !rest_of_line.trim().is_empty() {
            return;
        }
        if let Some(slash) = slash_trigger(&edit.text, edit.focus)
            && !doc_markdown::block_format::in_code_or_front_matter(&edit.text, slash)
        {
            self.slash.menu = Some(SlashMenu {
                window: self.windows.editing.clone(),
                note: self.slash_note_id(self.windows.editing.as_deref()),
                slash,
                selected: 0,
            });
        }
    }

    /// The cursor moved: close the menu if it's no longer after the slash.
    pub fn check_slash_menu(&mut self) {
        let mine = self
            .slash
            .menu
            .as_ref()
            .is_some_and(|m| m.window == self.windows.editing);
        if mine && self.slash_query().is_none() {
            self.slash.menu = None;
        }
    }

    /// What the menu shows for the editor of `window` (`None`: the main window): the slash's
    /// byte offset, the matching items and the highlighted row.
    pub fn slash_menu_for(
        &self,
        window: Option<&str>,
    ) -> Option<(usize, Vec<&'static SlashItem>, usize)> {
        let q = self.slash_query_in(window)?;
        let menu = self.slash.menu.as_ref()?;
        let items = slash_matches(&q);
        let selected = menu.selected.min(items.len().saturating_sub(1));
        Some((menu.slash, items, selected))
    }

    /// Keys while the menu is open: ↑ ↓ move, Enter or Tab inserts, Esc closes. `None` lets
    /// the key through; `Some(true)` means it was handled.
    pub fn slash_menu_key(&mut self, ev: &KeyEvent) -> Option<bool> {
        let query = self.slash_query()?;
        let items = slash_matches(&query);
        let plain = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt;
        let menu = self.slash.menu.as_mut()?;
        match &ev.key {
            Key::Escape => {
                self.slash.menu = None;
                Some(true)
            }
            _ if items.is_empty() => None,
            Key::Down if plain && !ev.mods.shift => {
                menu.selected = (menu.selected.min(items.len() - 1) + 1) % items.len();
                Some(true)
            }
            Key::Up if plain && !ev.mods.shift => {
                let cur = menu.selected.min(items.len() - 1);
                menu.selected = (cur + items.len() - 1) % items.len();
                Some(true)
            }
            Key::Enter | Key::Tab if plain && !ev.mods.shift => {
                let pick = menu.selected.min(items.len() - 1);
                self.pick_slash_item(items[pick].command);
                Some(true)
            }
            _ => None,
        }
    }

    /// Remove the `/query` and run `command` where it was (for the editor being edited).
    pub fn pick_slash_item(&mut self, command: &str) {
        if self.slash_query().is_none() {
            return;
        }
        let Some(menu) = self.slash.menu.take() else {
            return;
        };
        let Some(edit) = self.active_edit_mut() else {
            return;
        };
        let range = menu.slash..edit.focus;
        // Commands that edit the text in one step take the `/query` out in that same step, so
        // one undo brings it back. The two that insert their own way get it removed first.
        let own_way = [
            core_commands::EDIT_DIAGRAM,
            core_commands::INSERT_PROPERTY_TABLE,
            core_commands::INSERT_CHART,
        ];
        if own_way.contains(&command) {
            let mut text = edit.text.clone();
            text.replace_range(range, "");
            edit.replace_text_recorded(&text);
            edit.anchor = menu.slash;
            edit.focus = menu.slash;
            self.on_active_buffer_changed();
        } else {
            self.slash.pending_removal = Some(range);
        }
        self.run_format_command(command);
        self.slash.pending_removal = None;
    }
}

/// The slash menu, while open, and the `/query` a pick replaces.
pub struct SlashState {
    /// The slash menu, while one is open (see `slash.rs`).
    pub menu: Option<SlashMenu>,
    /// The `/query` a slash pick is replacing, for the formatting edit it runs to take out in
    /// the same undo step.
    pub pending_removal: Option<std::ops::Range<usize>>,
}

impl Default for SlashState {
    fn default() -> Self {
        Self {
            menu: None,
            pending_removal: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(q: &str) -> Vec<&'static str> {
        slash_matches(q).iter().map(|i| i.name).collect()
    }

    #[test]
    fn queries_find_blocks_by_name_and_alias() {
        assert_eq!(names("").len(), SLASH_ITEMS.len());
        assert_eq!(names("h")[..3], ["Heading 1", "Heading 2", "Heading 3"]);
        assert_eq!(names("h2")[0], "Heading 2");
        assert_eq!(names("todo"), ["Checklist"]);
        assert_eq!(names("TAB")[0], "Table");
        assert_eq!(names("list")[..2], ["Bulleted List", "Numbered List"]);
        assert_eq!(names("hr"), ["Divider"]);
        assert_eq!(names("mermaid"), ["Diagram"]);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn a_slash_opens_the_menu_only_at_a_lines_start() {
        assert_eq!(slash_trigger("/", 1), Some(0));
        assert_eq!(slash_trigger("a\n  /", 5), Some(4));
        assert_eq!(
            slash_trigger("a/", 2),
            None,
            "inside text: a path or a fraction"
        );
        assert_eq!(slash_trigger("x", 1), None);
        assert_eq!(slash_trigger("", 0), None);
    }
}
