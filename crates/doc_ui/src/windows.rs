//! Generic multi-window model (Layer 5).
//!
//! Every native window is an entry in a [`WindowRegistry`]: the main window is
//! [`MAIN_WINDOW`], and each extra window has a generated key and a [`WindowContent`] that says
//! what it shows. Rune views are plain `fn` pointers, so all extra windows share one view
//! (`views::window::secondary_window_view`) that looks its entry up by `Cx::window_key` and
//! draws the content registered there. Handlers find their window the same way through
//! `Tx::window_key`.
//!
//! Adding a kind of window means adding a [`WindowContent`] variant and answering, per
//! variant: its title, its scope, when two windows show the same thing, how it reacts to
//! [`WindowEvent`]s, and (in `views::window`) how it draws and handles keys. Everything else
//! (opening, focusing, closing, title sync, saving and restoring with the vault, the Window
//! menu) is shared.
//!
//! This module is pure data: it never talks to Rune's windowing, so it can be tested alone.
//! `state::windows` drives the native windows from it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Key of the main window (Rune's default for `App::run`).
pub const MAIN_WINDOW: &str = "main";

/// Prefix of generated extra-window keys (`win-1`, `win-2`, …).
const WINDOW_KEY_PREFIX: &str = "win-";

/// What an extra window shows.
///
/// Serialized into the vault session (as opaque JSON, so `doc_storage` stays unaware of it)
/// for windows whose [`WindowScope`] is [`WindowScope::Vault`]; unknown variants from newer
/// versions are skipped on load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WindowContent {
    /// A note's rendered preview in its own window. It follows the note's open tab while you
    /// edit, follows renames, and closes when the note goes to the Trash.
    NoteViewer { note: PathBuf },
    /// A plugin's `window` slot (`SlotLocation::Window`), drawn from the UI tree the plugin
    /// renders for it. It closes when the plugin stops providing the slot (disabled,
    /// removed, reloaded without it, or its vault loses trust).
    PluginSlot { plugin_id: String, slot_id: String },
    /// The quick-capture window: a draft that goes to the inbox (or today's note). It belongs
    /// to the app, not a vault, so it is never saved with a session.
    QuickCapture,
    /// A vault file that isn't a note (an image, a PDF, a table…), read-only. It follows
    /// renames and closes when the file goes to the Trash.
    FileViewer { path: PathBuf },
    /// The whole vault's connection graph: every note and what it links to.
    VaultGraph,
    /// The open vault's agent activity log: what agents changed, and what was refused.
    AgentActivity,
    /// The agents' changes to review part by part (and, when the vault asks before each
    /// change, the changes waiting for the user).
    AgentReview,
    /// The Appearance settings: themes, mode, density, corners, accent, fonts, style
    /// snippets and what's wrong with the theme files. It belongs to the app.
    Appearance,
    /// The Customize editor: every value of the theme in use (or a style snippet), with where
    /// it comes from, edited in place. It belongs to the app.
    Customize,
    /// A live editor for the `index`th Mermaid block of `note`: its source beside the drawn
    /// diagram, written back into the note. It follows renames, and closes when the note goes
    /// to the Trash.
    Diagram { note: PathBuf, index: usize },
    /// A drawing (an SVG the drawing tool made) on its canvas. It follows renames, and closes
    /// when the file goes to the Trash.
    Drawing { file: PathBuf },
    /// A minimal content kind that exercises the window machinery (tests and the
    /// `window-probe` headless scene). It optionally follows a note: renames retitle it and
    /// moving the note to the Trash closes it, as real note-based windows will.
    #[doc(hidden)]
    Probe {
        label: String,
        #[serde(default)]
        note: Option<PathBuf>,
    },
}

/// Who a window belongs to, which decides when it closes on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowScope {
    /// Lives with the open vault: closed when the vault is switched or closed, saved with the
    /// vault's session and reopened with it.
    Vault,
    /// Lives with the app, whatever vault is open.
    App,
}

/// Something that happened which windows may need to follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowEvent {
    /// A note or folder moved from `from` to `to` (vault-relative paths). A folder rename
    /// moves every note under it.
    Renamed { from: PathBuf, to: PathBuf },
    /// A note or folder was moved to the Trash or vanished from disk (vault-relative).
    Removed { path: PathBuf },
}

