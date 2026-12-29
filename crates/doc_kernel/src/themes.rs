//! The themes the app knows, from every source: built in, the user's themes folder, the open
//! vault's own theme, and plugins (a hook for now). Also the user's style snippets.
//!
//! The registry reads files through `doc_storage` and makes sense of them with `doc_theme`;
//! it never fails. A file that can't be read or parsed is reported, and if an earlier read of
//! it worked, that version stays in use until the file is fixed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use doc_storage::config::{AppearancePreferences, CornerChoice, DensityChoice, PaneChoice};
use doc_storage::themes::{ThemeFile, list_theme_files, read_vault_theme, vault_has_theme};
use doc_theme::{
    CLASSIC_ID, Corners, Density, Diagnostic, MODERN_ID, PRISM_ID, PanelStyle, Prefs, ThemeDoc,
    Tokens, chain, classic_doc, clean_name, keep_text_readable, modern_doc, parse, prism_doc,
    resolve, sort_problems, toml_string, write_theme,
};

/// The id of the open vault's own theme.
pub const VAULT_THEME_ID: &str = "vault";

/// Where a theme comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeSource {
    /// Comes with the app.
    BuiltIn,
    /// A file in the user's themes folder.
    User,
    /// The open vault's `.doc-editor/theme.toml`.
    Vault,
    /// A plugin's, by the plugin's id.
    Plugin(String),
}

impl ThemeSource {
    /// How the source is shown beside a theme's name.
    pub fn label(&self) -> &'static str {
        match self {
            ThemeSource::BuiltIn => "Built in",
            ThemeSource::User => "Yours",
            ThemeSource::Vault => "This vault",
            ThemeSource::Plugin(_) => "Plugin",
        }
    }
}

/// A theme the registry knows.
#[derive(Debug, Clone)]
pub struct ThemeEntry {
    /// `builtin:classic`, `user:<file name>`, `vault`, or `plugin:<plugin>:<name>`.
    pub id: String,
    pub source: ThemeSource,
    pub doc: ThemeDoc,
    /// The file it was read from (none for built-in themes).
    pub path: Option<PathBuf>,
    /// Problems reading it, from its last load.
    pub problems: Vec<Diagnostic>,
}

impl ThemeEntry {
    /// The name shown for the theme: its own, or its file's.
    pub fn name(&self) -> String {
        self.doc.name.clone().unwrap_or_else(|| match &self.path {
            Some(p) => p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.id.clone()),
            None => self.id.clone(),
        })
    }
}

/// A style snippet: a few values put over any theme, switched on one by one.
#[derive(Debug, Clone)]
pub struct StyleEntry {
    /// Its file name without `.toml`.
    pub id: String,
    pub doc: ThemeDoc,
    pub path: PathBuf,
    pub problems: Vec<Diagnostic>,
}

impl StyleEntry {
    pub fn name(&self) -> String {
        self.doc.name.clone().unwrap_or_else(|| self.id.clone())
    }
}

/// Where the registry looks for theme files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeSources {
    /// `<config>/themes`.
    pub themes_dir: Option<PathBuf>,
    /// `<config>/styles`.
    pub styles_dir: Option<PathBuf>,
    /// The open vault, whose `.doc-editor/theme.toml` is its own theme.
    pub vault_root: Option<PathBuf>,
    /// Whether the user allowed the open vault's theme. Until then the file is only noticed,
    /// never read: a vault from someone else can't affect the app before the user says yes.
    pub vault_allowed: bool,
}

impl ThemeSources {
    /// The folders a watcher should watch for these sources.
    pub fn watched_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = [&self.themes_dir, &self.styles_dir]
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        if let Some(vault) = &self.vault_root {
            dirs.push(doc_storage::themes::vault_theme_path(vault).with_file_name(""));
        }
        dirs
    }
}

/// Every theme and style snippet the app knows.
#[derive(Debug, Clone)]
pub struct ThemeRegistry {
    /// Built-in themes first, then the user's by file name, the vault's, plugins'.
    themes: Vec<ThemeEntry>,
    styles: Vec<StyleEntry>,
    /// Plugin themes by plugin id, kept between loads (plugins hand them over themselves).
    plugin_themes: HashMap<String, Vec<ThemeEntry>>,
    /// Whether the open vault has a theme file, read or not.
    vault_present: bool,
    /// The vault the last load read from: a last good version never crosses to another one.
    loaded_vault: Option<PathBuf>,
}

