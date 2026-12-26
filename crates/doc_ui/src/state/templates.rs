//! "New Note from Template…" and "Open Today's Note" (the work is in `doc_kernel::notes`).

use std::path::{Path, PathBuf};

use doc_kernel::fuzzy_score;
use doc_storage::{EXAMPLE_TEMPLATES, note_title};
use rune::Tx;

use super::{AppState, NewItemKind, NewItemPrompt, PaletteMode};

/// Rows the template picker shows at most.
pub const TEMPLATE_ROWS: usize = 18;

/// The local time, which placeholders like `{{date}}` and daily-note names use.
pub(crate) fn local_now() -> chrono::NaiveDateTime {
    chrono::Local::now().naive_local()
}

impl AppState {
    /// The time templates are filled in with: the clock, or a fixed time in tests.
    pub(crate) fn now(&self) -> chrono::NaiveDateTime {
        self.clock_override.unwrap_or_else(local_now)
    }

    /// Templates matching the picker's query, best first.
    pub fn template_picker_items(&self) -> Vec<PathBuf> {
        let query = self.palette.query.text.trim();
        let mut scored: Vec<(i64, PathBuf)> = self
            .kernel
            .list_templates()
            .into_iter()
            .filter_map(|path| {
                if query.is_empty() {
                    return Some((0, path));
                }
                let title = note_title(&path);
                fuzzy_score(&title, query).map(|(score, _)| (score, path))
            })
            .collect();
        // Stable: equal scores keep the index's (alphabetical) order.
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        scored
            .into_iter()
            .map(|(_, p)| p)
            .take(TEMPLATE_ROWS)
            .collect()
    }

    /// Open the template picker. New notes go into `parent_dir` unless the template names a
    /// folder of its own.
    pub fn open_template_picker(&mut self, parent_dir: Option<PathBuf>, tx: &mut Tx) {
        if !self.has_vault() {
            return;
        }
        self.close_transient_overlays();
        self.template_parent_dir = parent_dir;
        self.open_palette(PaletteMode::TemplatePicker, tx);
    }

    /// A template was picked: ask for the new note's name.
    pub fn pick_template(&mut self, template: &Path, tx: &mut Tx) {
        self.close_palette();
        let parent = self.template_parent_dir.take();
        self.open_new_item_dialog(NewItemKind::Note, parent);
        let folder = self.kernel.template_folder(template).map(PathBuf::from);
        if let Some(prompt) = &mut self.tree.new_item {
            prompt.template = Some(template.to_path_buf());
            prompt.template_folder = folder;
        }
        tx.focus("new-item-input", false);
    }

    /// Where a note made from `template` goes, for the name prompt: the template's own folder,
    /// else the folder it was asked for.
    pub fn template_destination(&self, prompt: &NewItemPrompt) -> Option<PathBuf> {
        prompt.template.as_ref()?;
        prompt
            .template_folder
            .clone()
            .or_else(|| prompt.parent_dir.clone())
    }

    /// Put the example templates in the vault's templates folder (skipping any that exist),
    /// then show the picker again.
    pub fn create_example_templates(&mut self, tx: &mut Tx) {
        let folder = self.kernel.config.notes.templates_folder.clone();
        let mut made = 0;
        let mut failed: Option<String> = None;
        for (file, text) in EXAMPLE_TEMPLATES {
            let path = folder.join(file);
            if self.kernel.index.find_note_ignoring_case(&path).is_some() {
                continue;
            }
            // One that can't be made (a name clash, say) doesn't stop the rest.
            match self.kernel.create_note(&path, text) {
                Ok(_) => made += 1,
                Err(e) => failed = Some(format!("Could not create {}: {e}", path.display())),
            }
        }
        self.rebuild_file_tree();
        self.set_status(failed.unwrap_or_else(|| {
            format!("Added {made} example template(s) to {}/", folder.display())
        }));
        let parent = self.template_parent_dir.clone();
        self.open_template_picker(parent, tx);
    }

    /// The name prompt was submitted for a note from a template.
    pub(super) fn submit_note_from_template(&mut self, template: &Path, name: &str) {
        let parent = self
            .tree
            .new_item
            .as_ref()
            .and_then(|p| p.parent_dir.clone());
        let now = self.now();
        match self
            .kernel
            .create_note_from_template(template, name, parent.as_deref(), now)
        {
            Ok(made) => {
                self.tree.new_item = None;
                self.rebuild_file_tree();
                self.refresh_all_previews();
                self.open_note(&made.path, None);
                self.place_cursor_in(&made.path, made.cursor);
                self.set_status(format!("Created {}", made.path.display()));
            }
            Err(e) => {
                if let Some(p) = self.tree.new_item.as_mut() {
                    p.error = Some(e.to_string());
                }
            }
        }
    }

    /// Open today's daily note, creating it from the daily template if needed.
    pub fn open_daily_note(&mut self) {
        if !self.has_vault() {
            return;
        }
        let now = self.now();
        match self.kernel.ensure_daily_note(now) {
            Ok(made) => {
                if made.cursor.is_some()
                    || !self
                        .tree
                        .model
                        .contains(&doc_storage::normalize_slash_path(&made.path))
                {
                    self.rebuild_file_tree();
                    self.refresh_all_previews();
                }
                self.open_note(&made.path, None);
                self.place_cursor_in(&made.path, made.cursor);
            }
            Err(e) => self.set_status(format!("Could not open today's note: {e}")),
        }
    }