/// What a window does about a [`WindowEvent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowReaction {
    Keep,
    /// Show this content instead (for example the note's new path).
    Replace(WindowContent),
    Close,
}

impl WindowContent {
    /// The native window title. `slot_title` is the title a plugin gave a
    /// [`WindowContent::PluginSlot`] window's slot (the slot id is used without it).
    pub fn title(&self, vault_name: Option<&str>, slot_title: Option<&str>) -> String {
        let base = match self {
            WindowContent::NoteViewer { note } => doc_storage::note_title(note),
            WindowContent::PluginSlot { slot_id, .. } => slot_title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(slot_id)
                .to_owned(),
            WindowContent::Probe { label, note } => match note {
                Some(note) => format!("{label}: {}", doc_storage::note_title(note)),
                None => label.clone(),
            },
            WindowContent::QuickCapture => "Quick Capture".to_owned(),
            WindowContent::FileViewer { path } => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            WindowContent::VaultGraph => "Graph".to_owned(),
            WindowContent::AgentActivity => "Agent Activity".to_owned(),
            WindowContent::AgentReview => "Review Agent Changes".to_owned(),
            WindowContent::Appearance => "Appearance".to_owned(),
            WindowContent::Customize => "Customize Theme".to_owned(),
            WindowContent::Diagram { note, .. } => {
                format!("Diagram in {}", doc_storage::note_title(note))
            }
            WindowContent::Drawing { file } => format!(
                "Drawing: {}",
                file.file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| file.display().to_string())
            ),
        };
        match vault_name {
            Some(vault) if self.scope() == WindowScope::Vault => format!("{base} — {vault}"),
            _ => base,
        }
    }

    /// The vault note this window follows, if any. A window whose note is gone is not
    /// reopened with the vault.
    pub fn note(&self) -> Option<&Path> {
        match self {
            WindowContent::NoteViewer { note } => Some(note),
            WindowContent::Diagram { note, .. } => Some(note),
            WindowContent::FileViewer { path } => Some(path),
            WindowContent::Drawing { file } => Some(file),
            WindowContent::Probe { note, .. } => note.as_deref(),
            WindowContent::PluginSlot { .. }
            | WindowContent::QuickCapture
            | WindowContent::VaultGraph
            | WindowContent::AgentActivity
            | WindowContent::AgentReview
            | WindowContent::Appearance
            | WindowContent::Customize => None,
        }
    }

    pub fn scope(&self) -> WindowScope {
        match self {
            // Plugins (and which ones are trusted) depend on the vault.
            WindowContent::NoteViewer { .. }
            | WindowContent::Diagram { .. }
            | WindowContent::Drawing { .. }
            | WindowContent::FileViewer { .. }
            | WindowContent::Probe { .. }
            | WindowContent::PluginSlot { .. }
            | WindowContent::VaultGraph
            | WindowContent::AgentActivity
            | WindowContent::AgentReview => WindowScope::Vault,
            WindowContent::QuickCapture | WindowContent::Appearance | WindowContent::Customize => {
                WindowScope::App
            }
        }
    }

    /// Initial logical size of a new window showing this content.
    pub fn default_size(&self) -> (f32, f32) {
        match self {
            WindowContent::NoteViewer { .. } => (1100.0, 780.0),
            WindowContent::PluginSlot { .. } => (440.0, 560.0),
            // Room for the largest overlay (the plugin manager, 640×520) at full size.
            WindowContent::Probe { .. } => (720.0, 580.0),
            WindowContent::QuickCapture => (480.0, 240.0),
            WindowContent::FileViewer { .. } => (860.0, 720.0),
            WindowContent::VaultGraph => (1040.0, 760.0),
            WindowContent::AgentActivity => (760.0, 640.0),
            WindowContent::AgentReview => (1040.0, 720.0),
            WindowContent::Appearance => (920.0, 780.0),
            WindowContent::Customize => (1320.0, 840.0),
            WindowContent::Diagram { .. } => (1100.0, 720.0),
            WindowContent::Drawing { .. } => (1080.0, 780.0),
        }
    }

    /// Whether a window showing `self` already shows `other`, so opening `other` should
    /// focus that window rather than open a second one.
    pub fn shows_same_as(&self, other: &WindowContent) -> bool {
        self == other
    }

    /// How a window showing this content follows `event`.
    pub fn react(&self, event: &WindowEvent) -> WindowReaction {
        let Some(note) = self.note() else {
            return WindowReaction::Keep;
        };
        match event {
            WindowEvent::Renamed { from, to } => match moved_path(note, from, to) {
                Some(moved) => WindowReaction::Replace(self.with_note(moved)),
                None => WindowReaction::Keep,
            },
            WindowEvent::Removed { path } if note.starts_with(path) => WindowReaction::Close,
            WindowEvent::Removed { .. } => WindowReaction::Keep,
        }
    }

    /// The same content following `note` instead (a rename, or a viewer following a link).
    pub fn with_note(&self, note: PathBuf) -> WindowContent {
        match self {
            WindowContent::NoteViewer { .. } => WindowContent::NoteViewer { note },
            WindowContent::Diagram { index, .. } => WindowContent::Diagram {
                note,
                index: *index,
            },
            WindowContent::FileViewer { .. } => WindowContent::FileViewer { path: note },
            WindowContent::Drawing { .. } => WindowContent::Drawing { file: note },
            WindowContent::Probe { label, .. } => WindowContent::Probe {
                label: label.clone(),
                note: Some(note),
            },
            // Follows no note; `react` never asks for this.
            WindowContent::PluginSlot { .. }
            | WindowContent::QuickCapture
            | WindowContent::VaultGraph
            | WindowContent::AgentActivity
            | WindowContent::AgentReview
            | WindowContent::Appearance
            | WindowContent::Customize => self.clone(),
        }
    }
}

