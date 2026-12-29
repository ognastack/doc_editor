//! The app's look: the theme registry, the user's appearance choices, and the theme built from
//! them, built once and shared by every window until something it depends on changes.
//!
//! What it depends on is in [`ThemeKey`]: the mode as drawn (light or dark, after following
//! the system), a generation that every change bumps (a theme picked, a choice changed, a
//! theme file edited on disk), and the theme drawn, which differs from the chosen one while the
//! theme picker previews another.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use doc_kernel::themes::{
    ThemeRegistry, ThemeSources, VAULT_THEME_ID, active_theme_id, prefs_from, snippet_template,
};
use doc_storage::config::{AppearanceMode, CornerChoice, DensityChoice, PaneChoice, ThemeMode};
use doc_storage::themes::{
    ThemeWatcher, create_theme_file, ensure_theme_dirs, new_theme_path, styles_dir, themes_dir,
};
use doc_theme::{CLASSIC_ID, Diagnostic, Prefs, Severity};
use rune::{ColorScheme, TextEdit};

use super::{AppState, PaletteMode};
use crate::theme::EditorTheme;

/// What a built theme depends on: the mode it is drawn in, how many times the theme itself
/// was changed (a new theme picked, a choice changed, a theme file edited), and which theme is
/// drawn (the picker's highlighted one while it previews). Anything drawn from the theme and
/// kept between frames (a memoised preview, the terminal's rows) keeps this key with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeKey {
    /// The mode as drawn: under "follow the system", the system's.
    pub mode: ThemeMode,
    pub generation: u64,
    /// A hash of the drawn theme's id.
    pub drawn: u64,
}

/// FNV-1a of `id`: the same on every run, so a key is too.
fn id_hash(id: &str) -> u64 {
    id.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The Appearance window's text fields, while being typed in.
#[derive(Default)]
pub struct AppearanceDrafts {
    pub accent: TextEdit,
    pub ui_font: TextEdit,
    pub mono_font: TextEdit,
    pub editor_size: TextEdit,
    pub prose_width: TextEdit,
    /// Why the last value typed couldn't be used, per field.
    pub errors: HashMap<&'static str, String>,
}

/// The accent colours Appearance offers: a label, and the palette colour it names, which has a
/// value for each mode (so a choice made in the light mode is right in the dark one too).
pub const ACCENT_PRESETS: [(&str, &str); 7] = [
    ("Red", "red"),
    ("Yellow", "yellow"),
    ("Green", "green"),
    ("Cyan", "cyan"),
    ("Blue", "azure"),
    ("Purple", "violet"),
    ("Magenta", "magenta"),
];

/// The theme built for the current [`ThemeKey`], the themes it can be built from, and what
/// was wrong with them.
#[derive(Default)]
pub struct LookState {
    /// Bumped by [`AppState::theme_changed`].
    pub generation: u64,
    built: RefCell<Option<(ThemeKey, String, Rc<EditorTheme>)>>,
    /// Problems found the last time the theme was built (values that didn't work out).
    built_problems: RefCell<Vec<Diagnostic>>,
    /// Every problem, as listed, for the key it was gathered at.
    problems: RefCell<Option<(ThemeKey, Rc<Vec<Diagnostic>>)>>,
    /// Every theme and style snippet.
    pub registry: ThemeRegistry,
    /// Where theme files are read from.
    pub sources: ThemeSources,
    watcher: Option<ThemeWatcher>,
    /// Whether the system is in dark mode, as the main window last saw it.
    system_dark: Cell<bool>,
    /// The system's mode changed since `poll` last looked: every window is drawn again.
    system_dark_changed: Cell<bool>,
    /// Built themes for the theme cards and the picker, by theme and mode, for the current
    /// generation.
    previews: RefCell<(u64, HashMap<(String, bool), Rc<EditorTheme>>)>,
    /// The window chrome scheme last asked of the system.
    applied_scheme: Option<ColorScheme>,
    /// The problems last reported in the status bar, so each new set is said once.
    reported: Vec<Diagnostic>,
    /// The theme highlighted in the theme picker, by id (so a reload or a new query keeps it).
    pub picker_highlight: Option<String>,
    /// `--safe-appearance`: Classic, with no snippets or choices, for this run.
    pub safe: bool,
    /// The plugins' themes as last taken from the kernel, by its revision.
    pub plugin_themes_seen: u64,
    /// What the design values plugins read were last worked out for, and how many times.
    pub tokens_published: Option<(ThemeKey, String)>,
    pub tokens_revision: u64,
    /// The values plugins read changed and their blocks weren't drawn again yet: set where the
    /// values are worked out, cleared only by `follow_theme_in_plugins`.
    pub tokens_dirty: bool,
    pub drafts: AppearanceDrafts,
}

/// A theme the picker or the Appearance window lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeChoice {
    pub id: String,
    pub name: String,
    /// "Built in", "Yours", "This vault", or the name of the plugin it comes from.
    pub source: String,
}

/// The title bars' scheme for `mode`.
pub fn color_scheme_for(mode: AppearanceMode) -> ColorScheme {
    match mode {
        AppearanceMode::System => ColorScheme::System,
        AppearanceMode::Light => ColorScheme::Light,
        AppearanceMode::Dark => ColorScheme::Dark,
    }
}

/// `base`, or `base 2`, `base 3`… : the first that `taken` doesn't hold.
fn unique_name(base: &str, taken: &[String]) -> String {
    (1..)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base} {n}")
            }
        })
        .find(|name| !taken.iter().any(|t| t.eq_ignore_ascii_case(name)))
        .unwrap_or_else(|| base.to_owned())
}

impl AppState {
    /// What the current theme depends on.
    pub fn theme_key(&self) -> ThemeKey {
        ThemeKey {
            mode: self.theme_mode(),
            generation: self.look.generation,
            drawn: id_hash(&self.active_theme_id()),
        }
    }

    /// The mode the app is drawn in: the chosen one, or the system's when following it.
    pub fn theme_mode(&self) -> ThemeMode {
        self.kernel
            .config
            .appearance
            .mode
            .resolve(self.look.system_dark.get())
    }

    /// Tell the look whether the system is in dark mode: the main window's view does, from
    /// `Cx::system_dark` (the toolkit tells only a view). A change wakes the app, and the next
    /// `poll` draws every window again in it ([`Self::take_system_dark_change`]).
    pub fn see_system_dark(&self, dark: bool) {
        if self.look.system_dark.replace(dark) != dark {
            self.look.system_dark_changed.set(true);
            if let Some(wake) = &self.waker {
                wake();
            }
        }
    }

    /// Whether the system's mode changed since the last call.
    pub fn take_system_dark_change(&self) -> bool {
        self.look.system_dark_changed.replace(false)
    }

    /// The theme in use: the open vault's when allowed, else the chosen one; while the
    /// theme picker is open, the highlighted one.
    pub fn active_theme_id(&self) -> String {
        if self.palette.mode == Some(PaletteMode::ThemePicker)
            && !self.look.safe
            && let Some(id) = &self.look.picker_highlight
            && self.look.registry.get(id).is_some()
        {
            return id.clone();
        }
        self.chosen_theme_id()
    }

    /// The theme in use, leaving the picker's preview out.
    pub fn chosen_theme_id(&self) -> String {
        if self.look.safe {
            return CLASSIC_ID.to_owned();
        }
        active_theme_id(
            &self.look.registry,
            &self.kernel.config.appearance,
            self.kernel.vault_root(),
        )
    }

