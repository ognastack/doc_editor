//! The themes the app knows, from every source: built in, the user's themes folder, the open
//! vault's own theme, and enabled plugins. Also the user's style snippets, what of a theme
//! the Customize editor may change, and the design values plugins read
//! ([`plugin_theme_tokens`]).
//!
//! The registry reads files through `doc_storage` and makes sense of them with `doc_theme`;
//! it never fails. A file that can't be read or parsed is reported, and if an earlier read of
//! it worked, that version stays in use until the file is fixed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use doc_storage::config::{AppearancePreferences, CornerChoice, DensityChoice, PaneChoice};
use doc_storage::themes::{ThemeFile, list_theme_files, read_vault_theme, vault_has_theme};
use doc_theme::{
    CLASSIC_ID, Corners, Density, Diagnostic, MODERN_ID, PRISM_ID, PanelStyle, Prefs, ThemeDoc,
    Tokens, chain, classic_doc, clean_name, keep_text_readable, modern_doc, parse, prism_doc,
    resolve_raw, sort_problems, toml_string, write_theme,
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
    /// A plugin's, with the plugin's id and name.
    Plugin { id: String, name: String },
}

impl ThemeSource {
    /// How the source is shown beside a theme's name: a plugin's theme as "From <plugin>", so
    /// a plugin's name never reads as a source of its own ("Built in").
    pub fn label(&self) -> String {
        match self {
            ThemeSource::BuiltIn => "Built in".into(),
            ThemeSource::User => "Yours".into(),
            ThemeSource::Vault => "This vault".into(),
            ThemeSource::Plugin { name, .. } => format!("From {name}"),
        }
    }

    fn is_plugin(&self) -> bool {
        matches!(self, ThemeSource::Plugin { .. })
    }

    fn is_users(&self) -> bool {
        matches!(self, ThemeSource::User | ThemeSource::Vault)
    }
}

/// The most themes one plugin can add.
pub const MAX_PLUGIN_THEMES: usize = 16;

/// One plugin's themes, as the plugin host hands them over: `(theme id, file text)`. The texts
/// are shared, not copied, each time the host lists its plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginThemes {
    pub plugin_id: String,
    pub plugin_name: String,
    pub themes: Vec<(String, Arc<str>)>,
}

/// Whether a plugin that ships themes may have `id`: 1–64 letters, digits, `.`, `-` and `_`,
/// so its themes' ids (`plugin:<id>/<theme>`) read as one name, without a `/` or a `:` of their
/// own.
pub fn is_theme_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// What plugins and the app's look exchange, kept on the kernel: the themes of every enabled
/// (and trusted) plugin, which the host puts here, and the design values of the drawn theme,
/// which the app puts here for plugins to read.
#[derive(Debug, Clone, Default)]
pub struct PluginLook {
    themes: Vec<PluginThemes>,
    /// Bumped whenever `themes` changes.
    pub themes_revision: u64,
    /// The drawn theme's values as plugins read them (none until the app first draws).
    pub tokens: Option<std::sync::Arc<doc_plugin_api::ThemeTokens>>,
}

impl PluginLook {
    /// The enabled plugins' themes, by plugin.
    pub fn themes(&self) -> &[PluginThemes] {
        &self.themes
    }

    /// Every enabled plugin's themes, replacing the list (the revision moves only on a change).
    pub fn set_themes(&mut self, mut list: Vec<PluginThemes>) {
        list.retain(|p| !p.themes.is_empty());
        list.sort_by(|a, b| a.plugin_id.cmp(&b.plugin_id));
        if list != self.themes {
            self.themes = list;
            self.themes_revision += 1;
        }
    }

    /// Takes the themes of `plugin_ids` away (plugins that stopped running).
    pub fn drop_themes_of(&mut self, plugin_ids: &[String]) {
        let before = self.themes.len();
        self.themes.retain(|p| !plugin_ids.contains(&p.plugin_id));
        if self.themes.len() != before {
            self.themes_revision += 1;
        }
    }
}

/// Where a theme's values are set ([`ThemeRegistry::provenance`]).
#[derive(Debug, Clone, Default)]
pub struct ThemeProvenance {
    /// By key: the file that sets the value it ends up with, and how it sets it.
    pub values: HashMap<String, doc_theme::Provenance>,
    /// The themes [`doc_theme::Origin::Theme`] counts, Classic first: id and name.
    pub chain: Vec<(String, String)>,
    /// The snippets [`doc_theme::Origin::Snippet`] counts: id and name.
    pub snippets: Vec<(String, String)>,
}

