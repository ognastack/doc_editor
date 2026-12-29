//! What each kind of extra window does, in one place.
//!
//! [`WindowContent`] is a window's identity, saved with the vault's session. Its pure facts
//! (title, scope, size, the note it follows) stay in [`crate::windows`], where every `match` is
//! exhaustive. What a window *does* in the app is here: one [`WindowKind`] table per kind, with
//! its view, the commands and keys it takes, how its per-window state keeps up with the open
//! windows, and what it does when vault files change on disk.
//!
//! The app goes through these tables rather than matching on the kind, so a new kind of window
//! is a variant in [`WindowContent`], a table here, and an arm in [`kind_of`]. Both matches are
//! exhaustive, so a kind can't be left half-wired.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;

use rune::{Cx, El, KeyEvent};

use crate::state::AppState;
use crate::theme::EditorTheme;
use crate::views::window as view;
use crate::windows::WindowContent;

/// Vault files that changed on disk (the watcher's batch).
pub struct DiskChanges<'a> {
    /// Notes whose text changed.
    pub notes: &'a [PathBuf],
    /// Other files (pictures, PDFs, drawings…) that changed.
    pub files: &'a [PathBuf],
    /// Files were added or removed: every preview is prepared again after this.
    pub tree_changed: bool,
}

/// What a kind of extra window does. One static per kind, listed in [`KINDS`].
pub struct WindowKind {
    pub name: &'static str,
    /// The window's content, under the shared window chrome.
    pub view: fn(&AppState, &mut Cx<AppState>, &str, &WindowContent, &EditorTheme) -> El,
    /// Commands run while the window is focused. Returns whether it took the command; those it
    /// doesn't take run as app commands.
    pub command: Option<fn(&mut AppState, &str, &str) -> bool>,
    /// Keys the window takes before the app's shortcuts (while no app overlay is open).
    pub key: Option<fn(&mut AppState, &str, &KeyEvent) -> bool>,
    /// Bring the kind's state up to date with the open windows: make it for new (and
    /// restored) windows, follow renames, drop it for closed ones. Runs on every poll, in
    /// [`KINDS`] order, whether or not a window of the kind is open. Returns whether anything
    /// shown changed.
    pub sync: Option<fn(&mut AppState) -> bool>,
    /// Work done in the window's own poll, so the wakes it asks for reach that window (the
    /// vault graph's layout). Returns whether it changed anything shown.
    pub poll: Option<fn(&mut AppState, &mut rune::Tx) -> bool>,
    /// Vault files changed on disk.
    pub files_changed: Option<fn(&mut AppState, &DiskChanges)>,
    /// What happens when the window's file leaves the vault outside the app. Only kinds that
    /// show a file that isn't a note: the watcher reports notes' removals itself.
    pub file_left: FileLeft,
}

/// What a window does when its file leaves the vault outside the app.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileLeft {
    /// Nothing here (not a file's window, or one the watcher closes).
    Stays,
    /// It closes.
    Closes,
    /// It closes and the status bar says why (the window may hold unsaved work).
    ClosesAndSays,
}

/// Every kind, in the order their `sync` runs: diagram windows before editor windows, so a
/// closed diagram window's last edits reach its note's buffer before that buffer is closed.
pub static KINDS: &[&WindowKind] = &[
    &DIAGRAM,
    &DRAWING,
    &NOTE,
    &FILE,
    &PLUGIN,
    &CAPTURE,
    &GRAPH,
    &ACTIVITY,
    &REVIEW,
    &APPEARANCE,
    &CUSTOMIZE,
    &PROBE,
];

