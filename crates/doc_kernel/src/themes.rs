//! The themes the app knows, from every source: built in, the user's themes folder, the open
//! vault's own theme, and plugins (a hook for now). Also the user's style snippets.
//!
//! The registry reads files through `doc_storage` and makes sense of them with `doc_theme`;
//! it never fails. A file that can't be read or parsed is reported, and if an earlier read of
//! it worked, that version stays in use until the file is fixed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use doc_storage::config::{AppearancePreferences, CornerChoice, DensityChoice};
use doc_storage::themes::{ThemeFile, list_theme_files, read_vault_theme};
use doc_theme::{
    CLASSIC_ID, Corners, Density, Diagnostic, Prefs, ThemeDoc, Tokens, chain, classic_doc, parse,
    resolve,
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
        }
    }

    /// Reads every source again. A file that is broken now but read fine before keeps its
    /// earlier version (with the new problems reported).
    pub fn load(&mut self, sources: &ThemeSources) {
        let old: HashMap<String, ThemeEntry> =
            self.themes.drain(..).map(|e| (e.id.clone(), e)).collect();
        let mut themes = builtins();
        if let Some(dir) = &sources.themes_dir {
            for file in list_theme_files(dir) {
                let id = format!("user:{}", file.stem);
                themes.push(entry_from_file(id, ThemeSource::User, file, &old));
            }
        }
        if let Some(root) = &sources.vault_root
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

        let old_styles: HashMap<String, StyleEntry> =
            self.styles.drain(..).map(|s| (s.id.clone(), s)).collect();
        self.styles = sources
            .styles_dir
            .as_deref()
            .map(list_theme_files)
            .unwrap_or_default()
            .into_iter()
            .map(|file| {
                let shown = shown_path(&file.path);
                let (doc, problems) = read_doc(&file, &shown);
                let doc = match old_styles.get(&file.stem) {
                    Some(prev) if doc.broken => prev.doc.clone(),
                    _ => doc,
                };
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

    /// Whether the open vault has a theme of its own.
    pub fn vault_theme(&self) -> Option<&ThemeEntry> {
        self.themes.iter().find(|e| e.source == ThemeSource::Vault)
    }

    /// Problems reading the theme and snippet files, every file's, and with what each theme
    /// builds on (a loop, a theme that isn't there).
    pub fn problems(&self) -> Vec<Diagnostic> {
        let mut all: Vec<Diagnostic> = Vec::new();
        for e in &self.themes {
            all.extend(e.problems.iter().cloned());
            let (_, chain_problems) = chain(&e.doc, &e.id, classic_doc(), CLASSIC_ID, |p| {
                self.get(p).map(|e| &e.doc)
            });
            for p in chain_problems {
                if !all.contains(&p) {
                    all.push(p);
                }
            }
        }
        all.extend(self.styles.iter().flat_map(|s| s.problems.iter().cloned()));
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
            self.get(p).map(|e| &e.doc)
        });
        problems.extend(chain_problems);
        let snippets: Vec<&ThemeDoc> = styles
            .iter()
            .filter_map(|s| self.styles.iter().find(|e| &e.id == s))
            .map(|e| &e.doc)
            .collect();
        let (tokens, resolve_problems) = resolve(&docs, &snippets, dark, prefs);
        problems.extend(resolve_problems);
        (tokens, problems)
    }
}

fn builtins() -> Vec<ThemeEntry> {
    vec![ThemeEntry {
        id: CLASSIC_ID.to_owned(),
        source: ThemeSource::BuiltIn,
        doc: classic_doc().clone(),
        path: None,
        problems: Vec::new(),
    }]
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

fn entry_from_file(
    id: String,
    source: ThemeSource,
    file: ThemeFile,
    old: &HashMap<String, ThemeEntry>,
) -> ThemeEntry {
    let shown = shown_path(&file.path);
    let (doc, problems) = read_doc(&file, &shown);
    let doc = match old.get(&id) {
        // Keep the last version that worked while the file is broken.
        Some(prev) if doc.broken && !prev.doc.broken => prev.doc.clone(),
        _ => doc,
    };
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
/// comments showing how to change things.
pub fn duplicate_template(name: &str, base_id: &str, base_name: &str) -> String {
    format!(
        r##"# {name}: a theme of your own, built on {base_name}.
#
# Every value a theme can set has a key; see the built-in Classic theme for all of them.
# A value may be a colour (#rrggbb, #rrggbbaa, oklch(L C H), a palette name, another key,
# mix(a, b, 0.5) or alpha(colour, 0.5)), a number, or a step of a scale ("md", "s4").
# Save the file and the app changes at once.

name = "{name}"
extends = "{base_id}"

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
    format!(
        r##"# {name}: a style snippet. Switch it on in Appearance; it applies over any theme.
# Set only what it changes, with the same keys a theme uses.

name = "{name}"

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
            ..sources(dir.path())
        });
        let ids: Vec<&str> = reg.themes().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            ["builtin:classic", "user:dusk", "user:harbour", "vault"]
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
            ..ThemeSources::default()
        });
        let mut a = AppearancePreferences::default();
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
}
