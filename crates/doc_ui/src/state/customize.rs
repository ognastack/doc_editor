//! The Customize editor: every value of the theme in use (or of one style snippet), where each
//! comes from, and an editor for each that changes the theme's file.
//!
//! Edits draw at once: the edited file is read again into the theme registry (no other file is
//! touched) and the theme is built again for the next frame. The file itself is written once
//! edits pause ([`doc_kernel::theme_edit::THEME_SAVE_DEBOUNCE`]), keeping its comments and order;
//! undo and redo walk the edits back and forth, and "Revert" goes back to the file as it was
//! when editing began.
//!
//! The rows are worked out once per theme generation (one resolve per mode, one look at where
//! each value comes from), never per row or per frame; the list then only filters them.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use doc_kernel::theme_edit::{DiskChange, EditTarget, Flushed, ThemeEditSession};
use doc_kernel::themes::{Editable, VAULT_THEME_ID, prefs_from};
use doc_theme::{Kind, Origin, Rgba, Scale, Scope, Slot, Tokens, number_range, scale_of};
use rune::TextEdit;

use super::{AppState, WakeKind};
use crate::theme::EditorTheme;
use crate::windows::WindowContent;

/// How the token groups are gathered in the editor's list, in order: what colours are named,
/// what they mean, the shared scales, then each part of the app.
pub const SECTIONS: [(&str, &[&str]); 4] = [
    ("Palette", &["palette"]),
    (
        "Meaning",
        &[
            "surface",
            "fill",
            "text",
            "icon",
            "border",
            "accent",
            "interaction",
            "states",
            "selection",
            "find",
            "wikilinks",
        ],
    ),
    (
        "Scales",
        &[
            "radius",
            "space",
            "density",
            "border_width",
            "icon_size",
            "elevation",
            "typography",
            "motion",
        ],
    ),
    ("Components", &[]),
];

/// The section a group is listed under.
pub fn section_of(group: &str) -> usize {
    SECTIONS
        .iter()
        .position(|(_, groups)| groups.contains(&group))
        .unwrap_or(SECTIONS.len() - 1)
}

/// A group's title: `tree_row` → "Tree row", `plugin_ui` → "Plugin UI".
pub fn group_title(group: &str) -> String {
    let mut out = group.replace('_', " ");
    if let Some(first) = out.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    out.replace(" ui", " UI")
}

/// What edits a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Editor {
    /// A swatch and a field: hex, `oklch(…)`, a palette name, a reference, `mix(…)`…
    Color {
        optional: bool,
    },
    /// A field, held to `lo`..=`hi`, and the scale's steps when it may name one.
    Number {
        lo: f32,
        hi: f32,
        scale: Option<Scale>,
    },
    Bool,
    /// A font family name (checked against the installed fonts).
    Font,
    Density,
    PanelStyle,
    /// Anything else, as it is written in a theme file.
    Text,
}

/// Where a value comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueFrom {
    /// The file being edited.
    Here,
    /// A theme it builds on (by name: "Classic", "Modern"…).
    Theme(String),
    /// A switched-on style snippet, by name.
    Snippet(String),
    /// The user's appearance choices (accent, density, corners, fonts).
    Choice,
}

impl ValueFrom {
    /// The chip's text. `file` names what is edited when it isn't a file (a built-in or a
    /// plugin's theme, shown read-only): its values then come from it by name.
    pub fn label(&self, file: Option<&str>) -> String {
        match self {
            ValueFrom::Here => file.map_or_else(|| "This file".into(), str::to_owned),
            ValueFrom::Theme(name) => name.clone(),
            ValueFrom::Snippet(name) => format!("Snippet: {name}"),
            ValueFrom::Choice => "Your choice".into(),
        }
    }
}

/// One value, as the editor shows it.
#[derive(Clone, Debug)]
pub struct TokenRow {
    pub key: String,
    /// The group it is listed in (the key's first part).
    pub group: String,
    /// What the value is for, when it says so itself (else its group's description, on the
    /// group's heading, says it).
    pub doc: &'static str,
    pub editor: Editor,
    /// How the value is written where it is set (`lg`, `accent`, `#1e1e2e`, `mix(…)`).
    pub text: String,
    /// The value worked out, for the swatch, and as a number.
    pub color: Option<Rgba>,
    pub number: Option<f32>,
    pub flag: Option<bool>,
    pub from: ValueFrom,
    /// Whether the file being edited sets it (in the mode shown, or for both).
    pub set_here: bool,
    /// Where an edit goes: the mode shown when the value differs between modes (or the file
    /// already sets it per mode), else both.
    pub scope: Scope,
    /// Whether the value differs between the light and dark modes.
    pub per_mode: bool,
    /// Text that reads below the 4.5:1 (AA) it should, and on what.
    pub warning: Option<String>,
    /// The key and its own description, lowercase, for the search.
    haystack: String,
}

/// An entry of the list as drawn: a group's heading, or a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Heading(String),
    Row(usize),
}

/// What is being edited, and whether it can be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The theme in use, by id.
    Theme(String),
    /// A style snippet, by id.
    Snippet(String),
}