/// The kind of window showing `content`.
pub fn kind_of(content: &WindowContent) -> &'static WindowKind {
    match content {
        WindowContent::NoteViewer { .. } => &NOTE,
        WindowContent::PluginSlot { .. } => &PLUGIN,
        WindowContent::QuickCapture => &CAPTURE,
        WindowContent::FileViewer { .. } => &FILE,
        WindowContent::VaultGraph => &GRAPH,
        WindowContent::AgentActivity => &ACTIVITY,
        WindowContent::AgentReview => &REVIEW,
        WindowContent::Appearance => &APPEARANCE,
        WindowContent::Customize => &CUSTOMIZE,
        WindowContent::Diagram { .. } => &DIAGRAM,
        WindowContent::Drawing { .. } => &DRAWING,
        WindowContent::Probe { .. } => &PROBE,
    }
}

/// A note in its own window: edited (Editor, Split, Preview), or read from disk while it has
/// no buffer.
pub static NOTE: WindowKind = WindowKind {
    name: "note",
    view: view::note_content,
    command: Some(|s, key, id| s.note_window_command(key, id)),
    key: None,
    // Both run: editor windows, then the disk copies of notes shown without a buffer.
    sync: Some(|s| s.sync_window_editors() | s.sync_viewer_docs()),
    files_changed: Some(|s, c| s.reload_viewer_docs(c.notes, !c.tree_changed)),
    poll: None,
    file_left: FileLeft::Stays,
};

