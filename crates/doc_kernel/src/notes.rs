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
    /// False when the note was already there (today's note, opened again).
    pub created: bool,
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
        // No usable folder set: no templates, rather than every note in the vault.
        let Ok(folder) = normalize_safe_rel_path(&self.config.notes.templates_folder) else {
            return Vec::new();
        };
        self.index
            .all_notes()
            .into_iter()
            .filter(|p| p.starts_with(&folder))
            .collect()
    }

    /// `rel_path` as a note path: made safe, with `.md` added when it has none.
    pub(crate) fn note_path(rel_path: &Path) -> Result<PathBuf> {
        let mut path = normalize_safe_rel_path(rel_path)?;
        if !is_markdown_path(&path) {
            path.as_mut_os_string().push(".md");
        }
        Ok(path)
    }

    /// The note already at `path`, if the index has it (ignoring case, as macOS and Windows
    /// do).
    pub(crate) fn existing_note(&self, path: &Path) -> Option<PathBuf> {
        self.index.find_note_ignoring_case(path)
    }

    /// Create `path` with `text`, or, when a file is already there that the index doesn't
    /// have yet (a sync client wrote it, or it differs only in case), index it and use it.
    /// Returns the path and whether it was created.
    fn create_or_adopt(&mut self, path: &Path, text: &str) -> Result<(PathBuf, bool)> {
        match self.create_note(path, text) {
            Ok(created) => Ok((created, true)),
            Err(StorageError::AlreadyExists(existing)) => {
                let store = self
                    .store
                    .clone()
                    .ok_or_else(|| StorageError::NotFound(existing.clone()))?;
                let (content, hash) = store.read_note(&existing)?;
                self.sync_tracker.record_saved(existing.clone(), hash);
                self.index.upsert_note(existing.clone(), &content);
                self.refresh_file_list()?;
                Ok((existing, false))
            }
            Err(e) => Err(e),
        }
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
    pub(crate) fn current_text(&self, rel_path: &Path) -> Result<String> {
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
    /// `template` rendered for a note named `name` at `now`.
    pub(crate) fn render_template_for(
        &self,
        template: &Path,
        name: &str,
        now: NaiveDateTime,
    ) -> Result<RenderedTemplate> {
        let source = self.current_text(template)?;
        // "Release 1.2" is titled "Release 1.2", not "Release 1" (its file is `Release 1.2.md`).
        let title = note_title(&Self::note_path(Path::new(name.trim()))?);
        Ok(render_template(&source, &TemplateContext { title, now }))
    }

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
        let RenderedTemplate {
            text,
            cursor,
            folder,
        } = self.render_template_for(template, name, now)?;
        let dir = match (&folder, parent_dir) {
            // `template-folder: .` (or `/`) is the vault root.
            (Some(folder), _) if is_root_folder(folder) => PathBuf::new(),
            (Some(folder), _) => normalize_safe_rel_path(Path::new(folder))?,
            (None, Some(dir)) => dir.to_path_buf(),
            (None, None) => PathBuf::new(),
        };
        let path = self.create_note(&dir.join(name), &text)?;
        Ok(CreatedFromTemplate {
            path,
            cursor,
            created: true,
        })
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
        let path = Self::note_path(&self.daily_note_path(now))?;
        if let Some(path) = self.existing_note(&path) {
            return Ok(CreatedFromTemplate {
                path,
                cursor: None,
                created: false,
            });
        }
        let template = self.config.notes.daily_template.clone();
        let source = if self.index.contains_note(&template) {
            self.current_text(&template)?
        } else {
            "# {{date:dddd, MMMM D, YYYY}}\n\n{{cursor}}".to_owned()
        };
        let title = note_title(&path);
        let rendered = render_template(&source, &TemplateContext { title, now });
        let (path, created) = self.create_or_adopt(&path, &rendered.text)?;
        Ok(CreatedFromTemplate {
            path,
            cursor: rendered.cursor.filter(|_| created),
            created,
        })
    }

    /// The note a capture at `now` goes to: the inbox, or today's daily note, whether or not it
    /// exists yet.
    pub fn capture_note_path(&self, now: NaiveDateTime) -> Result<PathBuf> {
        let path = match self.config.notes.capture_target {
            doc_storage::config::CaptureTarget::DailyNote => {
                Self::note_path(&self.daily_note_path(now))?
            }
            doc_storage::config::CaptureTarget::Inbox => {
                Self::note_path(&self.config.notes.inbox_note.clone())?
            }
        };
        Ok(self.existing_note(&path).unwrap_or(path))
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
                let daily = self.ensure_daily_note(now)?;
                (daily.path, daily.created)
            }
            doc_storage::config::CaptureTarget::Inbox => {
                let path = Self::note_path(&self.config.notes.inbox_note.clone())?;
                match self.existing_note(&path) {
                    Some(path) => (path, false),
                    None => {
                        let title = note_title(&path);
                        self.create_or_adopt(&path, &format!("# {title}\n"))?
                    }
                }
            }
        };
        // A note whose file changed on disk while it had unsaved edits waits for the user to
        // pick a version; an entry added now would be lost to Reload, or hidden behind it.
        if let Some(idx) = self.buffers.position_by_path(&path)
            && self.buffers.buffers[idx].conflict_on_disk
        {
            return Err(StorageError::UnsavedChanges(vec![path]));
        }
        let content = with_capture(self.current_text(&path)?, &entry);
        self.write_note_text(&path, &content)?;
        Ok(CaptureOutcome { path, created })
    }

    /// What [`Self::append_capture`] would do to the capture note: its text before (`None`
    /// if it would be created) and after. Nothing is written.
    pub fn capture_texts(
        &self,
        text: &str,
        now: NaiveDateTime,
    ) -> Result<(Option<String>, String)> {
        let text = text.trim();
        if text.is_empty() {
            return Err(StorageError::InvalidName(String::new()));
        }
        let entry = capture_entry(text, now);
        let path = self.capture_note_path(now)?;
        if let Some(existing) = self.existing_note(&path) {
            let before = self.current_text(&existing)?;
            return Ok((Some(before.clone()), with_capture(before, &entry)));
        }
        // A file the index doesn't have yet is taken as it is, as the capture itself does.
        if let Some(Ok((before, _))) = self.store.as_ref().map(|s| s.read_note(&path)) {
            return Ok((Some(before.clone()), with_capture(before, &entry)));
        }
        let start = match self.config.notes.capture_target {
            doc_storage::config::CaptureTarget::DailyNote => {
                let template = self.config.notes.daily_template.clone();
                let source = if self.index.contains_note(&template) {
                    self.current_text(&template)?
                } else {
                    "# {{date:dddd, MMMM D, YYYY}}\n\n{{cursor}}".to_owned()
                };
                let title = note_title(&path);
                render_template(&source, &TemplateContext { title, now }).text
            }
            doc_storage::config::CaptureTarget::Inbox => format!("# {}\n", note_title(&path)),
        };
        Ok((None, with_capture(start, &entry)))
    }
}