/// Every value of the edited file, worked out.
#[derive(Debug, Default)]
pub struct RowModel {
    pub rows: Vec<TokenRow>,
    /// The groups, in order, and the index of the first row of each.
    pub groups: Vec<(String, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
struct RowsKey {
    generation: u64,
    dark: bool,
    target: Target,
}

#[derive(Clone, Debug, PartialEq)]
struct ShownKey {
    rows: RowsKey,
    query: String,
    group: Option<String>,
    unset: bool,
}

/// The Customize editor's state.
#[derive(Default)]
pub struct CustomizeState {
    /// The file being edited (none for a theme that can't be).
    pub session: Option<ThemeEditSession>,
    /// The snippet edited instead of the theme.
    pub snippet: Option<String>,
    pub query: TextEdit,
    /// The group the list is narrowed to.
    pub group: Option<String>,
    /// The mode whose values are shown and edited; unset, the mode the app is drawn in.
    pub mode: Option<bool>,
    /// In a snippet, also list the values it doesn't set (to add one).
    pub show_unset: bool,
    /// Value fields being typed in, by key.
    pub drafts: HashMap<String, TextEdit>,
    /// Why the last value typed for a key couldn't be used.
    pub errors: HashMap<String, String>,
    /// Why the file couldn't be read or written.
    pub notice: Option<String>,
    last_write: Option<Instant>,
    /// The window's own look, built when it opened, in both modes: edits never change how the
    /// editor itself is drawn (a bad edit can't make it unreadable); they show in the main
    /// window and the preview.
    chrome: RefCell<Option<[Rc<EditorTheme>; 2]>>,
    /// The Snippet / theme chooser in the toolbar, open or not.
    pub target_picker: rune_kit::SelectState,
    rows: RefCell<Option<(RowsKey, Rc<RowModel>)>>,
    shown: RefCell<Option<(ShownKey, Rc<Vec<Item>>)>>,
    /// How many times the rows were worked out (tests: once per change, not per row).
    pub row_builds: Cell<u64>,
}

impl CustomizeState {
    /// Whether the editor wrote a theme file a moment ago (so the watcher's reload is its own).
    pub fn wrote_recently(&self) -> bool {
        self.last_write
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    }
}

/// The fields' accessible names and the search's highlight need what a row matched: the
/// byte ranges of `words` in `text`, merged, in order (the matching is ASCII-case-blind).
pub fn matches_in(text: &str, words: &[&str]) -> Vec<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for w in words.iter().filter(|w| !w.is_empty()) {
        let w = w.to_ascii_lowercase();
        let mut from = 0;
        while let Some(i) = lower[from..].find(&w) {
            out.push((from + i, from + i + w.len()));
            from += i + w.len();
        }
    }
    out.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in out {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
}

/// The value at a slot as text, to compare the modes.
fn slot_value(slot: &Slot<'_>) -> String {
    match slot {
        Slot::Color(c) => c.to_hex(),
        Slot::OptColor(c) => c.map(Rgba::to_hex).unwrap_or_default(),
        Slot::Number(n) => format!("{n}"),
        Slot::Bool(b) => format!("{b}"),
        Slot::Font(f) => format!("{f:?}"),
        Slot::Density(d) => doc_theme::density_name(**d).into(),
        Slot::PanelStyle(p) => doc_theme::panel_style_name(**p).into(),
        Slot::Pair(p) => format!("{p:?}"),
        Slot::Shadows(s) => format!("{s:?}"),
        Slot::Gradients(g) => format!("{g:?}"),
    }
}

fn editor_for(key: &str, kind: Kind) -> Editor {
    match kind {
        Kind::Color => Editor::Color { optional: false },
        Kind::OptColor => Editor::Color { optional: true },
        Kind::Number => {
            let (lo, hi) = number_range(key);
            Editor::Number {
                lo,
                hi,
                scale: scale_of(key),
            }
        }
        Kind::Bool => Editor::Bool,
        Kind::Font => Editor::Font,
        Kind::Density => Editor::Density,
        Kind::PanelStyle => Editor::PanelStyle,
        Kind::Pair | Kind::Shadows | Kind::Gradients => Editor::Text,
    }
}

impl AppState {
    // ----------------------------------------------------------------------------------------
    // What is edited.

    /// The mode whose values the editor shows and edits.
    pub fn customize_dark(&self) -> bool {
        self.customize
            .mode
            .unwrap_or_else(|| self.theme_mode().is_dark())
    }

    /// What the editor edits: the snippet picked, else the theme in use.
    pub fn customize_target(&self) -> Target {
        match &self.customize.snippet {
            Some(id) => Target::Snippet(id.clone()),
            None => Target::Theme(self.chosen_theme_id()),
        }
    }

    /// Whether the user let the editor change the open vault's own theme.
    pub fn vault_theme_editable(&self) -> bool {
        self.kernel
            .vault_root()
            .is_some_and(|r| self.kernel.config.appearance.vault_theme_editable(r))
    }

    /// Whether the edited theme (or snippet) can be changed, and its file.
    pub fn customize_editability(&self) -> Editable {
        match self.customize_target() {
            Target::Theme(id) => self
                .look
                .registry
                .editability(&id, self.vault_theme_editable()),
            Target::Snippet(id) => self
                .look
                .registry
                .styles()
                .iter()
                .find(|e| e.id == id)
                .map(|e| Editable::File(e.path.clone()))
                .unwrap_or(Editable::Missing),
        }
    }

    /// The edited theme's (or snippet's) name.
    pub fn customize_target_name(&self) -> String {
        match self.customize_target() {
            Target::Theme(id) => self.look.registry.get(&id).map(|e| e.name()).unwrap_or(id),
            Target::Snippet(id) => self
                .look
                .registry
                .styles()
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.name())
                .unwrap_or(id),
        }
    }

    /// Open (or focus) the Customize window, on the theme in use.
    pub fn open_customize(&mut self) {
        let open = self.customize_window_open();
        if !open {
            self.customize.snippet = None;
            self.customize.drafts.clear();
            self.customize.errors.clear();
            self.customize.chrome.replace(None);
        }
        self.windows.registry.open(WindowContent::Customize, None);
        // The window's own look is the theme as it is now, before any edit.
        let _ = self.customize_chrome_theme();
        self.ensure_customize_session();
    }

    /// Edit snippet `id` (none: the theme in use again).
    pub fn customize_snippet(&mut self, id: Option<&str>) {
        if self.customize.snippet.as_deref() == id {
            return;
        }
        self.customize_flush_now();
        self.customize.snippet = id.map(str::to_owned);
        self.customize.group = None;
        self.customize.drafts.clear();
        self.customize.errors.clear();
        self.ensure_customize_session();
    }

    /// The theme the Customize window draws itself with: the one in use when it opened, in
    /// the mode the app is drawn in now, opaque ([`EditorTheme::opaque`]) so its long lists
    /// stay readable over a glass theme's page.
    pub fn customize_chrome_theme(&self) -> Rc<EditorTheme> {
        let dark = self.theme_mode().is_dark();
        if let Some(pair) = &*self.customize.chrome.borrow() {
            return pair[usize::from(dark)].clone();
        }
        let id = self.chosen_theme_id();
        let pair = [false, true].map(|d| {
            let theme = if d == dark {
                self.theme()
            } else {
                self.theme_preview_with_accent(&id, d)
            };
            EditorTheme::opaque(&theme)
        });
        let theme = pair[usize::from(dark)].clone();
        *self.customize.chrome.borrow_mut() = Some(pair);
        theme
    }

    fn customize_window_open(&self) -> bool {
        self.windows
            .registry
            .entries()
            .iter()
            .any(|e| e.content == WindowContent::Customize)
    }

    /// Start editing the target's file if it isn't already (writing what the last one had).
    pub fn ensure_customize_session(&mut self) {
        let target = self.customize_target();
        let (path, edit_target) = match (self.customize_editability(), &target) {
            (Editable::File(p), Target::Theme(id)) => (p, EditTarget::Theme(id.clone())),
            (Editable::File(p), Target::Snippet(id)) => (p, EditTarget::Snippet(id.clone())),
            _ => {
                if self.customize.session.is_some() {
                    self.customize_flush_now();
                    self.customize.session = None;
                }
                return;
            }
        };
        if self
            .customize
            .session
            .as_ref()
            .is_some_and(|s| s.path == path && s.target == edit_target)
        {
            return;
        }
        // What can't be written is kept as a copy: the session it was in goes.
        self.customize_flush_now();
        self.customize.drafts.clear();
        self.customize.errors.clear();
        // A vault's theme is written only inside the vault.
        let vault_root = match &edit_target {
            EditTarget::Theme(id) if id == VAULT_THEME_ID => {
                self.kernel.vault_root().map(Path::to_path_buf)
            }
            _ => None,
        };
        let shown = shown_path(&path);
        match ThemeEditSession::open(edit_target, path.clone(), shown, vault_root.as_deref()) {
            Ok(session) => {
                self.customize.session = Some(session);
                self.customize.notice = None;
            }
            Err(e) => {
                self.customize.session = None;
                self.customize.notice = Some(format!("Couldn't read {}: {e}", path.display()));
            }
        }
    }

    /// Runs on every poll (the window kind's `sync`): a closed editor writes what it has and
    /// stops; an open one follows the theme in use, and writes its edits once they pause.
    pub fn sync_customize(&mut self) -> bool {
        if !self.customize_window_open() {
            if self.customize.session.is_some() {
                self.customize_window_closing();
                return true;
            }
            return false;
        }
        let before = self.customize.session.as_ref().map(|s| s.path.clone());
        self.ensure_customize_session();
        let mut changed = before != self.customize.session.as_ref().map(|s| s.path.clone());
        // A field left: the runtime may write its unfocusing after `customize_blur` dropped
        // the draft, bringing it back; one neither focused nor waiting on a fix goes.
        let errors = &self.customize.errors;
        let drafts = self.customize.drafts.len();
        self.customize
            .drafts
            .retain(|k, d| d.focused || errors.contains_key(k));
        changed |= drafts != self.customize.drafts.len();
        if self
            .customize
            .session
            .as_ref()
            .is_some_and(|s| s.save_due(Instant::now()))
        {
            self.customize_flush();
            changed = true;
        }
        changed
    }

    /// Write the edited file now, if it has edits not written (a conflict waits for the
    /// user's choice; a failed write for its pause, and is reported once).
    pub fn customize_flush(&mut self) {
        let Some(session) = &mut self.customize.session else {
            return;
        };
        let shown = session.shown.clone();
        let retry = match session.flush() {
            Flushed::Nothing => return,
            Flushed::Saved => {
                self.customize.last_write = Some(Instant::now());
                self.customize.notice = None;
                return;
            }
            Flushed::Conflict => {
                self.customize.notice = None;
                self.set_status(format!(
                    "{shown} changed on disk while you edited it: keep yours or take the file's"
                ));
                return;
            }
            Flushed::Failed { message, first } => {
                let at = session.save_at();
                let msg = format!("Couldn't save {shown}: {message}");
                self.customize.notice = Some(msg.clone());
                if first {
                    self.set_status(msg);
                }
                at
            }
        };
        // Tried again after the pause (or with the next edit), not on every poll.
        if let Some(at) = retry {
            self.schedule_wake(WakeKind::Theme, at + Duration::from_millis(25));
        }
    }

    /// Edits not written when the window closes, the main window closes or the app quits: the
    /// fields being typed in are used, and the file is written at once. What still can't be
    /// written (a conflict, a failed write) is kept as a copy beside it, as notes are.
    pub fn customize_flush_now(&mut self) {
        self.customize_commit_all_drafts();
        if let Some(session) = &mut self.customize.session {
            session.make_save_due();
        }
        self.customize_flush();
        let Some(session) = &self.customize.session else {
            return;
        };
        if !session.unsaved() {
            return;
        }
        let stamp = chrono::Local::now().format("%Y-%m-%d %H%M").to_string();
        match session.save_copy(&stamp) {
            Ok(copy) => self.set_status(format!(
                "Your theme edits are saved as {}",
                shown_path(&copy)
            )),
            Err(e) => {
                let msg = format!("Couldn't keep your edits to {}: {e}", session.shown);
                eprintln!("doc-editor: {msg}");
                self.set_status(msg);
            }
        }
    }

    /// The Customize window is closing: its edits are written, and editing stops.
    pub fn customize_window_closing(&mut self) {
        self.customize_flush_now();
        self.customize.session = None;
        self.customize.drafts.clear();
        self.customize.errors.clear();
        self.customize.snippet = None;
        self.customize.notice = None;
        self.customize.chrome.replace(None);
    }

    /// Use what is typed in every field (closing, quitting).
    pub fn customize_commit_all_drafts(&mut self) {
        let keys: Vec<String> = self.customize.drafts.keys().cloned().collect();
        for key in keys {
            self.customize_commit(&key);
        }
    }

    /// Theme files were read again: the edited one, if changed by another editor, is taken as
    /// it is now when no edits wait, else held as a conflict; edits not written yet stay drawn.
    pub(crate) fn customize_files_reloaded(&mut self) {
        let Some(session) = &mut self.customize.session else {
            return;
        };
        match session.disk_changed() {
            DiskChange::Taken => {
                self.customize.drafts.clear();
                self.customize.errors.clear();
            }
            DiskChange::Conflict => {
                let shown = session.shown.clone();
                self.set_status(format!(
                    "{shown} changed on disk while you edited it: keep yours or take the file's"
                ));
            }
            DiskChange::Same => {}
        }
        if self
            .customize
            .session
            .as_ref()
            .is_some_and(ThemeEditSession::unsaved)
        {
            self.customize_draw_edits();
        }
    }

    /// The file changed on disk while edits waited: write these edits over it.
    pub fn customize_keep_mine(&mut self) {
        if let Some(s) = &mut self.customize.session {
            s.keep_mine();
        }
        self.customize_flush();
    }

    /// The file changed on disk while edits waited: use the file's version (Undo brings the
    /// edits back).
    pub fn customize_take_theirs(&mut self) {
        if self
            .customize
            .session
            .as_mut()
            .is_some_and(ThemeEditSession::take_theirs)
        {
            self.customize_after_history();
        }
    }

    /// Draw the edited file as it is now (saved or not).
    fn customize_draw_edits(&mut self) {
        let Some(session) = &self.customize.session else {
            return;
        };
        let doc = session.doc().0.clone();
        match &session.target {
            EditTarget::Theme(id) => self.look.registry.preview_doc(id, doc),
            EditTarget::Snippet(id) => self.look.registry.preview_style(id, doc),
        }
    }

    /// The session changed: draw it, and write it once edits pause.
    fn customize_edited(&mut self) {
        self.customize_draw_edits();
        self.theme_changed();
        if let Some(at) = self.customize.session.as_ref().and_then(|s| s.save_at()) {
            self.schedule_wake(WakeKind::Theme, at + Duration::from_millis(25));
        }
    }

    // ----------------------------------------------------------------------------------------
    // Edits.

    /// Set `key` to what was typed. Returns why it couldn't be, also kept for the row.
    pub fn customize_set(&mut self, key: &str, input: &str) -> Result<(), String> {
        let scope = self.customize_scope_of(key);
        let Some(session) = &mut self.customize.session else {
            return Err("This theme can't be edited".into());
        };
        match session.set(scope, key, input) {
            Ok(changed) => {
                self.customize.errors.remove(key);
                // The field being typed in keeps its text and its focus (Return); any other
                // goes back to showing the value.
                if self.customize.drafts.get(key).is_some_and(|d| !d.focused) {
                    self.customize.drafts.remove(key);
                }
                if changed {
                    self.customize_edited();
                }
                Ok(())
            }
            Err(e) => {
                self.customize.errors.insert(key.to_owned(), e.clone());
                Err(e)
            }
        }
    }

    /// Use what was typed in `key`'s field (Return): the field keeps its text and focus.
    pub fn customize_commit(&mut self, key: &str) {
        let Some(draft) = self.customize.drafts.get(key) else {
            return;
        };
        let text = draft.text.clone();
        let current = self
            .customize_rows()
            .rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.text.clone());
        if current.as_deref() == Some(text.trim()) {
            self.customize.errors.remove(key);
            if !draft.focused {
                self.customize.drafts.remove(key);
            }
            return;
        }
        let _ = self.customize_set(key, &text);
    }