/// Where `path` ends up when `from` (a note or folder) moves to `to`, if it is affected.
pub fn moved_path(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

/// A window's place on the desktop, saved with the vault session so it reopens there
/// (a serializable copy of `rune::WindowPlacement`, which is not serde).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedPlacement {
    pub position: (i32, i32),
    pub content_position: (i32, i32),
    pub content_size: (u32, u32),
    pub scale: f64,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub full_screen: bool,
    /// The normal frame of a maximized or minimized window, where the system records one
    /// (Windows). Rune reopens a window at this frame before `position`/`content_size`, so
    /// dropping it would reopen a window that was minimized at its minimized frame.
    #[serde(default)]
    pub restore: Option<((i32, i32), (u32, u32))>,
    #[serde(default)]
    pub display: Option<((i32, i32), (u32, u32))>,
    #[serde(default)]
    pub work_area: Option<((i32, i32), (u32, u32))>,
}

impl From<rune::WindowPlacement> for SavedPlacement {
    fn from(p: rune::WindowPlacement) -> Self {
        Self {
            position: p.position,
            content_position: p.content_position,
            content_size: p.content_size,
            scale: p.scale,
            maximized: p.maximized,
            full_screen: p.full_screen,
            restore: p.restore,
            display: p.display,
            work_area: p.work_area,
        }
    }
}

impl From<SavedPlacement> for rune::WindowPlacement {
    fn from(p: SavedPlacement) -> Self {
        rune::WindowPlacement {
            position: p.position,
            content_position: p.content_position,
            content_size: p.content_size,
            scale: p.scale,
            maximized: p.maximized,
            // A window is never reopened minimized.
            minimized: false,
            full_screen: p.full_screen,
            restore: p.restore,
            display: p.display,
            work_area: p.work_area,
        }
    }
}

/// A window as saved in the vault session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub content: WindowContent,
    #[serde(default)]
    pub placement: Option<SavedPlacement>,
}

/// An extra window the app has asked for or that is open.
#[derive(Clone)]
pub struct WindowEntry {
    pub key: String,
    pub content: WindowContent,
    /// Last known place on the desktop.
    pub placement: Option<SavedPlacement>,
    /// Rune's handle once the open request was sent (`None` while queued).
    pub handle: Option<rune::WindowHandle>,
    /// The title last sent to the native window, to send it only when it changes.
    pub shown_title: Option<String>,
    /// Open without taking focus (windows restored with a vault stay behind the main window).
    pub open_inactive: bool,
}