impl Default for ThemeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// How a theme file is named in its problems: its folder and name (`themes/ink.toml`,
/// `.doc-editor/theme.toml`), short enough to read and the same on every machine.
pub fn shown_path(path: &std::path::Path) -> String {
    let mut parts: Vec<String> = path
        .components()
        .rev()
        .take(2)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.reverse();
    parts.join("/")
}

impl ThemeRegistry {
    /// The built-in themes only.
    pub fn new() -> Self {
        ThemeRegistry {
            themes: builtins(),
            styles: Vec::new(),
            plugin_themes: HashMap::new(),
            vault_present: false,
            loaded_vault: None,
        }
    }

    /// Reads every source again. A file that is broken now (or suddenly empty, as an editor
    /// leaves it halfway through saving) but read fine before keeps its earlier version, with
    /// the new problems reported. Earlier versions are kept by file, and never from another
    /// vault's theme. The vault's theme is read only when [`ThemeSources::vault_allowed`].
    pub fn load(&mut self, sources: &ThemeSources) {
        if self.loaded_vault != sources.vault_root {
            self.themes.retain(|e| e.source != ThemeSource::Vault);
            self.loaded_vault = sources.vault_root.clone();
        }
        let old: HashMap<PathBuf, ThemeEntry> = self
            .themes
            .drain(..)
            .filter_map(|e| e.path.clone().map(|p| (p, e)))
            .collect();
        let mut themes = builtins();
        if let Some(dir) = &sources.themes_dir {
            for file in list_theme_files(dir) {
                let id = format!("user:{}", file.stem);
                themes.push(entry_from_file(id, ThemeSource::User, file, &old));
            }
        }
        self.vault_present = sources.vault_root.as_deref().is_some_and(vault_has_theme);
        if sources.vault_allowed
            && let Some(root) = &sources.vault_root
            && let Some(file) = read_vault_theme(root)
        {
            themes.push(entry_from_file(
                VAULT_THEME_ID.to_owned(),
                ThemeSource::Vault,
                file,
                &old,
            ));
        }
        let mut plugin_ids: Vec<&String> = self.plugin_themes.keys().collect();
        plugin_ids.sort();
        for id in plugin_ids {
            themes.extend(self.plugin_themes[id].iter().cloned());
        }
        self.themes = themes;

        let old_styles: HashMap<PathBuf, StyleEntry> =
            self.styles.drain(..).map(|s| (s.path.clone(), s)).collect();
        self.styles = sources
            .styles_dir
            .as_deref()
            .map(list_theme_files)
            .unwrap_or_default()
            .into_iter()
            .map(|file| {
                let shown = shown_path(&file.path);
                let (doc, problems) = read_doc(&file, &shown);
                let prev = old_styles.get(&file.path).map(|p| &p.doc);
                let (doc, problems) = keep_last_good(doc, problems, prev, &file, &shown);
                StyleEntry {
                    id: file.stem,
                    doc,
                    path: file.path,
                    problems,
                }
            })
            .collect();
    }

    /// Hands over a plugin's themes (`(name, file text)`), replacing any it had. A hook for
    /// plugin themes; takes effect at the next [`Self::load`].
    pub fn set_plugin_themes(&mut self, plugin_id: &str, themes: &[(String, String)]) {
        let entries: Vec<ThemeEntry> = themes
            .iter()
            .map(|(name, text)| {
                let shown = format!("{plugin_id}/{name}");
                let (doc, problems) = parse(text, &shown);
                ThemeEntry {
                    id: format!("plugin:{plugin_id}:{name}"),
                    source: ThemeSource::Plugin(plugin_id.to_owned()),
                    doc,
                    path: None,
                    problems,
                }
            })
            .collect();
        if entries.is_empty() {
            self.plugin_themes.remove(plugin_id);
        } else {
            self.plugin_themes.insert(plugin_id.to_owned(), entries);
        }
    }

    /// Every theme, built-in ones first.
    pub fn themes(&self) -> &[ThemeEntry] {
        &self.themes
    }

    /// The style snippets, by file name.
    pub fn styles(&self) -> &[StyleEntry] {
        &self.styles
    }

    /// The theme `id`, or the one an `extends` names: an exact id, or a user theme's file name
    /// (`harbour` for `user:harbour`).
    pub fn get(&self, id: &str) -> Option<&ThemeEntry> {
        self.themes.iter().find(|e| e.id == id).or_else(|| {
            (!id.contains(':') && id != VAULT_THEME_ID)
                .then(|| format!("user:{id}"))
                .and_then(|user| self.themes.iter().find(|e| e.id == user))
        })
    }