/// A live editor for one Mermaid block of a note.
pub static DIAGRAM: WindowKind = WindowKind {
    name: "diagram",
    view: view::diagram_content,
    command: Some(|s, key, id| s.diagram_window_command(key, id)),
    key: None,
    sync: Some(AppState::sync_diagram_windows),
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// A drawing on its canvas.
pub static DRAWING: WindowKind = WindowKind {
    name: "drawing",
    view: view::drawing_content,
    command: Some(|s, key, id| s.drawing_window_command(key, id)),
    key: Some(|s, key, ev| s.drawing_window_key(key, ev)),
    sync: Some(AppState::sync_drawing_windows),
    files_changed: Some(|s, c| s.reload_changed_drawings(c.files)),
    poll: None,
    file_left: FileLeft::ClosesAndSays,
};

/// A vault file that isn't a note, read-only.
pub static FILE: WindowKind = WindowKind {
    name: "file",
    view: view::file_content,
    command: None,
    key: None,
    sync: Some(AppState::sync_file_views),
    files_changed: Some(|s, c| s.reload_changed_files(c.files)),
    poll: None,
    file_left: FileLeft::Closes,
};

/// A plugin's window slot. Its windows are kept in step with the plugins when they change
/// (`sync_plugin_windows`), not on every poll.
pub static PLUGIN: WindowKind = WindowKind {
    name: "plugin",
    view: view::plugin_content,
    command: None,
    key: None,
    sync: None,
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// The quick-capture window.
pub static CAPTURE: WindowKind = WindowKind {
    name: "capture",
    view: view::capture_content,
    command: None,
    key: None,
    sync: None,
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// The whole vault's graph.
pub static GRAPH: WindowKind = WindowKind {
    name: "graph",
    view: view::graph_content,
    command: None,
    key: None,
    sync: None,
    files_changed: None,
    poll: Some(|s, tx| s.poll_graph_in(crate::state::graph::GraphWhich::Vault, tx)),
    file_left: FileLeft::Stays,
};

/// The open vault's agent activity log.
pub static ACTIVITY: WindowKind = WindowKind {
    name: "activity",
    view: view::activity_content,
    command: None,
    key: None,
    sync: Some(AppState::sync_activity_window),
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// The agents' changes, to review part by part.
pub static REVIEW: WindowKind = WindowKind {
    name: "review",
    view: view::review_content,
    command: None,
    key: Some(AppState::review_window_key),
    sync: Some(AppState::sync_review_window),
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// The Appearance settings.
pub static APPEARANCE: WindowKind = WindowKind {
    name: "appearance",
    view: view::appearance_content,
    command: None,
    key: None,
    sync: None,
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// The Customize editor: its edits are written once they pause, and when it closes.
pub static CUSTOMIZE: WindowKind = WindowKind {
    name: "customize",
    view: view::customize_content,
    command: None,
    key: Some(AppState::customize_window_key),
    sync: Some(AppState::sync_customize),
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// The window machinery's test kind.
pub static PROBE: WindowKind = WindowKind {
    name: "probe",
    view: view::probe_content,
    command: None,
    key: None,
    sync: None,
    files_changed: None,
    poll: None,
    file_left: FileLeft::Stays,
};

/// State kept for each open window of a kind, by window key.
pub struct WindowStates<T>(HashMap<String, T>);

impl<T> Default for WindowStates<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> Deref for WindowStates<T> {
    type Target = HashMap<String, T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for WindowStates<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> WindowStates<T> {
    /// Take out the state of windows that are no longer open (`open` lists the open windows'
    /// keys), sorted by key. A kind whose state must be saved first (diagram drafts) saves it
    /// before calling this.
    pub fn take_closed<'a>(&mut self, open: impl IntoIterator<Item = &'a str>) -> Vec<(String, T)> {
        let open: Vec<&str> = open.into_iter().collect();
        let mut closed: Vec<String> = self
            .0
            .keys()
            .filter(|k| !open.contains(&k.as_str()))
            .cloned()
            .collect();
        closed.sort();
        closed
            .into_iter()
            .filter_map(|k| self.0.remove(&k).map(|v| (k, v)))
            .collect()
    }
}

impl AppState {
    /// Every kind's [`WindowKind::sync`], after closing windows whose files left the vault.
    /// Returns whether anything shown changed.
    pub fn sync_window_kinds(&mut self) -> bool {
        let mut changed = self.close_windows_whose_files_left();
        for kind in KINDS {
            if let Some(sync) = kind.sync {
                changed |= sync(self);
            }
        }
        changed
    }

    /// Tell every kind that vault files changed on disk.
    pub(crate) fn window_files_changed(&mut self, changes: &DiskChanges) {
        for kind in KINDS {
            if let Some(f) = kind.files_changed {
                f(self, changes);
            }
        }
    }

    /// The poll of the window `tx` is drawing, for kinds that have one.
    pub(crate) fn window_kind_poll(&mut self, tx: &mut rune::Tx) -> bool {
        let key = crate::state::tx_window(tx).to_owned();
        let Some(entry) = self.windows.registry.get(&key) else {
            return false;
        };
        match kind_of(&entry.content).poll {
            Some(f) => f(self, tx),
            None => false,
        }
    }

    /// Run `command_id` in window `key` if its kind takes it.
    pub(crate) fn window_kind_command(&mut self, key: &str, command_id: &str) -> bool {
        let Some(entry) = self.windows.registry.get(key) else {
            return false;
        };
        match kind_of(&entry.content).command {
            Some(f) => f(self, key, command_id),
            None => false,
        }
    }

    /// Give `ev` to window `key` if its kind takes keys. Returns whether it took it.
    pub(crate) fn window_kind_key(&mut self, key: &str, ev: &KeyEvent) -> bool {
        let Some(entry) = self.windows.registry.get(key) else {
            return false;
        };
        match kind_of(&entry.content).key {
            Some(f) => f(self, key, ev),
            None => false,
        }
    }

    /// Note the vault's file list a newly opened window starts from: its file is checked when
    /// the list next changes. (Windows not opened through here, like restored ones, are
    /// stamped by their first check.)
    pub(crate) fn stamp_window_files(&mut self, key: &str) {
        let shows_file = self
            .windows
            .registry
            .get(key)
            .is_some_and(|e| kind_of(&e.content).file_left != FileLeft::Stays);
        if shows_file {
            let rev = self.kernel.vault_files_rev;
            self.windows
                .files_seen
                .entry(key.to_string())
                .or_insert(rev);
        }
    }

    /// Close windows whose file left the vault outside the app (deleted, or moved where the
    /// app didn't follow it), for kinds whose [`WindowKind::file_left`] says so. The app's own
    /// renames and deletes have already moved or closed them. Each window is checked when the
    /// vault's file list changes after it opened (a window opened on a missing file shows why
    /// it can't be read until then), and a file the store still finds is never taken for gone,
    /// even if the list is behind.
    fn close_windows_whose_files_left(&mut self) -> bool {
        let rev = self.kernel.vault_files_rev;
        let mut seen = std::mem::take(&mut self.windows.files_seen);
        let mut gone: Vec<(PathBuf, FileLeft)> = Vec::new();
        for e in self.windows.registry.entries() {
            let left = kind_of(&e.content).file_left;
            let Some(path) = e.content.note().filter(|_| left != FileLeft::Stays) else {
                continue;
            };
            let checked = seen.insert(e.key.clone(), rev);
            if checked.is_none_or(|was| was == rev) {
                continue;
            }
            let listed = self.kernel.attachment_files.iter().any(|f| f == path);
            let found = (self.kernel.store.as_ref()).is_some_and(|s| s.file_info(path).is_some());
            if !listed && !found {
                gone.push((path.to_path_buf(), left));
            }
        }
        self.windows.files_seen = seen;
        gone.sort_by(|a, b| a.0.cmp(&b.0));
        gone.dedup_by(|a, b| a.0 == b.0);
        let changed = !gone.is_empty();
        for (path, left) in gone {
            if left == FileLeft::ClosesAndSays {
                self.set_status(format!(
                    "{} was moved or deleted outside the app, so its window closed",
                    path.display()
                ));
            }
            self.notify_windows(crate::windows::WindowEvent::Removed { path });
        }
        let open = &self.windows.registry;
        self.windows.files_seen.retain(|k, _| open.get(k).is_some());
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new kind of content doesn't compile here until it has a sample in [`samples`].
    #[allow(dead_code)]
    fn has_a_sample(c: &WindowContent) {
        match c {
            WindowContent::NoteViewer { .. }
            | WindowContent::PluginSlot { .. }
            | WindowContent::QuickCapture
            | WindowContent::FileViewer { .. }
            | WindowContent::VaultGraph
            | WindowContent::AgentActivity
            | WindowContent::AgentReview
            | WindowContent::Appearance
            | WindowContent::Customize
            | WindowContent::Diagram { .. }
            | WindowContent::Drawing { .. }
            | WindowContent::Probe { .. } => {}
        }
    }

    /// One sample of every kind of content.
    fn samples() -> Vec<WindowContent> {
        vec![
            WindowContent::NoteViewer {
                note: "a.md".into(),
            },
            WindowContent::PluginSlot {
                plugin_id: "p".into(),
                slot_id: "s".into(),
            },
            WindowContent::QuickCapture,
            WindowContent::FileViewer {
                path: "a.png".into(),
            },
            WindowContent::VaultGraph,
            WindowContent::AgentActivity,
            WindowContent::AgentReview,
            WindowContent::Appearance,
            WindowContent::Customize,
            WindowContent::Diagram {
                note: "a.md".into(),
                index: 0,
            },
            WindowContent::Drawing {
                file: "Drawings/a.svg".into(),
            },
            WindowContent::Probe {
                label: "p".into(),
                note: None,
            },
        ]
    }

    #[test]
    fn every_kind_is_listed_once_and_named_uniquely() {
        for content in samples() {
            let kind = kind_of(&content);
            let listed = KINDS.iter().filter(|k| std::ptr::eq(**k, kind)).count();
            assert_eq!(listed, 1, "{} is in KINDS once", kind.name);
        }
        let mut names: Vec<&str> = KINDS.iter().map(|k| k.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), KINDS.len());
        assert_eq!(KINDS.len(), samples().len(), "no kind without content");
    }

    /// The order `sync` runs in matters in one place: a closed diagram window's last edits
    /// reach its note's buffer before the editor windows' sync closes that buffer.
    #[test]
    fn diagram_windows_sync_before_editor_windows() {
        let at = |k: &WindowKind| KINDS.iter().position(|x| std::ptr::eq(*x, k)).unwrap();
        assert!(at(&DIAGRAM) < at(&NOTE));
    }

    /// A window opened on a file that's already missing shows why until the file list next
    /// changes; then it closes, saying so only for kinds that may hold unsaved work. Files
    /// the vault doesn't show (hidden folders, outside the vault) count as gone even if they
    /// exist.
    #[test]
    fn file_windows_close_when_the_list_next_changes_without_their_file() {
        let root = tempfile::TempDir::new().unwrap();
        let vault = root.path().join("vault");
        std::fs::create_dir_all(vault.join(".hid")).unwrap();
        std::fs::write(vault.join(".hid/p.png"), b"x").unwrap();
        std::fs::write(root.path().join("out.png"), b"x").unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(vault.clone());
        let open = |s: &mut AppState, content| s.open_window(content);
        let keys = [
            open(
                &mut s,
                WindowContent::FileViewer {
                    path: "gone.png".into(),
                },
            ),
            open(
                &mut s,
                WindowContent::Drawing {
                    file: "Drawings/gone.svg".into(),
                },
            ),
            open(
                &mut s,
                WindowContent::FileViewer {
                    path: ".hid/p.png".into(),
                },
            ),
            open(
                &mut s,
                WindowContent::FileViewer {
                    path: "../out.png".into(),
                },
            ),
        ];
        s.poll();
        assert!(
            keys.iter().all(|k| s.windows.registry.get(k).is_some()),
            "kept until the list changes"
        );
        assert_eq!(
            s.windows.drawing_pads.len(),
            1,
            "the drawing window shows why it can't be read"
        );

        s.kernel.vault_files_rev += 1; // the list changed (another file came or went)
        s.poll();
        assert!(s.windows.registry.entries().is_empty(), "all closed");
        assert!(s.windows.drawing_pads.is_empty());
        assert!(
            s.windows.files_seen.is_empty(),
            "closed windows are forgotten"
        );
        let status = s
            .status_message
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        assert!(status.contains("Drawings/gone.svg"), "{status}");
    }

    fn open_kinds(s: &mut AppState, dir: &str) -> Vec<String> {
        let mut keys = vec![
            s.open_window(WindowContent::NoteViewer {
                note: format!("{dir}/Plan.md").into(),
            }),
            s.open_window(WindowContent::Diagram {
                note: format!("{dir}/Plan.md").into(),
                index: 0,
            }),
            s.open_window(WindowContent::FileViewer {
                path: format!("{dir}/pic.svg").into(),
            }),
        ];
        keys.extend(s.open_drawing_window(std::path::Path::new(&format!("{dir}/sketch.svg"))));
        s.sync_window_kinds();
        keys
    }

    /// Every kind that follows a vault file, through the app's own rename, a deletion outside
    /// the app and a vault switch: windows follow or close, and their state goes with them.
    #[test]
    fn every_file_kind_follows_renames_and_closes_with_its_file_or_vault() {
        use std::path::Path;
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "Notes/Plan.md",
            "# Plan\n\n```mermaid\nflowchart LR\n  A --> B\n```\n",
        );
        write(
            "Notes/pic.svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#,
        );
        write(
            "Notes/sketch.svg",
            &doc_markdown::drawing::to_svg(&doc_markdown::drawing::Drawing::default()),
        );
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        let keys = open_kinds(&mut s, "Notes");
        assert_eq!(keys.len(), 4, "every kind opened");
        assert_eq!(s.windows.editors.len(), 1);
        assert_eq!(s.windows.diagram_drafts.len(), 1);
        assert_eq!(s.windows.drawing_pads.len(), 1);
        assert!(s.files.views.contains_key(Path::new("Notes/pic.svg")));

        // Renamed in the app: every window follows, and so does its state.
        s.commit_tree_rename("Notes", "Work");
        s.sync_window_kinds();
        for key in &keys {
            let note = s.windows.registry.get(key).unwrap().content.note().unwrap();
            assert!(note.starts_with("Work"), "{key} follows: {note:?}");
        }
        assert!(
            s.windows
                .editors
                .values()
                .all(|w| w.note == Path::new("Work/Plan.md"))
        );
        assert!(
            s.windows
                .drawing_pads
                .values()
                .all(|p| p.file == Path::new("Work/sketch.svg"))
        );
        assert!(s.files.views.contains_key(Path::new("Work/pic.svg")));
        assert!(!s.files.views.contains_key(Path::new("Notes/pic.svg")));

        // Deleted outside the app: the windows of files that aren't notes close, with their
        // state. (A note's removal comes from the disk watcher.)
        std::fs::remove_file(dir.path().join("Work/pic.svg")).unwrap();
        std::fs::remove_file(dir.path().join("Work/sketch.svg")).unwrap();
        s.kernel.refresh_file_list().unwrap();
        s.sync_window_kinds();
        let kinds: Vec<&str> = s
            .windows
            .registry
            .entries()
            .iter()
            .map(|e| kind_of(&e.content).name)
            .collect();
        assert_eq!(kinds, ["note", "diagram"]);
        assert!(s.windows.drawing_pads.is_empty());
        assert!(!s.files.views.contains_key(Path::new("Work/pic.svg")));
        assert!(
            s.status_message
                .as_ref()
                .is_some_and(|(m, _)| m.contains("outside the app"))
        );

        // A file the list hasn't caught up with yet isn't taken for gone.
        write(
            "Work/late.svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#,
        );
        let late = s.open_window(WindowContent::FileViewer {
            path: "Work/late.svg".into(),
        });
        s.sync_window_kinds();
        s.kernel.vault_files_rev += 1;
        s.sync_window_kinds();
        assert!(
            s.windows.registry.get(&late).is_some(),
            "still on disk: kept"
        );

        // Another vault: every vault window closes, and every kind lets its state go.
        let other = tempfile::TempDir::new().unwrap();
        s.open_vault_path(other.path().to_path_buf());
        s.sync_window_kinds();
        assert!(s.windows.registry.entries().is_empty());
        assert!(s.windows.editors.is_empty());
        assert!(s.windows.diagram_drafts.is_empty());
        assert!(s.windows.drawing_pads.is_empty());
        assert!(s.files.views.is_empty());
    }

    /// Sessions saved before window kinds still open: every kind's saved form is unchanged.
    #[test]
    fn saved_windows_keep_their_form() {
        let expected = [
            r#"{"kind":"note_viewer","note":"a.md"}"#,
            r#"{"kind":"plugin_slot","plugin_id":"p","slot_id":"s"}"#,
            r#"{"kind":"quick_capture"}"#,
            r#"{"kind":"file_viewer","path":"a.png"}"#,
            r#"{"kind":"vault_graph"}"#,
            r#"{"kind":"agent_activity"}"#,
            r#"{"kind":"agent_review"}"#,
            r#"{"kind":"appearance"}"#,
            r#"{"kind":"customize"}"#,
            r#"{"kind":"diagram","note":"a.md","index":0}"#,
            r#"{"kind":"drawing","file":"Drawings/a.svg"}"#,
            r#"{"kind":"probe","label":"p","note":null}"#,
        ];
        for (content, json) in samples().iter().zip(expected) {
            assert_eq!(serde_json::to_string(content).unwrap(), json);
            let back: WindowContent = serde_json::from_str(json).unwrap();
            assert_eq!(&back, content);
        }
    }

    #[test]
    fn the_closed_windows_state_is_taken_out() {
        let mut states: WindowStates<u32> = WindowStates::default();
        states.insert("win-1".into(), 1);
        states.insert("win-2".into(), 2);
        states.insert("win-3".into(), 3);
        let closed = states.take_closed(["win-2"]);
        assert_eq!(closed, vec![("win-1".into(), 1), ("win-3".into(), 3)]);
        assert_eq!(states.len(), 1);
    }
}