    /// Put the cursor of `path`'s tab at byte `offset` (if any).
    fn place_cursor_in(&mut self, path: &Path, offset: Option<usize>) {
        let Some(offset) = offset else {
            return;
        };
        let Some(idx) = self.kernel.buffers.position_by_path(path) else {
            return;
        };
        let buf = &mut self.kernel.buffers.buffers[idx];
        let byte = doc_markdown::editor_ops::snap_char_boundary(&buf.content, offset);
        buf.cursor_byte = byte;
        buf.selection_anchor = byte;
        let id = buf.id.clone();
        if let Some(view) = self.tab_views.get_mut(&id) {
            view.edit.anchor = byte;
            view.edit.focus = byte;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::NaiveDate;
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, TextEdit, el};
    use tempfile::TempDir;

    use super::*;

    fn vault(notes: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (name, text) in notes {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    fn state_in(dir: &TempDir) -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.clock_override = NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(9, 30, 0);
        s.open_vault_path(dir.path().to_path_buf());
        s
    }

    fn in_main(s: &mut AppState, f: impl FnOnce(&mut AppState, &mut Tx)) {
        let taken = std::mem::replace(
            s,
            AppState::with_config(
                AppConfig::default(),
                Box::new(doc_kernel::NoopPluginRuntime),
            ),
        );
        let mut rt = Runtime::new(taken, |_, _| el(), (800.0, 600.0), Env::default());
        rt.update(f);
        *s = rt.state;
    }

    #[test]
    fn picking_a_template_names_and_fills_in_a_note() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            (
                "Templates/Competitor.md",
                "---\ntemplate-folder: Competitors\n---\n# {{title}}\n\n{{cursor}}\n\nAdded {{date}}",
            ),
            ("Templates/Meeting.md", "# {{title}}"),
        ]);
        let mut s = state_in(&dir);
        in_main(&mut s, |s, tx| s.open_template_picker(None, tx));
        s.palette.query = TextEdit::new("comp");
        assert_eq!(
            s.template_picker_items(),
            vec![PathBuf::from("Templates/Competitor.md")]
        );
        in_main(&mut s, |s, tx| {
            s.pick_template(Path::new("Templates/Competitor.md"), tx)
        });
        assert!(s.palette.mode.is_none());
        let prompt = s.tree.new_item.as_ref().unwrap();
        assert_eq!(
            s.template_destination(prompt),
            Some(PathBuf::from("Competitors"))
        );

        s.tree.new_item.as_mut().unwrap().input = TextEdit::new("Acme");
        s.submit_new_item_dialog();
        assert!(s.tree.new_item.is_none());
        let text = std::fs::read_to_string(dir.path().join("Competitors/Acme.md")).unwrap();
        assert_eq!(text, "# Acme\n\n\n\nAdded 2026-12-20");
        let buf = s.active_buffer().unwrap();
        assert_eq!(buf.id, "Competitors/Acme.md");
        assert_eq!(buf.cursor_byte, "# Acme\n\n".len());
        assert_eq!(
            s.tab_views["Competitors/Acme.md"].edit.focus,
            buf.cursor_byte
        );
    }

    #[test]
    fn a_vault_without_templates_can_get_the_examples() {
        let dir = vault(&[("Welcome.md", "# Welcome")]);
        let mut s = state_in(&dir);
        in_main(&mut s, |s, tx| s.open_template_picker(None, tx));
        assert!(s.template_picker_items().is_empty());
        in_main(&mut s, |s, tx| s.create_example_templates(tx));
        assert_eq!(s.template_picker_items().len(), EXAMPLE_TEMPLATES.len());
        assert_eq!(s.palette.mode, Some(PaletteMode::TemplatePicker));
        // Running it again changes nothing.
        std::fs::write(dir.path().join("Templates/Meeting.md"), "# mine").unwrap();
        in_main(&mut s, |s, tx| s.create_example_templates(tx));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Templates/Meeting.md")).unwrap(),
            "# mine"
        );
    }

    #[test]
    fn todays_note_opens_and_is_made_once() {
        let dir = vault(&[
            ("Welcome.md", "# Welcome"),
            ("Templates/Daily.md", "# {{date:dddd}}\n\n- {{cursor}}"),
        ]);
        let mut s = state_in(&dir);
        s.open_daily_note();
        let buf = s.active_buffer().unwrap();
        assert_eq!(buf.id, "Daily/2026-12-20.md");
        assert_eq!(buf.content, "# Sunday\n\n- ");
        assert_eq!(buf.cursor_byte, buf.content.len());
        assert!(s.tree.model.contains("Daily/2026-12-20.md"));

        s.open_note(Path::new("Welcome.md"), None);
        s.open_daily_note();
        assert_eq!(s.active_buffer().unwrap().id, "Daily/2026-12-20.md");
        assert_eq!(s.kernel.buffers.buffers.len(), 2);
    }
}
