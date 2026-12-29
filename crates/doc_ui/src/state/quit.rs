//! Quitting: nothing typed is lost when the app quits or its main window closes.
//!
//! Edits reach the disk on a 500 ms debounce, and diagram windows keep their drafts until
//! they write them, so a quit has to write them itself. Edits it can't write (a note that
//! changed on disk too, or a save that failed) hold the first quit, with a status naming the
//! note; asking to quit again soon after quits anyway, writing those edits to new notes
//! beside theirs so they are not lost.

use std::time::{Duration, Instant};

use super::AppState;

/// How long after a held quit another quit request goes ahead.
pub(crate) const QUIT_AGAIN_WITHIN: Duration = Duration::from_secs(5);

impl AppState {
    /// Write everything that can be written: diagram windows' drafts into their notes, every
    /// dirty note not in conflict with the disk, and the session.
    pub fn flush_before_quit(&mut self) {
        // The Customize editor's edits, typed or waiting for their pause.
        self.customize_flush_now();
        self.flush_all_dirty();
        self.flush_activity_now();
        self.save_current_session();
    }

    /// Quitting anyway: edits that couldn't be saved (a disk conflict, a failed save) go to
    /// new notes beside theirs, `Name (unsaved <date time>).md`, instead of being lost.
    pub fn save_unsaved_as_copies(&mut self) {
        let stamp = chrono::Local::now().format("%Y-%m-%d %H%M").to_string();
        let (copies, failed) = self.kernel.save_unsaved_as_copies(&stamp);
        for (note, e) in &failed {
            eprintln!(
                "doc-editor: could not save the unsaved edits of {} as a copy: {e}",
                note.display()
            );
        }
        if !copies.is_empty() {
            self.set_status(format!(
                "Unsaved edits saved as {}",
                copies
                    .iter()
                    .map(|(_, c)| doc_storage::normalize_slash_path(c))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }

    /// Write every dirty note not in conflict with the disk, and nothing else (no windows, no
    /// session), for the main window closing.
    pub fn flush_notes_on_close(&mut self) {
        self.customize_flush_now();
        let _ = self.kernel.flush_all_dirty();
        let _ = self.kernel.activity.flush_now();
    }

    /// The app was asked to quit (or its last window to close). Saves what it can, and
    /// returns whether the quit may go ahead. A session end (logout, shutdown) always may.
    pub fn quit_requested(&mut self, session_end: bool) -> bool {
        // What can be saved without a choice is saved; a diagram window waiting for one keeps
        // its draft while the quit may still be held.
        self.flush_all_dirty_keeping_windows();
        self.customize_commit_all_drafts();
        if let Some(s) = &mut self.customize.session {
            s.make_save_due();
        }
        self.customize_flush();
        let mut unsaved = self.kernel.unsaved_paths();
        unsaved.extend(
            self.windows
                .diagram_drafts
                .values()
                .filter(|d| d.has_unwritten())
                .map(|d| d.note.clone()),
        );
        unsaved.sort();
        unsaved.dedup();
        let now = Instant::now();
        let go = unsaved.is_empty()
            || session_end
            || self
                .quit_held_at
                .is_some_and(|at| now.saturating_duration_since(at) < QUIT_AGAIN_WITHIN);
        if go {
            // Changes waiting for the user: their callers are told, and the log says so.
            self.withdraw_all_proposals(super::proposals::Withdrawal::Quit);
            // The windows close next: a draft that couldn't go into its block is added at its
            // note's end.
            self.flush_before_quit();
            self.save_unsaved_as_copies();
            return true;
        }
        self.quit_held_at = Some(now);
        let first = doc_storage::normalize_slash_path(&unsaved[0]);
        let more = match unsaved.len() - 1 {
            0 => String::new(),
            1 => " and 1 other note".to_owned(),
            n => format!(" and {n} other notes"),
        };
        self.set_status(format!(
            "Not quit: {first}{more} has edits that can't be saved without your choice (it \
             changed elsewhere too, or couldn't be saved). Resolve it, or quit again to quit and \
             save your edits as copies beside the notes."
        ));
        false
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use doc_storage::config::AppConfig;
    use tempfile::TempDir;

    use super::*;

    fn state_in(notes: &[(&str, &str)]) -> (TempDir, AppState) {
        let dir = TempDir::new().unwrap();
        for (name, text) in notes {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        (dir, s)
    }

    fn type_in_tab(s: &mut AppState, text: &str) {
        let edit = s.active_edit_mut().unwrap();
        edit.text.push_str(text);
        edit.focus = edit.text.len();
        edit.anchor = edit.focus;
        s.on_active_buffer_changed();
    }

    #[test]
    fn quitting_writes_edits_still_waiting_for_autosave() {
        let (dir, mut s) = state_in(&[("Welcome.md", "# Welcome")]);
        type_in_tab(&mut s, " typed");
        // Typed in a note window too, and in a diagram window whose draft isn't written yet.
        std::fs::write(dir.path().join("Plan.md"), "```mermaid\ngraph TD\nA\n```\n").unwrap();
        s.rebuild_file_tree();
        s.kernel.index.upsert_note(
            Path::new("Plan.md").to_path_buf(),
            "```mermaid\ngraph TD\nA\n```\n",
        );
        let diagram = s.open_diagram_window(Path::new("Plan.md"), 0).unwrap();
        s.diagram_edit_mut(&diagram).unwrap().text = "graph TD\nB".into();
        s.on_diagram_typed(&diagram);

        assert!(s.quit_requested(false));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Welcome.md")).unwrap(),
            "# Welcome typed"
        );
        assert!(
            std::fs::read_to_string(dir.path().join("Plan.md"))
                .unwrap()
                .contains("graph TD\nB"),
        );
        assert!(s.kernel.unsaved_paths().is_empty());
    }

    #[test]
    fn a_disk_conflict_holds_the_first_quit_only() {
        let (dir, mut s) = state_in(&[("Welcome.md", "# Welcome")]);
        type_in_tab(&mut s, " mine");
        std::fs::write(dir.path().join("Welcome.md"), "theirs").unwrap();
        s.kernel.buffers.buffers[0].conflict_on_disk = true;

        assert!(!s.quit_requested(false), "held, with a status saying why");
        assert!(s.status_message.as_ref().unwrap().0.contains("Welcome.md"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Welcome.md")).unwrap(),
            "theirs",
            "the other version isn't written over"
        );
        assert!(s.quit_requested(false), "asked again: quits");
        // ...keeping the edits as a copy beside the note, the other version untouched.
        let copies: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("Welcome (unsaved "))
            .collect();
        assert_eq!(copies.len(), 1, "{copies:?}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(&copies[0])).unwrap(),
            "# Welcome mine"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Welcome.md")).unwrap(),
            "theirs"
        );

        // A logout or shutdown is never held.
        s.quit_held_at = None;
        assert!(s.quit_requested(true));
    }

    fn blank() -> AppState {
        AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        )
    }

    /// The hooks as `doc_app` registers them, driven by Rune's headless runtime.
    #[test]
    fn the_app_hooks_save_on_quit_and_on_closing_the_main_window() {
        use rune::{App, AppSpec, Env, QuitReason, QuitResponse, el};
        let app = |s: AppState| {
            let mut rt = App::new(AppSpec::new("Doc Editor", (200.0, 100.0), blank, |_, _| {
                el()
            }))
            .on_quit_request_with_reason(crate::on_quit_request)
            .on_quit(crate::on_quit)
            .on_close(crate::main_window_close)
            .headless_runtime((200.0, 100.0), Env::default());
            rt.state = s;
            rt
        };

        let (dir, mut s) = state_in(&[("Welcome.md", "# Welcome")]);
        type_in_tab(&mut s, " typed");
        let mut rt = app(s);
        assert_eq!(rt.request_quit(QuitReason::User), QuitResponse::Quit);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Welcome.md")).unwrap(),
            "# Welcome typed"
        );

        let (dir, mut s) = state_in(&[("Welcome.md", "# Welcome")]);
        type_in_tab(&mut s, " typed");
        let mut rt = app(s);
        rt.request_close();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Welcome.md")).unwrap(),
            "# Welcome typed"
        );

        let (dir, mut s) = state_in(&[("Welcome.md", "# Welcome")]);
        type_in_tab(&mut s, " mine");
        std::fs::write(dir.path().join("Welcome.md"), "theirs").unwrap();
        s.kernel.buffers.buffers[0].conflict_on_disk = true;
        let mut rt = app(s);
        assert_eq!(rt.request_quit(QuitReason::User), QuitResponse::Defer);
        assert_eq!(rt.request_quit(QuitReason::User), QuitResponse::Quit);
    }
}