    /// `key`'s field lost focus: what was typed is used, and the field shows the value again
    /// (unless it couldn't be used: then it keeps the text, with why, to fix).
    pub fn customize_blur(&mut self, key: &str) {
        if let Some(d) = self.customize.drafts.get_mut(key) {
            d.focused = false;
        }
        self.customize_commit(key);
        if !self.customize.errors.contains_key(key) {
            self.customize.drafts.remove(key);
        }
    }

    /// Take `key` out of the file where the value shown is set: the shown mode's table when it
    /// sets the key, else the part both modes share (the other mode's table is left as it
    /// is). The value it builds on then shows again.
    pub fn customize_reset(&mut self, key: &str) {
        let dark = self.customize_dark();
        let Some(session) = &mut self.customize.session else {
            return;
        };
        let parsed = session.doc();
        let doc = &parsed.0;
        let mode_entries = if dark { &doc.dark } else { &doc.light };
        let scope = if mode_entries.iter().any(|e| e.key == key) {
            Scope::of_mode(dark)
        } else {
            Scope::Shared
        };
        match session.reset(scope, key) {
            Ok(true) => {
                self.customize.errors.remove(key);
                self.customize_after_history();
            }
            Ok(false) => {}
            Err(e) => {
                self.customize.errors.insert(key.to_owned(), e);
            }
        }
    }