/// A change to native windows that needs a `Tx`, queued until the next poll in a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowRequest {
    Open(String),
    Focus(String),
}

/// All extra windows, which window has focus, and window changes waiting for a `Tx`.
#[derive(Default)]
pub struct WindowRegistry {
    entries: Vec<WindowEntry>,
    focused: Option<String>,
    next_id: u64,
    requests: Vec<WindowRequest>,
}

impl WindowRegistry {
    /// The window with keyboard focus; the main window when none has reported focus.
    pub fn focused(&self) -> &str {
        self.focused.as_deref().unwrap_or(MAIN_WINDOW)
    }

    /// Record a window gaining or losing focus. Returns whether the focused window changed.
    ///
    /// The last window to gain focus stays the focused one while the app is in the background
    /// (a blur alone changes nothing), so switching to another app and back keeps overlays
    /// where they were. Focus reported by a window the registry no longer knows (one that
    /// is closing) is ignored, so overlays always have a window to draw in.
    pub fn set_focus(&mut self, key: &str, focused: bool) -> bool {
        if !focused || (key != MAIN_WINDOW && self.get(key).is_none()) {
            return false;
        }
        let before = self.focused().to_owned();
        self.focused = (key != MAIN_WINDOW).then(|| key.to_owned());
        before != self.focused()
    }

    pub fn entries(&self) -> &[WindowEntry] {
        &self.entries
    }

    pub fn get(&self, key: &str) -> Option<&WindowEntry> {
        self.entries.iter().find(|e| e.key == key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut WindowEntry> {
        self.entries.iter_mut().find(|e| e.key == key)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Ask for a window showing `content`: focuses one that already shows it, otherwise
    /// registers a new one. Returns its key; the native side happens at the next
    /// [`Self::take_requests`].
    pub fn open(&mut self, content: WindowContent, placement: Option<SavedPlacement>) -> String {
        if let Some(existing) = self
            .entries
            .iter()
            .find(|e| e.content.shows_same_as(&content))
        {
            let key = existing.key.clone();
            self.requests.push(WindowRequest::Focus(key.clone()));
            return key;
        }
        self.next_id += 1;
        let key = format!("{WINDOW_KEY_PREFIX}{}", self.next_id);
        self.entries.push(WindowEntry {
            key: key.clone(),
            content,
            placement,
            handle: None,
            shown_title: None,
            open_inactive: false,
        });
        self.requests.push(WindowRequest::Open(key.clone()));
        key
    }

    /// Reopen a saved window without taking focus. Returns `None`, and changes nothing,
    /// if a window already shows the same thing (a session saved with a duplicate).
    pub fn restore_inactive(
        &mut self,
        content: WindowContent,
        placement: Option<SavedPlacement>,
    ) -> Option<String> {
        if self
            .entries
            .iter()
            .any(|e| e.content.shows_same_as(&content))
        {
            return None;
        }
        let key = self.open(content, placement);
        if let Some(entry) = self.get_mut(&key) {
            entry.open_inactive = true;
        }
        Some(key)
    }

    /// Forget a window (closed by the user or the app). Returns its entry so the caller can
    /// close the native window if it is still open.
    pub fn remove(&mut self, key: &str) -> Option<WindowEntry> {
        let idx = self.entries.iter().position(|e| e.key == key)?;
        self.requests.retain(|r| match r {
            WindowRequest::Open(k) | WindowRequest::Focus(k) => k != key,
        });
        if self.focused.as_deref() == Some(key) {
            self.focused = None;
        }
        Some(self.entries.remove(idx))
    }

    /// Whether `key` is the window with focus.
    pub fn is_focused(&self, key: &str) -> bool {
        self.focused() == key
    }

    /// Remove every window of `scope`, returning them.
    pub fn remove_scope(&mut self, scope: WindowScope) -> Vec<WindowEntry> {
        let keys: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.content.scope() == scope)
            .map(|e| e.key.clone())
            .collect();
        keys.iter().filter_map(|k| self.remove(k)).collect()
    }

    /// Apply `event` to every window. Returns the windows that must close (already removed).
    pub fn apply_event(&mut self, event: &WindowEvent) -> Vec<WindowEntry> {
        let mut closing = Vec::new();
        for entry in &mut self.entries {
            match entry.content.react(event) {
                WindowReaction::Keep => {}
                WindowReaction::Replace(content) => entry.content = content,
                WindowReaction::Close => closing.push(entry.key.clone()),
            }
        }
        closing.iter().filter_map(|k| self.remove(k)).collect()
    }

    /// Native changes waiting for a `Tx`, oldest first.
    pub fn take_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.requests)
    }