    /// The current theme: built the first time it's asked for after its key changes, and
    /// shared after that.
    pub fn theme(&self) -> Rc<EditorTheme> {
        let key = self.theme_key();
        let id = self.active_theme_id();
        let mut built = self.look.built.borrow_mut();
        match &*built {
            Some((k, built_id, theme)) if *k == key && *built_id == id => theme.clone(),
            _ => {
                let (theme, problems) = self.build_theme(&id, key.mode.is_dark(), true);
                let theme = Rc::new(theme);
                *built = Some((key, id, theme.clone()));
                *self.look.built_problems.borrow_mut() = problems;
                theme
            }
        }
    }

    /// Theme `id` with the user's choices (and their accent, with `accent`) and snippets.
    fn build_theme(&self, id: &str, dark: bool, accent: bool) -> (EditorTheme, Vec<Diagnostic>) {
        let a = &self.kernel.config.appearance;
        let (styles, prefs) = if self.look.safe {
            (Vec::new(), Prefs::default())
        } else {
            let mut prefs = prefs_from(a);
            if !accent {
                prefs.accent = None;
            }
            // A font chosen once and since uninstalled gives way to the theme's own (Modern's
            // JetBrains Mono, say), not to the toolkit's.
            for font in [&mut prefs.ui_font, &mut prefs.mono_font] {
                if font
                    .as_deref()
                    .is_some_and(|f| !crate::theme::font_exists(f))
                {
                    *font = None;
                }
            }
            (a.styles.clone(), prefs)
        };
        let (tokens, problems) = self.look.registry.resolve(id, &styles, dark, &prefs);
        (EditorTheme::from_tokens(&tokens), problems)
    }

    /// Theme `id` in the `dark` or light mode, with the user's choices but its own accent, for
    /// a theme card or a picker row: built once per generation.
    pub fn theme_preview(&self, id: &str, dark: bool) -> Rc<EditorTheme> {
        let mut previews = self.look.previews.borrow_mut();
        if previews.0 != self.look.generation {
            *previews = (self.look.generation, HashMap::new());
        }
        previews
            .1
            .entry((id.to_owned(), dark))
            .or_insert_with(|| Rc::new(self.build_theme(id, dark, false).0))
            .clone()
    }

    /// Theme `id` in the `dark` or light mode exactly as it would be drawn (the user's accent
    /// too), built now and not kept.
    pub(crate) fn theme_preview_with_accent(&self, id: &str, dark: bool) -> Rc<EditorTheme> {
        Rc::new(self.build_theme(id, dark, true).0)
    }

    /// The theme itself changed (not only the mode): the next frame builds it again, and
    /// everything kept from the old one is drawn again.
    pub fn theme_changed(&mut self) {
        self.look.generation += 1;
    }

    /// Every problem with the theme files and the current theme, sorted by file and place,
    /// without repeats: gathered once per [`ThemeKey`].
    pub fn theme_problems(&self) -> Rc<Vec<Diagnostic>> {
        // Build first, so the problems are the current theme's.
        let _ = self.theme();
        let key = self.theme_key();
        if let Some((k, list)) = &*self.look.problems.borrow()
            && *k == key
        {
            return list.clone();
        }
        let mut all = self.look.registry.problems();
        all.extend(self.look.built_problems.borrow().iter().cloned());
        doc_theme::sort_problems(&mut all);
        let list = Rc::new(all);
        *self.look.problems.borrow_mut() = Some((key, list.clone()));
        list
    }

    /// Every theme, as the picker and the Appearance window list them: built in first.
    pub fn theme_choices(&self) -> Vec<ThemeChoice> {
        self.look
            .registry
            .themes()
            .iter()
            .map(|e| ThemeChoice {
                id: e.id.clone(),
                name: e.name(),
                source: e.source.label(),
            })
            .collect()
    }