    pub fn customize_undo(&mut self) {
        if self.customize.session.as_mut().is_some_and(|s| s.undo()) {
            self.customize_after_history();
        }
    }

    pub fn customize_redo(&mut self) {
        if self.customize.session.as_mut().is_some_and(|s| s.redo()) {
            self.customize_after_history();
        }
    }

    /// Many values may have changed at once (undo, redo, revert, the file's version): the
    /// fields show the values again, except the one being typed in, which keeps its focus and
    /// shows its key's value now.
    fn customize_after_history(&mut self) {
        self.customize.errors.clear();
        self.customize.drafts.retain(|_, d| d.focused);
        self.customize_edited();
        if self.customize.drafts.is_empty() {
            return;
        }
        let rows = self.customize_rows();
        for (key, draft) in self.customize.drafts.iter_mut() {
            if let Some(r) = rows.rows.iter().find(|r| &r.key == key) {
                draft.replace_text(r.text.clone());
                let end = draft.text.len();
                draft.set_caret(end);
            }
        }
    }

    /// The value of a scale's `step` in the theme as shown (`radius.md` → 6).
    pub fn customize_scale_value(&self, scale: Scale, step: &str) -> Option<f32> {
        let key = scale.key_of(step);
        self.customize_rows()
            .rows
            .iter()
            .find(|r| r.key == key)
            .and_then(|r| r.number)
    }

    /// The step of `scale` that `r` names, or whose size it equals.
    pub fn customize_step_index(&self, r: &TokenRow, scale: Scale) -> Option<usize> {
        let steps = scale.steps();
        steps.iter().position(|st| *st == r.text).or_else(|| {
            let v = r.number?;
            steps
                .iter()
                .position(|st| self.customize_scale_value(scale, st) == Some(v))
        })
    }

    /// The steps of `scale` just below and just above `r`'s value: the neighbours of the
    /// step it is, else the nearest steps smaller and larger than its size.
    pub fn customize_neighbour_steps(
        &self,
        r: &TokenRow,
        scale: Scale,
    ) -> (Option<usize>, Option<usize>) {
        let steps = scale.steps();
        if let Some(i) = self.customize_step_index(r, scale) {
            return (i.checked_sub(1), (i + 1 < steps.len()).then_some(i + 1));
        }
        let v = r.number.unwrap_or(0.0);
        let size = |st: &&str| self.customize_scale_value(scale, st).unwrap_or(0.0);
        (
            steps.iter().rposition(|st| size(&st) < v),
            steps.iter().position(|st| size(&st) > v),
        )
    }

    /// Step `key`'s number one way (`dir` 1 or -1): to the next step of its scale when it has
    /// one, else by one (a tenth for values under 2), held to its range. A field being typed
    /// in shows the new value.
    pub fn customize_step(&mut self, key: &str, dir: i32) {
        let Some(r) = self
            .customize_rows()
            .rows
            .iter()
            .find(|r| r.key == key)
            .cloned()
        else {
            return;
        };
        let Editor::Number { lo, hi, scale } = r.editor else {
            return;
        };
        let next = match scale {
            Some(scale) => {
                let (down, up) = self.customize_neighbour_steps(&r, scale);
                match if dir < 0 { down } else { up } {
                    Some(i) => scale.steps()[i].to_owned(),
                    None => return,
                }
            }
            None => {
                let v = r.number.unwrap_or(0.0);
                let by = if hi - lo <= 2.0 { 0.1 } else { 1.0 };
                let n = ((v + by * dir as f32) / by).round() * by;
                let n = n.clamp(lo, hi);
                if n == v {
                    return;
                }
                let s = format!("{n:.1}");
                s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
            }
        };
        if self.customize_set(key, &next).is_ok() {
            let text = self
                .customize_rows()
                .rows
                .iter()
                .find(|r| r.key == key)
                .map(|r| r.text.clone());
            if let (Some(d), Some(text)) = (self.customize.drafts.get_mut(key), text) {
                d.replace_text(text);
                let end = d.text.len();
                d.set_caret(end);
            }
        }
    }

    /// A press on a value that can't be edited here: say how to edit it.
    pub fn customize_point_to_duplicate(&mut self) {
        let why = match self.customize_editability() {
            Editable::VaultLocked => {
                "This is the vault's theme: choose \"Edit the vault's theme\" above to change it"
            }
            Editable::BuiltIn | Editable::Plugin => {
                "This theme can't be changed itself: \"Duplicate to edit\" above makes your own copy"
            }
            _ => return,
        };
        self.set_status(why.to_owned());
    }

    /// ⌘Z and ⇧⌘Z (Ctrl on other systems) in the window, outside a field being typed in
    /// (where they undo the typing): undo and redo the edits.
    pub(crate) fn customize_window_key(&mut self, _key: &str, ev: &rune::KeyEvent) -> bool {
        use rune::Key;
        if ev.mods.alt
            || self.customize.query.focused
            || self.customize.drafts.values().any(|d| d.focused)
        {
            return false;
        }
        match ev.key {
            Key::Command('z') if !ev.mods.shift => self.customize_undo(),
            Key::Command('z' | 'Z' | 'y') => self.customize_redo(),
            _ => return false,
        }
        true
    }

    /// The mode shown (and edited) changed: the fields show that mode's values.
    pub fn customize_set_mode(&mut self, dark: bool) {
        self.customize.mode = Some(dark);
        self.customize.errors.clear();
        self.customize.drafts.retain(|_, d| d.focused);
        let rows = self.customize_rows();
        for (key, draft) in self.customize.drafts.iter_mut() {
            if let Some(r) = rows.rows.iter().find(|r| &r.key == key) {
                draft.replace_text(r.text.clone());
            }
        }
    }

    /// Back to the file as it was when editing began (itself undoable).
    pub fn customize_revert_all(&mut self) {
        if self
            .customize
            .session
            .as_mut()
            .is_some_and(|s| s.revert_all())
        {
            self.customize_after_history();
            self.set_status("Back to the file as it was");
        }
    }

