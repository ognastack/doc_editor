//! Authoring embeds and block links: "Insert Embed…" (a picker of notes, then their headings
//! with `Note#`, or their blocks with `Note#^`, that puts `![[Note#…]]` on a line of its own)
//! and "Copy Block Link" (gives the block at the cursor an ID if it has none, in one undoable
//! edit, and copies `[[Note#^id]]`, or `[[Note#Heading]]` on a heading line).

use std::path::{Path, PathBuf};

use doc_markdown::blocks::{add_block_id, parse_block_ids};
use doc_markdown::callout::plain_text;
use doc_markdown::editor_ops::{EditResult, Selection};
use doc_markdown::sections::{heading_link, heading_spans};
use doc_storage::config::ViewMode;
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

/// A note's headings and blocks as the picker lists them, kept while the note's text stays
/// the same, so drawing the picker reads and parses nothing.
#[derive(Debug, Clone, Default)]
pub struct EmbedOutline {
    rel: PathBuf,
    /// The text's hash (the index's for a saved note, the buffer's for an open one).
    hash: Option<[u8; 32]>,
    headings: Vec<EmbedPick>,
    blocks: Vec<EmbedPick>,
}

impl AppState {
    /// "Insert Embed…": the picker, over the note being edited (its cursor is where the
    /// embed goes): the main window's, or a note window's while it runs the command.
    pub fn open_embed_picker(&mut self, tx: &mut Tx) {
        if self.start_embed_picker() {
            let target = self.palette.embed_target.clone();
            self.open_palette(PaletteMode::EmbedPicker, tx);
            self.palette.embed_target = target;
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

    /// The view the note being edited is in: the note window's, or the main window's.
    fn editing_view_mode(&self) -> ViewMode {
        match &self.windows.editing {
            Some(key) => self.window_mode(key),
            None => self.view_mode(),
        }
    }

    fn start_embed_picker(&mut self) -> bool {
        if self.editing_note().is_none() {
            self.set_status("Open a note to embed another in.");
            return false;
        }
        if self.editing_view_mode() == ViewMode::Preview {
            self.set_status("Switch to Editor or Split to insert an embed");
            return false;
        }
        self.close_transient_overlays();
        // Where the embed goes, whichever window the picker ends up in.
        self.palette.embed_target = self.windows.editing.clone();
        true
    }

    /// The note the picker inserts into.
    fn embed_host(&self) -> Option<PathBuf> {
        match &self.palette.embed_target {
            Some(key) => self.windows.editors.get(key).map(|w| w.note.clone()),
            None => self.active_buffer().map(|b| b.rel_path.clone()),
        }
    }

    /// Note `rel`'s headings and blocks, from the outline kept for it while its text is
    /// unchanged, else read and parsed once.
    fn embed_outline(&self, rel: &Path) -> Option<EmbedOutline> {
        let k = &self.kernel;
        let hash = match k.buffers.position_by_path(rel) {
            Some(i) => Some(doc_storage::content_hash(&k.buffers.buffers[i].content)),
            None => k.index.note_hash(rel),
        };
        if let Some(o) = self.palette.embed_outline.borrow().as_ref()
            && o.rel == rel
            && o.hash == hash
        {
            return Some(o.clone());
        }
        let target = k.index.link_target_for(rel)?;
        let text = k.api_read(rel).ok()?;
        let spans = heading_spans(&text);
        let headings = spans
            .iter()
            .enumerate()
            .filter(|(_, h)| !h.text.is_empty())
            .map(|(i, h)| {
                let sub = heading_link(&spans, i);
                EmbedPick {
                    // A heading named twice says which it is.
                    label: sub.replace('#', " \u{203a} "),
                    detail: "#".repeat(h.level),
                    link: format!("{target}#{sub}"),
                    kind: EmbedPickKind::Heading,
                }
            })
            .collect();
        let blocks = parse_block_ids(&text)
            .into_iter()
            .map(|b| {
                let first = text[b.block.clone()].lines().next().unwrap_or("").trim();
                let first = first.strip_suffix(&format!("^{}", b.id)).unwrap_or(first);
                EmbedPick {
                    label: format!("^{}", b.id),
                    detail: plain_text(strip_block_lead(first.trim())).trim().to_owned(),
                    link: format!("{target}#^{}", b.id),
                    kind: EmbedPickKind::Block,
                }
            })
            .collect();
        let outline = EmbedOutline {
            rel: rel.to_path_buf(),
            hash,
            headings,
            blocks,
        };
        self.palette.embed_outline.replace(Some(outline.clone()));
        Some(outline)
    }

    /// The picker's rows for its query: notes (not the one the embed goes in); `Note#…` the
    /// note's headings; `Note#^…` its blocks, each with its first line. `#…` alone is this
    /// note's.
    pub fn embed_picker_items(&self) -> Vec<EmbedPick> {
        let query = self.palette.query.text.trim();
        let k = &self.kernel;
        let host = self.embed_host();
        let Some((name, sub)) = query.split_once('#') else {
            return k
                .quick_switch(query)
                .into_iter()
                .filter(|item| host.as_deref() != Some(item.rel_path.as_path()))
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
        let rel = match name.trim() {
            "" => host,
            name => k.index.resolve_wikilink(name),
        };
        let Some(rel) = rel else {
            return Vec::new();
        };
        let Some(outline) = self.embed_outline(&rel) else {
            return Vec::new();
        };
        let wanted = |s: &str, q: &str| s.to_lowercase().contains(&q.trim().to_lowercase());
        // A part of this note is linked as `#…`.
        let here = name.trim().is_empty();
        let local = |mut p: EmbedPick| {
            if here && let Some((_, part)) = p.link.split_once('#') {
                p.link = format!("#{part}");
            }
            p
        };
        if let Some(q) = sub.strip_prefix('^') {
            return outline
                .blocks
                .into_iter()
                .filter(|b| wanted(&b.label[1..], q))
                .map(local)
                .take(PICKER_ROWS)
                .collect();
        }
        outline
            .headings
            .into_iter()
            .filter(|h| wanted(&h.label, sub))
            .map(local)
            .take(PICKER_ROWS)
            .collect()
    }

    /// What the picker says when it lists nothing for its query.
    pub fn embed_picker_empty_text(&self) -> String {
        let query = self.palette.query.text.trim();
        let Some((name, sub)) = query.split_once('#') else {
            return if query.is_empty() {
                "No other notes yet".to_owned()
            } else {
                format!("No note \u{201c}{query}\u{201d}")
            };
        };
        let k = &self.kernel;
        let rel = match name.trim() {
            "" => self.embed_host(),
            name => k.index.resolve_wikilink(name),
        };
        let Some(rel) = rel else {
            return format!("No note \u{201c}{}\u{201d}", name.trim());
        };
        let note = doc_storage::note_title(&rel);
        let outline = self.embed_outline(&rel).unwrap_or_default();
        match sub.strip_prefix('^') {
            Some(_) if outline.blocks.is_empty() => format!(
                "\u{201c}{note}\u{201d} has no block IDs yet: put the cursor in a block and run Copy Block Link"
            ),
            Some(q) => format!("No block ^{} in \u{201c}{note}\u{201d}", q.trim()),
            None if outline.headings.is_empty() => {
                format!("\u{201c}{note}\u{201d} has no headings: type ^ for its blocks")
            }
            None => format!(
                "No heading \u{201c}{}\u{201d} in \u{201c}{note}\u{201d}",
                sub.trim()
            ),
        }
    }

    /// Tab on a note's row: the query becomes `Note#`, to pick one of its headings (or,
    /// typing `^`, its blocks). Returns whether it did.
    pub fn complete_embed_pick(&mut self) -> bool {
        let Some(pick) = self
            .embed_picker_items()
            .get(self.palette.selected)
            .cloned()
        else {
            return false;
        };
        if pick.kind != EmbedPickKind::Note {
            return false;
        }
        let query = format!("{}#", pick.link);
        let mut edit = rune::TextEdit::new(&query);
        edit.anchor = query.len();
        edit.focus = query.len();
        edit.focused = true;
        self.palette.query = edit;
        self.palette.selected = 0;
        true
    }

    /// Put `![[link]]` on a line of its own at the cursor of the note the picker was opened
    /// for (in its own window, if it was opened there), and close the picker.
    pub fn pick_embed(&mut self, pick: &EmbedPick) {
        let target = self.palette.embed_target.take();
        self.close_palette();
        let embed = format!("![[{}]]", pick.link);
        let insert = |s: &mut AppState| {
            s.apply_block_edit(|t, sel| {
                doc_markdown::block_format::insert_text_block(t, sel, &embed)
            });
        };
        match target {
            Some(key) if self.windows.editors.contains_key(&key) => {
                self.in_window_editor(&key, insert)
            }
            // The window closed while the picker was open: nowhere to put it.
            Some(_) => {
                self.set_status("The note window closed: nothing was embedded");
                return;
            }
            None => insert(self),
        }
        self.set_status(format!("Embedded {}", pick.link));
    }

    /// The link "Copy Block Link" copies for the cursor's place in the note being edited
    /// (a note window's while it runs the command), after giving its block an ID if it had
    /// none (one undoable edit). A heading line links to its heading. `Err` says why there is
    /// nothing to link to. The second part says the ID it added, if it added one.
    pub fn block_link_at_cursor(&mut self) -> Result<(String, Option<String>), String> {
        let Some(rel) = self.editing_note() else {
            return Err("Open a note to link to a block in it.".to_owned());
        };
        if self.editing_view_mode() == ViewMode::Preview {
            return Err("Switch to Editor or Split to link to a block".to_owned());
        }
        let Some(edit) = self.active_edit_mut() else {
            return Err("Open a note to link to a block in it.".to_owned());
        };
        let at = edit.focus.min(edit.text.len());
        let text = edit.text.clone();
        let spans = heading_spans(&text);
        if let Some(i) = spans
            .iter()
            .position(|h| at >= h.range.start && at < h.body_start.max(h.range.start + 1))
            .filter(|&i| !spans[i].text.is_empty())
        {
            return self
                .kernel
                .note_link(&rel, Some(&heading_link(&spans, i)), None)
                .map(|l| (l, None))
                .map_err(|e| e.to_string());
        }
        let Some((new_text, id)) = add_block_id(&text, at) else {
            return Err(
                "Put the cursor in a paragraph, list item, table, quote or code block to link to it."
                    .to_owned(),
            );
        };
        let added = new_text != text;
        if added {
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
            .map(|l| (l, added.then_some(id)))
            .map_err(|e| e.to_string())
    }

    /// "Copy Block Link": copy the link to the block (or heading) at the cursor.
    pub fn copy_block_link(&mut self, tx: &mut Tx) {
        match self.block_link_at_cursor() {
            Ok((link, added)) => {
                self.set_status(match added {
                    Some(id) => format!("Copied {link} (added ^{id} to the block)"),
                    None => format!("Copied {link}"),
                });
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
        let (link, added) = s.block_link_at_cursor().unwrap();
        let content = s.active_edit_mut().unwrap().text.clone();
        let id = doc_markdown::blocks::block_range(
            &content,
            link.trim_start_matches("[[Pricing#^")
                .trim_end_matches("]]"),
        )
        .expect("the copied ID is in the note")
        .id;
        assert_eq!(link, format!("[[Pricing#^{id}]]"));
        assert_eq!(added.as_deref(), Some(id.as_str()));
        assert_eq!(
            content,
            format!("# Pricing\n\nPrices rose this quarter. ^{id}\n\n- a\n")
        );
        // Asked again: the same link, no second edit.
        assert_eq!(s.block_link_at_cursor().unwrap(), (link, None));
        assert_eq!(s.active_edit_mut().unwrap().text, content);
        // One undo takes the ID out.
        s.active_edit_mut().unwrap().undo();
        assert_eq!(s.active_edit_mut().unwrap().text, text);
        // On a heading: the heading's link, the note unchanged.
        cursor_at(&mut s, "Pricing\n");
        assert_eq!(
            s.block_link_at_cursor().unwrap(),
            ("[[Pricing#Pricing]]".to_owned(), None)
        );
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

    /// Run `f` with a `Tx` of window `key`, as a command issued there would be.
    fn in_window(s: AppState, key: &str, f: impl FnOnce(&mut AppState, &mut Tx)) -> AppState {
        let mut rt = Runtime::new(s, |_, _| rune::col(), (200.0, 100.0), Env::default());
        rt.set_window_key(Some(key));
        rt.update(f);
        rt.state
    }

    /// Two notes: the main window shows Other in Preview, a note window edits Brief.
    fn with_window() -> (tempfile::TempDir, AppState, String) {
        let (dir, mut s) = app(
            &[
                ("Pricing.md", "# Pricing\n## Q3\nRose. ^q3-rise\n"),
                ("Brief.md", "# Brief\n\nIntro\n"),
                ("Other.md", "Other text.\n"),
            ],
            "Other.md",
        );
        let key = s.open_note_window(Path::new("Brief.md")).unwrap();
        s.set_window_mode(&key, ViewMode::Editor);
        s.kernel.config.view_mode = ViewMode::Preview;
        s.in_window_editor(&key, |s| cursor_at(s, "Intro"));
        (dir, s, key)
    }

    fn content(s: &AppState, note: &str) -> String {
        let i = s.kernel.buffers.position_by_path(Path::new(note)).unwrap();
        s.kernel.buffers.buffers[i].content.clone()
    }

    #[test]
    fn insert_embed_from_a_note_window_goes_into_its_note() {
        let (_dir, s, key) = with_window();
        // The command, from the window: the picker opens for the window's note.
        let mut s = in_window(s, &key, |s, tx| {
            s.execute_command(core_commands::INSERT_EMBED, tx)
        });
        assert_eq!(s.palette.mode, Some(PaletteMode::EmbedPicker));
        assert_eq!(s.palette.embed_target.as_deref(), Some(key.as_str()));
        // Its own note is not offered.
        s.palette.query = rune::TextEdit::new("");
        let notes: Vec<String> = s.embed_picker_items().into_iter().map(|p| p.link).collect();
        assert!(!notes.contains(&"Brief".to_owned()), "{notes:?}");
        s.palette.query = rune::TextEdit::new("Pricing#^");
        let pick = s.embed_picker_items().remove(0);
        s.pick_embed(&pick);
        // On a line of its own after the cursor's.
        assert!(
            content(&s, "Brief.md").starts_with("# Brief\n\nIntro\n\n![[Pricing#^q3-rise]]\n"),
            "{}",
            content(&s, "Brief.md")
        );
        assert_eq!(
            content(&s, "Other.md"),
            "Other text.\n",
            "the main window's note"
        );

        // From the window's slash menu too.
        let (_dir, mut s, key) = with_window();
        s.in_window_editor(&key, |s| {
            for typed in ["# Brief\n\nIntro\n/", "# Brief\n\nIntro\n/embed"] {
                let edit = s.active_edit_mut().unwrap();
                edit.replace_text_recorded(typed);
                edit.anchor = typed.len();
                edit.focus = typed.len();
                s.on_active_buffer_changed();
                s.update_slash_menu();
            }
            s.pick_slash_item(core_commands::INSERT_EMBED)
        });
        assert_eq!(s.palette.embed_target.as_deref(), Some(key.as_str()));
        s.palette.query = rune::TextEdit::new("Pricing#Q3");
        let pick = s.embed_picker_items().remove(0);
        s.pick_embed(&pick);
        assert!(content(&s, "Brief.md").contains("![[Pricing#Q3]]"));
        assert_eq!(content(&s, "Other.md"), "Other text.\n");
    }

    #[test]
    fn copy_block_link_from_a_note_window_links_its_note() {
        let (_dir, s, key) = with_window();
        let s = in_window(s, &key, |s, tx| {
            s.execute_command(core_commands::COPY_BLOCK_LINK, tx)
        });
        let status = s.status_message.clone().unwrap().0;
        assert!(status.starts_with("Copied [[Brief#^"), "{status}");
        assert!(status.contains("(added ^"), "{status}");
        assert!(content(&s, "Brief.md").starts_with("# Brief\n\nIntro ^"));
        assert_eq!(content(&s, "Other.md"), "Other text.\n");
    }

    #[test]
    fn copy_block_link_waits_in_preview() {
        let (_dir, mut s) = app(&[("Note.md", "Para.\n")], "Note.md");
        cursor_at(&mut s, "Para");
        s.kernel.config.view_mode = ViewMode::Preview;
        assert_eq!(
            s.block_link_at_cursor(),
            Err("Switch to Editor or Split to link to a block".to_owned())
        );
        assert_eq!(content(&s, "Note.md"), "Para.\n");
    }

    #[test]
    fn the_picker_says_what_is_missing_and_lists_this_notes_parts() {
        let (_dir, mut s) = app(
            &[
                ("Architecture.md", "# Architecture\nNo IDs here.\n"),
                ("Brief.md", "# Brief\n## Scope\nWide. ^wide\n\nIntro\n"),
            ],
            "Brief.md",
        );
        s.open_embed_picker_here();
        let empty = |s: &mut AppState, q: &str| {
            s.palette.query = rune::TextEdit::new(q);
            assert!(s.embed_picker_items().is_empty(), "{q}");
            s.embed_picker_empty_text()
        };
        assert_eq!(empty(&mut s, "Nope"), "No note \u{201c}Nope\u{201d}");
        assert_eq!(empty(&mut s, "Nope#x"), "No note \u{201c}Nope\u{201d}");
        assert_eq!(
            empty(&mut s, "Architecture#^"),
            "\u{201c}Architecture\u{201d} has no block IDs yet: put the cursor in a block and run Copy Block Link"
        );
        // `#` alone is this note: its own headings and blocks, linked as `#…`.
        s.palette.query = rune::TextEdit::new("#Sc");
        let links: Vec<String> = s.embed_picker_items().into_iter().map(|p| p.link).collect();
        assert_eq!(links, ["#Scope"]);
        s.palette.query = rune::TextEdit::new("#^");
        let links: Vec<String> = s.embed_picker_items().into_iter().map(|p| p.link).collect();
        assert_eq!(links, ["#^wide"]);
    }

    #[test]
    fn tab_on_a_note_lists_its_headings_and_repeated_ones_say_where() {
        let (_dir, mut s) = app(
            &[
                (
                    "Plan.md",
                    "# 2025\n## Q3\nold\n# 2026\n## Q3\nnew `code` here ^n\n",
                ),
                ("Brief.md", "x\n"),
            ],
            "Brief.md",
        );
        s.open_embed_picker_here();
        s.palette.query = rune::TextEdit::new("Plan");
        assert!(s.complete_embed_pick());
        assert_eq!(s.palette.query.text, "Plan#");
        assert_eq!(s.palette.query.focus, "Plan#".len());
        let picks = s.embed_picker_items();
        let rows: Vec<(&str, &str)> = picks
            .iter()
            .map(|p| (p.label.as_str(), p.link.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("2025", "Plan#2025"),
                ("2025 \u{203a} Q3", "Plan#2025#Q3"),
                ("2026", "Plan#2026"),
                ("2026 \u{203a} Q3", "Plan#2026#Q3"),
            ]
        );
        assert!(
            !s.complete_embed_pick(),
            "a heading's row has nothing to complete"
        );
        s.palette.query = rune::TextEdit::new("Plan#^");
        assert_eq!(
            s.embed_picker_items()[0].detail,
            "new code here",
            "plain words"
        );
        // The outline is kept: the picker draws without reading the note again.
        assert!(s.palette.embed_outline.borrow().is_some());
    }
}