    /// The vault-scoped windows to save with the vault session.
    pub fn saved_vault_windows(&self) -> Vec<SavedWindow> {
        self.entries
            .iter()
            .filter(|e| e.content.scope() == WindowScope::Vault)
            .map(|e| SavedWindow {
                content: e.content.clone(),
                placement: e.placement,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(label: &str, note: Option<&str>) -> WindowContent {
        WindowContent::Probe {
            label: label.into(),
            note: note.map(PathBuf::from),
        }
    }

    #[test]
    fn opening_the_same_content_focuses_the_existing_window() {
        let mut reg = WindowRegistry::default();
        let a = reg.open(probe("A", None), None);
        let b = reg.open(probe("B", None), None);
        assert_ne!(a, b);
        let again = reg.open(probe("A", None), None);
        assert_eq!(again, a);
        assert_eq!(reg.entries().len(), 2);
        assert_eq!(
            reg.take_requests(),
            vec![
                WindowRequest::Open(a.clone()),
                WindowRequest::Open(b),
                WindowRequest::Focus(a),
            ]
        );
        assert!(reg.take_requests().is_empty());
    }

    #[test]
    fn keys_are_never_reused() {
        let mut reg = WindowRegistry::default();
        let a = reg.open(probe("A", None), None);
        reg.remove(&a);
        let b = reg.open(probe("A", None), None);
        assert_ne!(a, b, "a closing window's key must not be handed out again");
    }

    #[test]
    fn focus_tracks_the_last_focused_window() {
        let mut reg = WindowRegistry::default();
        assert_eq!(reg.focused(), MAIN_WINDOW);
        let w = reg.open(probe("A", None), None);
        assert!(reg.set_focus(&w, true));
        assert_eq!(reg.focused(), w);
        // Switching to another app (a blur alone) keeps it.
        assert!(!reg.set_focus(&w, false));
        assert_eq!(reg.focused(), w);
        // Main gaining focus moves it there; a stale blur from `w` changes nothing.
        assert!(reg.set_focus(MAIN_WINDOW, true));
        assert!(!reg.set_focus(&w, false));
        assert_eq!(reg.focused(), MAIN_WINDOW);
        // Removing the focused window falls back to main.
        reg.set_focus(&w, true);
        reg.remove(&w);
        assert_eq!(reg.focused(), MAIN_WINDOW);
        // A late focus event from the removed window is ignored.
        assert!(!reg.set_focus(&w, true));
        assert_eq!(reg.focused(), MAIN_WINDOW);
    }

    #[test]
    fn removing_a_queued_window_drops_its_requests() {
        let mut reg = WindowRegistry::default();
        let w = reg.open(probe("A", None), None);
        reg.remove(&w);
        assert!(reg.take_requests().is_empty());
    }

    #[test]
    fn events_retitle_follow_renames_and_close_on_removal() {
        let mut reg = WindowRegistry::default();
        let note = reg.open(probe("P", Some("Projects/Plan.md")), None);
        let other = reg.open(probe("Q", Some("Other.md")), None);
        let free = reg.open(probe("R", None), None);

        // A folder rename moves the note inside it.
        let closed = reg.apply_event(&WindowEvent::Renamed {
            from: "Projects".into(),
            to: "Archive/Projects".into(),
        });
        assert!(closed.is_empty());
        assert_eq!(
            reg.get(&note).unwrap().content,
            probe("P", Some("Archive/Projects/Plan.md"))
        );
        assert_eq!(
            reg.get(&other).unwrap().content,
            probe("Q", Some("Other.md"))
        );

        // "Other.md" is not inside "Other": matching is by whole path component.
        reg.apply_event(&WindowEvent::Renamed {
            from: "Other".into(),
            to: "X".into(),
        });
        assert_eq!(
            reg.get(&other).unwrap().content,
            probe("Q", Some("Other.md"))
        );

        let closed = reg.apply_event(&WindowEvent::Removed {
            path: "Archive".into(),
        });
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].key, note);
        assert!(reg.get(&note).is_none());
        assert!(reg.get(&other).is_some());
        assert!(reg.get(&free).is_some());
    }

    #[test]
    fn vault_windows_are_saved_and_removed_by_scope() {
        let mut reg = WindowRegistry::default();
        let w = reg.open(probe("A", Some("A.md")), None);
        reg.get_mut(&w).unwrap().placement = Some(SavedPlacement {
            position: (10, 20),
            content_position: (10, 48),
            content_size: (800, 600),
            scale: 2.0,
            maximized: true,
            full_screen: false,
            restore: Some(((5, 5), (700, 500))),
            display: None,
            work_area: None,
        });
        let saved = reg.saved_vault_windows();
        assert_eq!(saved.len(), 1);
        let json = serde_json::to_value(&saved[0]).unwrap();
        assert_eq!(json["content"]["kind"], "probe");
        let back: SavedWindow = serde_json::from_value(json).unwrap();
        assert_eq!(back, saved[0]);

        let removed = reg.remove_scope(WindowScope::Vault);
        assert_eq!(removed.len(), 1);
        assert!(reg.is_empty());
    }

    #[test]
    fn note_viewers_are_titled_by_their_note_and_follow_it() {
        let v = WindowContent::NoteViewer {
            note: "Notes/Plan.md".into(),
        };
        assert_eq!(v.title(Some("Work"), None), "Plan — Work");
        assert_eq!(
            v.react(&WindowEvent::Renamed {
                from: "Notes".into(),
                to: "Docs".into()
            }),
            WindowReaction::Replace(WindowContent::NoteViewer {
                note: "Docs/Plan.md".into()
            })
        );
        assert_eq!(
            v.react(&WindowEvent::Removed {
                path: "Notes/Plan.md".into()
            }),
            WindowReaction::Close
        );
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["kind"], "note_viewer");
    }