/// Whether the Customize editor can change a theme, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Editable {
    /// Yes: it writes this file.
    File(PathBuf),
    /// Built into the app: duplicate it to edit the copy.
    BuiltIn,
    /// A plugin's: duplicate it to edit the copy.
    Plugin,
    /// The open vault's own, which the user hasn't let the editor change.
    VaultLocked,
    /// Not a theme here.
    Missing,
}

/// A theme the registry knows.
#[derive(Debug, Clone)]
pub struct ThemeEntry {
    /// `builtin:classic`, `user:<file name>`, `vault`, or `plugin:<plugin>/<theme>`.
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
    /// Each file's version as last read (or kept), by path: what a broken file falls back to.
    /// Apart from what is drawn, which Customize's preview of unsaved edits may replace.
    last_read: HashMap<PathBuf, ThemeDoc>,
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
            last_read: HashMap::new(),
        }
    }

    /// Reads every source again. A file that is broken now (or suddenly empty, as an editor
    /// leaves it halfway through saving) but read fine before keeps its earlier version, with
    /// the new problems reported. Earlier versions are kept by file, and never from another
    /// vault's theme. The vault's theme is read only when [`ThemeSources::vault_allowed`].
    pub fn load(&mut self, sources: &ThemeSources) {
        if self.loaded_vault != sources.vault_root {
            if let Some(path) = self
                .themes
                .iter()
                .find(|e| e.source == ThemeSource::Vault)
                .and_then(|e| e.path.clone())
            {
                self.last_read.remove(&path);
            }
            self.themes.retain(|e| e.source != ThemeSource::Vault);
            self.loaded_vault = sources.vault_root.clone();
        }
        let old = std::mem::take(&mut self.last_read);
        self.themes.clear();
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
        for e in &themes {
            if let Some(path) = &e.path {
                self.last_read.insert(path.clone(), e.doc.clone());
            }
        }
        self.themes = themes;
        self.add_plugin_entries();

        self.styles = sources
            .styles_dir
            .as_deref()
            .map(list_theme_files)
            .unwrap_or_default()
            .into_iter()
            .map(|file| {
                let shown = shown_path(&file.path);
                let (doc, problems) = read_doc(&file, &shown);
                let prev = old.get(&file.path);
                let (doc, problems) = keep_last_good(doc, problems, prev, &file, &shown);
                self.last_read.insert(file.path.clone(), doc.clone());
                StyleEntry {
                    id: file.stem,
                    doc,
                    path: file.path,
                    problems,
                }
            })
            .collect();
    }

    /// Hands over a plugin's themes (`(theme id, file text)`), replacing any it had; none takes
    /// its themes away. They are listed at once as `plugin:<plugin id>/<theme id>`, with the
    /// same checks as any theme file (and at most [`MAX_PLUGIN_THEMES`] of them).
    pub fn set_plugin_themes(
        &mut self,
        plugin_id: &str,
        plugin_name: &str,
        themes: &[(String, Arc<str>)],
    ) {
        let name = clean_name(plugin_name);
        // The plugin host refuses such a plugin's themes; this holds for any other caller.
        let ok = is_theme_plugin_id(plugin_id);
        let entries: Vec<ThemeEntry> = themes
            .iter()
            .filter(|_| ok)
            .take(MAX_PLUGIN_THEMES)
            .map(|(theme, text)| {
                let shown = format!("{}/{}", clean_name(plugin_id), clean_name(theme));
                let (doc, problems) = parse(text, &shown);
                ThemeEntry {
                    id: plugin_theme_id(plugin_id, theme),
                    source: ThemeSource::Plugin {
                        id: plugin_id.to_owned(),
                        name: name.clone(),
                    },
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
        self.add_plugin_entries();
    }

    /// Every enabled plugin's themes at once, as the plugin host lists them: plugins missing
    /// from `list` lose theirs. Returns whether the themes listed changed.
    pub fn sync_plugin_themes(&mut self, list: &[PluginThemes]) -> bool {
        let before: Vec<String> = self.plugin_ids_listed();
        let before_docs: Vec<ThemeDoc> = self
            .themes
            .iter()
            .filter(|e| matches!(e.source, ThemeSource::Plugin { .. }))
            .map(|e| e.doc.clone())
            .collect();
        self.plugin_themes.clear();
        for p in list {
            self.set_plugin_themes(&p.plugin_id, &p.plugin_name, &p.themes);
        }
        self.add_plugin_entries();
        let after_docs: Vec<ThemeDoc> = self
            .themes
            .iter()
            .filter(|e| matches!(e.source, ThemeSource::Plugin { .. }))
            .map(|e| e.doc.clone())
            .collect();
        before != self.plugin_ids_listed() || before_docs != after_docs
    }

    fn plugin_ids_listed(&self) -> Vec<String> {
        self.themes
            .iter()
            .filter(|e| matches!(e.source, ThemeSource::Plugin { .. }))
            .map(|e| e.id.clone())
            .collect()
    }

    /// Lists the plugins' themes after every other theme, by plugin id.
    fn add_plugin_entries(&mut self) {
        self.themes
            .retain(|e| !matches!(e.source, ThemeSource::Plugin { .. }));
        let mut plugin_ids: Vec<&String> = self.plugin_themes.keys().collect();
        plugin_ids.sort();
        for id in plugin_ids {
            self.themes.extend(self.plugin_themes[id].iter().cloned());
        }
    }

    /// Draws theme `id` from `doc` (what the Customize editor has, saved or not) until its file
    /// is read again. Unknown ids are ignored.
    pub fn preview_doc(&mut self, id: &str, doc: ThemeDoc) {
        if let Some(e) = self.themes.iter_mut().find(|e| e.id == id) {
            e.doc = doc;
        }
    }

    /// Draws style snippet `id` from `doc`, as [`Self::preview_doc`] does for a theme.
    pub fn preview_style(&mut self, id: &str, doc: ThemeDoc) {
        if let Some(e) = self.styles.iter_mut().find(|e| e.id == id) {
            e.doc = doc;
        }
    }

    /// Whether the Customize editor may change theme `id`: a file of the user's, or the open
    /// vault's own theme when `vault_editable` (the user let it).
    pub fn editability(&self, id: &str, vault_editable: bool) -> Editable {
        let Some(e) = self.get(id) else {
            return Editable::Missing;
        };
        match (&e.source, &e.path) {
            (ThemeSource::BuiltIn, _) => Editable::BuiltIn,
            (ThemeSource::Plugin { .. }, _) => Editable::Plugin,
            (ThemeSource::Vault, Some(p)) if vault_editable => Editable::File(p.clone()),
            (ThemeSource::Vault, _) => Editable::VaultLocked,
            (ThemeSource::User, Some(p)) => Editable::File(p.clone()),
            (ThemeSource::User, None) => Editable::Missing,
        }
    }

    /// Where each value of theme `id` (with the snippets `styles` and `prefs`) is set, as
    /// [`doc_theme::provenance`] says, with the same files [`Self::resolve`] uses, and those
    /// files' ids and names (what the Customize editor says a value comes from).
    pub fn provenance(
        &self,
        id: &str,
        styles: &[String],
        dark: bool,
        prefs: &Prefs,
    ) -> ThemeProvenance {
        let leaf = self.get(id).unwrap_or(&self.themes[0]);
        let (docs, _) = chain(&leaf.doc, &leaf.id, classic_doc(), CLASSIC_ID, |p| {
            self.parent(&leaf.source, p)
        });
        let snippets: Vec<_> = styles
            .iter()
            .filter_map(|s| self.styles.iter().find(|e| &e.id == s))
            .collect();
        let snippet_docs: Vec<&ThemeDoc> = snippets.iter().map(|e| &e.doc).collect();
        let named = |doc: &ThemeDoc| {
            self.themes
                .iter()
                .find(|e| std::ptr::eq(&e.doc, doc))
                .map(|e| (e.id.clone(), e.name()))
                .unwrap_or_else(|| (CLASSIC_ID.to_owned(), "Classic".to_owned()))
        };
        ThemeProvenance {
            values: doc_theme::provenance(&docs, &snippet_docs, dark, prefs),
            chain: docs.iter().map(|d| named(d)).collect(),
            snippets: snippets.iter().map(|e| (e.id.clone(), e.name())).collect(),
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

    /// The theme an `extends` in a theme from `from` names, or why it can't be built on. A
    /// vault's own theme can't: it belongs to whichever vault is open, and only while the user
    /// allows it. Nor can a theme from another kind of source: the user's themes don't build on
    /// a plugin's (which goes when the plugin is switched off), and a plugin's don't build on
    /// the user's (which a plugin can't know, and could read through).
    fn parent(&self, from: &ThemeSource, id: &str) -> Result<&ThemeDoc, String> {
        if id == VAULT_THEME_ID {
            return Err("a vault's own theme, which other themes can't build on".into());
        }
        let e = self
            .get(id)
            .ok_or_else(|| "which isn't a theme here".to_owned())?;
        if from.is_users() && e.source.is_plugin() {
            return Err(
                "a plugin's theme, which your themes can't build on (duplicate it instead)".into(),
            );
        }
        if from.is_plugin() && e.source.is_users() {
            return Err("one of your themes, which a plugin's theme can't build on".into());
        }
        Ok(&e.doc)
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
            let (_, chain_problems) = chain(&e.doc, &e.id, classic_doc(), CLASSIC_ID, |p| {
                self.parent(&e.source, p)
            });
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
        let (tokens, problems) = self.resolve_with(id, styles, dark, prefs, true);
        (tokens.densified(), problems)
    }

    /// As [`resolve`](Self::resolve), with the values as the theme's files set them, for
    /// Customize, which shows them and writes them back: no density applied, and text kept
    /// as set even when too faint to read (Customize warns on it; the theme drawn uses
    /// Classic's text then).
    pub fn resolve_raw(
        &self,
        id: &str,
        styles: &[String],
        dark: bool,
        prefs: &Prefs,
    ) -> (Tokens, Vec<Diagnostic>) {
        self.resolve_with(id, styles, dark, prefs, false)
    }

    fn resolve_with(
        &self,
        id: &str,
        styles: &[String],
        dark: bool,
        prefs: &Prefs,
        keep_readable: bool,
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
            self.parent(&leaf.source, p)
        });
        problems.extend(chain_problems);
        let snippets: Vec<&ThemeDoc> = styles
            .iter()
            .filter_map(|s| self.styles.iter().find(|e| &e.id == s))
            .map(|e| &e.doc)
            .collect();
        let (mut tokens, resolve_problems) = resolve_raw(&docs, &snippets, dark, prefs);
        problems.extend(resolve_problems);
        // A theme from a file (or snippets over a built-in one) keeps its text readable.
        if keep_readable
            && (leaf.source != ThemeSource::BuiltIn || !snippets.is_empty())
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
    /// on it, with a commented template; or, for the open vault's own theme and a plugin's
    /// (which no theme of the user's can build on), a copy of every value it has in both modes.
    pub fn duplicate_text(&self, name: &str, base_id: &str) -> String {
        let base = self.get(base_id);
        let base_name = base.map(|e| e.name()).unwrap_or_else(|| "Classic".into());
        let whose = match base.map(|e| &e.source) {
            _ if base_id == VAULT_THEME_ID => Some("a vault's theme".to_owned()),
            Some(ThemeSource::Plugin { name, .. }) => Some(format!("a theme from {name}")),
            _ => None,
        };
        if let Some(whose) = whose {
            let prefs = Prefs::default();
            let light = self.resolve(base_id, &[], false, &prefs).0;
            let dark = self.resolve(base_id, &[], true, &prefs).0;
            let header = format!(
                "{}: a copy of {whose}, {}.\n\nEvery value it had, in both modes. \
                 Save the file and the app changes at once.",
                clean_name(name),
                clean_name(&base_name)
            );
            return write_theme(&clean_name(name), &header, &light, &dark);
        }
        duplicate_template(name, base_id, &base_name)
    }
}

/// The id a plugin's theme is listed under: `plugin:<plugin id>/<theme id>`.
pub fn plugin_theme_id(plugin_id: &str, theme: &str) -> String {
    format!("plugin:{plugin_id}/{theme}")
}

/// What plugins are told the drawn theme is: a built-in or plugin theme by its id and name; the
/// user's own themes and a vault's only as `user` / "Your theme" and `vault` / "Vault theme",
/// so file names and names the user gave never reach a plugin.
pub fn plugin_theme_identity(id: &str, name: &str) -> (String, String) {
    if id.starts_with("builtin:") || is_plugin_theme_id(id) {
        (id.to_owned(), name.to_owned())
    } else if id == VAULT_THEME_ID {
        ("vault".into(), "Vault theme".into())
    } else {
        ("user".into(), "Your theme".into())
    }
}

/// The design values plugins read ([`doc_plugin_api::ThemeTokens`]) from the drawn theme `t`
/// (worked out, density applied), listed as `id` ([`plugin_theme_identity`]), at `revision`.
///
/// A glass theme's colours are given in its opaque form ([`Tokens::solidified`]): a plugin
/// paints them flat, with nothing behind them to show through, so a translucent surface would
/// read wrong. The schema has nothing for glass itself.
pub fn plugin_theme_tokens(t: &Tokens, id: &str, revision: u64) -> doc_plugin_api::ThemeTokens {
    use doc_plugin_api::{THEME_TOKENS_SCHEMA, ThemeColors, ThemeFonts, ThemeTokens};
    use doc_theme::visit::{RADIUS_NAMES, SPACE_NAMES};
    let solid = t.solidified();
    let t = &solid;
    let hex = |c: doc_theme::Rgba| c.to_hex();
    let mut palette = std::collections::BTreeMap::new();
    t.palette.clone().for_each_palette(|name, c| {
        palette.insert(name.to_owned(), hex(c));
    });
    let mut radius = std::collections::BTreeMap::new();
    // One value per name: a name added to the scale without its value here doesn't build.
    let radii: [f32; RADIUS_NAMES.len()] = [
        t.radius.none,
        t.radius.xs,
        t.radius.sm,
        t.radius.md,
        t.radius.lg,
        t.radius.xl,
        t.radius.xxl,
        t.radius.full,
    ];
    for (name, v) in RADIUS_NAMES.iter().zip(radii) {
        radius.insert((*name).to_owned(), v);
    }
    let space = SPACE_NAMES
        .iter()
        .zip(t.space.steps)
        .map(|(n, v)| ((*n).to_owned(), v))
        .collect();
    let ty = &t.typography;
    let font_sizes = [
        ("ui", ty.ui.size),
        ("small", ty.small.size),
        ("body", ty.body.size),
        ("mono", ty.mono.size),
        ("editor", ty.editor.size),
    ]
    .into_iter()
    .map(|(n, v)| (n.to_owned(), v))
    .collect();
    let s = &t.surface;
    let (theme_id, theme_name) = plugin_theme_identity(id, &t.name);
    ThemeTokens {
        schema: THEME_TOKENS_SCHEMA,
        revision,
        theme_id,
        theme_name,
        mode: if t.dark { "dark" } else { "light" }.into(),
        palette,
        colors: ThemeColors {
            page: hex(s.page),
            sunken: hex(s.sunken),
            base: hex(s.base),
            raised: hex(s.raised),
            overlay: hex(s.overlay),
            preview: hex(s.preview),
            text: hex(t.text.base),
            text_muted: hex(t.text.muted),
            text_faint: hex(t.text.faint),
            on_accent: hex(t.accent.on_solid),
            border_muted: hex(t.border.muted),
            border: hex(t.border.base),
            border_strong: hex(t.border.strong),
            focus: hex(t.border.focus),
            accent: hex(t.accent.base),
            accent_solid: hex(t.accent.solid),
            success: hex(t.states.success.fg),
            warning: hex(t.states.warning.fg),
            danger: hex(t.states.danger.fg),
            info: hex(t.states.info.fg),
            selection: hex(t.selection.bg),
            link: hex(t.wikilinks.resolved),
        },
        radius,
        space,
        border_width: t.border_width,
        fonts: ThemeFonts {
            ui: ty.fonts.ui.clone(),
            mono: ty.fonts.mono.clone(),
            prose: ty.fonts.prose.clone(),
        },
        font_sizes,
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
    old: &HashMap<PathBuf, ThemeDoc>,
) -> ThemeEntry {
    let shown = shown_path(&file.path);
    let (doc, problems) = read_doc(&file, &shown);
    let prev = old.get(&file.path);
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
/// chosen one. A plugin's theme whose plugin isn't running (switched off, its vault not
/// trusted, or not loaded yet at launch) gives way to [`PLUGIN_THEME_FALLBACK`] while it is
/// away; the choice itself stays saved, so the theme comes back with its plugin.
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
        _ if is_plugin_theme_id(&appearance.theme) && registry.get(&appearance.theme).is_none() => {
            PLUGIN_THEME_FALLBACK.to_owned()
        }
        _ => appearance.theme.clone(),
    }
}

/// What is drawn while a chosen plugin theme's plugin is away: the default theme. The same
/// every time (at launch, before plugins load, too), whatever the theme built on.
pub const PLUGIN_THEME_FALLBACK: &str = doc_theme::MODERN_ID;

/// Whether `id` names a plugin's theme.
pub fn is_plugin_theme_id(id: &str) -> bool {
    id.starts_with("plugin:")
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
        reg.set_plugin_themes(
            "acme",
            "Acme Looks",
            &[("neon".into(), "name = \"Neon\"\n".into())],
        );
        let e = reg.get("plugin:acme/neon").expect("listed at once");
        assert_eq!(e.source.label(), "From Acme Looks");
        // A reload keeps them: plugins hand them over themselves.
        reg.load(&ThemeSources::default());
        assert!(reg.get("plugin:acme/neon").is_some());
        assert_eq!(reg.editability("plugin:acme/neon", false), Editable::Plugin);
        reg.set_plugin_themes("acme", "Acme Looks", &[]);
        assert!(reg.get("plugin:acme/neon").is_none());
    }

    #[test]
    fn plugin_themes_are_held_to_the_limits_of_any_theme_file() {
        let mut reg = ThemeRegistry::new();
        let hostile = "name = \"Hostile\"\n[palette]\ntext = \"#000000\"\n\
                       editor = \"#000000\"\ncard = \"#000000\"\npreview = \"#000000\"\n\
                       sidebar = \"#000000\"\nchrome = \"#000000\"\n\
                       [row]\nradius = 1e30\n[typography]\nui.size = 5000\n"
            .to_owned();
        let hostile: Arc<str> = hostile.into();
        let many: Vec<(String, Arc<str>)> = (0..40)
            .map(|i| (format!("t{i}"), hostile.clone()))
            .collect();
        let changed = reg.sync_plugin_themes(&[PluginThemes {
            plugin_id: "evil".into(),
            plugin_name: "Evil".into(),
            themes: many,
        }]);
        assert!(changed);
        let listed = reg
            .themes()
            .iter()
            .filter(|e| matches!(e.source, ThemeSource::Plugin { .. }))
            .count();
        assert_eq!(listed, MAX_PLUGIN_THEMES);
        let (t, problems) = reg.resolve("plugin:evil/t0", &[], true, &Prefs::default());
        assert!(t.row.radius <= 999.0 && t.typography.ui.size <= 96.0);
        assert!(
            doc_theme::contrast(t.text.base, t.surface.editor) >= doc_theme::TEXT_FLOOR,
            "the contrast floor holds"
        );
        assert!(
            problems.iter().any(|p| p.message.contains("too faint")),
            "{problems:?}"
        );
        // Unchanged: nothing to do. Gone from the list: gone.
        assert!(
            !reg.sync_plugin_themes(&[PluginThemes {
                plugin_id: "evil".into(),
                plugin_name: "Evil".into(),
                themes: (0..40)
                    .map(|i| (format!("t{i}"), hostile.clone()))
                    .collect(),
            }])
        );
        assert!(reg.sync_plugin_themes(&[]));
        assert!(reg.get("plugin:evil/t0").is_none());
    }

    #[test]
    fn plugin_look_bumps_its_revision_only_on_a_change() {
        let mut look = PluginLook::default();
        let one = PluginThemes {
            plugin_id: "a".into(),
            plugin_name: "A".into(),
            themes: vec![("x".into(), "name = \"X\"".into())],
        };
        look.set_themes(vec![one.clone()]);
        assert_eq!(look.themes_revision, 1);
        look.set_themes(vec![one.clone()]);
        assert_eq!(look.themes_revision, 1);
        look.drop_themes_of(&["b".into()]);
        assert_eq!(look.themes_revision, 1);
        look.drop_themes_of(&["a".into()]);
        assert_eq!(look.themes_revision, 2);
        assert!(look.themes().is_empty());
    }

    #[test]
    fn tokens_for_plugins_carry_the_drawn_themes_values() {
        let reg = ThemeRegistry::new();
        let (t, _) = reg.resolve(MODERN_ID, &[], false, &Prefs::default());
        let tokens = plugin_theme_tokens(&t, MODERN_ID, 7);
        assert_eq!(tokens.schema, doc_plugin_api::THEME_TOKENS_SCHEMA);
        assert_eq!(tokens.revision, 7);
        assert_eq!(tokens.mode, "light");
        assert_eq!(tokens.theme_name, "Modern");
        assert_eq!(tokens.colors.accent, t.accent.base.to_hex());
        assert_eq!(tokens.colors.text, t.text.base.to_hex());
        assert_eq!(tokens.radius["md"], t.radius.md);
        assert_eq!(tokens.space["s4"], t.space.steps[4]);
        assert_eq!(tokens.font_sizes["ui"], t.typography.ui.size);
        assert!(tokens.palette.contains_key("accent"));
        assert!(tokens.colors.page.starts_with('#'));
    }

    #[test]
    fn tokens_for_plugins_give_a_glass_themes_opaque_colours() {
        let reg = ThemeRegistry::new();
        for dark in [false, true] {
            let (t, _) = reg.resolve(PRISM_ID, &[], dark, &Prefs::default());
            assert!(t.has_glass());
            let opaque = t.solidified();
            let tokens = plugin_theme_tokens(&t, PRISM_ID, 1);
            assert_eq!(tokens.theme_name, "Prism");
            for (got, want) in [
                (&tokens.colors.page, opaque.surface.page),
                (&tokens.colors.base, opaque.surface.base),
                (&tokens.colors.raised, opaque.surface.raised),
                (&tokens.colors.overlay, opaque.surface.overlay),
                (&tokens.colors.preview, opaque.surface.preview),
            ] {
                assert_eq!(*got, want.to_hex());
                assert_eq!(want.alpha, 1.0, "{got} is opaque");
            }
        }
    }

    #[test]
    fn only_the_users_files_and_an_allowed_vault_theme_are_editable() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        write(dir.path().join("themes/mine.toml"), "name = \"Mine\"\n");
        write(vault.join(".doc-editor/theme.toml"), "name = \"Work\"\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&ThemeSources {
            vault_root: Some(vault.clone()),
            vault_allowed: true,
            ..sources(dir.path())
        });
        assert_eq!(reg.editability(CLASSIC_ID, true), Editable::BuiltIn);
        assert_eq!(reg.editability(MODERN_ID, true), Editable::BuiltIn);
        assert!(matches!(
            reg.editability("user:mine", false),
            Editable::File(_)
        ));
        assert_eq!(
            reg.editability(VAULT_THEME_ID, false),
            Editable::VaultLocked
        );
        assert!(matches!(
            reg.editability(VAULT_THEME_ID, true),
            Editable::File(_)
        ));
        assert_eq!(reg.editability("user:none", true), Editable::Missing);
    }

    #[test]
    fn provenance_names_the_files_values_come_from() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/mine.toml"),
            "name = \"Mine\"\nextends = \"builtin:modern\"\n[row]\nradius = 3\n",
        );
        write(dir.path().join("styles/flat.toml"), "[chip]\nradius = 0\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        let p = reg.provenance("user:mine", &["flat".into()], true, &Prefs::default());
        let ids: Vec<&str> = p.chain.iter().map(|(i, _)| i.as_str()).collect();
        assert_eq!(ids, [CLASSIC_ID, MODERN_ID, "user:mine"]);
        assert_eq!(p.snippets, [("flat".to_owned(), "flat".to_owned())]);
        assert_eq!(p.values["row.radius"].origin, doc_theme::Origin::Theme(2));
        assert_eq!(
            p.values["chip.radius"].origin,
            doc_theme::Origin::Snippet(0)
        );
        assert_eq!(p.values["text.base"].origin, doc_theme::Origin::Theme(0));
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

    fn plugin(id: &str, name: &str, themes: &[(&str, &str)]) -> PluginThemes {
        PluginThemes {
            plugin_id: id.into(),
            plugin_name: name.into(),
            themes: themes
                .iter()
                .map(|(t, text)| ((*t).to_owned(), Arc::from(*text)))
                .collect(),
        }
    }

    #[test]
    fn themes_dont_build_on_another_kind_of_source() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/mine.toml"),
            "name = \"Mine\"\nextends = \"plugin:looks/dusk\"\n",
        );
        write(
            dir.path().join("themes/base.toml"),
            "name = \"Base\"\n[row]\nradius = 3\n",
        );
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        reg.sync_plugin_themes(&[plugin(
            "looks",
            "Looks",
            &[
                ("dusk", "name = \"Dusk\"\n[row]\nradius = 11\n"),
                ("peek", "name = \"Peek\"\nextends = \"base\"\n"),
                ("peek2", "name = \"Peek 2\"\nextends = \"user:base\"\n"),
                ("on", "name = \"On\"\nextends = \"plugin:looks/dusk\"\n"),
            ],
        )]);
        let prefs = Prefs::default();
        // Yours on a plugin's: refused, Classic's value.
        let (t, problems) = reg.resolve("user:mine", &[], true, &prefs);
        assert_eq!(t.row.radius, 7.0);
        assert!(
            problems
                .iter()
                .any(|p| p.message.contains("plugin's theme")),
            "{problems:?}"
        );
        // A plugin's on yours: refused, by name or by id.
        for id in ["plugin:looks/peek", "plugin:looks/peek2"] {
            let (t, problems) = reg.resolve(id, &[], true, &prefs);
            assert_eq!(t.row.radius, 7.0, "{id}");
            assert!(
                problems.iter().any(|p| p.message.contains("your themes")),
                "{problems:?}"
            );
        }
        // A plugin's on its own, and on a built-in one: fine.
        let (t, _) = reg.resolve("plugin:looks/on", &[], true, &prefs);
        assert_eq!(t.row.radius, 11.0);
    }

    #[test]
    fn duplicating_a_plugins_theme_copies_its_values() {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        reg.sync_plugin_themes(&[plugin(
            "looks",
            "Looks",
            &[(
                "dusk",
                "name = \"Dusk\"\nextends = \"builtin:modern\"\n[row]\nradius = 11\n",
            )],
        )]);
        let text = reg.duplicate_text("My Dusk", "plugin:looks/dusk");
        assert!(!text.contains("plugin:"), "{text}");
        assert!(text.contains("a theme from Looks"), "{text}");
        write(dir.path().join("themes/copy.toml"), &text);
        reg.load(&sources(dir.path()));
        // The plugin goes: the copy keeps every value.
        reg.sync_plugin_themes(&[]);
        let (t, problems) = reg.resolve("user:copy", &[], true, &Prefs::default());
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(t.row.radius, 11.0);
        let modern = reg.resolve(MODERN_ID, &[], true, &Prefs::default()).0;
        assert_eq!(t.surface.page, modern.surface.page, "Modern's values too");
    }

    #[test]
    fn a_chosen_plugin_theme_away_draws_the_fallback_without_changing_the_choice() {
        let mut reg = ThemeRegistry::new();
        let mut a = AppearancePreferences {
            theme: "plugin:looks/dusk".into(),
            ..Default::default()
        };
        // At launch, before the plugin loads: the fallback, every time.
        assert_eq!(active_theme_id(&reg, &a, None), PLUGIN_THEME_FALLBACK);
        reg.sync_plugin_themes(&[plugin("looks", "Looks", &[("dusk", "name = \"Dusk\"\n")])]);
        assert_eq!(active_theme_id(&reg, &a, None), "plugin:looks/dusk");
        reg.sync_plugin_themes(&[]);
        assert_eq!(active_theme_id(&reg, &a, None), PLUGIN_THEME_FALLBACK);
        assert_eq!(a.theme, "plugin:looks/dusk");
        // Any other missing theme is resolved (and reported) as before.
        a.theme = "user:gone".into();
        assert_eq!(active_theme_id(&reg, &a, None), "user:gone");
    }

    #[test]
    fn plugins_with_odd_ids_ship_no_themes() {
        let mut reg = ThemeRegistry::new();
        for id in ["a/b", "a:b", "", "spaced id", &"x".repeat(65)] {
            reg.sync_plugin_themes(&[plugin(id, "Odd", &[("t", "name = \"T\"\n")])]);
            assert!(reg.themes().iter().all(|e| !e.source.is_plugin()), "{id:?}");
        }
        assert!(is_theme_plugin_id("reading-stats.v2_x"));
    }

    #[test]
    fn plugins_learn_built_in_and_plugin_themes_by_name_but_not_yours() {
        assert_eq!(
            plugin_theme_identity(MODERN_ID, "Modern"),
            (MODERN_ID.to_owned(), "Modern".to_owned())
        );
        assert_eq!(
            plugin_theme_identity("plugin:looks/dusk", "Dusk").0,
            "plugin:looks/dusk"
        );
        assert_eq!(
            plugin_theme_identity("user:my-secret-project", "Secret Project"),
            ("user".to_owned(), "Your theme".to_owned())
        );
        assert_eq!(
            plugin_theme_identity(VAULT_THEME_ID, "Acme Corp"),
            ("vault".to_owned(), "Vault theme".to_owned())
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

    /// Customize's preview of unsaved edits is never what a broken file falls back to: the
    /// last version read from the file is.
    #[test]
    fn a_broken_file_falls_back_to_what_was_read_not_a_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("themes/t.toml");
        write(path.clone(), "name = \"T\"\n[row]\nradius = 11\n");
        let mut reg = ThemeRegistry::new();
        reg.load(&sources(dir.path()));
        let (preview, _) = parse("name = \"T\"\n[row]\nradius = 3\n", "t.toml");
        reg.preview_doc("user:t", preview);
        assert_eq!(
            reg.resolve("user:t", &[], true, &Prefs::default())
                .0
                .row
                .radius,
            3.0
        );
        write(path.clone(), "name = \"T\"\n[row\n");
        reg.load(&sources(dir.path()));
        let (t, _) = reg.resolve("user:t", &[], true, &Prefs::default());
        assert_eq!(
            t.row.radius, 11.0,
            "the file's last version, not the preview"
        );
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
