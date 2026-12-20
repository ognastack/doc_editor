//! Templates, the daily note and quick capture: notes the app writes for the user.
//!
//! Times come in as a `NaiveDateTime` (the user's local time) so the UI decides the clock and
//! tests can fix it.

use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;
use doc_markdown::{RenderedTemplate, TemplateContext, format_moment, render_template};
use doc_storage::vault::normalize_safe_rel_path;
use doc_storage::{Result, StorageError, is_markdown_path, note_title};

use crate::WorkspaceKernel;

/// A note made from a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedFromTemplate {
    pub path: PathBuf,
    /// Byte offset of the template's `{{cursor}}` in the new note.
    pub cursor: Option<usize>,
}

/// What a capture was added to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureOutcome {
    pub path: PathBuf,
    /// The note did not exist and was created.
    pub created: bool,
}

impl WorkspaceKernel {
    /// The vault's templates: notes in the templates folder (and below it), sorted by path.
    pub fn list_templates(&self) -> Vec<PathBuf> {
        let folder = &self.config.notes.templates_folder;
        self.index
            .all_notes()
            .into_iter()
            .filter(|p| p.starts_with(folder))
            .collect()
    }

    /// The folder `template` puts its notes in (its `template-folder:`), if it names one.
    pub fn template_folder(&self, template: &Path) -> Option<String> {
        let source = self.current_text(template).ok()?;
        let cx = TemplateContext {
            title: String::new(),
            now: NaiveDateTime::default(),
        };
        render_template(&source, &cx).folder
    }

    /// The text of `rel_path`: its open buffer, else the file.
    fn current_text(&self, rel_path: &Path) -> Result<String> {
        if let Some(idx) = self.buffers.position_by_path(rel_path) {
            return Ok(self.buffers.buffers[idx].content.clone());
        }
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| StorageError::NotFound(rel_path.to_path_buf()))?;
        Ok(store.read_note(rel_path)?.0)
    }

    /// Create note `name` from `template`. It goes in the template's `template-folder:`, else
    /// in `parent_dir` (the vault root if `None`). `name` may contain folders.
    pub fn create_note_from_template(
        &mut self,
        template: &Path,
        name: &str,
        parent_dir: Option<&Path>,
        now: NaiveDateTime,
    ) -> Result<CreatedFromTemplate> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StorageError::InvalidName(String::new()));
        }
        let source = self.current_text(template)?;
        let title = note_title(Path::new(name));
        let RenderedTemplate {
            text,
            cursor,
            folder,
        } = render_template(&source, &TemplateContext { title, now });
        let dir = match (&folder, parent_dir) {
            (Some(folder), _) => normalize_safe_rel_path(Path::new(folder))?,
            (None, Some(dir)) => dir.to_path_buf(),
            (None, None) => PathBuf::new(),
        };
        let path = self.create_note(&dir.join(name), &text)?;
        Ok(CreatedFromTemplate { path, cursor })
    }

    /// Where today's daily note is (or would be).
    pub fn daily_note_path(&self, now: NaiveDateTime) -> PathBuf {
        let prefs = &self.config.notes;
        let mut name = format_moment(&now, &prefs.daily_format);
        if name.trim().is_empty() {
            name = format_moment(&now, "YYYY-MM-DD");
        }
        let mut path = prefs.daily_folder.join(name);
        if !is_markdown_path(&path) {
            path.as_mut_os_string().push(".md");
        }
        path
    }

    /// Today's daily note, created from the daily template (or a bare heading) if it is not
    /// there yet. Returns its path and, when it was just created, the template's cursor.
    pub fn ensure_daily_note(&mut self, now: NaiveDateTime) -> Result<CreatedFromTemplate> {
        let path = normalize_safe_rel_path(&self.daily_note_path(now))?;
        if self.index.contains_note(&path) {
            return Ok(CreatedFromTemplate { path, cursor: None });
        }
        let template = self.config.notes.daily_template.clone();
        let source = if self.index.contains_note(&template) {
            self.current_text(&template)?
        } else {
            "# {{date:dddd, MMMM D, YYYY}}\n\n{{cursor}}".to_owned()
        };
        let title = note_title(&path);
        let rendered = render_template(&source, &TemplateContext { title, now });
        let path = self.create_note(&path, &rendered.text)?;
        Ok(CreatedFromTemplate {
            path,
            cursor: rendered.cursor,
        })
    }

    /// Add `text` to the capture note (the inbox, or today's daily note) as a timestamped
    /// list item. A note open in a tab takes it as an edit, autosaved like typing.
    pub fn append_capture(&mut self, text: &str, now: NaiveDateTime) -> Result<CaptureOutcome> {
        let text = text.trim();
        if text.is_empty() {
            return Err(StorageError::InvalidName(String::new()));
        }
        let entry = capture_entry(text, now);
        let (path, created) = match self.config.notes.capture_target {
            doc_storage::config::CaptureTarget::DailyNote => {
                let existed = self.index.contains_note(&self.daily_note_path(now));
                (self.ensure_daily_note(now)?.path, !existed)
            }
            doc_storage::config::CaptureTarget::Inbox => {
                let path = normalize_safe_rel_path(&self.config.notes.inbox_note.clone())?;
                if self.index.contains_note(&path) {
                    (path, false)
                } else {
                    let title = note_title(&path);
                    (self.create_note(&path, &format!("# {title}\n"))?, true)
                }
            }
        };
        let mut content = self.current_text(&path)?;
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        // A list right after a heading or paragraph needs a blank line to be a list.
        let last_line = content.trim_end_matches('\n').lines().last().unwrap_or("");
        if !last_line.is_empty()
            // A list item, or a continuation line of one.
            && !last_line.trim_start().starts_with("- ")
            && !last_line.starts_with(char::is_whitespace)
            && !content.ends_with("\n\n")
        {
            content.push('\n');
        }
        content.push_str(&entry);
        self.write_note_text(&path, &content)?;
        Ok(CaptureOutcome { path, created })
    }
}

