//! Authoring embeds and block links: "Insert Embed…" (a picker of notes, then their headings
//! with `Note#`, or their blocks with `Note#^`, that puts `![[Note#…]]` on a line of its own)
//! and "Copy Block Link" (gives the block at the cursor an ID if it has none, in one undoable
//! edit, and copies `[[Note#^id]]`, or `[[Note#Heading]]` on a heading line).

use doc_markdown::blocks::{add_block_id, parse_block_ids};
use doc_markdown::editor_ops::{EditResult, Selection};
use doc_markdown::sections::heading_spans;
use rune::Tx;

use super::{AppState, PaletteMode};

/// The most rows the embed picker lists.
const PICKER_ROWS: usize = 12;

/// One row of the embed picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedPick {
    /// What the row shows: a note's name, a heading, a block's ID.
    pub label: String,
    /// Beside it: a note's folder, a heading's level, a block's first line.
    pub detail: String,
    /// What goes between `![[` and `]]`.
    pub link: String,
    pub kind: EmbedPickKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedPickKind {
    Note,
    Heading,
    Block,
}

impl AppState {
    /// "Insert Embed…": the picker, over the note being edited (its cursor is where the
    /// embed goes).
    pub fn open_embed_picker(&mut self, tx: &mut Tx) {
        if self.start_embed_picker() {
            self.open_palette(PaletteMode::EmbedPicker, tx);
        }
    }

    /// The picker opened from the slash menu, which has no `tx`: the input takes focus as it
    /// appears.
    pub fn open_embed_picker_here(&mut self) {
        if self.start_embed_picker() {
            self.palette.mode = Some(PaletteMode::EmbedPicker);
            self.palette.query = rune::TextEdit::new("");
            self.palette.query.focused = true;
            self.palette.selected = 0;
        }
    }

    fn start_embed_picker(&mut self) -> bool {
        if self.active_buffer().is_none() {
            self.set_status("Open a note to embed another in.");
            return false;
        }
        if self.view_mode() == doc_storage::config::ViewMode::Preview {
            self.set_status("Switch to Editor or Split to insert an embed");
            return false;
        }
        self.close_transient_overlays();
        true
    }

    /// The picker's rows for its query: notes; `Note#…` the note's headings; `Note#^…` its
    /// blocks, each with its first line.
    pub fn embed_picker_items(&self) -> Vec<EmbedPick> {
        let query = self.palette.query.text.trim();
        let k = &self.kernel;
        let Some((name, sub)) = query.split_once('#') else {
            return k
                .quick_switch(query)
                .into_iter()
                .filter_map(|item| {
                    let link = k.index.link_target_for(&item.rel_path)?;
                    Some(EmbedPick {
                        label: item.title,
                        detail: item.display_path,
                        link,
                        kind: EmbedPickKind::Note,
                    })
                })
                .take(PICKER_ROWS)
                .collect();
        };
        let Some(rel) = k.index.resolve_wikilink(name.trim()) else {
            return Vec::new();
        };
        let Some(target) = k.index.link_target_for(&rel) else {
            return Vec::new();
        };
        let Ok(text) = k.api_read(&rel) else {
            return Vec::new();
        };
        let wanted = |s: &str, q: &str| s.to_lowercase().contains(&q.trim().to_lowercase());
        if let Some(q) = sub.strip_prefix('^') {
            return parse_block_ids(&text)
                .into_iter()
                .filter(|b| wanted(&b.id, q))
                .map(|b| {
                    let first = text[b.block.clone()].lines().next().unwrap_or("").trim();
                    let first = first.strip_suffix(&format!("^{}", b.id)).unwrap_or(first);
                    let first = strip_block_lead(first.trim());
                    EmbedPick {
                        label: format!("^{}", b.id),
                        detail: first.trim().to_owned(),
                        link: format!("{target}#^{}", b.id),
                        kind: EmbedPickKind::Block,
                    }
                })
                .take(PICKER_ROWS)
                .collect();
        }
        heading_spans(&text)
            .into_iter()
            .filter(|h| !h.text.is_empty() && wanted(&h.text, sub))
            .map(|h| EmbedPick {
                label: h.text.clone(),
                detail: "#".repeat(h.level),
                link: format!(
                    "{target}#{}",
                    h.text.replace(['[', ']', '|', '#', '^'], " ")
                ),
                kind: EmbedPickKind::Heading,
            })
            .take(PICKER_ROWS)
            .collect()
    }

    /// Put `![[link]]` on a line of its own at the cursor, and close the picker.
    pub fn pick_embed(&mut self, pick: &EmbedPick) {
        self.close_palette();
        let embed = format!("![[{}]]", pick.link);
        self.apply_block_edit(|t, sel| {
            doc_markdown::block_format::insert_text_block(t, sel, &embed)
        });
        self.set_status(format!("Embedded {}", pick.link));
    }

