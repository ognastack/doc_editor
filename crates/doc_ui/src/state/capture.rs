//! Quick capture: a small window that adds a thought to the inbox (or today's note) from
//! anywhere. The writing is in `doc_kernel::notes::append_capture`.

use rune::{TextEdit, Tx};

use super::AppState;
use super::windows::tx_window;
use crate::windows::WindowContent;

impl AppState {
    /// Show the capture window (or bring it forward), keeping any unsent draft.
    pub fn open_quick_capture(&mut self) {
        // The window names the vault a capture goes to from this list, every frame.
        self.refresh_recent_vaults();
        self.capture.error = None;
        self.capture.draft.focused = true;
        self.windows
            .registry
            .open(WindowContent::QuickCapture, None);
    }

    /// The vault a capture goes to when none is open: the last one, or else (after Close
    /// Vault, which forgets the last one) the most recent that still exists.
    pub fn capture_fallback_vault(&self) -> Option<std::path::PathBuf> {
        let config = &self.kernel.config;
        config
            .last_vault
            .clone()
            .filter(|p| p.is_dir())
            .or_else(|| config.existing_recent_vaults().into_iter().next())
    }

    /// [`Self::capture_fallback_vault`] as of the last [`Self::refresh_recent_vaults`], for
    /// views: no look at the disk (a vault on an offline share can block a `stat`).
    pub fn capture_fallback_vault_cached(&self) -> Option<&std::path::Path> {
        let last = self.kernel.config.last_vault.as_deref();
        last.filter(|l| self.recent_vaults.iter().any(|r| r == l))
            .or_else(|| self.recent_vaults.first().map(|p| p.as_path()))
    }

    /// Add the draft to the capture note and close the capture window. With no vault open,
    /// the last vault ([`Self::capture_fallback_vault`]) is opened first.
    pub fn submit_capture(&mut self, tx: &mut Tx) {
        let draft = self.capture.draft.text.trim().to_owned();
        if draft.is_empty() {
            return;
        }
        if !self.has_vault() {
            match self.capture_fallback_vault() {
                Some(last) => self.open_vault_path(last),
                None => {
                    self.capture.error = Some("Open or create a vault first.".into());
                    return;
                }
            }
            if !self.has_vault() {
                self.capture.error = Some("Could not open your last vault.".into());
                return;
            }
        }
        let now = self.now();
        match self.kernel.append_capture(&draft, now) {
            Ok(outcome) => {
                if outcome.created {
                    self.rebuild_file_tree();
                }
                if let Some(idx) = self.kernel.buffers.position_by_path(&outcome.path) {
                    self.sync_buffer_view(idx);
                } else {
                    self.reload_viewer_docs(std::slice::from_ref(&outcome.path), true);
                    self.sync_plugins_after_change();
                }
                self.set_status(format!("Captured to {}", outcome.path.display()));
                self.capture.draft = TextEdit::new("");
                self.capture.error = None;
                let key = tx_window(tx).to_owned();
                if self
                    .windows
                    .registry
                    .get(&key)
                    .is_some_and(|e| e.content == WindowContent::QuickCapture)
                {
                    self.close_window(&key);
                }
            }
            Err(doc_storage::StorageError::UnsavedChanges(paths)) if !paths.is_empty() => {
                self.capture.error = Some(format!(
                    "Not captured: {} changed on disk while it had unsaved edits. Reload it or \
                     Keep Mine first; your text is kept here.",
                    doc_storage::normalize_slash_path(&paths[0])
                ));
            }
            Err(e) => self.capture.error = Some(format!("Not captured: {e}")),
        }
    }
}

/// The quick-capture window's draft and its last error.
pub struct CaptureState {
    /// The quick-capture draft, kept while its window is closed unsent.
    pub draft: TextEdit,
    /// Why the last capture could not be added, shown in the capture window.
    pub error: Option<String>,
}

impl Default for CaptureState {
    fn default() -> Self {
        Self {
            draft: TextEdit::new(""),
            error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, el};
    use tempfile::TempDir;

    use super::*;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.clock_override = NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(14, 32, 0);
        s
    }

    fn in_window(s: &mut AppState, key: &str, f: impl FnOnce(&mut AppState, &mut Tx)) {
        let taken = std::mem::replace(s, state());
        let mut rt = Runtime::new(taken, |_, _| el(), (480.0, 220.0), Env::default());
        rt.set_window_key(Some(key));
        rt.update(f);
        *s = rt.state;
    }