    /// The theme an `extends` names, or why it can't be built on. A vault's own theme can't:
    /// it belongs to whichever vault is open, and only while the user allows it.
    fn parent(&self, id: &str) -> Result<&ThemeDoc, String> {
        if id == VAULT_THEME_ID {
            return Err("a vault's own theme, which other themes can't build on".into());
        }
        self.get(id)
            .map(|e| &e.doc)
            .ok_or_else(|| "which isn't a theme here".into())
    }

    /// The open vault's own theme, once the user has allowed it (and it has been read).
    pub fn vault_theme(&self) -> Option<&ThemeEntry> {
        self.themes.iter().find(|e| e.source == ThemeSource::Vault)
    }

    /// Whether the open vault has a theme file, allowed or not.
    pub fn vault_has_theme(&self) -> bool {
        self.vault_present
    }

    /// Problems reading the theme and snippet files, every file's, and with what each theme
    /// builds on (a loop, a theme that isn't there), sorted and without repeats.
    pub fn problems(&self) -> Vec<Diagnostic> {
        let mut all: Vec<Diagnostic> = Vec::new();
        for e in &self.themes {
            all.extend(e.problems.iter().cloned());
            let (_, chain_problems) =
                chain(&e.doc, &e.id, classic_doc(), CLASSIC_ID, |p| self.parent(p));
            all.extend(chain_problems);
        }
        all.extend(self.styles.iter().flat_map(|s| s.problems.iter().cloned()));
        sort_problems(&mut all);
        all
    }

    /// Theme `id` worked out in the `dark` or light mode, with the snippets `styles` (by id,
    /// in order; unknown ones are skipped) and `prefs` on top, and the problems found doing
    /// it. A theme that isn't known is reported and Classic is used.
    pub fn resolve(
        &self,
        id: &str,
        styles: &[String],
        dark: bool,
        prefs: &Prefs,
    ) -> (Tokens, Vec<Diagnostic>) {
        let mut problems = Vec::new();
        let leaf = match self.get(id) {
            Some(e) => e,
            None => {
                problems.push(Diagnostic::error(
                    doc_theme::PREFS_FILE,
                    (0, 0),
                    format!("the theme \"{id}\" isn't here any more; using Classic"),
                ));
                &self.themes[0]
            }
        };
        let (docs, chain_problems) = chain(&leaf.doc, &leaf.id, classic_doc(), CLASSIC_ID, |p| {
            self.parent(p)
        });
        problems.extend(chain_problems);
        let snippets: Vec<&ThemeDoc> = styles
            .iter()
            .filter_map(|s| self.styles.iter().find(|e| &e.id == s))
            .map(|e| &e.doc)
            .collect();
        let (mut tokens, resolve_problems) = resolve(&docs, &snippets, dark, prefs);
        problems.extend(resolve_problems);
        // A theme from a file (or snippets over a built-in one) keeps its text readable.
        if (leaf.source != ThemeSource::BuiltIn || !snippets.is_empty())
            && let Some(why) = keep_text_readable(&mut tokens)
        {
            let file = if leaf.source == ThemeSource::BuiltIn {
                doc_theme::PREFS_FILE.to_owned()
            } else {
                leaf.doc.file.clone()
            };
            problems.push(Diagnostic::error(&file, (0, 0), why));
        }
        sort_problems(&mut problems);
        (tokens, problems)
    }

    /// The text of a new theme file called `name`, built from theme `base_id`: one that builds
    /// on it, with a commented template; or, for the open vault's own theme (which no theme
    /// can build on), a copy of every value it has in both modes.
    pub fn duplicate_text(&self, name: &str, base_id: &str) -> String {
        let base_name = self
            .get(base_id)
            .map(|e| e.name())
            .unwrap_or_else(|| "Classic".into());
        if base_id == VAULT_THEME_ID {
            let prefs = Prefs::default();
            let light = self.resolve(base_id, &[], false, &prefs).0;
            let dark = self.resolve(base_id, &[], true, &prefs).0;
            let header = format!(
                "{}: a copy of a vault's theme, {}.\n\nEvery value it had, in both modes. \
                 Save the file and the app changes at once.",
                clean_name(name),
                clean_name(&base_name)
            );
            return write_theme(&clean_name(name), &header, &light, &dark);
        }
        duplicate_template(name, base_id, &base_name)
    }
}