    /// The link "Copy Block Link" copies for the cursor's place in the note being edited,
    /// after giving its block an ID if it had none (one undoable edit). A heading line links
    /// to its heading. `Err` says why there is nothing to link to.
    pub fn block_link_at_cursor(&mut self) -> Result<String, String> {
        let Some(rel) = self.active_buffer().map(|b| b.rel_path.clone()) else {
            return Err("Open a note to link to a block in it.".to_owned());
        };
        let Some(edit) = self.active_edit_mut() else {
            return Err("Open a note to link to a block in it.".to_owned());
        };
        let at = edit.focus.min(edit.text.len());
        let text = edit.text.clone();
        if let Some(h) = heading_spans(&text)
            .into_iter()
            .find(|h| at >= h.range.start && at < h.body_start.max(h.range.start + 1))
            .filter(|h| !h.text.is_empty())
        {
            return self
                .kernel
                .note_link(
                    &rel,
                    Some(&h.text.replace(['[', ']', '|', '#', '^'], " ")),
                    None,
                )
                .map_err(|e| e.to_string());
        }
        let Some((new_text, id)) = add_block_id(&text, at) else {
            return Err(
                "Put the cursor in a paragraph, list item, table, quote or code block to link to it."
                    .to_owned(),
            );
        };
        if new_text != text {
            self.apply_block_edit(|_, sel| EditResult {
                text: new_text,
                selection: Selection {
                    start: sel.start,
                    end: sel.end,
                },
            });
        }
        self.kernel
            .note_link(&rel, Some(&format!("^{id}")), None)
            .map_err(|e| e.to_string())
    }

    /// "Copy Block Link": copy the link to the block (or heading) at the cursor.
    pub fn copy_block_link(&mut self, tx: &mut Tx) {
        match self.block_link_at_cursor() {
            Ok(link) => {
                self.set_status(format!("Copied {link}: paste it, or embed it with !"));
                tx.copy(link);
            }
            Err(why) => self.set_status(why),
        }
    }
}