    /// Let the editor change the open vault's own theme (it writes the vault's file).
    pub fn allow_vault_theme_edits(&mut self) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.kernel
            .config
            .appearance
            .set_vault_theme_editable(&root, true);
        self.persist_config();
        self.ensure_customize_session();
        self.set_status("You can edit this vault's theme: changes are saved in the vault");
    }

    /// Take back the yes to editing the open vault's own theme: its edits are written, and
    /// the editor shows its values without changing them again.
    pub fn stop_vault_theme_edits(&mut self) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.customize_flush_now();
        self.kernel
            .config
            .appearance
            .set_vault_theme_editable(&root, false);
        self.persist_config();
        self.ensure_customize_session();
        self.set_status("The vault's theme is no longer edited here");
    }

    /// Whether the file edited is the open vault's own theme.
    pub fn customize_edits_vault_theme(&self) -> bool {
        self.customize
            .session
            .as_ref()
            .is_some_and(|s| s.target == EditTarget::Theme(VAULT_THEME_ID.into()))
    }

    /// Where an edit of `key` goes: see [`TokenRow::scope`].
    fn customize_scope_of(&self, key: &str) -> Scope {
        self.customize_rows()
            .rows
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.scope)
            .unwrap_or(Scope::Shared)
    }

    // ----------------------------------------------------------------------------------------
    // Rows.

    fn customize_rows_key(&self) -> RowsKey {
        RowsKey {
            generation: self.look.generation,
            dark: self.customize_dark(),
            target: self.customize_target(),
        }
    }

    /// Every value of the edited theme or snippet: worked out once per change.
    pub fn customize_rows(&self) -> Rc<RowModel> {
        let key = self.customize_rows_key();
        if let Some((k, rows)) = &*self.customize.rows.borrow()
            && *k == key
        {
            return rows.clone();
        }
        let rows = Rc::new(self.build_customize_rows(&key));
        self.customize
            .row_builds
            .set(self.customize.row_builds.get() + 1);
        *self.customize.rows.borrow_mut() = Some((key, rows.clone()));
        rows
    }

    fn build_customize_rows(&self, key: &RowsKey) -> RowModel {
        let dark = key.dark;
        let a = &self.kernel.config.appearance;
        let (theme_id, snippet) = match &key.target {
            Target::Theme(id) => (id.clone(), None),
            Target::Snippet(id) => (self.chosen_theme_id(), Some(id.clone())),
        };
        let mut styles = if self.look.safe {
            Vec::new()
        } else {
            a.styles.clone()
        };
        if let Some(id) = &snippet
            && !styles.contains(id)
        {
            styles.push(id.clone());
        }
        let prefs = if self.look.safe {
            doc_theme::Prefs::default()
        } else {
            prefs_from(a)
        };
        let reg = &self.look.registry;
        // One resolve per mode, and one look at where values come from. Without density
        // applied: a row shows, and steps, the number the file has.
        let worked = |d: bool| -> Tokens { reg.resolve_raw(&theme_id, &styles, d, &prefs).0 };
        let mut shown = worked(dark);
        let mut other = worked(!dark);
        let prov = reg.provenance(&theme_id, &styles, dark, &prefs);

        // What the edited file sets, for each mode.
        let parsed = self.customize.session.as_ref().map(ThemeEditSession::doc);
        let file_doc = parsed.as_ref().map(|p| &p.0).or_else(|| match &snippet {
            Some(id) => reg.styles().iter().find(|e| &e.id == id).map(|e| &e.doc),
            None => reg.get(&theme_id).map(|e| &e.doc),
        });
        let keys_of = |entries: Option<&Vec<doc_theme::Entry>>| -> HashSet<String> {
            entries
                .map(|es| es.iter().map(|e| e.key.clone()).collect())
                .unwrap_or_default()
        };
        let shared = keys_of(file_doc.map(|d| &d.shared));
        let in_mode = keys_of(file_doc.map(|d| if dark { &d.dark } else { &d.light }));
        let other_mode = keys_of(file_doc.map(|d| if dark { &d.light } else { &d.dark }));

        // Text that falls short of AA, by both of its keys.
        let mut warnings: HashMap<&'static str, String> = HashMap::new();
        for c in doc_theme::check_contrast(&shown) {
            if c.ratio < 4.5 {
                warnings.entry(c.fg).or_insert_with(|| {
                    format!("{:.1}:1 on {}: text wants 4.5:1 (AA)", c.ratio, c.bg)
                });
                warnings.entry(c.bg).or_insert_with(|| {
                    format!(
                        "{} reads {:.1}:1 on it: text wants 4.5:1 (AA)",
                        c.fg, c.ratio
                    )
                });
            }
        }

        let mut other_values: HashMap<String, String> = HashMap::new();
        other.for_each_slot(|k, slot| {
            other_values.insert(k.to_owned(), slot_value(&slot));
        });
        let edited_id = match &snippet {
            Some(id) => id.clone(),
            None => theme_id.clone(),
        };
        // What every theme builds on: the root of the chain (Classic), named as it is.
        let root = || {
            ValueFrom::Theme(
                prov.chain
                    .first()
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| "Classic".into()),
            )
        };
        let docs = doc_theme::docs();
        let mut rows = Vec::new();
        shown.for_each_slot(|k, slot| {
            let value = slot_value(&slot);
            let per_mode = other_values.get(k) != Some(&value);
            let editor = editor_for(k, slot.kind());
            let (color, number, flag) = match &slot {
                Slot::Color(c) => (Some(**c), None, None),
                Slot::OptColor(c) => (**c, None, None),
                Slot::Number(n) => (None, Some(**n), None),
                Slot::Bool(b) => (None, None, Some(**b)),
                _ => (None, None, None),
            };
            let p = prov.values.get(k);
            let text = p
                .map(|p| doc_theme::expr_text(&p.expr))
                .unwrap_or_else(|| value.clone());
            let from = match p.map(|p| p.origin.clone()) {
                Some(Origin::Theme(i)) => match prov.chain.get(i) {
                    Some((id, _)) if snippet.is_none() && *id == edited_id => ValueFrom::Here,
                    Some((_, name)) => ValueFrom::Theme(name.clone()),
                    None => root(),
                },
                Some(Origin::Snippet(i)) => match prov.snippets.get(i) {
                    Some((id, _)) if snippet.as_deref() == Some(id) => ValueFrom::Here,
                    Some((_, name)) => ValueFrom::Snippet(name.clone()),
                    None => root(),
                },
                Some(Origin::Prefs) => ValueFrom::Choice,
                None => root(),
            };
            let set_here = shared.contains(k) || in_mode.contains(k);
            let scope = if per_mode || in_mode.contains(k) || other_mode.contains(k) {
                Scope::of_mode(dark)
            } else {
                Scope::Shared
            };
            let own = docs.get(k).map(String::as_str).unwrap_or("");
            let group = k.split('.').next().unwrap_or(k).to_owned();
            rows.push(TokenRow {
                key: k.to_owned(),
                haystack: format!("{k} {own}").to_lowercase(),
                group,
                doc: own,
                editor,
                text,
                color,
                number,
                flag,
                from,
                set_here,
                scope,
                per_mode,
                warning: warnings.get(k).cloned(),
            });
        });
        // Listed by section, groups in the order the tokens declare them.
        rows.sort_by_key(|r| section_of(&r.group));
        let mut groups: Vec<(String, usize)> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            if groups.last().is_none_or(|(g, _)| *g != r.group) {
                groups.push((r.group.clone(), i));
            }
        }
        RowModel { rows, groups }
    }

    /// The list as drawn: the rows the search, the group and (in a snippet) what it sets let
    /// through, under their groups' headings.
    pub fn customize_items(&self) -> Rc<Vec<Item>> {
        let rows_key = self.customize_rows_key();
        let snippet = self.customize.snippet.is_some();
        let key = ShownKey {
            rows: rows_key,
            query: self.customize.query.text.trim().to_lowercase(),
            group: self.customize.group.clone(),
            unset: snippet && self.customize.show_unset,
        };
        if let Some((k, items)) = &*self.customize.shown.borrow()
            && *k == key
        {
            return items.clone();
        }
        let model = self.customize_rows();
        let words: Vec<&str> = key.query.split_whitespace().collect();
        let mut items = Vec::new();
        let mut last_group: Option<&str> = None;
        // A search looks through every group; without one, the list shows the group picked.
        let group = if words.is_empty() {
            key.group.as_deref()
        } else {
            None
        };
        for (i, r) in model.rows.iter().enumerate() {
            if group.is_some_and(|g| g != r.group) {
                continue;
            }
            if snippet && !key.unset && !r.set_here {
                continue;
            }
            if !words.iter().all(|w| r.haystack.contains(w)) {
                continue;
            }
            if last_group != Some(r.group.as_str()) {
                items.push(Item::Heading(r.group.clone()));
                last_group = Some(r.group.as_str());
            }
            items.push(Item::Row(i));
        }
        let items = Rc::new(items);
        *self.customize.shown.borrow_mut() = Some((key, items.clone()));
        items
    }
}