/// The built-in themes: Classic first (what everything builds on), then Modern, then Prism.
fn builtins() -> Vec<ThemeEntry> {
    [
        (CLASSIC_ID, classic_doc()),
        (MODERN_ID, modern_doc()),
        (PRISM_ID, prism_doc()),
    ]
    .into_iter()
    .map(|(id, doc)| ThemeEntry {
        id: id.to_owned(),
        source: ThemeSource::BuiltIn,
        doc: doc.clone(),
        path: None,
        problems: Vec::new(),
    })
    .collect()
}

/// A file's theme: what it says, or (when it can't be read) nothing, with why.
fn read_doc(file: &ThemeFile, shown: &str) -> (ThemeDoc, Vec<Diagnostic>) {
    match &file.text {
        Ok(text) => parse(text, shown),
        Err(why) => (
            ThemeDoc {
                file: shown.to_owned(),
                broken: true,
                ..ThemeDoc::default()
            },
            vec![Diagnostic::error(
                shown,
                (0, 0),
                format!("couldn't be read: {why}"),
            )],
        ),
    }
}

/// The doc to use for a file just read: what it says, or, while it is broken (or suddenly
/// empty, half-way through an editor's save), the last version of it that worked.
fn keep_last_good(
    doc: ThemeDoc,
    mut problems: Vec<Diagnostic>,
    prev: Option<&ThemeDoc>,
    file: &ThemeFile,
    shown: &str,
) -> (ThemeDoc, Vec<Diagnostic>) {
    let Some(prev) = prev.filter(|p| !p.broken) else {
        return (doc, problems);
    };
    if doc.broken {
        return (prev.clone(), problems);
    }
    let empty_now = file.text.as_ref().is_ok_and(|t| t.trim().is_empty());
    let had_something = prev.name.is_some()
        || !prev.shared.is_empty()
        || !prev.light.is_empty()
        || !prev.dark.is_empty();
    if empty_now && had_something {
        problems.push(Diagnostic::warning(
            shown,
            (0, 0),
            "the file is empty now; its last version is used until it has something in it",
        ));
        return (prev.clone(), problems);
    }
    (doc, problems)
}

fn entry_from_file(
    id: String,
    source: ThemeSource,
    file: ThemeFile,
    old: &HashMap<PathBuf, ThemeEntry>,
) -> ThemeEntry {
    let shown = shown_path(&file.path);
    let (doc, problems) = read_doc(&file, &shown);
    let prev = old.get(&file.path).map(|e| &e.doc);
    let (doc, problems) = keep_last_good(doc, problems, prev, &file, &shown);
    ThemeEntry {
        id,
        source,
        doc,
        path: Some(file.path),
        problems,
    }
}

/// The user's appearance choices as theme preferences.
pub fn prefs_from(a: &AppearancePreferences) -> Prefs {
    Prefs {
        accent: a.accent.clone().filter(|s| !s.trim().is_empty()),
        density: a.density.map(|d| match d {
            DensityChoice::Compact => Density::Compact,
            DensityChoice::Regular => Density::Regular,
            DensityChoice::Comfortable => Density::Comfortable,
        }),
        corners: match a.corners {
            CornerChoice::Sharp => Corners::Sharp,
            CornerChoice::Default => Corners::Default,
            CornerChoice::Round => Corners::Round,
        },
        ui_font: a.ui_font.clone().filter(|s| !s.trim().is_empty()),
        mono_font: a.mono_font.clone().filter(|s| !s.trim().is_empty()),
        editor_font_size: a.editor_font_size,
        prose_width: a.prose_width,
        panel_style: match a.panes {
            PaneChoice::ThemeDefault => None,
            PaneChoice::Flat => Some(PanelStyle::Flat),
            PaneChoice::Cards => Some(PanelStyle::Card),
        },
    }
}

/// The theme to use: the open vault's own when it has one and the user allowed it, else the
/// chosen one.
pub fn active_theme_id(
    registry: &ThemeRegistry,
    appearance: &AppearancePreferences,
    vault_root: Option<&Path>,
) -> String {
    match vault_root {
        Some(root)
            if registry.vault_theme().is_some()
                && appearance.vault_theme_choice(root) == Some(true) =>
        {
            VAULT_THEME_ID.to_owned()
        }
        _ => appearance.theme.clone(),
    }
}