/// A block's first line without what starts it as a list item, task or quote, so the picker
/// shows its words.
fn strip_block_lead(line: &str) -> &str {
    let mut line = line;
    loop {
        let before = line;
        line = line.trim_start_matches('>').trim_start();
        for lead in [
            "- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "- ", "* ", "+ ",
        ] {
            if let Some(rest) = line.strip_prefix(lead) {
                line = rest;
            }
        }
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && let Some(rest) = line[digits..]
                .strip_prefix(". ")
                .or_else(|| line[digits..].strip_prefix(") "))
        {
            line = rest;
        }
        if line == before {
            return line.trim();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use doc_kernel::core_commands;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use super::*;
    use crate::views::shell::app_view;

    fn app(files: &[(&str, &str)], open: &str) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::TempDir::new().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Split;
        s.open_note(Path::new(open), None);
        (dir, s)
    }

    fn cursor_at(s: &mut AppState, needle: &str) {
        let edit = s.active_edit_mut().unwrap();
        let at = edit.text.find(needle).unwrap();
        edit.anchor = at;
        edit.focus = at;
    }

    #[test]
    fn copy_block_link_adds_an_id_in_one_undo_step() {
        let text = "# Pricing\n\nPrices rose this quarter.\n\n- a\n";
        let (_dir, mut s) = app(&[("Pricing.md", text)], "Pricing.md");
        cursor_at(&mut s, "rose");
        let link = s.block_link_at_cursor().unwrap();
        let content = s.active_edit_mut().unwrap().text.clone();
        let id = doc_markdown::blocks::block_range(
            &content,
            link.trim_start_matches("[[Pricing#^")
                .trim_end_matches("]]"),
        )
        .expect("the copied ID is in the note")
        .id;
        assert_eq!(link, format!("[[Pricing#^{id}]]"));
        assert_eq!(
            content,
            format!("# Pricing\n\nPrices rose this quarter. ^{id}\n\n- a\n")
        );
        // Asked again: the same link, no second edit.
        assert_eq!(s.block_link_at_cursor().unwrap(), link);
        assert_eq!(s.active_edit_mut().unwrap().text, content);
        // One undo takes the ID out.
        s.active_edit_mut().unwrap().undo();
        assert_eq!(s.active_edit_mut().unwrap().text, text);
        // On a heading: the heading's link, the note unchanged.
        cursor_at(&mut s, "Pricing\n");
        assert_eq!(s.block_link_at_cursor().unwrap(), "[[Pricing#Pricing]]");
        assert_eq!(s.active_edit_mut().unwrap().text, text);
        // On a blank line: nothing to link.
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 10;
        edit.focus = 10;
        assert!(s.block_link_at_cursor().is_err());
    }

    #[test]
    fn copy_block_link_runs_from_the_palette_command() {
        let (_dir, s) = app(&[("Note.md", "Para.\n")], "Note.md");
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        rt.frame(0.0);
        rt.update(|s, tx| {
            cursor_at(s, "Para");
            s.execute_command(core_commands::COPY_BLOCK_LINK, tx)
        });
        let status = rt.state.status_message.clone().unwrap().0;
        assert!(status.starts_with("Copied [[Note#^"), "{status}");
        assert!(
            rt.state
                .active_buffer()
                .unwrap()
                .content
                .starts_with("Para. ^")
        );
    }

    #[test]
    fn the_embed_picker_lists_notes_headings_and_blocks_and_inserts_the_embed() {
        let (_dir, s) = app(
            &[
                (
                    "Pricing.md",
                    "# Pricing\n## Q3\nRose. ^q3-rise\n## Q4\nFlat.\n",
                ),
                ("Brief.md", "# Brief\n\nIntro\n"),
            ],
            "Brief.md",
        );
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        let mut t = 0.0;
        rt.frame(t);
        rt.update(|s, tx| {
            cursor_at(s, "Intro");
            let at = s.active_edit_mut().unwrap().text.len();
            let edit = s.active_edit_mut().unwrap();
            edit.anchor = at;
            edit.focus = at;
            s.execute_command(core_commands::INSERT_EMBED, tx)
        });
        for _ in 0..3 {
            t += 0.016;
            rt.frame(t);
        }
        assert_eq!(rt.state.palette.mode, Some(PaletteMode::EmbedPicker));
        let typed = |rt: &mut Runtime<AppState>, text: &str, t: &mut f64| {
            for ch in text.chars() {
                rt.key(KeyEvent {
                    key: Key::Text(ch.to_string()),
                    mods: Mods::default(),
                });
                *t += 0.016;
                rt.frame(*t);
            }
        };
        typed(&mut rt, "Pric", &mut t);
        let notes = rt.state.embed_picker_items();
        assert_eq!(notes[0].link, "Pricing");
        typed(&mut rt, "ing#", &mut t);
        let headings: Vec<String> = rt
            .state
            .embed_picker_items()
            .into_iter()
            .map(|p| p.link)
            .collect();
        assert_eq!(headings, ["Pricing#Pricing", "Pricing#Q3", "Pricing#Q4"]);
        typed(&mut rt, "^", &mut t);
        let blocks = rt.state.embed_picker_items();
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            (blocks[0].label.as_str(), blocks[0].detail.as_str()),
            ("^q3-rise", "Rose.")
        );
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(t + 0.016);
        assert_eq!(rt.state.palette.mode, None);
        assert_eq!(
            rt.state.active_buffer().unwrap().content,
            "# Brief\n\nIntro\n\n![[Pricing#^q3-rise]]\n"
        );
    }

    #[test]
    fn the_slash_menu_offers_embed() {
        let names = |q: &str| -> Vec<&str> {
            crate::state::slash::slash_matches(q)
                .iter()
                .map(|i| i.name)
                .collect()
        };
        for q in ["embed", "transclude", "include", "section"] {
            assert_eq!(names(q).first(), Some(&"Embed"), "{q}");
        }
        let (_dir, mut s) = app(&[("Brief.md", "x\n\n")], "Brief.md");
        let set = |s: &mut AppState, text: &str| {
            let edit = s.active_edit_mut().unwrap();
            edit.replace_text_recorded(text);
            edit.anchor = text.len();
            edit.focus = text.len();
        };
        set(&mut s, "x\n\n/");
        s.update_slash_menu();
        set(&mut s, "x\n\n/transcl");
        s.update_slash_menu();
        s.pick_slash_item(core_commands::INSERT_EMBED);
        assert_eq!(s.palette.mode, Some(PaletteMode::EmbedPicker));
        assert_eq!(
            s.active_edit_mut().unwrap().text,
            "x\n\n",
            "the /query is gone"
        );
    }

    #[test]
    fn block_details_drop_list_task_and_quote_leads() {
        assert_eq!(super::strip_block_lead("- [x] Ship it"), "Ship it");
        assert_eq!(super::strip_block_lead("> - Quoted item"), "Quoted item");
        assert_eq!(super::strip_block_lead("12. Twelfth"), "Twelfth");
        assert_eq!(super::strip_block_lead("Plain words"), "Plain words");
    }
}