/// A file as the editor names it: its folder and name.
fn shown_path(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
    {
        Some(dir) => format!("{dir}/{name}"),
        None => name,
    }
}

/// The edited file's path, if a file is being edited.
impl CustomizeState {
    pub fn path(&self) -> Option<&PathBuf> {
        self.session.as_ref().map(|s| &s.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use doc_kernel::themes::VAULT_THEME_ID;
    use doc_storage::config::AppearanceMode;

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn state(dir: &tempfile::TempDir) -> AppState {
        let mut config = crate::state::classic_config();
        config.appearance.mode = AppearanceMode::Dark;
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.persist_enabled = false;
        s.use_theme_dir(Some(dir.path()));
        s
    }

    const MINE: &str =
        "# My theme: keep this comment.\nname = \"Mine\"\n\n[row]\n# rows\nradius = 9\n";

    fn mine(dir: &tempfile::TempDir) -> AppState {
        write(dir.path().join("themes/mine.toml"), MINE);
        let mut s = state(dir);
        s.select_theme("user:mine");
        s.open_customize();
        s
    }

    fn row(s: &AppState, key: &str) -> TokenRow {
        s.customize_rows()
            .rows
            .iter()
            .find(|r| r.key == key)
            .unwrap_or_else(|| panic!("no row {key}"))
            .clone()
    }

    #[test]
    fn rows_say_where_values_come_from_and_edits_draw_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        let r = row(&s, "row.radius");
        assert_eq!(r.from, ValueFrom::Here);
        assert!(r.set_here);
        assert_eq!(r.text, "9");
        assert!(matches!(
            r.editor,
            Editor::Number {
                scale: Some(Scale::Radius),
                ..
            }
        ));
        assert_eq!(
            row(&s, "text.base").from,
            ValueFrom::Theme("Classic".into())
        );
        assert!(!row(&s, "text.base").set_here);
        assert!(!row(&s, "surface.page").doc.is_empty(), "described");

        s.customize_set("row.radius", "lg").unwrap();
        assert_eq!(
            s.theme().t.row.radius,
            s.theme().t.radius.lg,
            "drawn at once"
        );
        assert_eq!(row(&s, "row.radius").text, "lg");
        // Not written until edits pause.
        let path = dir.path().join("themes/mine.toml");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), MINE);
        s.customize.session.as_mut().unwrap().make_save_due();
        s.sync_customize();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# My theme: keep this comment.") && saved.contains("# rows"));
        assert!(saved.contains("radius = \"lg\""), "{saved}");
    }

    #[test]
    fn undo_reset_and_revert() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        s.customize_set("row.radius", "3").unwrap();
        s.customize_set("row.radius", "5").unwrap();
        s.customize_undo();
        assert_eq!(s.theme().t.row.radius, 3.0);
        s.customize_redo();
        assert_eq!(s.theme().t.row.radius, 5.0);

        // Reset: the key leaves the file, and Classic's value shows.
        s.customize_reset("row.radius");
        assert_eq!(s.theme().t.row.radius, 7.0);
        let r = row(&s, "row.radius");
        assert!(!r.set_here);
        assert_eq!(r.from, ValueFrom::Theme("Classic".into()));
        assert!(
            !s.customize
                .session
                .as_ref()
                .unwrap()
                .text()
                .contains("radius =")
        );

        s.customize_revert_all();
        assert_eq!(s.customize.session.as_ref().unwrap().text(), MINE);
        assert_eq!(s.theme().t.row.radius, 9.0);
    }

    #[test]
    fn numbers_out_of_range_are_refused_with_why() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        let err = s.customize_set("row.radius", "5000").unwrap_err();
        assert!(err.contains("0 to 999"), "{err}");
        assert_eq!(s.customize.errors.get("row.radius"), Some(&err));
        assert_eq!(s.theme().t.row.radius, 9.0);
        assert!(
            s.customize_set("surface.page", "oklch(0.2 0.02 260)")
                .is_ok()
        );
        assert!(s.customize_set("surface.page", "nope(").is_err());
        assert!(s.customize_set("row.radius", "md").is_ok());
    }

    #[test]
    fn built_in_and_plugin_themes_are_not_edited_and_the_vault_needs_a_yes() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state(&dir);
        s.open_customize();
        assert_eq!(s.customize_editability(), Editable::BuiltIn);
        assert!(s.customize.session.is_none());
        assert!(s.customize_set("row.radius", "3").is_err());

        // Duplicating makes a copy that is edited.
        s.duplicate_current_theme().unwrap();
        s.sync_customize();
        assert!(matches!(s.customize_editability(), Editable::File(_)));
        assert!(s.customize_set("row.radius", "3").is_ok());

        // The vault's own theme: only once the user says yes.
        let vault = tempfile::tempdir().unwrap();
        std::fs::write(vault.path().join("Note.md"), "# Note\n").unwrap();
        write(
            vault.path().join(".doc-editor/theme.toml"),
            "name = \"Work\"\n",
        );
        s.kernel.open_local_vault(vault.path(), None).unwrap();
        s.theme_vault_changed();
        s.select_theme(VAULT_THEME_ID);
        s.sync_customize();
        assert_eq!(s.customize_editability(), Editable::VaultLocked);
        assert!(s.customize.session.is_none());
        s.allow_vault_theme_edits();
        assert!(matches!(s.customize_editability(), Editable::File(_)));
        s.customize_set("row.radius", "4").unwrap();
        s.customize_flush();
        let text = std::fs::read_to_string(vault.path().join(".doc-editor/theme.toml")).unwrap();
        assert!(text.contains("radius = 4"), "{text}");
    }

    #[test]
    fn rows_are_worked_out_once_per_change_not_per_row_or_search() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        let builds = s.customize.row_builds.get();
        let model = s.customize_rows();
        assert!(model.rows.len() > 300);
        for _ in 0..50 {
            let _ = s.customize_rows();
            let _ = s.customize_items();
        }
        s.customize.query = TextEdit::new("radius");
        let items = s.customize_items();
        assert!(items.iter().all(|i| match i {
            Item::Row(r) => model.rows[*r].haystack.contains("radius"),
            Item::Heading(_) => true,
        }));
        s.customize.query = TextEdit::new("corner");
        let by_description = s.customize_items();
        assert!(by_description.len() > 1, "found by what the values are for");
        assert_eq!(s.customize.row_builds.get(), builds + 1);
        s.customize_set("row.radius", "2").unwrap();
        let _ = s.customize_items();
        assert_eq!(s.customize.row_builds.get(), builds + 2);
    }

    #[test]
    fn a_snippet_lists_only_what_it_sets_and_values_can_be_added_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("styles/flat.toml"),
            "# Flat chips\n[chip]\nradius = 0\n",
        );
        let mut s = state(&dir);
        s.open_customize();
        s.customize_snippet(Some("flat"));
        let rows: Vec<String> = s
            .customize_items()
            .iter()
            .filter_map(|i| match i {
                Item::Row(r) => Some(s.customize_rows().rows[*r].key.clone()),
                Item::Heading(_) => None,
            })
            .collect();
        assert_eq!(rows, ["chip.radius"]);
        assert_eq!(row(&s, "chip.radius").from, ValueFrom::Here);
        s.customize_set("row.radius", "2").unwrap();
        assert!(row(&s, "row.radius").set_here);
        s.customize_reset("chip.radius");
        s.customize_flush();
        let text = std::fs::read_to_string(dir.path().join("styles/flat.toml")).unwrap();
        assert!(text.contains("# Flat chips"), "{text}");
        assert!(text.contains("radius = 2"), "{text}");
        assert!(!text.contains("radius = 0"), "{text}");
    }

    #[test]
    fn low_contrast_text_is_warned_about_by_both_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        assert!(row(&s, "text.muted").warning.is_none());
        s.customize_set("text.muted", "#3a3a3a").unwrap();
        let w = row(&s, "text.muted").warning.expect("warned");
        assert!(w.contains("4.5:1"), "{w}");
    }

    #[test]
    fn values_that_differ_by_mode_are_edited_for_the_mode_shown() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        assert!(row(&s, "surface.page").per_mode);
        assert_eq!(row(&s, "surface.page").scope, Scope::Dark);
        assert!(!row(&s, "row.radius").per_mode);
        assert_eq!(row(&s, "row.radius").scope, Scope::Shared);
        s.customize_set("surface.page", "#101010").unwrap();
        let text = s.customize.session.as_ref().unwrap().text().to_owned();
        assert!(text.contains("[dark") || text.contains("dark."), "{text}");
        s.customize.mode = Some(false);
        assert_eq!(row(&s, "surface.page").scope, Scope::Light);
    }

    fn file(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(dir.path().join("themes/mine.toml")).unwrap()
    }

    /// A field typed in but not yet used, and an edit waiting for its pause: both reach the
    /// file when the window closes, the main window closes, or the app quits.
    #[test]
    fn typed_and_waiting_edits_are_written_on_close_and_quit() {
        for how in ["window", "main window", "quit"] {
            let dir = tempfile::tempdir().unwrap();
            let mut s = mine(&dir);
            s.customize_set("row.radius", "3").unwrap();
            s.customize
                .drafts
                .insert("row.icon".into(), TextEdit::new("31"));
            assert!(
                !file(&dir).contains("radius = 3"),
                "{how}: waits for a pause"
            );
            match how {
                "window" => s.customize_window_closing(),
                "main window" => s.flush_notes_on_close(),
                _ => s.flush_before_quit(),
            }
            let text = file(&dir);
            assert!(text.contains("radius = 3"), "{how}: {text}");
            assert!(text.contains("icon = 31"), "{how}: {text}");
        }
    }

    #[test]
    fn a_file_changed_on_disk_meanwhile_asks_keep_mine_or_take_theirs() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        s.customize_set("row.radius", "3").unwrap();
        let theirs = "name = \"Mine\"\n[row]\nradius = 12\n";
        write(dir.path().join("themes/mine.toml"), theirs);
        s.customize.session.as_mut().unwrap().make_save_due();
        s.customize_flush();
        assert!(s.customize.session.as_ref().unwrap().conflict().is_some());
        assert_eq!(file(&dir), theirs, "nothing written over theirs");
        let status = s.status_message.clone().unwrap().0;
        assert!(status.contains("changed on disk"), "{status}");
        s.customize_flush_now();
        assert_eq!(file(&dir), theirs);
        // Quitting anyway keeps the edits beside it.
        let copies: Vec<_> = std::fs::read_dir(dir.path().join("themes"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("(unsaved "))
            .collect();
        assert_eq!(copies.len(), 1);
        std::fs::remove_file(copies[0].path()).unwrap();

        s.customize_take_theirs();
        assert_eq!(s.theme().t.row.radius, 12.0);
        s.customize_undo();
        assert_eq!(s.theme().t.row.radius, 3.0, "undo brings mine back");
        s.customize_keep_mine();
        s.customize_flush();
        assert!(file(&dir).contains("radius = 3"), "{}", file(&dir));
    }

    /// Reset takes the value out of the shown mode's table when that sets it, else out of the
    /// part both modes share; the other mode's table is left as it is.
    #[test]
    fn reset_takes_the_shown_modes_value_first() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/mine.toml"),
            "name = \"Mine\"\n[row]\nradius = 9\n[dark.row]\nradius = 4\n[light.row]\nradius = 2\n",
        );
        let mut s = state(&dir);
        s.select_theme("user:mine");
        s.open_customize();
        assert_eq!(s.theme().t.row.radius, 4.0);
        s.customize_reset("row.radius");
        assert_eq!(s.theme().t.row.radius, 9.0, "the shared value shows");
        s.customize_reset("row.radius");
        assert_eq!(s.theme().t.row.radius, 7.0, "Classic's");
        let text = s.customize.session.as_ref().unwrap().text().to_owned();
        assert!(text.contains("[light.row]\nradius = 2"), "{text}");
    }

    #[test]
    fn editing_the_vaults_theme_can_be_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state(&dir);
        let vault = tempfile::tempdir().unwrap();
        std::fs::write(vault.path().join("Note.md"), "# Note\n").unwrap();
        write(
            vault.path().join(".doc-editor/theme.toml"),
            "name = \"Work\"\n",
        );
        s.kernel.open_local_vault(vault.path(), None).unwrap();
        s.theme_vault_changed();
        s.select_theme(VAULT_THEME_ID);
        s.open_customize();
        s.allow_vault_theme_edits();
        assert!(s.customize_edits_vault_theme());
        s.customize_set("row.radius", "4").unwrap();
        s.stop_vault_theme_edits();
        assert_eq!(s.customize_editability(), Editable::VaultLocked);
        assert!(s.customize.session.is_none());
        assert!(!s.customize_edits_vault_theme());
        let text = std::fs::read_to_string(vault.path().join(".doc-editor/theme.toml")).unwrap();
        assert!(
            text.contains("radius = 4"),
            "the edit made before is kept: {text}"
        );
    }

    /// Under Compact (or Comfortable) density the rows show and step the number the file
    /// has, not the one density scaled it to, and the theme drawn is still densified.
    #[test]
    fn steps_under_a_density_start_from_the_files_number() {
        use doc_storage::config::DensityChoice;
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/mine.toml"),
            "name = \"Mine\"\n[field]\nheight = 28\n",
        );
        let mut s = state(&dir);
        s.select_theme("user:mine");
        s.set_density(Some(DensityChoice::Compact));
        s.open_customize();
        assert_eq!(row(&s, "field.height").number, Some(28.0));
        s.customize_step("field.height", 1);
        s.customize_flush();
        let text = std::fs::read_to_string(dir.path().join("themes/mine.toml")).unwrap();
        assert!(text.contains("height = 29"), "{text}");
        assert_eq!(row(&s, "field.height").number, Some(29.0), "it grew");
        assert_eq!(
            s.theme().t.field.height,
            (29.0f32 * 0.8).round(),
            "drawn compact"
        );
    }

    /// Switching away from a theme whose edits can't be written (here a folder stands where
    /// its file was) keeps them as a copy: they aren't lost with the session.
    #[test]
    fn edits_that_cant_be_written_survive_a_switch() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        s.customize_set("row.radius", "4").unwrap();
        let file = dir.path().join("themes/mine.toml");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        s.select_theme(doc_theme::CLASSIC_ID);
        s.sync_customize();
        assert!(s.customize.session.is_none(), "Classic isn't edited itself");
        let copies: Vec<String> = std::fs::read_dir(dir.path().join("themes"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".mine (unsaved "))
            .collect();
        assert_eq!(copies.len(), 1, "{copies:?}");
        let copy = std::fs::read_to_string(dir.path().join("themes").join(&copies[0])).unwrap();
        assert!(copy.contains("radius = 4"), "{copy}");
        // And no new theme is listed.
        s.reload_themes();
        assert!(
            s.look
                .registry
                .themes()
                .iter()
                .all(|t| !t.id.contains("unsaved"))
        );
    }

    /// Text too faint to read is drawn in Classic's colours, but its row shows the colour
    /// the file sets, with a warning, so it can be fixed there.
    #[test]
    fn a_faint_texts_row_shows_the_files_colour_and_warns() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/faint.toml"),
            "name = \"Faint\"\n[text]\nbase = \"#202020\"\n",
        );
        let mut s = state(&dir);
        s.select_theme("user:faint");
        s.open_customize();
        let drawn = s
            .look
            .registry
            .resolve("user:faint", &[], true, &doc_theme::Prefs::default())
            .0;
        assert_ne!(drawn.text.base, Rgba::hex(0x202020), "drawn readable");
        let r = row(&s, "text.base");
        assert_eq!(r.color, Some(Rgba::hex(0x202020)));
        assert!(
            r.warning.as_deref().is_some_and(|w| w.contains("4.5:1")),
            "{r:?}"
        );
    }

    #[test]
    fn a_search_looks_in_every_group_and_steps_follow_the_scale() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        s.customize.group = Some("surface".into());
        s.customize.query = TextEdit::new("row.radius");
        let items = s.customize_items();
        assert!(items.contains(&Item::Heading("row".into())), "{items:?}");

        // Radius 9 is no step: Up goes to the next step larger, Down to the one smaller.
        let r = row(&s, "row.radius");
        assert_eq!(s.customize_step_index(&r, Scale::Radius), None);
        s.customize_step("row.radius", 1);
        let up = row(&s, "row.radius");
        assert!(
            Scale::Radius.steps().contains(&up.text.as_str()),
            "{}",
            up.text
        );
        assert!(up.number.unwrap() > 9.0);
        // A number equal to a step's size counts as that step.
        let md = s.customize_scale_value(Scale::Radius, "md").unwrap();
        s.customize_set("row.radius", &format!("{md}")).unwrap();
        let r = row(&s, "row.radius");
        let at = s.customize_step_index(&r, Scale::Radius).unwrap();
        assert_eq!(Scale::Radius.steps()[at], "md");
    }

    #[test]
    fn the_glass_group_is_listed_described_and_its_gradients_edited_as_text() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/frost.toml"),
            "# Frost.\nname = \"Frost\"\nextends = \"builtin:prism\"\n",
        );
        let mut s = state(&dir);
        s.select_theme("user:frost");
        s.open_customize();
        let model = s.customize_rows();
        assert!(model.groups.iter().any(|(g, _)| g == "glass"));
        assert!(
            !doc_theme::docs()["glass"].is_empty(),
            "the group is described"
        );
        let glass: Vec<String> = doc_theme::keys()
            .iter()
            .filter(|(k, _)| k.starts_with("glass."))
            .map(|(k, _)| k.clone())
            .collect();
        assert_eq!(glass.len(), 10, "{glass:?}");
        for key in &glass {
            let r = row(&s, key);
            assert_eq!(r.group, "glass");
            assert!(!r.doc.is_empty(), "{key} is described");
            assert_ne!(r.from, ValueFrom::Here, "{key}");
        }
        let page = row(&s, "glass.page");
        assert_eq!(page.editor, Editor::Text);
        assert!(page.text.starts_with("[\"linear("), "{}", page.text);
        assert_eq!(page.from, ValueFrom::Theme("Prism".into()));
        assert_eq!(row(&s, "glass.accent").editor, Editor::Text);
        assert!(matches!(
            row(&s, "glass.blur").editor,
            Editor::Number { scale: None, .. }
        ));
        assert_eq!(row(&s, "glass.blur").from, ValueFrom::Theme("Prism".into()));

        // A gradient is set as typed, drawn at once, and reset to Prism's.
        let prism_accent = s.theme().tokens.glass.accent.clone();
        let typed = "linear(90deg, #ff0000 0%, #0000ff 100%)";
        s.customize_set("glass.accent", typed).unwrap();
        let r = row(&s, "glass.accent");
        assert_eq!(r.text, typed);
        assert_eq!(r.from, ValueFrom::Here);
        assert!(r.set_here);
        let drawn = &s.theme().tokens.glass.accent;
        assert_eq!(drawn.len(), 1);
        assert_eq!(
            drawn[0].shape,
            doc_theme::GradientShape::Linear { angle: 90.0 }
        );
        assert!(s.customize.session.as_ref().unwrap().text().contains(typed));

        // A bad one is refused with why, and the drawn value stays.
        let err = s
            .customize_set("glass.accent", "linear(90deg)")
            .unwrap_err();
        assert!(err.contains("no colours"), "{err}");
        assert_eq!(s.customize.errors.get("glass.accent"), Some(&err));
        assert_eq!(s.theme().tokens.glass.accent.len(), 1);

        s.customize_reset("glass.accent");
        assert_eq!(s.theme().tokens.glass.accent, prism_accent);
        assert_eq!(
            row(&s, "glass.accent").from,
            ValueFrom::Theme("Prism".into())
        );
        let text = s.customize.session.as_ref().unwrap().text();
        assert!(!text.contains("accent ="), "{text}");
    }

    #[test]
    fn undo_and_redo_keys_leave_a_field_being_typed_in_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        s.customize_set("row.radius", "3").unwrap();
        let z = rune::KeyEvent {
            key: rune::Key::Command('z'),
            mods: rune::Mods::default(),
        };
        let mut typing = TextEdit::new("4");
        typing.focused = true;
        s.customize.drafts.insert("row.radius".into(), typing);
        assert!(!s.customize_window_key("", &z));
        assert_eq!(s.theme().t.row.radius, 3.0);
        s.customize.drafts.clear();
        assert!(s.customize_window_key("", &z));
        assert_eq!(s.theme().t.row.radius, 9.0);
    }
}