/// The text of a new theme file that builds on `base` (an id) and changes nothing yet, with
/// comments showing how to change things. The name and id are written as TOML strings
/// (quotes and line breaks escaped), and on one line in the comment.
pub fn duplicate_template(name: &str, base_id: &str, base_name: &str) -> String {
    let (title, base_title) = (clean_name(name), clean_name(base_name));
    let (name, base_id) = (toml_string(&clean_name(name)), toml_string(base_id));
    format!(
        r##"# {title}: a theme of your own, built on {base_title}.
#
# Every value a theme can set has a key; see the built-in Classic theme for all of them.
# A value may be a colour (#rrggbb, #rrggbbaa, oklch(L C H), a palette name, another key,
# mix(a, b, 0.5) or alpha(colour, 0.5)), a number, or a step of a scale ("md", "s4").
# A gradient is "linear(160deg, #0b0820, #3b1050 60%)" or
# "radial(20% 15%, 60% 55%, alpha(violet, 0.5), transparent)": [glass] lists the page's
# layers, the blur behind panes and overlays and their rim (see the built-in Prism).
# Save the file and the app changes at once.

name = {name}
extends = {base_id}

[palette]
# accent = "oklch(0.62 0.15 200)"

# [row]
# radius = "lg"
# selected_fill = "alpha(accent, 0.2)"

# Values for one mode only:
# [light]
# surface.page = "#f3f4f7"
#
# [dark]
# surface.page = "#101114"
"##
    )
}

