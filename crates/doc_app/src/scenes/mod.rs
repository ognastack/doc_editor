//! Headless scenes for screenshots (`--snap <png> --scene <name>`): each sets up the app
//! to show one feature. One module per feature, each with its own `SCENES`; a new feature
//! adds a module and a line in [`GROUPS`].

use std::path::{Path, PathBuf};

use doc_plugin_host::PluginManager;
use doc_storage::VaultStore;
use doc_storage::config::{ThemeMode, ViewMode};
use doc_ui::state::clip::{ClipDialog, ClipMode};
use doc_ui::{
    AppState, InspectorTab, PaletteMode, SidebarMode, VaultChange, WindowContent,
    find_demo_vault_dir, windows::WindowRegistry,
};
use rune::TextEdit;

mod agent;
mod appearance;
mod diagrams;
mod drawing;
mod editor;
mod files;
mod graph;
mod navigation;
mod plugins;
mod research;
mod states;
mod tables;
mod templates;
mod terminal;
mod vaults;
mod windows;

#[cfg(test)]
mod parity;

/// A scene: its `--scene` name, and what sets it up.
pub type Scene = (&'static str, fn(&mut AppState));

/// Every feature's scenes.
const GROUPS: &[&[Scene]] = &[
    agent::SCENES,
    editor::SCENES,
    navigation::SCENES,
    graph::SCENES,
    files::SCENES,
    plugins::SCENES,
    vaults::SCENES,
    windows::SCENES,
    diagrams::SCENES,
    drawing::SCENES,
    templates::SCENES,
    tables::SCENES,
    research::SCENES,
    terminal::SCENES,
    states::SCENES,
    appearance::SCENES,
];

/// Every scene, for the app's `--scene`.
pub fn all() -> &'static [Scene] {
    static ALL: std::sync::LazyLock<Vec<Scene>> =
        std::sync::LazyLock::new(|| GROUPS.iter().flat_map(|g| g.iter().copied()).collect());
    &ALL
}

/// Whether this run shows a scene (`--scene`) or runs headless (`--snap`…): then the app
/// keeps the agent activity log in memory, so no scene touches the user's real log.
pub fn requested() -> bool {
    rune::is_headless() || std::env::args().any(|a| a == "--scene" || a.starts_with("--scene="))
}

fn load_demo_vault(s: &mut AppState) {
    load_demo_vault_with_trust(s, true);
}

fn load_demo_vault_with_trust(s: &mut AppState, trust_plugins: bool) {
    s.persist_enabled = false;
    // Scenes draw the built-in themes with the default choices, whatever the user picked.
    s.kernel.config.appearance = doc_storage::config::AppearancePreferences {
        mode: doc_storage::config::AppearanceMode::Dark,
        ..Default::default()
    };
    s.use_theme_dir(None);
    // The agent activity log stays in memory: a scene never writes the user's data folder.
    s.kernel.activity.set_dir(None);
    s.plugins = Box::new(PluginManager::new());
    if let Some(dir) = find_demo_vault_dir() {
        if let Ok(canonical) = std::fs::canonicalize(&dir) {
            s.kernel.config.set_vault_trusted(&canonical, trust_plugins);
        }
        // Scenes run on `fixtures/` in place: nothing they do (an autosave, a diagram window
        // writing its draft) may reach it, so the vault opens read-only from the start.
        if let Ok(store) = doc_storage::LocalFsStore::open(&dir) {
            s.open_vault_store(std::sync::Arc::new(ReadOnlyStore(std::sync::Arc::new(
                store,
            ))));
        }
    }
}

/// The demo vault as scenes see it: read as usual, while every write "succeeds" without
/// touching the disk, so the app behaves (and looks) as it would after saving.
struct ReadOnlyStore(std::sync::Arc<dyn VaultStore>);

