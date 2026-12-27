//! The app's look: the theme registry, the user's appearance choices, and the theme built from
//! them, built once and shared by every window until something it depends on changes.
//!
//! What it depends on is in [`ThemeKey`]: the mode as drawn (light or dark, after following
//! the system) and a generation that every change bumps (a theme picked, a choice changed, a
//! theme file edited on disk). The theme picker's preview is the one exception: it is built
//! for the highlighted theme while the picker is open, and dropped when it closes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use doc_kernel::themes::{
    ThemeRegistry, ThemeSources, VAULT_THEME_ID, active_theme_id, duplicate_template, prefs_from,
    snippet_template,
};
use doc_storage::config::{AppearanceMode, CornerChoice, DensityChoice, ThemeMode};
use doc_storage::themes::{
    ThemeWatcher, create_theme_file, new_theme_path, styles_dir, themes_dir,
};
use doc_theme::{Diagnostic, Severity};
use rune::{ColorScheme, TextEdit};

use super::{AppState, PaletteMode};
use crate::theme::EditorTheme;

/// What a built theme depends on: the mode it is drawn in, and how many times the theme
/// itself was changed (a new theme picked, a choice changed, a theme file edited). Anything
/// drawn from the theme and kept between frames (a memoised preview, the terminal's rows)
/// keeps this key with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeKey {
    /// The mode as drawn: under "follow the system", the system's.
    pub mode: ThemeMode,
    pub generation: u64,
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

/// The theme built for the current [`ThemeKey`], the themes it can be built from, and what
/// was wrong with them.
#[derive(Default)]
pub struct LookState {
    /// Bumped by [`AppState::theme_changed`].
    pub generation: u64,
    built: RefCell<Option<(ThemeKey, String, Rc<EditorTheme>)>>,
    /// Problems found the last time the theme was built (values that didn't work out).
    built_problems: RefCell<Vec<Diagnostic>>,
    /// Every theme and style snippet.
    pub registry: ThemeRegistry,
    /// Where theme files are read from.
    pub sources: ThemeSources,
    watcher: Option<ThemeWatcher>,
    /// Whether the system is in dark mode, as the windows last saw it.
    system_dark: Cell<bool>,
    /// Built themes for the theme cards and the picker, by theme and mode, for the current
    /// generation.
    previews: RefCell<(u64, HashMap<(String, bool), Rc<EditorTheme>>)>,
    /// The window chrome scheme last asked of the system.
    applied_scheme: Option<ColorScheme>,
    /// The number of problems last reported in the status bar, so each new set is said once.
    reported: usize,
    pub drafts: AppearanceDrafts,
}

/// A theme the picker or the Appearance window lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeChoice {
    pub id: String,
    pub name: String,
    /// "Built in", "Yours", "This vault", "Plugin".
    pub source: &'static str,
}

impl AppState {
    /// What the current theme depends on.
    pub fn theme_key(&self) -> ThemeKey {
        ThemeKey {
            mode: self.theme_mode(),
            generation: self.look.generation,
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

    /// Tell the look whether the system is in dark mode (each window's view does, from
    /// `Cx::system_dark`). Under "follow the system" a change builds the theme again.
    pub fn see_system_dark(&self, dark: bool) {
        self.look.system_dark.set(dark);
    }

    /// The theme in use: the open vault's when allowed, else the chosen one; while the
    /// theme picker is open, the highlighted one.
    pub fn active_theme_id(&self) -> String {
        if self.palette.mode == Some(PaletteMode::ThemePicker)
            && let Some(choice) = self.theme_picker_items().get(self.palette.selected)
        {
            return choice.id.clone();
        }
        self.chosen_theme_id()
    }

    /// The theme in use, leaving the picker's preview out.
    pub fn chosen_theme_id(&self) -> String {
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
                let (theme, problems) = self.build_theme(&id, key.mode.is_dark());
                let theme = Rc::new(theme);
                *built = Some((key, id, theme.clone()));
                *self.look.built_problems.borrow_mut() = problems;
                theme
            }
        }
    }