    /// The themes the picker shows for its query.
    pub fn theme_picker_items(&self) -> Vec<ThemeChoice> {
        let q = self.palette.query.text.trim().to_lowercase();
        self.theme_choices()
            .into_iter()
            .filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q))
            .collect()
    }

    // ----------------------------------------------------------------------------------------
    // The theme picker.

    /// Open the theme picker on the theme in use, so nothing changes until another is
    /// highlighted.
    pub fn open_theme_picker(&mut self, tx: &mut rune::Tx) {
        self.open_palette(PaletteMode::ThemePicker, tx);
        self.theme_picker_opened();
    }

    /// The picker just opened: its highlight is the theme in use.
    pub fn theme_picker_opened(&mut self) {
        let chosen = self.chosen_theme_id();
        self.look.picker_highlight = Some(chosen);
        self.sync_theme_picker();
    }

    /// The picker's highlight moved to row `palette.selected`.
    pub fn theme_picker_moved(&mut self) {
        self.look.picker_highlight = self
            .theme_picker_items()
            .get(self.palette.selected)
            .map(|c| c.id.clone());
    }

    /// The picker's query changed: the first match is highlighted (none, with no match: the
    /// theme in use is drawn).
    pub fn theme_picker_query_changed(&mut self) {
        self.palette.selected = 0;
        self.theme_picker_moved();
    }

    /// Put the picker's row on its highlighted theme, after the list changed (a reload); a
    /// theme that is gone gives way to the first row.
    pub(crate) fn sync_theme_picker(&mut self) {
        if self.palette.mode != Some(PaletteMode::ThemePicker) {
            return;
        }
        let items = self.theme_picker_items();
        match items
            .iter()
            .position(|c| Some(&c.id) == self.look.picker_highlight.as_ref())
        {
            Some(i) => self.palette.selected = i,
            None => {
                self.palette.selected = 0;
                self.look.picker_highlight = items.first().map(|c| c.id.clone());
            }
        }
    }

    // ----------------------------------------------------------------------------------------
    // Where themes come from.

    /// Read themes from `config_dir`'s `themes` and `styles` folders (none: built-in themes
    /// only, as in tests and scenes), and from the open vault.
    pub fn use_theme_dir(&mut self, config_dir: Option<&Path>) {
        self.look.sources.themes_dir = config_dir.map(themes_dir);
        self.look.sources.styles_dir = config_dir.map(styles_dir);
        self.set_theme_vault_sources();
        self.reload_themes_quietly();
    }

    /// The open vault, and whether the user allowed its theme, as the sources have them.
    fn set_theme_vault_sources(&mut self) {
        let root = self.kernel.vault_root().map(Path::to_path_buf);
        self.look.sources.vault_allowed = root
            .as_deref()
            .is_some_and(|r| self.kernel.config.appearance.vault_theme_choice(r) == Some(true));
        self.look.sources.vault_root = root;
    }

    /// The vault changed: its own theme (if any, and allowed) is read, and watched.
    pub(crate) fn theme_vault_changed(&mut self) {
        let before = self.look.sources.clone();
        self.set_theme_vault_sources();
        if self.look.sources != before {
            self.reload_themes_quietly();
            if self.look.watcher.is_some() {
                self.start_theme_watcher();
            }
        }
    }

    /// Watch the theme folders (and the vault's theme), waking the app when they change.
    pub fn start_theme_watcher(&mut self) {
        let wake = self.waker.clone().map(|w| {
            let f: Arc<dyn Fn() + Send + Sync> = Arc::new(move || w());
            f
        });
        // The folders are made, so a theme put there later is seen.
        let dirs: Vec<&Path> = [&self.look.sources.themes_dir, &self.look.sources.styles_dir]
            .into_iter()
            .flatten()
            .map(PathBuf::as_path)
            .collect();
        let _ = ensure_theme_dirs(dirs);
        let dirs = self.look.sources.watched_dirs();
        self.look.watcher = ThemeWatcher::start(&dirs, wake).ok();
    }

    /// Theme files changed on disk (or the system's mode did): read them again. Returns
    /// whether anything changed, so every window is drawn again.
    pub fn poll_themes(&mut self) -> bool {
        let mut changed = self.take_system_dark_change();
        if self.look.watcher.as_ref().is_some_and(|w| w.take_changed()) {
            // A vault's `.doc-editor` folder made since watching began is watched from now.
            if self
                .look
                .watcher
                .as_ref()
                .is_some_and(|w| w.needs_restart())
            {
                self.start_theme_watcher();
            }
            self.reload_themes();
            changed = true;
        }
        changed
    }

    /// Read every theme file again and rebuild the theme; problems are said in the status
    /// bar, each new set once.
    pub fn reload_themes(&mut self) {
        self.reload_themes_quietly();
        let problems = self.theme_problems();
        if problems.is_empty() {
            self.look.reported.clear();
            // The Customize editor's own saves aren't news.
            if !self.customize.wrote_recently() {
                self.set_status("Themes reloaded");
            }
        } else if *problems != self.look.reported {
            self.look.reported = problems.to_vec();
            let errors = problems
                .iter()
                .filter(|p| p.severity == Severity::Error)
                .count();
            let first = &problems[0];
            self.set_status(format!(
                "Theme files: {} {} ({} errors) · {} · see Appearance",
                problems.len(),
                if problems.len() == 1 {
                    "problem"
                } else {
                    "problems"
                },
                errors,
                first
            ));
        }
    }

    fn reload_themes_quietly(&mut self) {
        self.look.registry.load(&self.look.sources);
        // Edits the Customize editor hasn't written yet stay drawn.
        self.customize_files_reloaded();
        self.theme_changed();
        self.sync_theme_picker();
    }

    // ----------------------------------------------------------------------------------------
    // The user's choices.

    /// Save the appearance choices: only them, over whatever else the config file has. A
    /// save that fails is said in the status bar.
    fn persist_appearance(&mut self) {
        if self.persist_enabled
            && let Some(path) = &self.config_path
            && let Err(e) = self.kernel.config.save_appearance_to(path)
        {
            self.set_status(format!("Couldn't save the appearance settings: {e}"));
        }
    }

    fn appearance_changed(&mut self) {
        self.theme_changed();
        self.persist_appearance();
    }

    /// Change the appearance choices with `f`; nothing happens (no rebuild, no save) when
    /// that changes nothing.
    pub(crate) fn change_appearance(
        &mut self,
        f: impl FnOnce(&mut doc_storage::config::AppearancePreferences),
    ) {
        let before = self.kernel.config.appearance.clone();
        f(&mut self.kernel.config.appearance);
        if self.kernel.config.appearance != before {
            self.appearance_changed();
        }
    }

    /// Use theme `id` (picking the vault's own theme allows it for this vault; picking
    /// another while it is in use stops using it).
    pub fn select_theme(&mut self, id: &str) {
        let root = self.kernel.vault_root().map(Path::to_path_buf);
        let id = id.to_owned();
        self.change_appearance(|a| {
            if id == VAULT_THEME_ID {
                if let Some(root) = &root {
                    a.set_vault_theme_choice(root, true);
                }
            } else {
                if let Some(root) = &root
                    && a.vault_theme_choice(root) == Some(true)
                {
                    a.set_vault_theme_choice(root, false);
                }
                a.theme = id.clone();
            }
        });
        self.vault_choice_changed();
        let name = self
            .look
            .registry
            .get(&id)
            .map(|e| e.name())
            .unwrap_or_else(|| id.clone());
        self.set_status(format!("Theme: {name}"));
    }

    /// The vault theme's choice may have changed: read (or drop) its theme to match.
    fn vault_choice_changed(&mut self) {
        let before = self.look.sources.vault_allowed;
        self.set_theme_vault_sources();
        if self.look.sources.vault_allowed != before {
            self.reload_themes_quietly();
        }
    }

    pub fn set_appearance_mode(&mut self, mode: AppearanceMode) {
        self.change_appearance(|a| a.mode = mode);
    }

    /// System, then Light, then Dark.
    pub fn cycle_appearance_mode(&mut self) {
        let next = self.kernel.config.appearance.mode.cycle();
        self.set_appearance_mode(next);
        self.set_status(match next {
            AppearanceMode::System => "Appearance follows the system",
            AppearanceMode::Light => "Light appearance",
            AppearanceMode::Dark => "Dark appearance",
        });
    }

    pub fn set_density(&mut self, density: Option<DensityChoice>) {
        self.change_appearance(|a| a.density = density);
    }

    pub fn set_corners(&mut self, corners: CornerChoice) {
        self.change_appearance(|a| a.corners = corners);
    }

    /// Flat or card panes over the theme's own (`ThemeDefault`).
    pub fn set_panes(&mut self, panes: PaneChoice) {
        self.change_appearance(|a| a.panes = panes);
    }

    /// Use `accent` over the theme's: a colour (hex or `oklch(…)`), or the palette name of one
    /// of [`ACCENT_PRESETS`] (which has a value for each mode); the theme's own with `None`. A
    /// colour that can't be read is refused, with why; a usable one clears the field's error.
    pub fn set_accent(&mut self, accent: Option<&str>) -> Result<(), String> {
        let accent = accent.map(str::trim).filter(|a| !a.is_empty());
        if let Some(a) = accent {
            match doc_theme::parse_color(a) {
                Err(e) => return Err(format!("Not a colour: {e}")),
                Ok(doc_theme::ColorExpr::Lit(_)) => {}
                Ok(doc_theme::ColorExpr::Name(n))
                    if ACCENT_PRESETS.iter().any(|(_, name)| *name == n) => {}
                Ok(_) => return Err("Write the colour itself: #rrggbb or oklch(L C H)".into()),
            }
        }
        self.look.drafts.errors.remove("accent");
        self.change_appearance(|a| a.accent = accent.map(str::to_owned));
        Ok(())
    }

    /// Use font family `name` for the UI (`mono`: for code and the editor), or the theme's
    /// with `None`. A family that isn't installed is refused.
    pub fn set_font(&mut self, mono: bool, name: Option<&str>) -> Result<(), String> {
        let name = name.map(str::trim).filter(|n| !n.is_empty());
        if let Some(n) = name
            && !crate::theme::font_exists(n)
        {
            return Err(format!("“{}” isn't an installed font", doc_theme::shown(n)));
        }
        self.look
            .drafts
            .errors
            .remove(if mono { "mono_font" } else { "ui_font" });
        self.change_appearance(|a| {
            let slot = if mono {
                &mut a.mono_font
            } else {
                &mut a.ui_font
            };
            *slot = name.map(str::to_owned);
        });
        Ok(())
    }

    /// The editor's text size in points (6–48), or the theme's with `None`.
    pub fn set_editor_font_size(&mut self, size: Option<f32>) -> Result<(), String> {
        if let Some(s) = size
            && !(6.0..=48.0).contains(&s)
        {
            return Err("Use a size from 6 to 48".into());
        }
        self.look.drafts.errors.remove("editor_size");
        self.change_appearance(|a| a.editor_font_size = size);
        Ok(())
    }

    /// The rendered note's column width in points (360–2000), or the theme's with `None`.
    pub fn set_prose_width(&mut self, width: Option<f32>) -> Result<(), String> {
        if let Some(w) = width
            && !(360.0..=2000.0).contains(&w)
        {
            return Err("Use a width from 360 to 2000".into());
        }
        self.look.drafts.errors.remove("prose_width");
        self.change_appearance(|a| a.prose_width = width);
        Ok(())
    }

    /// Switch style snippet `id` on (at the end of the list) or off.
    pub fn toggle_style(&mut self, id: &str) {
        self.change_appearance(|a| {
            if let Some(i) = a.styles.iter().position(|s| s == id) {
                a.styles.remove(i);
            } else {
                a.styles.push(id.to_owned());
            }
        });
    }

    /// Back to Classic with none of the choices over it (no accent, fonts, sizes or
    /// snippets) and without the vault's theme; the mode stays. The way out of a theme that
    /// makes the app hard to use.
    pub fn reset_appearance(&mut self) {
        let root = self.kernel.vault_root().map(Path::to_path_buf);
        self.change_appearance(|a| {
            let mode = a.mode;
            let vault_themes = std::mem::take(&mut a.vault_themes);
            *a = doc_storage::config::AppearancePreferences {
                theme: CLASSIC_ID.to_owned(),
                mode,
                vault_themes,
                ..Default::default()
            };
            if let Some(root) = &root
                && a.vault_theme_choice(root) == Some(true)
            {
                a.set_vault_theme_choice(root, false);
            }
        });
        self.vault_choice_changed();
        self.reset_appearance_drafts();
        self.set_status("Appearance reset to Classic");
    }

    /// Draw this run in Classic, ignoring the chosen theme, snippets and choices
    /// (`--safe-appearance`); nothing is saved or changed.
    pub fn use_safe_appearance(&mut self) {
        self.look.safe = true;
        self.theme_changed();
        self.set_status("Safe appearance: Classic, without your theme and snippets, for this run");
    }

    /// Accent colours to pick from: the label, the palette name saved, and the colour as
    /// drawn in the current theme and mode.
    pub fn accent_presets(&self) -> Vec<(&'static str, &'static str, rune::Color)> {
        let theme = self.theme();
        let p = &theme.t.palette;
        ACCENT_PRESETS
            .iter()
            .map(|(label, name)| {
                let color = match *name {
                    "red" => p.red,
                    "yellow" => p.yellow,
                    "green" => p.green,
                    "cyan" => p.cyan,
                    "azure" => p.azure,
                    "violet" => p.violet,
                    _ => p.magenta,
                };
                (*label, *name, color)
            })
            .collect()
    }

    /// Whether the open vault has a theme the user hasn't said yes or no to.
    pub fn vault_theme_offered(&self) -> bool {
        match self.kernel.vault_root() {
            Some(root) => {
                self.look.registry.vault_has_theme()
                    && self
                        .kernel
                        .config
                        .appearance
                        .vault_theme_choice(root)
                        .is_none()
            }
            None => false,
        }
    }

    /// Whether the open vault has a theme of its own, allowed or not.
    pub fn vault_has_theme(&self) -> bool {
        self.kernel.vault_root().is_some() && self.look.registry.vault_has_theme()
    }

    /// Whether the open vault's theme is in use.
    pub fn vault_theme_in_use(&self) -> bool {
        self.kernel
            .vault_root()
            .is_some_and(|r| self.kernel.config.appearance.vault_theme_choice(r) == Some(true))
    }

    /// Use the open vault's own theme (`true`), or keep the user's and stop asking (`false`).
    pub fn choose_vault_theme(&mut self, use_it: bool) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.change_appearance(|a| a.set_vault_theme_choice(&root, use_it));
        self.vault_choice_changed();
        self.set_status(if use_it {
            "Using this vault's theme"
        } else {
            "Keeping your theme in this vault"
        });
    }

    /// The window chrome scheme to ask of the system, when it differs from the last one
    /// asked: windows' title bars follow the app's mode.
    pub fn color_scheme_change(&mut self) -> Option<ColorScheme> {
        let want = color_scheme_for(self.kernel.config.appearance.mode);
        (self.look.applied_scheme != Some(want)).then(|| {
            self.look.applied_scheme = Some(want);
            want
        })
    }

    /// Open (or focus) the Appearance window, its fields filled from the choices.
    pub fn open_appearance(&mut self) {
        let open = self
            .windows
            .registry
            .entries()
            .iter()
            .any(|e| e.content == crate::windows::WindowContent::Appearance);
        if !open {
            self.reset_appearance_drafts();
        }
        self.windows
            .registry
            .open(crate::windows::WindowContent::Appearance, None);
    }

    // ----------------------------------------------------------------------------------------
    // Theme files.

    /// A new theme file in the user's themes folder, made from the theme in use (see
    /// [`ThemeRegistry::duplicate_text`]), named so no theme has its name already ("My
    /// Classic", then "My Classic 2"); it is read and picked at once. Returns its path.
    pub fn duplicate_current_theme(&mut self) -> Result<PathBuf, String> {
        let dir = self
            .look
            .sources
            .themes_dir
            .clone()
            .ok_or("There's no themes folder")?;
        let base_id = self.chosen_theme_id();
        let base_name = self
            .look
            .registry
            .get(&base_id)
            .map(|e| e.name())
            .unwrap_or_else(|| "Classic".into());
        let base = doc_theme::clean_name(&base_name);
        let base = if base.starts_with("My ") {
            base
        } else {
            format!("My {base}")
        };
        let taken: Vec<String> = self.theme_choices().into_iter().map(|c| c.name).collect();
        let name = unique_name(&base, &taken);
        let path = new_theme_path(&dir, &name);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = self.look.registry.duplicate_text(&name, &base_id);
        create_theme_file(&path, &text)
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
        self.reload_themes_quietly();
        self.select_theme(&format!("user:{stem}"));
        self.set_status(format!(
            "Made {}: edit it, and the app follows",
            path.display()
        ));
        Ok(path)
    }

    /// A new style snippet in the user's styles folder, switched off, with a name no snippet
    /// has yet. Returns its path, to open.
    pub fn new_style_snippet(&mut self) -> Result<PathBuf, String> {
        let dir = self
            .look
            .sources
            .styles_dir
            .clone()
            .ok_or("There's no styles folder")?;
        let taken: Vec<String> = self
            .look
            .registry
            .styles()
            .iter()
            .map(|s| s.name())
            .collect();
        let name = unique_name("My snippet", &taken);
        let path = new_theme_path(&dir, &name);
        create_theme_file(&path, &snippet_template(&name))
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
        self.reload_themes_quietly();
        self.set_status(format!("Made {}", path.display()));
        Ok(path)
    }

    /// Open the themes folder (`styles`: the snippets folder) in the file manager, making it
    /// first.
    pub fn open_theme_folder(&mut self, styles: bool, tx: &mut rune::Tx) {
        let dir = if styles {
            self.look.sources.styles_dir.clone()
        } else {
            self.look.sources.themes_dir.clone()
        };
        let Some(dir) = dir else {
            self.set_status("There's no themes folder");
            return;
        };
        if let Err(e) = ensure_theme_dirs([dir.as_path()]) {
            self.set_status(format!("Couldn't make {}: {e}", dir.display()));
            return;
        }
        if let Err(e) = tx.open_path(&dir) {
            self.set_status(format!("Couldn't open {}: {e}", dir.display()));
        }
    }

    /// What the Appearance window's field `field` shows for the saved choice.
    fn saved_field_text(&self, field: &str) -> String {
        let a = &self.kernel.config.appearance;
        let num = |v: Option<f32>| v.map(|v| format!("{v}")).unwrap_or_default();
        match field {
            // A preset accent is shown by its swatch, not as text.
            "accent" => a
                .accent
                .clone()
                .filter(|v| !ACCENT_PRESETS.iter().any(|(_, n)| n == v))
                .unwrap_or_default(),
            "ui_font" => a.ui_font.clone().unwrap_or_default(),
            "mono_font" => a.mono_font.clone().unwrap_or_default(),
            "editor_size" => num(a.editor_font_size),
            "prose_width" => num(a.prose_width),
            _ => String::new(),
        }
    }

    /// Fill the Appearance window's fields from the choices.
    pub fn reset_appearance_drafts(&mut self) {
        let field = |name| TextEdit::new(&self.saved_field_text(name));
        self.look.drafts = AppearanceDrafts {
            accent: field("accent"),
            ui_font: field("ui_font"),
            mono_font: field("mono_font"),
            editor_size: field("editor_size"),
            prose_width: field("prose_width"),
            errors: HashMap::new(),
        };
    }

    /// Use what the Appearance window's field `field` holds; a value that can't be used
    /// stays in the field with why. A field left as it was changes nothing.
    pub fn commit_appearance_field(&mut self, field: &'static str) {
        let d = &self.look.drafts;
        let text = match field {
            "accent" => d.accent.text.clone(),
            "ui_font" => d.ui_font.text.clone(),
            "mono_font" => d.mono_font.text.clone(),
            "editor_size" => d.editor_size.text.clone(),
            "prose_width" => d.prose_width.text.clone(),
            _ => return,
        };
        let text = text.trim();
        // Leaving a field as it was changes nothing (and checks nothing: a font saved on
        // another computer isn't refused just for being looked at).
        if text == self.saved_field_text(field).trim() {
            self.look.drafts.errors.remove(field);
            return;
        }
        let number = |t: &str| -> Result<Option<f32>, String> {
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(Some)
                    .ok_or_else(|| "Write a number".to_owned())
            }
        };
        let result = match field {
            // An empty accent field under a picked swatch leaves the swatch's accent.
            "accent" if text.is_empty() && self.preset_accent().is_some() => Ok(()),
            "accent" => self.set_accent(Some(text)),
            "ui_font" => self.set_font(false, Some(text)),
            "mono_font" => self.set_font(true, Some(text)),
            "editor_size" => number(text).and_then(|n| self.set_editor_font_size(n)),
            _ => number(text).and_then(|n| self.set_prose_width(n)),
        };
        match result {
            Ok(()) => {
                self.look.drafts.errors.remove(field);
            }
            Err(e) => {
                self.look.drafts.errors.insert(field, e);
            }
        }
    }

    /// The accent preset in use, by palette name, if the accent is one.
    pub fn preset_accent(&self) -> Option<&'static str> {
        let a = self.kernel.config.appearance.accent.as_deref()?;
        ACCENT_PRESETS
            .iter()
            .find(|(_, n)| *n == a)
            .map(|(_, n)| *n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;
    use std::fs;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            crate::state::classic_config(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn with_theme_dir() -> (AppState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state();
        s.use_theme_dir(Some(dir.path()));
        (s, dir)
    }

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_theme_is_built_once_per_key() {
        let mut s = state();
        s.kernel.config.appearance.mode = AppearanceMode::Dark;
        let a = s.theme();
        assert!(Rc::ptr_eq(&a, &s.theme()), "shared while nothing changes");

        s.set_appearance_mode(AppearanceMode::Light);
        let b = s.theme();
        assert!(!Rc::ptr_eq(&a, &b), "a new mode builds a new theme");
        assert_eq!(b.kit.dark, s.theme_mode().is_dark());

        let key = s.theme_key();
        s.theme_changed();
        assert_ne!(s.theme_key(), key);
        assert!(
            !Rc::ptr_eq(&b, &s.theme()),
            "a changed theme is built again"
        );
    }

    #[test]
    fn following_the_system_rebuilds_when_it_changes() {
        let mut s = state();
        s.set_appearance_mode(AppearanceMode::System);
        s.see_system_dark(false);
        let light = s.theme();
        assert!(!light.kit.dark);
        assert_eq!(s.theme_key().mode, ThemeMode::Light);
        // The system turns dark: the key is the drawn mode, so the theme is built again.
        s.see_system_dark(true);
        let dark = s.theme();
        assert!(dark.kit.dark);
        assert!(!Rc::ptr_eq(&light, &dark));
        // A chosen mode ignores the system.
        s.set_appearance_mode(AppearanceMode::Light);
        assert!(!s.theme().kit.dark);
        // The old toggle cycles System → Light → Dark → System.
        s.set_appearance_mode(AppearanceMode::System);
        s.cycle_appearance_mode();
        assert_eq!(s.kernel.config.appearance.mode, AppearanceMode::Light);
        s.cycle_appearance_mode();
        assert_eq!(s.kernel.config.appearance.mode, AppearanceMode::Dark);
        s.cycle_appearance_mode();
        assert_eq!(s.kernel.config.appearance.mode, AppearanceMode::System);
    }

    #[test]
    fn selecting_a_user_theme_draws_it() {
        let (mut s, dir) = with_theme_dir();
        write(
            dir.path().join("themes/round.toml"),
            "name = \"Round\"\n[palette]\naccent = \"#0f766e\"\n[row]\nradius = 16\n",
        );
        s.reload_themes();
        assert!(
            s.theme_choices()
                .iter()
                .any(|c| c.id == "user:round" && c.name == "Round")
        );
        s.select_theme("user:round");
        assert_eq!(s.kernel.config.appearance.theme, "user:round");
        let t = s.theme();
        assert_eq!(t.t.row.radius, 16.0);
        assert_eq!(
            t.accent,
            crate::theme::color(doc_theme::Rgba::hex(0x0f766e))
        );
    }

    #[test]
    fn editing_a_theme_file_reloads_with_a_new_generation() {
        let (mut s, dir) = with_theme_dir();
        let path = dir.path().join("themes/t.toml");
        write(path.clone(), "name = \"T\"\n[row]\nradius = 3\n");
        s.reload_themes();
        s.select_theme("user:t");
        assert_eq!(s.theme().t.row.radius, 3.0);
        let before = s.theme_key();
        write(path.clone(), "name = \"T\"\n[row]\nradius = 5\n");
        s.reload_themes();
        assert_ne!(s.theme_key().generation, before.generation);
        assert_eq!(s.theme().t.row.radius, 5.0);

        // A broken edit keeps the last good theme and says what's wrong, with where.
        write(path, "name = \"T\"\n[row\n");
        s.reload_themes();
        assert_eq!(s.theme().t.row.radius, 5.0);
        let problems = s.theme_problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].line, 2);
        let status = s
            .status_message
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        assert!(status.contains("Theme files: 1 problem"), "{status}");
    }

    #[test]
    fn the_watcher_reloads_an_edited_theme() {
        let (mut s, dir) = with_theme_dir();
        let path = dir.path().join("themes/live.toml");
        write(path.clone(), "name = \"Live\"\n[row]\nradius = 3\n");
        s.reload_themes();
        s.select_theme("user:live");
        s.start_theme_watcher();
        write(path, "name = \"Live\"\n[row]\nradius = 9\n");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !s.poll_themes() {
            assert!(std::time::Instant::now() < deadline, "the edit is seen");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(s.theme().t.row.radius, 9.0);
    }

    /// The picker as opened by its command (which needs a window's `Tx`; see the views' tests).
    fn open_picker(s: &mut AppState) {
        s.palette.mode = Some(PaletteMode::ThemePicker);
        s.palette.query = TextEdit::new("");
        s.theme_picker_opened();
    }

    fn down(s: &mut AppState) {
        let total = s.theme_picker_items().len();
        s.palette.selected = (s.palette.selected + 1) % total;
        s.theme_picker_moved();
    }

    #[test]
    fn the_picker_previews_and_reverts() {
        let (mut s, dir) = with_theme_dir();
        write(
            dir.path().join("themes/big.toml"),
            "name = \"Big\"\n[row]\nradius = 20\n",
        );
        s.reload_themes();
        let before = s.theme_key();
        open_picker(&mut s);
        assert_eq!(s.theme_key(), before, "opening changes nothing");
        down(&mut s);
        assert_eq!(
            s.active_theme_id(),
            doc_theme::MODERN_ID,
            "the built-ins come first"
        );
        down(&mut s);
        assert_eq!(s.active_theme_id(), doc_theme::PRISM_ID);
        down(&mut s);
        assert_eq!(s.active_theme_id(), "user:big");
        assert_eq!(s.theme().t.row.radius, 20.0, "previewed live");
        // Anything kept with the key (a preview's memo, the terminal's rows) is drawn again.
        let previewing = s.theme_key();
        assert_eq!(previewing.generation, before.generation);
        assert_ne!(previewing, before);
        s.close_palette();
        assert_eq!(s.active_theme_id(), doc_theme::CLASSIC_ID, "reverted");
        assert_eq!(s.theme_key(), before, "and drawn as before again");
        assert_eq!(s.theme().t.row.radius, 7.0);
    }

    #[test]
    fn the_picker_opens_on_the_theme_in_use() {
        let (mut s, dir) = with_theme_dir();
        for name in ["a", "b", "c"] {
            write(
                dir.path().join(format!("themes/{name}.toml")),
                &format!("name = \"{}\"\n", name.to_uppercase()),
            );
        }
        s.reload_themes();
        s.select_theme("user:b");
        open_picker(&mut s);
        let items = s.theme_picker_items();
        assert_eq!(items[s.palette.selected].id, "user:b");
        assert_eq!(s.active_theme_id(), "user:b");
        // No match: nothing is highlighted, and the theme in use is drawn.
        s.palette.query = TextEdit::new("zzz");
        s.theme_picker_query_changed();
        assert!(s.theme_picker_items().is_empty());
        assert_eq!(s.active_theme_id(), "user:b");
    }

    #[test]
    fn a_reload_keeps_the_highlighted_theme() {
        let (mut s, dir) = with_theme_dir();
        write(dir.path().join("themes/m.toml"), "name = \"M\"\n");
        s.reload_themes();
        open_picker(&mut s);
        while s.look.picker_highlight.as_deref() != Some("user:m") {
            down(&mut s);
        }
        // A theme added before it moves it down a row; the highlight stays on it.
        write(dir.path().join("themes/a.toml"), "name = \"A\"\n");
        s.reload_themes();
        assert_eq!(s.theme_picker_items()[s.palette.selected].id, "user:m");
        assert_eq!(s.active_theme_id(), "user:m");
        // The highlighted theme is deleted: the first row is highlighted.
        fs::remove_file(dir.path().join("themes/m.toml")).unwrap();
        s.reload_themes();
        assert_eq!(s.palette.selected, 0);
        assert_eq!(
            s.look.picker_highlight.as_deref(),
            Some(s.theme_picker_items()[0].id.as_str())
        );
    }

    #[test]
    fn escape_leaves_the_config_file_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        crate::state::classic_config().save_to(&path).unwrap();
        let bytes = fs::read(&path).unwrap();
        let mut s = state();
        s.use_theme_dir(Some(dir.path()));
        write(dir.path().join("themes/x.toml"), "name = \"X\"\n");
        s.reload_themes();
        s.persist_enabled = true;
        s.config_path = Some(path.clone());
        open_picker(&mut s);
        down(&mut s);
        down(&mut s);
        let _ = s.theme();
        s.close_palette();
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn a_vault_theme_waits_for_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(vault.join("Welcome.md"), "# Hi\n");
        write(
            vault.join(".doc-editor/theme.toml"),
            "name = \"Work\"\n[row]\nradius = 14\n",
        );
        let mut s = state();
        s.use_theme_dir(None);
        s.open_vault_path(vault.clone());
        assert!(s.vault_theme_offered());
        assert_eq!(s.theme().t.row.radius, 7.0, "not used until allowed");
        s.choose_vault_theme(true);
        assert!(!s.vault_theme_offered());
        assert_eq!(s.active_theme_id(), VAULT_THEME_ID);
        assert_eq!(s.theme().t.row.radius, 14.0);
        // Picking another theme stops using it, and doesn't ask again.
        s.select_theme(doc_theme::CLASSIC_ID);
        assert_eq!(s.theme().t.row.radius, 7.0);
        assert!(!s.vault_theme_offered());
    }

    #[test]
    fn choices_are_checked_and_applied() {
        let mut s = state();
        s.kernel.config.appearance.mode = AppearanceMode::Dark;
        assert!(s.set_accent(Some("not a colour(")).is_err());
        assert!(s.set_accent(Some("accent")).is_err());
        s.set_accent(Some("#ff0066")).unwrap();
        assert_eq!(
            s.theme().accent,
            crate::theme::color(doc_theme::Rgba::hex(0xff0066))
        );
        s.set_accent(None).unwrap();
        assert_eq!(s.kernel.config.appearance.accent, None);
        assert!(s.set_font(false, Some("No Such Font 12345")).is_err());
        assert!(s.set_editor_font_size(Some(200.0)).is_err());
        s.set_editor_font_size(Some(15.0)).unwrap();
        assert_eq!(s.theme().editor_style.size, 15.0);
        s.set_density(Some(DensityChoice::Compact));
        assert!(s.theme().t.row.padding_x < doc_theme::classic(true).row.padding_x);
        s.set_corners(CornerChoice::Sharp);
        assert!(s.theme().t.radius.md < doc_theme::classic(true).radius.md);

        s.look.drafts.prose_width = TextEdit::new("wide");
        s.commit_appearance_field("prose_width");
        assert!(s.look.drafts.errors.contains_key("prose_width"));
        s.look.drafts.prose_width = TextEdit::new("900");
        s.commit_appearance_field("prose_width");
        assert!(s.look.drafts.errors.is_empty());
        assert_eq!(s.theme().t.preview.prose_width, 900.0);
    }

    /// A saved font that is no longer installed falls back to the theme's own font, not the
    /// toolkit's; an installed (or bundled) one is used.
    #[test]
    fn an_uninstalled_saved_font_gives_way_to_the_themes() {
        let mut s = state();
        s.kernel.config.appearance.theme = doc_theme::MODERN_ID.to_owned();
        s.kernel.config.appearance.mono_font = Some("No Such Mono 9000".to_owned());
        s.kernel.config.appearance.ui_font = Some("No Such Sans 9000".to_owned());
        s.theme_changed();
        let fonts = s.theme().t.typography.fonts.clone();
        assert_eq!(fonts.mono.as_deref(), Some("JetBrains Mono"));
        assert_eq!(fonts.ui.as_deref(), Some("Inter"));
        s.kernel.config.appearance.theme = CLASSIC_ID.to_owned();
        s.kernel.config.appearance.mono_font = Some("JetBrains Mono".to_owned());
        s.theme_changed();
        let fonts = s.theme().t.typography.fonts.clone();
        assert_eq!(
            fonts.mono.as_deref(),
            Some("JetBrains Mono"),
            "bundled, so used"
        );
        assert_eq!(fonts.ui, None, "Classic's own");
    }

    #[test]
    fn the_pane_choice_overrides_the_themes_and_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state();
        s.config_path = Some(dir.path().join("config.json"));
        s.persist_enabled = true;
        s.kernel.config.appearance.mode = AppearanceMode::Dark;
        s.select_theme(doc_theme::MODERN_ID);
        assert!(s.theme().cards(), "Modern has card panes");
        s.set_panes(PaneChoice::Flat);
        assert!(!s.theme().cards());
        let saved = doc_storage::config::AppConfig::load_from(&dir.path().join("config.json"))
            .unwrap()
            .appearance;
        assert_eq!(saved.panes, PaneChoice::Flat);
        assert_eq!(saved.theme, doc_theme::MODERN_ID);
        s.select_theme(CLASSIC_ID);
        assert!(!s.theme().cards(), "Classic, flat as chosen");
        s.set_panes(PaneChoice::Cards);
        assert!(s.theme().cards(), "Classic in cards");
        s.set_panes(PaneChoice::ThemeDefault);
        assert!(!s.theme().cards(), "Classic's own: flat");
        s.reset_appearance();
        assert_eq!(s.kernel.config.appearance.panes, PaneChoice::ThemeDefault);
    }

    #[test]
    fn duplicating_makes_a_theme_that_builds_on_the_current_one() {
        let (mut s, dir) = with_theme_dir();
        let path = s.duplicate_current_theme().unwrap();
        assert_eq!(path, dir.path().join("themes/my-classic.toml"));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("extends = \"builtin:classic\""), "{text}");
        assert_eq!(s.kernel.config.appearance.theme, "user:my-classic");
        assert!(s.theme_problems().is_empty());
        // Again: a second file, never over the first.
        let again = s.duplicate_current_theme().unwrap();
        assert_ne!(again, path);
        assert!(
            fs::read_to_string(&again)
                .unwrap()
                .contains("extends = \"user:my-classic\"")
        );
    }

    #[test]
    fn snippets_switch_on_and_off() {
        let (mut s, dir) = with_theme_dir();
        write(dir.path().join("styles/tight.toml"), "[row]\nradius = 1\n");
        s.reload_themes();
        s.toggle_style("tight");
        assert_eq!(s.theme().t.row.radius, 1.0);
        s.toggle_style("tight");
        assert_eq!(s.theme().t.row.radius, 7.0);
        assert!(s.new_style_snippet().unwrap().exists());
    }

    #[test]
    fn appearance_saves_only_appearance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut on_disk = crate::state::classic_config();
        on_disk.view_mode = doc_storage::config::ViewMode::Editor;
        on_disk.save_to(&path).unwrap();
        let mut s = state();
        s.persist_enabled = true;
        s.config_path = Some(path.clone());
        s.set_appearance_mode(AppearanceMode::Dark);
        let disk = AppConfig::load_from(&path).unwrap();
        assert_eq!(disk.appearance.mode, AppearanceMode::Dark);
        assert_eq!(disk.view_mode, doc_storage::config::ViewMode::Editor);
    }

    #[test]
    fn the_title_bars_follow_the_mode() {
        let mut s = state();
        s.kernel.config.appearance.mode = AppearanceMode::System;
        assert_eq!(s.color_scheme_change(), Some(ColorScheme::System));
        assert_eq!(s.color_scheme_change(), None, "asked once");
        s.set_appearance_mode(AppearanceMode::Dark);
        assert_eq!(s.color_scheme_change(), Some(ColorScheme::Dark));
    }

    #[test]
    fn leaving_a_field_as_it_was_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut s = state();
        // A font from another computer: looked at, it isn't refused or saved again.
        s.kernel.config.appearance.ui_font = Some("No Such Font 12345".into());
        s.kernel.config.appearance.editor_font_size = Some(15.0);
        s.persist_enabled = true;
        s.config_path = Some(path.clone());
        s.reset_appearance_drafts();
        let generation = s.look.generation;
        for field in [
            "accent",
            "ui_font",
            "mono_font",
            "editor_size",
            "prose_width",
        ] {
            s.commit_appearance_field(field);
        }
        assert!(
            s.look.drafts.errors.is_empty(),
            "{:?}",
            s.look.drafts.errors
        );
        assert_eq!(s.look.generation, generation, "nothing rebuilt");
        assert!(!path.exists(), "nothing saved");
        // A change is saved.
        s.look.drafts.editor_size = TextEdit::new("16");
        s.commit_appearance_field("editor_size");
        assert!(path.exists());
        assert_ne!(s.look.generation, generation);
    }

    #[test]
    fn a_save_that_fails_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state();
        s.persist_enabled = true;
        // A folder where the file should be: the save fails.
        s.config_path = Some(dir.path().to_path_buf());
        s.set_appearance_mode(AppearanceMode::Light);
        let status = s.status_message.as_ref().map(|(m, _)| m.clone());
        assert!(
            status.is_some_and(|m| m.starts_with("Couldn't save the appearance")),
            "{:?}",
            s.status_message
        );
    }

    #[test]
    fn a_swatch_clears_the_fields_error() {
        let mut s = state();
        s.look.drafts.accent = TextEdit::new("not a colour(");
        s.commit_appearance_field("accent");
        assert!(s.look.drafts.errors.contains_key("accent"));
        s.set_accent(Some("violet")).unwrap();
        assert!(s.look.drafts.errors.is_empty());
        assert_eq!(s.preset_accent(), Some("violet"));
    }

    #[test]
    fn an_accent_preset_has_a_colour_for_each_mode() {
        let mut s = state();
        s.set_appearance_mode(AppearanceMode::Light);
        s.set_accent(Some("violet")).unwrap();
        assert_eq!(s.kernel.config.appearance.accent.as_deref(), Some("violet"));
        let light = s.theme();
        assert_eq!(light.accent, light.t.palette.violet);
        s.set_appearance_mode(AppearanceMode::Dark);
        let dark = s.theme();
        assert_eq!(dark.accent, dark.t.palette.violet);
        assert_ne!(light.accent, dark.accent, "each mode has its own");
        // The swatches show the colour as drawn now.
        let (_, name, color) = s.accent_presets()[5];
        assert_eq!((name, color), ("violet", dark.t.palette.violet));
        // Every preset reads, and Classic's own colours are untouched.
        for (_, name) in ACCENT_PRESETS {
            s.set_accent(Some(name)).unwrap();
        }
        s.set_accent(None).unwrap();
        assert_eq!(*s.theme().t, *EditorTheme::build(ThemeMode::Dark).t);
    }

    #[test]
    fn theme_cards_keep_their_own_accent() {
        let mut s = state();
        s.kernel.config.appearance.mode = AppearanceMode::Dark;
        s.set_accent(Some("#ff0066")).unwrap();
        let card = s.theme_preview(doc_theme::CLASSIC_ID, true);
        assert_eq!(
            card.accent,
            crate::theme::color(doc_theme::classic(true).palette.accent)
        );
        assert_ne!(card.accent, s.theme().accent);
    }

    #[test]
    fn a_vault_theme_is_asked_for_and_can_be_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let (work, plain) = (dir.path().join("work"), dir.path().join("plain"));
        write(work.join("Welcome.md"), "# Hi\n");
        write(plain.join("Welcome.md"), "# Hi\n");
        write(
            work.join(".doc-editor/theme.toml"),
            "name = \"Work\"\n[row]\nradius = 14\n",
        );
        let mut s = state();
        s.use_theme_dir(None);
        s.open_vault_path(work.clone());
        assert!(s.vault_theme_offered() && s.vault_has_theme());
        assert!(
            s.look.registry.vault_theme().is_none(),
            "not read before yes"
        );
        // "Keep mine": not asked again, the switch stays off.
        s.choose_vault_theme(false);
        assert!(!s.vault_theme_offered());
        assert!(!s.vault_theme_in_use());
        assert_eq!(s.theme().t.row.radius, 7.0);
        // The switch in Appearance turns it on.
        let generation = s.look.generation;
        s.choose_vault_theme(true);
        assert!(s.vault_theme_in_use());
        assert!(s.look.generation > generation);
        assert_eq!(s.theme().t.row.radius, 14.0);
        // Another vault: a new generation, without the first vault's theme.
        let generation = s.look.generation;
        s.open_vault_path(plain);
        assert!(s.look.generation > generation);
        assert!(!s.vault_has_theme() && !s.vault_theme_offered());
        assert_eq!(s.theme().t.row.radius, 7.0);
        // Back: still allowed.
        s.open_vault_path(work);
        assert_eq!(s.theme().t.row.radius, 14.0);
    }

    #[test]
    fn duplicates_get_names_of_their_own() {
        let (mut s, dir) = with_theme_dir();
        let first = s.duplicate_current_theme().unwrap();
        s.select_theme(doc_theme::CLASSIC_ID);
        let second = s.duplicate_current_theme().unwrap();
        assert_ne!(first, second);
        let names: Vec<String> = s.theme_choices().into_iter().map(|c| c.name).collect();
        assert!(names.contains(&"My Classic".to_owned()), "{names:?}");
        assert!(names.contains(&"My Classic 2".to_owned()), "{names:?}");

        // A name with a quote and a line break stays one name.
        write(
            dir.path().join("themes/q.toml"),
            "name = \"Say \\\"hi\\\"\\nthere\"\n",
        );
        s.reload_themes();
        s.select_theme("user:q");
        s.duplicate_current_theme().unwrap();
        assert!(s.theme_problems().is_empty(), "{:?}", s.theme_problems());
        assert!(
            s.theme_choices()
                .iter()
                .any(|c| c.name == "My Say \"hi\" there"),
            "{:?}",
            s.theme_choices()
        );

        // New snippets too.
        let a = s.new_style_snippet().unwrap();
        let b = s.new_style_snippet().unwrap();
        assert_ne!(a, b);
        let names: Vec<String> = s.look.registry.styles().iter().map(|e| e.name()).collect();
        assert_eq!(names.len(), 2);
        assert_ne!(names[0], names[1]);
    }

    #[test]
    fn duplicating_the_vaults_theme_keeps_its_values() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(vault.join("Welcome.md"), "# Hi\n");
        write(
            vault.join(".doc-editor/theme.toml"),
            "name = \"Work\"\n[row]\nradius = 14\n",
        );
        let mut s = state();
        s.use_theme_dir(Some(&dir.path().join("config")));
        s.open_vault_path(vault);
        s.choose_vault_theme(true);
        let path = s.duplicate_current_theme().unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("extends"));
        assert_eq!(s.chosen_theme_id(), "user:my-work");
        assert!(!s.vault_theme_in_use());
        assert_eq!(s.theme().t.row.radius, 14.0);
        assert!(s.theme_problems().is_empty(), "{:?}", s.theme_problems());
    }

    #[test]
    fn hostile_values_are_kept_in_range_and_text_readable() {
        let (mut s, dir) = with_theme_dir();
        write(
            dir.path().join("themes/wild.toml"),
            "name = \"Wild\"\n[row]\nradius = 99999\n[text]\nbase = \"surface.editor\"\n",
        );
        s.reload_themes();
        s.select_theme("user:wild");
        for mode in [AppearanceMode::Light, AppearanceMode::Dark] {
            s.set_appearance_mode(mode);
            let t = s.theme();
            assert_eq!(t.t.row.radius, 999.0);
            let classic = EditorTheme::build(if mode == AppearanceMode::Dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            });
            assert_eq!(t.t.text, classic.t.text);
            let problems = s.theme_problems();
            assert!(problems.iter().any(|p| p.message.contains("too faint")));
            assert!(problems.iter().any(|p| p.message.contains("row.radius")));
        }
    }

    #[test]
    fn reset_to_classic_and_safe_appearance() {
        let (mut s, dir) = with_theme_dir();
        write(
            dir.path().join("themes/big.toml"),
            "name = \"Big\"\n[row]\nradius = 20\n",
        );
        write(dir.path().join("styles/tight.toml"), "[row]\nradius = 1\n");
        s.reload_themes();
        s.select_theme("user:big");
        s.toggle_style("tight");
        s.set_accent(Some("red")).unwrap();
        s.set_appearance_mode(AppearanceMode::Light);

        // Safe appearance draws Classic for this run, changing no choice.
        s.use_safe_appearance();
        assert_eq!(*s.theme().t, *EditorTheme::build(ThemeMode::Light).t);
        assert_eq!(s.kernel.config.appearance.theme, "user:big");
        s.look.safe = false;
        s.theme_changed();
        assert_eq!(s.theme().t.row.radius, 1.0);

        // Reset keeps only the mode.
        s.reset_appearance();
        let a = &s.kernel.config.appearance;
        assert_eq!(a.theme, doc_theme::CLASSIC_ID);
        assert!(a.styles.is_empty() && a.accent.is_none());
        assert_eq!(a.mode, AppearanceMode::Light);
        assert_eq!(*s.theme().t, *EditorTheme::build(ThemeMode::Light).t);
    }

    #[test]
    fn a_change_of_the_systems_mode_redraws_every_window() {
        let mut s = state();
        s.set_appearance_mode(AppearanceMode::System);
        s.see_system_dark(false);
        let _ = s.poll_themes();
        assert!(!s.poll_themes(), "nothing new");
        s.see_system_dark(false);
        assert!(!s.poll_themes(), "the same mode again isn't a change");
        s.see_system_dark(true);
        assert!(s.poll_themes(), "a change is, once");
        assert!(!s.poll_themes());
    }

    #[test]
    fn the_title_bars_follow_each_mode() {
        let mut s = state();
        for (mode, scheme) in [
            (AppearanceMode::Light, ColorScheme::Light),
            (AppearanceMode::Dark, ColorScheme::Dark),
            (AppearanceMode::System, ColorScheme::System),
        ] {
            s.set_appearance_mode(mode);
            assert_eq!(s.color_scheme_change(), Some(scheme));
            assert_eq!(color_scheme_for(mode), scheme);
        }
    }
}
