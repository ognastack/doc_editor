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

use doc_kernel::theme_edit::{EditTarget, ThemeEditSession};
use doc_kernel::themes::{Editable, prefs_from};
use doc_storage::themes::{read_theme_file, save_theme_file};
use doc_theme::{Kind, Origin, Rgba, Scale, Scope, Slot, Tokens, number_range, scale_of};
use rune::TextEdit;

use super::{AppState, WakeKind};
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
    pub fn label(&self) -> String {
        match self {
            ValueFrom::Here => "This file".into(),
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
        Kind::Pair | Kind::Shadows => Editor::Text,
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
        }
        self.windows.registry.open(WindowContent::Customize, None);
        self.ensure_customize_session();
    }

    /// Edit snippet `id` (none: the theme in use again).
    pub fn customize_snippet(&mut self, id: Option<&str>) {
        if self.customize.snippet.as_deref() == id {
            return;
        }
        self.customize_flush();
        self.customize.snippet = id.map(str::to_owned);
        self.customize.group = None;
        self.customize.drafts.clear();
        self.customize.errors.clear();
        self.ensure_customize_session();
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
                self.customize_flush();
                self.customize.session = None;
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
        self.customize_flush();
        self.customize.drafts.clear();
        self.customize.errors.clear();
        match read_theme_file(&path) {
            Ok(text) => {
                let shown = shown_path(&path);
                self.customize.session =
                    Some(ThemeEditSession::new(edit_target, path, shown, text));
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
                self.customize_flush();
                self.customize.session = None;
                self.customize.drafts.clear();
                self.customize.errors.clear();
                self.customize.snippet = None;
                return true;
            }
            return false;
        }
        let before = self.customize.session.as_ref().map(|s| s.path.clone());
        self.ensure_customize_session();
        let mut changed = before != self.customize.session.as_ref().map(|s| s.path.clone());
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

    /// Write the edited file now, if it has edits not written.
    pub fn customize_flush(&mut self) {
        let Some(session) = &mut self.customize.session else {
            return;
        };
        if !session.unsaved() {
            return;
        }
        let text = session.text().to_owned();
        match save_theme_file(&session.path, &text) {
            Ok(()) => {
                session.saved(&text);
                self.customize.last_write = Some(Instant::now());
                self.customize.notice = None;
            }
            Err(e) => {
                let msg = format!("Couldn't save {}: {e}", session.path.display());
                self.customize.notice = Some(msg.clone());
                self.set_status(msg);
            }
        }
    }

    /// Theme files were read again: the edited one, if changed by another editor and not here,
    /// is taken as it is now; edits not written yet stay drawn.
    pub(crate) fn customize_files_reloaded(&mut self) {
        let Some(session) = &mut self.customize.session else {
            return;
        };
        if let Ok(text) = read_theme_file(&session.path)
            && session.file_changed(&text)
        {
            self.customize.drafts.clear();
            self.customize.errors.clear();
        }
        if session.unsaved() {
            self.customize_draw_edits();
        }
    }

    /// Draw the edited file as it is now (saved or not).
    fn customize_draw_edits(&mut self) {
        let Some(session) = &self.customize.session else {
            return;
        };
        let (doc, _) = session.doc();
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
                self.customize.drafts.remove(key);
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

    /// Use what was typed in `key`'s field (Return, or leaving it).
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
            self.customize.drafts.remove(key);
            self.customize.errors.remove(key);
            return;
        }
        let _ = self.customize_set(key, &text);
    }

    /// Take `key` out of the file (the mode shown first, else both), so the value it builds
    /// on shows again.
    pub fn customize_reset(&mut self, key: &str) {
        let dark = self.customize_dark();
        let Some(session) = &mut self.customize.session else {
            return;
        };
        let (doc, _) = session.doc();
        let mode_entries = if dark { &doc.dark } else { &doc.light };
        let scope = if mode_entries.iter().any(|e| e.key == key) {
            Scope::of_mode(dark)
        } else {
            Scope::Shared
        };
        match session.reset(scope, key) {
            Ok(true) => {
                self.customize.drafts.remove(key);
                self.customize.errors.remove(key);
                self.customize_edited();
            }
            Ok(false) => {}
            Err(e) => {
                self.customize.errors.insert(key.to_owned(), e);
            }
        }
    }

    pub fn customize_undo(&mut self) {
        if self.customize.session.as_mut().is_some_and(|s| s.undo()) {
            self.customize.drafts.clear();
            self.customize.errors.clear();
            self.customize_edited();
        }
    }

    pub fn customize_redo(&mut self) {
        if self.customize.session.as_mut().is_some_and(|s| s.redo()) {
            self.customize.drafts.clear();
            self.customize.errors.clear();
            self.customize_edited();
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
            self.customize.drafts.clear();
            self.customize.errors.clear();
            self.customize_edited();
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
        // One resolve per mode, and one look at where values come from.
        let worked = |d: bool| -> Tokens {
            let (t, _) = reg.resolve(&theme_id, &styles, d, &prefs);
            t.densified()
        };
        let mut shown = worked(dark);
        let mut other = worked(!dark);
        let prov = reg.provenance(&theme_id, &styles, dark, &prefs);

        // What the edited file sets, for each mode.
        let file_doc = self.customize.session.as_ref().map(|s| s.doc().0);
        let file_doc = file_doc.as_ref().or_else(|| match &snippet {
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
                    None => ValueFrom::Theme("Classic".into()),
                },
                Some(Origin::Snippet(i)) => match prov.snippets.get(i) {
                    Some((id, _)) if snippet.as_deref() == Some(id) => ValueFrom::Here,
                    Some((_, name)) => ValueFrom::Snippet(name.clone()),
                    None => ValueFrom::Theme("Classic".into()),
                },
                Some(Origin::Prefs) => ValueFrom::Choice,
                None => ValueFrom::Theme("Classic".into()),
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
        for (i, r) in model.rows.iter().enumerate() {
            if key.group.as_deref().is_some_and(|g| g != r.group) {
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
}