    fn build_theme(&self, id: &str, dark: bool) -> (EditorTheme, Vec<Diagnostic>) {
        let a = &self.kernel.config.appearance;
        let (tokens, problems) = self
            .look
            .registry
            .resolve(id, &a.styles, dark, &prefs_from(a));
        (EditorTheme::from_tokens(&tokens), problems)
    }

    /// Theme `id` in the `dark` or light mode, with the user's choices, for a theme card:
    /// built once per generation.
    pub fn theme_preview(&self, id: &str, dark: bool) -> Rc<EditorTheme> {
        let mut previews = self.look.previews.borrow_mut();
        if previews.0 != self.look.generation {
            *previews = (self.look.generation, HashMap::new());
        }
        previews
            .1
            .entry((id.to_owned(), dark))
            .or_insert_with(|| Rc::new(self.build_theme(id, dark).0))
            .clone()
    }

    /// The theme itself changed (not only the mode): the next frame builds it again, and
    /// everything kept from the old one is drawn again.
    pub fn theme_changed(&mut self) {
        self.look.generation += 1;
    }

    /// Every problem with the theme files and the current theme, files first.
    pub fn theme_problems(&self) -> Vec<Diagnostic> {
        // Build first, so the problems are the current theme's.
        let _ = self.theme();
        let mut all = self.look.registry.problems();
        for p in self.look.built_problems.borrow().iter() {
            if !all.contains(p) {
                all.push(p.clone());
            }
        }
        all.sort_by(|a, b| (&a.file, a.line, a.col).cmp(&(&b.file, b.line, b.col)));
        all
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
    // Where themes come from.

    /// Read themes from `config_dir`'s `themes` and `styles` folders (none: built-in themes
    /// only, as in tests and scenes), and from the open vault.
    pub fn use_theme_dir(&mut self, config_dir: Option<&Path>) {
        self.look.sources.themes_dir = config_dir.map(themes_dir);
        self.look.sources.styles_dir = config_dir.map(styles_dir);
        self.look.sources.vault_root = self.kernel.vault_root().map(Path::to_path_buf);
        self.reload_themes_quietly();
    }

    /// The vault changed: its own theme (if any) is read, and watched.
    pub(crate) fn theme_vault_changed(&mut self) {
        let root = self.kernel.vault_root().map(Path::to_path_buf);
        if self.look.sources.vault_root != root {
            self.look.sources.vault_root = root;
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
        for dir in [&self.look.sources.themes_dir, &self.look.sources.styles_dir]
            .into_iter()
            .flatten()
        {
            let _ = std::fs::create_dir_all(dir);
        }
        let dirs = self.look.sources.watched_dirs();
        self.look.watcher = ThemeWatcher::start(&dirs, wake).ok();
    }

    /// Theme files changed on disk: read them again. Returns whether anything did.
    pub fn poll_themes(&mut self) -> bool {
        if self.look.watcher.as_ref().is_some_and(|w| w.take_changed()) {
            self.reload_themes();
            true
        } else {
            false
        }
    }

    /// Read every theme file again and rebuild the theme; problems are said in the status
    /// bar.
    pub fn reload_themes(&mut self) {
        self.reload_themes_quietly();
        let problems = self.theme_problems();
        let errors = problems
            .iter()
            .filter(|p| p.severity == Severity::Error)
            .count();
        if problems.is_empty() {
            self.look.reported = 0;
            self.set_status("Themes reloaded");
        } else if problems.len() != self.look.reported {
            self.look.reported = problems.len();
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
        self.theme_changed();
    }

    // ----------------------------------------------------------------------------------------
    // The user's choices.

    /// Save the appearance choices: only them, over whatever else the config file has.
    fn persist_appearance(&self) {
        if self.persist_enabled
            && let Some(path) = &self.config_path
        {
            let _ = self.kernel.config.save_appearance_to(path);
        }
    }

    fn appearance_changed(&mut self) {
        self.theme_changed();
        self.persist_appearance();
    }

    /// Use theme `id` (picking the vault's own theme allows it for this vault; picking
    /// another while it is in use stops using it).
    pub fn select_theme(&mut self, id: &str) {
        let root = self.kernel.vault_root().map(Path::to_path_buf);
        let a = &mut self.kernel.config.appearance;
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
            a.theme = id.to_owned();
        }
        self.appearance_changed();
        let name = self
            .look
            .registry
            .get(id)
            .map(|e| e.name())
            .unwrap_or_else(|| id.to_owned());
        self.set_status(format!("Theme: {name}"));
    }

    pub fn set_appearance_mode(&mut self, mode: AppearanceMode) {
        self.kernel.config.appearance.mode = mode;
        self.appearance_changed();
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
        self.kernel.config.appearance.density = density;
        self.appearance_changed();
    }

    pub fn set_corners(&mut self, corners: CornerChoice) {
        self.kernel.config.appearance.corners = corners;
        self.appearance_changed();
    }

    /// Use `accent` (a colour: hex or `oklch(…)`) over the theme's, or the theme's own with
    /// `None`. A colour that can't be read is refused, with why.
    pub fn set_accent(&mut self, accent: Option<&str>) -> Result<(), String> {
        let accent = accent.map(str::trim).filter(|a| !a.is_empty());
        if let Some(a) = accent {
            match doc_theme::parse_color(a) {
                Err(e) => return Err(format!("Not a colour: {e}")),
                Ok(doc_theme::ColorExpr::Lit(_)) => {}
                Ok(_) => return Err("Write the colour itself: #rrggbb or oklch(L C H)".into()),
            }
        }
        self.kernel.config.appearance.accent = accent.map(str::to_owned);
        self.appearance_changed();
        Ok(())
    }

    /// Use font family `name` for the UI (`mono`: for code and the editor), or the theme's
    /// with `None`. A family that isn't installed is refused.
    pub fn set_font(&mut self, mono: bool, name: Option<&str>) -> Result<(), String> {
        let name = name.map(str::trim).filter(|n| !n.is_empty());
        if let Some(n) = name
            && !crate::theme::font_exists(n)
        {
            return Err(format!("“{n}” isn't an installed font"));
        }
        let a = &mut self.kernel.config.appearance;
        let slot = if mono {
            &mut a.mono_font
        } else {
            &mut a.ui_font
        };
        *slot = name.map(str::to_owned);
        self.appearance_changed();
        Ok(())
    }

    /// The editor's text size in points (6–48), or the theme's with `None`.
    pub fn set_editor_font_size(&mut self, size: Option<f32>) -> Result<(), String> {
        if let Some(s) = size
            && !(6.0..=48.0).contains(&s)
        {
            return Err("Use a size from 6 to 48".into());
        }
        self.kernel.config.appearance.editor_font_size = size;
        self.appearance_changed();
        Ok(())
    }

    /// The rendered note's column width in points (360–2000), or the theme's with `None`.
    pub fn set_prose_width(&mut self, width: Option<f32>) -> Result<(), String> {
        if let Some(w) = width
            && !(360.0..=2000.0).contains(&w)
        {
            return Err("Use a width from 360 to 2000".into());
        }
        self.kernel.config.appearance.prose_width = width;
        self.appearance_changed();
        Ok(())
    }

    /// Switch style snippet `id` on (at the end of the list) or off.
    pub fn toggle_style(&mut self, id: &str) {
        let styles = &mut self.kernel.config.appearance.styles;
        if let Some(i) = styles.iter().position(|s| s == id) {
            styles.remove(i);
        } else {
            styles.push(id.to_owned());
        }
        self.appearance_changed();
    }

    /// Accent colours to pick from: the built-in theme's terminal colours for this mode, by
    /// name, as written to the settings and as drawn.
    pub fn accent_presets(&self) -> Vec<(&'static str, String, rune::Color)> {
        let t = doc_theme::classic(self.theme_mode().is_dark());
        let ansi = &t.terminal.ansi;
        [
            ("Red", ansi[1]),
            ("Yellow", ansi[3]),
            ("Green", ansi[2]),
            ("Cyan", ansi[6]),
            ("Blue", ansi[4]),
            ("Purple", t.palette.purple),
            ("Magenta", ansi[5]),
        ]
        .into_iter()
        .map(|(name, c)| (name, doc_theme::color_literal(c), crate::theme::color(c)))
        .collect()
    }

    /// Whether the open vault has a theme the user hasn't said yes or no to.
    pub fn vault_theme_offered(&self) -> bool {
        match self.kernel.vault_root() {
            Some(root) => {
                self.look.registry.vault_theme().is_some()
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

    /// Use the open vault's own theme (`true`), or don't and stop asking (`false`).
    pub fn choose_vault_theme(&mut self, use_it: bool) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        self.kernel
            .config
            .appearance
            .set_vault_theme_choice(&root, use_it);
        self.appearance_changed();
        if use_it {
            self.set_status("Using this vault's theme");
        }
    }

    /// The window chrome scheme to ask of the system, when it differs from the last one
    /// asked: windows' title bars follow the app's mode.
    pub fn color_scheme_change(&mut self) -> Option<ColorScheme> {
        let want = match self.kernel.config.appearance.mode {
            AppearanceMode::System => ColorScheme::System,
            AppearanceMode::Light => ColorScheme::Light,
            AppearanceMode::Dark => ColorScheme::Dark,
        };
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

    /// A new theme file in the user's themes folder that builds on the theme in use, with a
    /// commented template; it is read and picked at once. Returns its path.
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
        let name = if base_name.starts_with("My ") {
            base_name.clone()
        } else {
            format!("My {base_name}")
        };
        let path = new_theme_path(&dir, &name);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        create_theme_file(&path, &duplicate_template(&name, &base_id, &base_name))
            .map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
        self.reload_themes_quietly();
        self.select_theme(&format!("user:{stem}"));
        self.set_status(format!(
            "Made {}: edit it, and the app follows",
            path.display()
        ));
        Ok(path)
    }

    /// A new style snippet in the user's styles folder, switched off. Returns its path.
    pub fn new_style_snippet(&mut self) -> Result<PathBuf, String> {
        let dir = self
            .look
            .sources
            .styles_dir
            .clone()
            .ok_or("There's no styles folder")?;
        let path = new_theme_path(&dir, "My snippet");
        create_theme_file(&path, &snippet_template("My snippet"))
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
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.set_status(format!("Couldn't make {}: {e}", dir.display()));
            return;
        }
        if let Err(e) = tx.open_path(&dir) {
            self.set_status(format!("Couldn't open {}: {e}", dir.display()));
        }
    }

    /// Fill the Appearance window's fields from the choices.
    pub fn reset_appearance_drafts(&mut self) {
        let a = &self.kernel.config.appearance;
        let num = |v: Option<f32>| v.map(|v| format!("{v}")).unwrap_or_default();
        self.look.drafts = AppearanceDrafts {
            accent: TextEdit::new(a.accent.as_deref().unwrap_or("")),
            ui_font: TextEdit::new(a.ui_font.as_deref().unwrap_or("")),
            mono_font: TextEdit::new(a.mono_font.as_deref().unwrap_or("")),
            editor_size: TextEdit::new(&num(a.editor_font_size)),
            prose_width: TextEdit::new(&num(a.prose_width)),
            errors: HashMap::new(),
        };
    }

    /// Use what the Appearance window's field `field` holds; a value that can't be used
    /// stays in the field with why.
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
        let number = |t: &str| -> Result<Option<f32>, String> {
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<f32>()
                    .map(Some)
                    .map_err(|_| "Write a number".to_owned())
            }
        };
        let result = match field {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;
    use std::fs;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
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

    #[test]
    fn the_picker_previews_and_reverts() {
        let (mut s, dir) = with_theme_dir();
        write(
            dir.path().join("themes/big.toml"),
            "name = \"Big\"\n[row]\nradius = 20\n",
        );
        s.reload_themes();
        s.palette.mode = Some(PaletteMode::ThemePicker);
        s.palette.selected = 1;
        assert_eq!(s.active_theme_id(), "user:big");
        assert_eq!(s.theme().t.row.radius, 20.0, "previewed live");
        s.close_palette();
        assert_eq!(s.active_theme_id(), doc_theme::CLASSIC_ID, "reverted");
        assert_eq!(s.theme().t.row.radius, 7.0);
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
        let mut on_disk = AppConfig::default();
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
}