    fn capture_key(s: &AppState) -> Option<String> {
        s.windows
            .registry
            .entries()
            .iter()
            .find(|e| e.content == WindowContent::QuickCapture)
            .map(|e| e.key.clone())
    }

    #[test]
    fn a_capture_goes_to_the_inbox_and_closes_the_window() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Welcome.md"), "# Welcome").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_quick_capture();
        s.open_quick_capture();
        let key = capture_key(&s).unwrap();
        assert_eq!(s.windows.registry.entries().len(), 1, "one capture window");

        s.capture.draft = TextEdit::new("  Pricing page says $49/seat  ");
        in_window(&mut s, &key, |s, tx| s.submit_capture(tx));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Inbox.md")).unwrap(),
            "# Inbox\n\n- 14:32 Pricing page says $49/seat\n"
        );
        assert!(capture_key(&s).is_none());
        assert!(s.capture.draft.text.is_empty());
        assert!(s.tree.model.contains("Inbox.md"));
    }

    #[test]
    fn a_capture_into_the_open_inbox_updates_its_tab() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Inbox.md"), "# Inbox\n").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(std::path::Path::new("Inbox.md"), None);
        s.open_quick_capture();
        let key = capture_key(&s).unwrap();
        s.capture.draft = TextEdit::new("idea");
        in_window(&mut s, &key, |s, tx| s.submit_capture(tx));
        let buf = s.active_buffer().unwrap();
        assert_eq!(buf.content, "# Inbox\n\n- 14:32 idea\n");
        assert_eq!(s.tab_views["Inbox.md"].edit.text, buf.content);
    }

    #[test]
    fn a_capture_waits_while_the_inbox_is_in_conflict_with_disk() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Inbox.md"), "# Inbox\n").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(std::path::Path::new("Inbox.md"), None);
        let idx = s.kernel.buffers.active_index.unwrap();
        s.kernel.buffers.buffers[idx].conflict_on_disk = true;
        s.open_quick_capture();
        let key = capture_key(&s).unwrap();
        s.capture.draft = TextEdit::new("idea");
        in_window(&mut s, &key, |s, tx| s.submit_capture(tx));
        assert_eq!(s.active_buffer().unwrap().content, "# Inbox\n");
        assert!(s.capture.error.as_deref().unwrap().contains("Inbox.md"));
        assert_eq!(s.capture.draft.text, "idea", "the draft is kept");
        assert!(capture_key(&s).is_some(), "the window stays open");
    }

    #[test]
    fn a_capture_reaches_a_window_on_the_inbox_at_once() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Inbox.md"), "# Inbox\n").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        let window = s
            .open_note_window(std::path::Path::new("Inbox.md"))
            .unwrap();
        s.open_quick_capture();
        let key = capture_key(&s).unwrap();
        s.capture.draft = TextEdit::new("idea");
        in_window(&mut s, &key, |s, tx| s.submit_capture(tx));
        // A key typed in the window before any poll keeps the capture.
        let edit = s.window_edit_mut(&window).unwrap();
        edit.text.push('!');
        s.on_window_editor_changed(&window);
        let idx = s.kernel.buffers.position_by_id("Inbox.md").unwrap();
        assert_eq!(
            s.kernel.buffers.buffers[idx].content,
            "# Inbox\n\n- 14:32 idea\n!"
        );
    }

    #[test]
    fn with_no_vault_open_the_last_one_is_used() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Welcome.md"), "# Welcome").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.close_vault();
        assert!(!s.has_vault());
        s.open_quick_capture();
        let key = capture_key(&s).unwrap();
        s.capture.draft = TextEdit::new("later");
        in_window(&mut s, &key, |s, tx| s.submit_capture(tx));
        assert!(s.has_vault());
        assert!(
            std::fs::read_to_string(dir.path().join("Inbox.md"))
                .unwrap()
                .contains("- 14:32 later")
        );

        // Never had a vault: the window says so and keeps the draft.
        let mut s = state();
        s.open_quick_capture();
        let key = capture_key(&s).unwrap();
        s.capture.draft = TextEdit::new("lost?");
        in_window(&mut s, &key, |s, tx| s.submit_capture(tx));
        assert!(s.capture.error.is_some());
        assert_eq!(s.capture.draft.text, "lost?");
        assert!(capture_key(&s).is_some());
    }
}