/// `- HH:mm text`, with any further lines indented under the item.
fn capture_entry(text: &str, now: NaiveDateTime) -> String {
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let mut entry = format!("- {} {first}\n", format_moment(&now, "HH:mm"));
    for line in lines {
        if line.trim().is_empty() {
            entry.push('\n');
        } else {
            entry.push_str("  ");
            entry.push_str(line);
            entry.push('\n');
        }
    }
    entry
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::NaiveDate;
    use doc_storage::config::CaptureTarget;
    use doc_storage::{MemoryStore, VaultStore};

    use super::*;

    fn at(h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    fn kernel(notes: &[(&str, &str)]) -> (WorkspaceKernel, Arc<MemoryStore>) {
        let store = Arc::new(MemoryStore::with_notes("V", notes.iter().copied()).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        (kernel, store)
    }

    fn text(store: &MemoryStore, path: &str) -> String {
        store.read_note(Path::new(path)).unwrap().0
    }

    #[test]
    fn templates_are_the_notes_in_the_templates_folder() {
        let (k, _) = kernel(&[
            ("Welcome.md", "# Hi"),
            ("Templates/Meeting.md", "# {{title}}"),
            ("Templates/Research/Question.md", "# ?"),
        ]);
        assert_eq!(
            k.list_templates(),
            vec![
                PathBuf::from("Templates/Meeting.md"),
                PathBuf::from("Templates/Research/Question.md"),
            ]
        );
    }

    #[test]
    fn a_note_from_a_template_is_filled_in_and_goes_where_the_template_says() {
        let (mut k, store) = kernel(&[
            (
                "Templates/Competitor.md",
                "---\ntemplate-folder: Competitors\ntags: [competitor]\n---\n# {{title}}\nAdded {{date}}\n\n{{cursor}}",
            ),
            ("Templates/Meeting.md", "# {{title}}\n"),
        ]);
        let made = k
            .create_note_from_template(Path::new("Templates/Competitor.md"), "Acme", None, at(9, 0))
            .unwrap();
        assert_eq!(made.path, PathBuf::from("Competitors/Acme.md"));
        let body = text(&store, "Competitors/Acme.md");
        assert_eq!(
            body,
            "---\ntags: [competitor]\n---\n# Acme\nAdded 2026-12-20\n\n"
        );
        assert_eq!(made.cursor, Some(body.len()));

        // Without a folder in the template, the note goes where it was asked for.
        let made = k
            .create_note_from_template(
                Path::new("Templates/Meeting.md"),
                "Kickoff",
                Some(Path::new("Projects")),
                at(9, 0),
            )
            .unwrap();
        assert_eq!(made.path, PathBuf::from("Projects/Kickoff.md"));
        assert_eq!(made.cursor, None);

        // An existing note is never overwritten.
        assert!(
            k.create_note_from_template(
                Path::new("Templates/Meeting.md"),
                "Projects/Kickoff",
                None,
                at(9, 0)
            )
            .is_err()
        );
    }

    #[test]
    fn the_daily_note_is_created_once_from_its_template() {
        let (mut k, store) =
            kernel(&[("Templates/Daily.md", "# {{date:dddd D MMMM}}\n\n## Log\n")]);
        let first = k.ensure_daily_note(at(8, 30)).unwrap();
        assert_eq!(first.path, PathBuf::from("Daily/2026-12-20.md"));
        assert_eq!(
            text(&store, "Daily/2026-12-20.md"),
            "# Sunday 20 December\n\n## Log\n"
        );
        let again = k.ensure_daily_note(at(17, 0)).unwrap();
        assert_eq!(again.path, first.path);
        assert_eq!(
            text(&store, "Daily/2026-12-20.md"),
            "# Sunday 20 December\n\n## Log\n"
        );

        // No template: a dated heading.
        let (mut k, store) = kernel(&[]);
        k.config.notes.daily_format = "YYYY/MM/[Day] DD".into();
        let made = k.ensure_daily_note(at(8, 30)).unwrap();
        assert_eq!(made.path, PathBuf::from("Daily/2026/12/Day 20.md"));
        assert_eq!(
            text(&store, "Daily/2026/12/Day 20.md"),
            "# Sunday, December 20, 2026\n\n"
        );
    }

    #[test]
    fn captures_are_added_to_the_inbox_as_timestamped_items() {
        let (mut k, store) = kernel(&[]);
        let first = k
            .append_capture("Pricing page says $49/seat", at(14, 32))
            .unwrap();
        assert_eq!(
            first,
            CaptureOutcome {
                path: PathBuf::from("Inbox.md"),
                created: true
            }
        );
        k.append_capture("Quote from the CEO:\n\"We grow 40% a year\"", at(14, 40))
            .unwrap();
        assert_eq!(
            text(&store, "Inbox.md"),
            "# Inbox\n\n- 14:32 Pricing page says $49/seat\n- 14:40 Quote from the CEO:\n  \"We grow 40% a year\"\n"
        );
        // After a multi-line item the list goes on without a blank line.
        k.append_capture("third", at(14, 50)).unwrap();
        assert!(text(&store, "Inbox.md").ends_with("  \"We grow 40% a year\"\n- 14:50 third\n"));
        assert!(k.append_capture("   ", at(15, 0)).is_err());
    }

    #[test]
    fn a_capture_into_an_open_note_is_an_edit_of_its_tab() {
        let (mut k, store) = kernel(&[("Inbox.md", "# Inbox\n\n- 09:00 old")]);
        k.open_note(Path::new("Inbox.md")).unwrap();
        k.append_capture("new", at(10, 0)).unwrap();
        let buf = k.buffers.active().unwrap();
        assert_eq!(buf.content, "# Inbox\n\n- 09:00 old\n- 10:00 new\n");
        assert!(buf.dirty);
        assert_eq!(
            text(&store, "Inbox.md"),
            "# Inbox\n\n- 09:00 old",
            "saved later by autosave"
        );
    }

    #[test]
    fn captures_can_go_to_the_daily_note() {
        let (mut k, store) = kernel(&[]);
        k.config.notes.capture_target = CaptureTarget::DailyNote;
        let out = k.append_capture("idea", at(11, 5)).unwrap();
        assert_eq!(out.path, PathBuf::from("Daily/2026-12-20.md"));
        assert!(out.created);
        assert_eq!(
            text(&store, "Daily/2026-12-20.md"),
            "# Sunday, December 20, 2026\n\n- 11:05 idea\n"
        );
    }
}