impl VaultStore for ReadOnlyStore {
    fn root_name(&self) -> String {
        self.0.root_name()
    }
    fn root_path(&self) -> Option<&Path> {
        self.0.root_path()
    }
    fn resolve_safe(&self, rel: &Path) -> doc_storage::Result<PathBuf> {
        self.0.resolve_safe(rel)
    }
    fn relativize(&self, abs: &Path) -> Option<PathBuf> {
        self.0.relativize(abs)
    }
    fn scan_tree(&self) -> doc_storage::Result<Vec<doc_storage::VaultNode>> {
        self.0.scan_tree()
    }
    fn list_markdown_files(&self) -> doc_storage::Result<Vec<PathBuf>> {
        self.0.list_markdown_files()
    }
    fn read_note(&self, rel: &Path) -> doc_storage::Result<(String, [u8; 32])> {
        self.0.read_note(rel)
    }
    fn modified_time(&self, rel: &Path) -> Option<std::time::SystemTime> {
        self.0.modified_time(rel)
    }
    fn list_attachment_files(&self) -> doc_storage::Result<Vec<PathBuf>> {
        self.0.list_attachment_files()
    }
    fn read_file_bytes(&self, rel: &Path, limit: u64) -> doc_storage::Result<(Vec<u8>, u64)> {
        self.0.read_file_bytes(rel, limit)
    }
    fn file_info(&self, rel: &Path) -> Option<doc_storage::FileInfo> {
        self.0.file_info(rel)
    }
    // Writes: nothing reaches the disk.
    fn write_note(&self, _rel: &Path, content: &str) -> doc_storage::Result<[u8; 32]> {
        Ok(doc_storage::content_hash(content))
    }
    fn create_note(&self, rel: &Path, _initial: &str) -> doc_storage::Result<PathBuf> {
        Ok(rel.with_extension("md"))
    }
    fn create_folder(&self, rel: &Path) -> doc_storage::Result<PathBuf> {
        Ok(rel.to_path_buf())
    }
    fn rename_entry(&self, _old: &Path, new: &Path) -> doc_storage::Result<PathBuf> {
        Ok(new.to_path_buf())
    }
    fn trash_entry(&self, _rel: &Path) -> doc_storage::Result<()> {
        Ok(())
    }
    fn create_file_bytes(&self, rel: &Path, _bytes: &[u8]) -> doc_storage::Result<PathBuf> {
        Ok(rel.to_path_buf())
    }
    fn write_file_bytes(
        &self,
        rel: &Path,
        _bytes: &[u8],
        _create_new: bool,
    ) -> doc_storage::Result<PathBuf> {
        Ok(rel.to_path_buf())
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn vault_scene_base(s: &mut AppState) {
    load_demo_vault(s);
    seed_recent_vaults(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Files;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
}

/// Demo vault first, then other existing folders of this repository as stand-in vaults.
fn seed_recent_vaults(s: &mut AppState) {
    let Some(demo) = find_demo_vault_dir().and_then(|d| std::fs::canonicalize(d).ok()) else {
        return;
    };
    let mut recent = vec![demo.clone()];
    if let Some(repo) = demo.parent().and_then(Path::parent) {
        for name in ["docs", "examples", "packaging"] {
            let dir = repo.join(name);
            if dir.is_dir() {
                recent.push(dir);
            }
        }
    }
    s.kernel.config.recent_vaults = recent;
    s.refresh_recent_vaults();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_names_are_unique() {
        let mut names: Vec<&str> = all().iter().map(|(n, _)| *n).collect();
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
        assert!(GROUPS.iter().all(|g| !g.is_empty()), "no empty group");
    }

    /// Every screenshot in `docs/screenshots/` has a scene that makes it, so the README's
    /// pictures can all be taken again.
    #[test]
    fn every_screenshot_has_a_scene() {
        // Screenshots saved under a shorter name than their scene's.
        const RENAMED: &[(&str, &str)] = &[
            ("diagram-chart", "diagram-window-chart"),
            ("diagram-quadrant", "diagram-window-quadrant"),
        ];
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/screenshots");
        let names: Vec<&str> = all().iter().map(|(n, _)| *n).collect();
        let mut shots = 0;
        let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        for entry in entries {
            let file = entry.unwrap().file_name().to_string_lossy().into_owned();
            let Some((shot, ext)) = file.rsplit_once('.') else {
                continue;
            };
            if !ext.eq_ignore_ascii_case("png") {
                continue;
            }
            let scene = RENAMED
                .iter()
                .find(|(s, _)| *s == shot)
                .map_or(shot, |(_, scene)| scene);
            assert!(names.contains(&scene), "{file} has a scene");
            shots += 1;
        }
        assert!(shots > 0, "screenshots found in {}", dir.display());
        for (shot, _) in RENAMED {
            assert!(
                dir.join(format!("{shot}.png")).exists(),
                "{shot}.png is still used"
            );
        }
    }
}