/// The text of a new style snippet: a few values put over any theme.
pub fn snippet_template(name: &str) -> String {
    let (title, name) = (clean_name(name), toml_string(&clean_name(name)));
    format!(
        r##"# {title}: a style snippet. Switch it on in Appearance; it applies over any theme.
# Set only what it changes, with the same keys a theme uses.

name = {name}

# [preview]
# prose_width = 820
"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppearanceMode;
    use std::fs;

    fn sources(dir: &Path) -> ThemeSources {
        ThemeSources {
            themes_dir: Some(dir.join("themes")),
            styles_dir: Some(dir.join("styles")),
            vault_root: None,
            vault_allowed: false,
        }
    }

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn lists_builtin_user_and_vault_themes() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(
            dir.path().join("themes/harbour.toml"),
            "name = \"Harbour\"\n",
        );
        write(
            dir.path().join("themes/dusk.toml"),
            "name = \"Dusk\"\nextends = \"harbour\"\n[row]\nradius = 9\n",
        );
        write(vault.join(".doc-editor/theme.toml"), "name = \"Work\"\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&ThemeSources {
            vault_root: Some(vault.clone()),
            vault_allowed: true,
            ..sources(dir.path())
        });
        let ids: Vec<&str> = reg.themes().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "builtin:classic",
                "builtin:modern",
                "builtin:prism",
                "user:dusk",
                "user:harbour",
                "vault"
            ]
        );
        assert_eq!(reg.get("harbour").map(|e| e.name()), Some("Harbour".into()));
        assert_eq!(reg.vault_theme().map(|e| e.name()), Some("Work".into()));
        assert!(reg.problems().is_empty());

        let (t, problems) = reg.resolve("user:dusk", &[], true, &Prefs::default());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(t.name, "Dusk");
        assert_eq!(t.row.radius, 9.0);
    }

    #[test]
    fn a_broken_file_keeps_the_last_good_theme() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("themes/t.toml");
        write(path.clone(), "name = \"T\"\n[row]\nradius = 11\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        write(path.clone(), "name = \"T\"\n[row\nradius = 30\n");
        reg.load(&sources(dir.path()));
        let problems = reg.problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].line, 2);
        let (t, _) = reg.resolve("user:t", &[], true, &Prefs::default());
        assert_eq!(t.row.radius, 11.0, "the last version that worked");

        // A theme that was never good builds on Classic, and says why.
        write(dir.path().join("themes/new.toml"), "[[[");
        reg.load(&sources(dir.path()));
        let (t, _) = reg.resolve("user:new", &[], true, &Prefs::default());
        assert_eq!(t.row.radius, doc_theme::classic(true).row.radius);
    }

    #[test]
    fn every_themes_loops_are_reported_and_files_named_shortly() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/loop.toml"),
            "name = \"Loop\"\nextends = \"user:loop\"\n",
        );
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        let problems = reg.problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].message.contains("loop"), "{problems:?}");
        assert_eq!(problems[0].file, "themes/loop.toml");
    }

    #[test]
    fn an_unknown_theme_falls_back_to_classic() {
        let reg = ThemeRegistry::new();
        let (t, problems) = reg.resolve("user:gone", &[], false, &Prefs::default());
        assert_eq!(t, doc_theme::classic(false));
        assert!(problems[0].message.contains("user:gone"));
    }

    #[test]
    fn styles_apply_in_order_when_switched_on() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path().join("styles/a.toml"), "[row]\nradius = 3\n");
        write(dir.path().join("styles/b.toml"), "[row]\nradius = 5\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        assert_eq!(reg.styles().len(), 2);
        let r = |styles: &[&str]| {
            let styles: Vec<String> = styles.iter().map(|s| (*s).to_owned()).collect();
            reg.resolve(CLASSIC_ID, &styles, true, &Prefs::default())
                .0
                .row
                .radius
        };
        assert_eq!(r(&[]), 7.0);
        assert_eq!(r(&["a"]), 3.0);
        assert_eq!(r(&["a", "b"]), 5.0);
        assert_eq!(r(&["b", "a"]), 3.0);
        assert_eq!(r(&["missing"]), 7.0);
    }

    #[test]
    fn the_vault_theme_is_used_only_when_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(vault.join(".doc-editor/theme.toml"), "name = \"Work\"\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&ThemeSources {
            vault_root: Some(vault.clone()),
            vault_allowed: true,
            ..ThemeSources::default()
        });
        let mut a = AppearancePreferences {
            theme: CLASSIC_ID.into(),
            ..AppearancePreferences::default()
        };
        assert_eq!(active_theme_id(&reg, &a, Some(&vault)), CLASSIC_ID);
        a.set_vault_theme_choice(&vault, true);
        assert_eq!(active_theme_id(&reg, &a, Some(&vault)), VAULT_THEME_ID);
        assert_eq!(active_theme_id(&reg, &a, None), CLASSIC_ID);
        a.set_vault_theme_choice(&vault, false);
        assert_eq!(active_theme_id(&reg, &a, Some(&vault)), CLASSIC_ID);
    }

    #[test]
    fn plugin_themes_have_a_place() {
        let mut reg = ThemeRegistry::new();
        reg.set_plugin_themes("acme", &[("Neon".into(), "name = \"Neon\"\n".into())]);
        reg.load(&ThemeSources::default());
        let e = reg.get("plugin:acme:Neon").expect("listed");
        assert_eq!(e.source, ThemeSource::Plugin("acme".into()));
        reg.set_plugin_themes("acme", &[]);
        reg.load(&ThemeSources::default());
        assert!(reg.get("plugin:acme:Neon").is_none());
    }

    #[test]
    fn prism_is_built_in_after_modern_and_new_installs_keep_modern() {
        let reg = ThemeRegistry::new();
        let ids: Vec<&str> = reg.themes().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, [CLASSIC_ID, MODERN_ID, PRISM_ID]);
        let e = reg.get(PRISM_ID).expect("built in");
        assert_eq!(e.source, ThemeSource::BuiltIn);
        assert_eq!(e.name(), "Prism");
        assert!(reg.problems().is_empty(), "{:?}", reg.problems());
        let a = AppearancePreferences::default();
        assert_eq!(a.theme, MODERN_ID, "new installs still start in Modern");
        for dark in [false, true] {
            let (t, problems) = reg.resolve(PRISM_ID, &[], dark, &prefs_from(&a));
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(t, doc_theme::prism(dark));
        }
    }

    #[test]
    fn modern_is_built_in_and_the_pane_choice_overrides_its_cards() {
        let reg = ThemeRegistry::new();
        let e = reg.get(MODERN_ID).expect("built in");
        assert_eq!(e.source, ThemeSource::BuiltIn);
        assert_eq!(e.name(), "Modern");
        assert!(reg.problems().is_empty(), "{:?}", reg.problems());
        let mut a = AppearancePreferences::default();
        assert_eq!(a.theme, MODERN_ID, "new installs start in Modern");
        for dark in [false, true] {
            let (t, problems) = reg.resolve(MODERN_ID, &[], dark, &prefs_from(&a));
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(t.panel.style, PanelStyle::Card);
            assert_eq!(t, doc_theme::modern(dark));
        }
        a.panes = PaneChoice::Flat;
        let (t, _) = reg.resolve(MODERN_ID, &[], true, &prefs_from(&a));
        assert_eq!(t.panel.style, PanelStyle::Flat);
        a.panes = PaneChoice::Cards;
        let (t, _) = reg.resolve(CLASSIC_ID, &[], true, &prefs_from(&a));
        assert_eq!(t.panel.style, PanelStyle::Card);
        let mut want = doc_theme::classic(true);
        want.panel.style = PanelStyle::Card;
        assert_eq!(t, want, "only the pane style changes");
        a.panes = PaneChoice::ThemeDefault;
        assert_eq!(prefs_from(&a).panel_style, None);
    }

    #[test]
    fn preferences_map_onto_the_theme() {
        let mut a = AppearancePreferences {
            mode: AppearanceMode::Dark,
            accent: Some("  ".into()),
            density: Some(DensityChoice::Compact),
            corners: CornerChoice::Round,
            ..AppearancePreferences::default()
        };
        let p = prefs_from(&a);
        assert_eq!(p.accent, None, "blank is unset");
        assert_eq!(p.density, Some(Density::Compact));
        assert_eq!(p.corners, Corners::Round);
        a.accent = Some("#123456".into());
        assert_eq!(prefs_from(&a).accent.as_deref(), Some("#123456"));
    }

    #[test]
    fn templates_read_as_themes() {
        let (doc, problems) = parse(
            &duplicate_template("Mine", "builtin:classic", "Classic"),
            "t",
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(doc.extends.as_deref(), Some("builtin:classic"));
        assert_eq!(doc.name.as_deref(), Some("Mine"));
        let (doc, problems) = parse(&snippet_template("Wide"), "t");
        assert!(problems.is_empty() && doc.extends.is_none());
    }

    /// A vault theme written to hurt the app: colour functions nested far too deep, a chain of
    /// names thousands long, a huge number of unknown keys.
    fn hostile_theme() -> String {
        let mut src = String::from("name = \"Hostile\"\n[palette]\n");
        src.push_str(&format!(
            "deep = \"{}#000{}\"\n",
            "mix(".repeat(5000),
            ", #fff, 0.5)".repeat(5000)
        ));
        for i in 0..5000 {
            src.push_str(&format!("p{i} = \"p{}\"\n", i + 1));
        }
        src.push_str("[surface]\npage = \"p0\"\nbase = \"deep\"\n[nothing]\n");
        for i in 0..5000 {
            src.push_str(&format!("key_{i}_{} = 1\n", "x".repeat(80)));
        }
        src
    }

    #[test]
    fn a_vault_theme_is_not_read_until_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(vault.join(".doc-editor/theme.toml"), &hostile_theme());
        let mut reg = ThemeRegistry::new();
        let mut src = ThemeSources {
            vault_root: Some(vault.clone()),
            ..ThemeSources::default()
        };
        reg.load(&src);
        assert!(reg.vault_has_theme());
        assert!(reg.vault_theme().is_none(), "not read");
        assert!(reg.problems().is_empty());
        assert!(reg.get(VAULT_THEME_ID).is_none());

        // Allowed, it is read and worked out without harm, with its problems capped.
        src.vault_allowed = true;
        reg.load(&src);
        assert!(reg.vault_theme().is_some());
        let problems = reg.problems();
        assert!(
            problems.len() <= doc_theme::MAX_DIAGNOSTICS + 1,
            "{}",
            problems.len()
        );
        for dark in [false, true] {
            let (t, problems) = reg.resolve(VAULT_THEME_ID, &[], dark, &Prefs::default());
            assert_eq!(t.surface.page, doc_theme::classic(dark).surface.page);
            assert!(problems.len() <= 2 * (doc_theme::MAX_DIAGNOSTICS + 1));
            assert!(problems.iter().all(|p| p.message.chars().count() < 300));
        }
    }

    #[test]
    fn no_theme_builds_on_the_vaults() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(
            vault.join(".doc-editor/theme.toml"),
            "name = \"Work\"\n[row]\nradius = 14\n",
        );
        write(
            dir.path().join("themes/sneaky.toml"),
            "name = \"S\"\nextends = \"vault\"\n",
        );
        let mut reg = ThemeRegistry::new();
        reg.load(&ThemeSources {
            vault_root: Some(vault),
            vault_allowed: true,
            ..sources(dir.path())
        });
        let (t, problems) = reg.resolve("user:sneaky", &[], true, &Prefs::default());
        assert_eq!(t.row.radius, 7.0, "the vault's values aren't pulled in");
        assert!(
            problems
                .iter()
                .any(|p| p.message.contains("can't build on")),
            "{problems:?}"
        );
    }

    #[test]
    fn duplicating_the_vault_theme_copies_its_values() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(
            vault.join(".doc-editor/theme.toml"),
            "name = \"Work\"\n[row]\nradius = 14\n[light]\nsurface.page = \"#eeeeee\"\n",
        );
        let mut reg = ThemeRegistry::new();
        reg.load(&ThemeSources {
            vault_root: Some(vault),
            vault_allowed: true,
            ..sources(dir.path())
        });
        let text = reg.duplicate_text("My Work", VAULT_THEME_ID);
        assert!(!text.contains("extends = \"vault\""), "{text}");
        write(dir.path().join("themes/copy.toml"), &text);
        reg.load(&sources(dir.path()));
        assert!(reg.vault_theme().is_none(), "the vault is gone");
        let (t, problems) = reg.resolve("user:copy", &[], false, &Prefs::default());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(t.name, "My Work");
        assert_eq!(t.row.radius, 14.0);
        assert_eq!(t.surface.page, doc_theme::Rgba::hex(0xeeeeee));
    }

    #[test]
    fn duplicate_names_with_quotes_and_line_breaks_stay_one_name() {
        let name = "Mine \"quoted\"\nextends = \"vault\"";
        let (doc, problems) = parse(&duplicate_template(name, "user:a\"b", "A\nB"), "t");
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            doc.name.as_deref(),
            Some("Mine \"quoted\" extends = \"vault\"")
        );
        assert_eq!(doc.extends.as_deref(), Some("user:a\"b"));
        let (doc, problems) = parse(&snippet_template("a\"\nb"), "t");
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(doc.name.as_deref(), Some("a\" b"));
    }

    #[test]
    fn a_last_good_version_stays_with_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        write(
            a.join(".doc-editor/theme.toml"),
            "name = \"A\"\n[row]\nradius = 11\n",
        );
        write(b.join(".doc-editor/theme.toml"), "name = \"B\"\n[row\n");
        let at = |root: &Path| ThemeSources {
            vault_root: Some(root.to_path_buf()),
            vault_allowed: true,
            ..ThemeSources::default()
        };
        let mut reg = ThemeRegistry::new();
        reg.load(&at(&a));
        assert_eq!(reg.vault_theme().map(|e| e.name()), Some("A".into()));
        // Vault B's theme is broken: it is not drawn as vault A's.
        reg.load(&at(&b));
        let (t, _) = reg.resolve(VAULT_THEME_ID, &[], true, &Prefs::default());
        assert_eq!(t.row.radius, 7.0);
        assert_ne!(t.name, "A");
    }

    #[test]
    fn a_file_that_comes_back_empty_keeps_its_last_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("themes/t.toml");
        write(path.clone(), "name = \"T\"\n[row]\nradius = 11\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        // An editor truncates the file before writing it.
        write(path.clone(), "");
        reg.load(&sources(dir.path()));
        let (t, _) = reg.resolve("user:t", &[], true, &Prefs::default());
        assert_eq!(t.row.radius, 11.0);
        assert!(reg.problems()[0].message.contains("empty"));
        write(path, "name = \"T\"\n[row]\nradius = 12\n");
        reg.load(&sources(dir.path()));
        assert_eq!(
            reg.resolve("user:t", &[], true, &Prefs::default())
                .0
                .row
                .radius,
            12.0
        );
        assert!(reg.problems().is_empty());
    }

    #[test]
    fn unreadable_text_in_a_user_theme_falls_back_to_classics() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/ghost.toml"),
            "name = \"Ghost\"\n[text]\nbase = \"surface.editor\"\n",
        );
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        for dark in [false, true] {
            let (t, problems) = reg.resolve("user:ghost", &[], dark, &Prefs::default());
            assert_eq!(t.text, doc_theme::classic(dark).text);
            assert!(
                problems.iter().any(|p| p.message.contains("too faint")),
                "{problems:?}"
            );
            assert_eq!(problems[0].file, "themes/ghost.toml");
        }
        // Classic itself is never touched.
        let (t, problems) = reg.resolve(CLASSIC_ID, &[], true, &Prefs::default());
        assert!(problems.is_empty());
        assert_eq!(t, doc_theme::classic(true));
    }
}