/// `content` with a capture `entry` added at its end, keeping its line endings.
fn with_capture(mut content: String, entry: &str) -> String {
    let nl = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if !content.is_empty() && !content.ends_with('\n') {
        content.push_str(nl);
    }
    // A list right after a heading or paragraph needs a blank line to be a list.
    let last_line = content
        .trim_end_matches(['\r', '\n'])
        .lines()
        .last()
        .unwrap_or("");
    if !last_line.is_empty()
        // A list item, or a continuation line of one.
        && !last_line.trim_start().starts_with("- ")
        && !last_line.starts_with(char::is_whitespace)
        && !content.ends_with("\n\n")
        && !content.ends_with("\r\n\r\n")
    {
        content.push_str(nl);
    }
    content.push_str(&entry.replace('\n', nl));
    content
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

/// `template-folder: .` (or `/`, `./`) names the vault root; `..` and the like don't.
pub(crate) fn is_root_folder(folder: &str) -> bool {
    let f = folder.trim();
    (!f.is_empty() && f.chars().all(|c| c == '/')) || matches!(f, "." | "./" | "/.")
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
    fn a_bad_templates_folder_lists_no_templates_and_dot_dot_is_not_the_root() {
        let (mut k, _) = kernel(&[
            ("Welcome.md", "# Hi"),
            ("T.md", "---\ntemplate-folder: ..\n---\n"),
        ]);
        k.config.notes.templates_folder = PathBuf::from("../elsewhere");
        assert!(k.list_templates().is_empty());
        assert!(is_root_folder("."));
        assert!(is_root_folder("/"));
        assert!(!is_root_folder(".."));
        assert!(
            k.create_note_from_template(Path::new("T.md"), "N", None, NaiveDateTime::default())
                .is_err()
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
    fn a_capture_is_refused_while_its_note_is_in_conflict_with_disk() {
        let (mut k, _store) = kernel(&[("Inbox.md", "# Inbox\n")]);
        k.open_note(Path::new("Inbox.md")).unwrap();
        k.buffers.buffers[0].conflict_on_disk = true;
        let err = k.append_capture("new", at(10, 0)).unwrap_err();
        assert!(
            matches!(err, StorageError::UnsavedChanges(ref p) if p == &[PathBuf::from("Inbox.md")])
        );
        assert_eq!(k.buffers.buffers[0].content, "# Inbox\n");
        assert!(matches!(
            crate::api::ApiError::from(err),
            crate::api::ApiError::DiskConflict(_)
        ));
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

    #[test]
    fn an_inbox_named_without_md_takes_every_capture() {
        let (mut k, store) = kernel(&[]);
        k.config.notes.inbox_note = "Inbox".into();
        let first = k.append_capture("one", at(9, 0)).unwrap();
        let second = k.append_capture("two", at(9, 1)).unwrap();
        assert_eq!(
            (first.path.clone(), first.created),
            ("Inbox.md".into(), true)
        );
        assert_eq!((second.path, second.created), ("Inbox.md".into(), false));
        assert_eq!(
            text(&store, "Inbox.md"),
            "# Inbox\n\n- 09:00 one\n- 09:01 two\n"
        );
    }

    #[test]
    fn notes_on_disk_but_not_indexed_or_in_another_case_are_used() {
        let (mut k, store) = kernel(&[("inbox.md", "# mine\n")]);
        // The index has `inbox.md`; the default inbox is `Inbox.md`.
        let out = k.append_capture("x", at(9, 0)).unwrap();
        assert_eq!((out.path, out.created), ("inbox.md".into(), false));
        // A sync client wrote today's note before the watcher saw it.
        store
            .write_note(Path::new("Daily/2026-12-20.md"), "# synced\n")
            .unwrap();
        assert!(!k.index.contains_note(Path::new("Daily/2026-12-20.md")));
        let daily = k.ensure_daily_note(at(9, 0)).unwrap();
        assert_eq!((daily.created, daily.cursor), (false, None));
        assert_eq!(text(&store, "Daily/2026-12-20.md"), "# synced\n");
        assert!(k.index.contains_note(Path::new("Daily/2026-12-20.md")));
    }

    #[test]
    fn titles_keep_dots_and_dot_folders_work() {
        let (mut k, store) = kernel(&[
            ("Templates/Release.md", "# {{title}}\n"),
            (
                "Templates/Root.md",
                "---\ntemplate-folder: .\n---\n# {{title}}\n",
            ),
        ]);
        let made = k
            .create_note_from_template(
                Path::new("Templates/Release.md"),
                "Release 1.2",
                None,
                at(9, 0),
            )
            .unwrap();
        assert_eq!(made.path, PathBuf::from("Release 1.2.md"));
        assert_eq!(text(&store, "Release 1.2.md"), "# Release 1.2\n");
        let root = k
            .create_note_from_template(
                Path::new("Templates/Root.md"),
                "Top",
                Some(Path::new("Deep")),
                at(9, 0),
            )
            .unwrap();
        assert_eq!(root.path, PathBuf::from("Top.md"));

        k.config.notes.templates_folder = "./Templates".into();
        assert_eq!(k.list_templates().len(), 2);
        k.config.notes.daily_folder = "./Daily".into();
        k.config.notes.capture_target = CaptureTarget::DailyNote;
        assert!(k.append_capture("a", at(9, 0)).unwrap().created);
        assert!(!k.append_capture("b", at(9, 1)).unwrap().created);
    }

    #[test]
    fn a_capture_keeps_the_notes_line_endings() {
        let (mut k, store) = kernel(&[("Inbox.md", "# Inbox\r\n")]);
        k.append_capture("first\nsecond", at(9, 0)).unwrap();
        assert_eq!(
            text(&store, "Inbox.md"),
            "# Inbox\r\n\r\n- 09:00 first\r\n  second\r\n"
        );
    }
}