    #[test]
    fn plugin_windows_are_titled_by_their_slot_and_follow_no_note() {
        let w = WindowContent::PluginSlot {
            plugin_id: "stats".into(),
            slot_id: "stats-window".into(),
        };
        assert_eq!(
            w.title(Some("Work"), Some("Reading Stats")),
            "Reading Stats — Work"
        );
        assert_eq!(w.title(None, Some("  ")), "stats-window");
        assert_eq!(w.note(), None);
        let renamed = WindowEvent::Renamed {
            from: "a.md".into(),
            to: "b.md".into(),
        };
        assert_eq!(w.react(&renamed), WindowReaction::Keep);
        assert_eq!(
            w.react(&WindowEvent::Removed { path: "".into() }),
            WindowReaction::Keep
        );
    }

    #[test]
    fn titles_name_the_vault_for_vault_windows() {
        let c = probe("Viewer", Some("Notes/Plan.md"));
        assert_eq!(c.title(Some("Work"), None), "Viewer: Plan — Work");
        assert_eq!(c.title(None, None), "Viewer: Plan");
    }

    #[test]
    fn moved_paths_match_whole_components() {
        let p = Path::new("Notes/Plan.md");
        assert_eq!(
            moved_path(p, Path::new("Notes"), Path::new("Docs")),
            Some(PathBuf::from("Docs/Plan.md"))
        );
        assert_eq!(
            moved_path(p, Path::new("Notes/Plan.md"), Path::new("Plan2.md")),
            Some(PathBuf::from("Plan2.md"))
        );
        assert_eq!(moved_path(p, Path::new("Not"), Path::new("X")), None);
    }
}
