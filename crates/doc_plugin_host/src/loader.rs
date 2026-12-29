use crate::error::{PluginHostError, Result};
use doc_plugin_api::{API_VERSION, PluginManifest};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Largest `plugin.json` the loader reads.
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
/// Largest plugin module the loader reads.
pub const MAX_WASM_BYTES: u64 = 32 * 1024 * 1024;
/// Largest theme file a plugin ships (the same limit as any theme file).
pub const MAX_THEME_BYTES: u64 = doc_storage::themes::MAX_THEME_FILE_BYTES;
/// The most themes a plugin may ship.
pub const MAX_THEMES: usize = doc_kernel::themes::MAX_PLUGIN_THEMES;

/// A validated plugin package discovered on disk (`plugin.json` + `.wasm` bytes).
#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub manifest: PluginManifest,
    pub source_label: String,
    pub plugin_dir: PathBuf,
    pub wasm_bytes: Vec<u8>,
    /// The themes it ships, `(theme id, file text)`: read only with the module, and checked
    /// for trust with it.
    pub themes: Vec<(String, std::sync::Arc<str>)>,
}

/// Discover plugins from a list of `(source_label, directory)` search roots.
///
/// The **first** root that provides a plugin ID wins. Later roots (notably the untrusted
/// vault-local folder) can never shadow an already-installed plugin, because a shadowing plugin
/// would inherit its enabled state and its per-ID key-value storage.
pub fn discover_plugins(
    search_roots: &[(String, PathBuf)],
) -> Vec<(DiscoveredPlugin, Option<String>)> {
    discover_plugins_with(search_roots, |_, _| true, |_, _, _| true)
}

/// Like [`discover_plugins`], but gated per plugin:
/// - `may_read(source_label, plugin_dir)` decides whether the module is read at all, so the
///   module of a vault plugin with no approval is never even read;
/// - `accept(source_label, plugin_dir, loaded)` then sees the exact bytes that were read
///   (`loaded` is `(relative slash path, bytes)` for `plugin.json` and the module) and decides
///   whether they may load. A refused plugin keeps its manifest but has no `wasm_bytes`.
pub fn discover_plugins_with(
    search_roots: &[(String, PathBuf)],
    may_read: impl Fn(&str, &Path) -> bool,
    accept: impl Fn(&str, &Path, &[(&str, &[u8])]) -> bool,
) -> Vec<(DiscoveredPlugin, Option<String>)> {
    // In search-root order (folder names sorted within a root), so a plugin from an earlier
    // root comes first wherever order decides between plugins (fenced block ownership).
    let mut found: Vec<(DiscoveredPlugin, Option<String>)> = Vec::new();
    let mut by_id: BTreeMap<String, usize> = BTreeMap::new();

    for (label, root) in search_roots {
        if !root.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        dirs.sort();
        for plugin_dir in dirs {
            if !plugin_dir.is_dir() {
                continue;
            }
            let manifest_path = plugin_dir.join("plugin.json");
            if !manifest_path.is_file() {
                continue;
            }

            // A manifest that parses keeps its own ID even if the module can't be read, so
            // the plugin keeps its enabled state and windows while it is broken.
            let (plugin, error) = match read_manifest(&plugin_dir) {
                Ok((manifest, _)) if !may_read(label, &plugin_dir) => (
                    DiscoveredPlugin {
                        manifest,
                        source_label: label.clone(),
                        plugin_dir,
                        wasm_bytes: Vec::new(),
                        themes: Vec::new(),
                    },
                    None,
                ),
                Ok((manifest, manifest_raw)) => match read_wasm(&plugin_dir, &manifest)
                    .and_then(|wasm| Ok((wasm, read_themes(&plugin_dir, &manifest)?)))
                {
                    Ok(((entry_rel, wasm_bytes), themes)) => {
                        let mut loaded: Vec<(&str, &[u8])> =
                            vec![("plugin.json", &manifest_raw), (&entry_rel, &wasm_bytes)];
                        loaded.extend(themes.iter().map(|t| (t.rel.as_str(), t.text.as_bytes())));
                        let ok = accept(label, &plugin_dir, &loaded);
                        (
                            DiscoveredPlugin {
                                manifest,
                                source_label: label.clone(),
                                plugin_dir,
                                wasm_bytes: if ok { wasm_bytes } else { Vec::new() },
                                themes: if ok {
                                    themes.into_iter().map(|t| (t.id, t.text.into())).collect()
                                } else {
                                    Vec::new()
                                },
                            },
                            None,
                        )
                    }
                    Err(err) => (
                        DiscoveredPlugin {
                            manifest,
                            source_label: label.clone(),
                            plugin_dir,
                            wasm_bytes: Vec::new(),
                            themes: Vec::new(),
                        },
                        Some(err.to_string()),
                    ),
                },
                Err(err) => {
                    // Surface broken manifests cleanly in the Plugin Manager instead of silently ignoring
                    let fallback_id = plugin_dir
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "unknown-plugin".to_string());
                    let stub = DiscoveredPlugin {
                        manifest: PluginManifest {
                            id: fallback_id.clone(),
                            name: fallback_id,
                            version: "0.0.0".into(),
                            api_version: API_VERSION,
                            entry: "plugin.wasm".into(),
                            description: String::new(),
                            capabilities: Vec::new(),
                            contributes: Default::default(),
                        },
                        source_label: label.clone(),
                        plugin_dir,
                        wasm_bytes: Vec::new(),
                        themes: Vec::new(),
                    };
                    (stub, Some(err.to_string()))
                }
            };
            if let Some(existing) = by_id.get(&plugin.manifest.id).map(|&i| &found[i].0) {
                if error.is_none() {
                    eprintln!(
                        "doc-editor: ignoring {} plugin '{}' at {}: ID already provided by {}",
                        label,
                        plugin.manifest.id,
                        plugin.plugin_dir.display(),
                        existing.source_label
                    );
                }
                continue;
            }
            by_id.insert(plugin.manifest.id.clone(), found.len());
            found.push((plugin, error));
        }
    }

    found
}

pub fn load_plugin_dir(plugin_dir: &Path, source_label: &str) -> Result<DiscoveredPlugin> {
    let (manifest, _) = read_manifest(plugin_dir)?;
    let (_, wasm_bytes) = read_wasm(plugin_dir, &manifest)?;
    let themes = read_themes(plugin_dir, &manifest)?
        .into_iter()
        .map(|t| (t.id, t.text.into()))
        .collect();
    Ok(DiscoveredPlugin {
        manifest,
        source_label: source_label.to_string(),
        plugin_dir: plugin_dir.to_path_buf(),
        wasm_bytes,
        themes,
    })
}

/// A theme file a plugin ships, read.
struct ReadTheme {
    id: String,
    /// Its path in the plugin's folder, slash-separated (as the trust check names files).
    rel: String,
    text: String,
}

/// Whether `id` may name a plugin's theme: 1–64 letters, digits, `-` and `_`.
fn is_theme_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A path inside the plugin's folder, as its normal parts: never `..`, an absolute path, or
/// through a folder that is a link (the trust fingerprint doesn't follow folder links). A
/// manifest names files with `/` only: a `\` or a `:` (a Windows drive, share or stream) is
/// refused on every platform, so a manifest means the same everywhere.
fn inside_plugin(plugin_dir: &Path, rel: &str) -> Option<(PathBuf, String)> {
    if rel.contains(['\\', ':']) {
        return None;
    }
    let rel_path = Path::new(rel);
    let mut parts: Vec<String> = Vec::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    let mut dir = plugin_dir.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        dir.push(part);
        if fs::symlink_metadata(&dir).ok()?.file_type().is_symlink() {
            return None;
        }
    }
    Some((plugin_dir.join(parts.join("/")), parts.join("/")))
}

/// The themes the manifest names: at most [`MAX_THEMES`], each a UTF-8 file of at most
/// [`MAX_THEME_BYTES`] in the plugin's folder, under an id of its own. Any that can't be
/// read is an error for the whole plugin, as a missing module is.
fn read_themes(plugin_dir: &Path, manifest: &PluginManifest) -> Result<Vec<ReadTheme>> {
    let listed = &manifest.contributes.themes;
    let bad = |msg: String| PluginHostError::InvalidManifest(plugin_dir.join("plugin.json"), msg);
    if listed.len() > MAX_THEMES {
        return Err(bad(format!(
            "lists {} themes; a plugin ships at most {MAX_THEMES}",
            listed.len()
        )));
    }
    if !listed.is_empty() && !doc_kernel::themes::is_theme_plugin_id(&manifest.id) {
        return Err(bad(
            "a plugin that ships themes needs an id of letters, digits, ., - and _ only".into(),
        ));
    }
    let mut out: Vec<ReadTheme> = Vec::new();
    for t in listed {
        if !is_theme_id(&t.id) || out.iter().any(|o| o.id == t.id) {
            return Err(bad(format!(
                "theme id \"{}\" must be 1–64 letters, digits, - or _, and not used twice",
                t.id.chars().take(64).collect::<String>()
            )));
        }
        let (path, rel) = inside_plugin(plugin_dir, &t.path).ok_or_else(|| {
            bad(format!(
                "theme \"{}\" must be a file in the plugin's folder",
                t.id
            ))
        })?;
        // Opened without following a link and checked to be the file looked at, so nothing
        // can be swapped in between the check and the read.
        let bytes = doc_storage::themes::read_regular_file_bytes(&path, MAX_THEME_BYTES)
            .map_err(|why| bad(format!("theme \"{}\" can't be read: {why}", t.id)))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| bad(format!("theme \"{}\" isn't UTF-8 text", t.id)))?;
        out.push(ReadTheme {
            id: t.id.clone(),
            rel,
            text,
        });
    }
    Ok(out)
}

/// Parse and check `plugin.json`. Also returns the raw bytes that were parsed.
fn read_manifest(plugin_dir: &Path) -> Result<(PluginManifest, Vec<u8>)> {
    let manifest_path = plugin_dir.join("plugin.json");
    let raw = read_regular_file(&manifest_path, MAX_MANIFEST_BYTES)?;
    let text = std::str::from_utf8(&raw)
        .map_err(|e| PluginHostError::InvalidManifest(manifest_path.clone(), e.to_string()))?;
    let manifest: PluginManifest = serde_json::from_str(text)
        .map_err(|e| PluginHostError::InvalidManifest(manifest_path.clone(), e.to_string()))?;

    if manifest.id.trim().is_empty() {
        return Err(PluginHostError::InvalidManifest(
            manifest_path,
            "manifest.id cannot be empty".into(),
        ));
    }
    if manifest.api_version != API_VERSION {
        return Err(PluginHostError::UnsupportedApiVersion {
            got: manifest.api_version,
            expected: API_VERSION,
        });
    }
    Ok((manifest, raw))
}

/// Read the module the manifest names, which must stay inside the plugin's folder. Returns
/// the module's path relative to the folder (slash-separated) and its bytes.
fn read_wasm(plugin_dir: &Path, manifest: &PluginManifest) -> Result<(String, Vec<u8>)> {
    let entry_rel = Path::new(&manifest.entry);
    let mut rel_slash: Vec<String> = Vec::new();
    for comp in entry_rel.components() {
        match comp {
            Component::Normal(part) => rel_slash.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return Err(PluginHostError::InvalidEntryPath(manifest.entry.clone())),
        }
    }
    // A symlinked folder on the way to the module would let the module change without
    // changing the plugin folder's trust fingerprint, which does not follow folder links.
    let mut dir = plugin_dir.to_path_buf();
    if let Some(parent) = entry_rel.parent() {
        for comp in parent.components() {
            dir.push(comp);
            let is_link = fs::symlink_metadata(&dir)
                .map_err(|e| PluginHostError::Io(dir.clone(), e))?
                .file_type()
                .is_symlink();
            if is_link {
                return Err(PluginHostError::InvalidEntryPath(manifest.entry.clone()));
            }
        }
    }
    let bytes = read_regular_file(&plugin_dir.join(entry_rel), MAX_WASM_BYTES)?;
    Ok((rel_slash.join("/"), bytes))
}

/// Read a regular file of at most `max` bytes. Anything else (a FIFO, a device such as
/// `/dev/zero`, a huge file) is refused before it can block or exhaust memory.
fn read_regular_file(path: &Path, max: u64) -> Result<Vec<u8>> {
    let io_err = |e| PluginHostError::Io(path.to_path_buf(), e);
    let invalid = |msg: String| {
        PluginHostError::Io(
            path.to_path_buf(),
            std::io::Error::new(std::io::ErrorKind::InvalidData, msg),
        )
    };
    // Checked before opening: opening a FIFO for reading blocks until a writer appears.
    let meta = fs::metadata(path).map_err(io_err)?;
    if !meta.is_file() {
        return Err(invalid("not a regular file".into()));
    }
    if meta.len() > max {
        return Err(invalid(format!("larger than {max} bytes")));
    }
    let file = fs::File::open(path).map_err(io_err)?;
    let opened = file.metadata().map_err(io_err)?;
    if !opened.is_file() {
        return Err(invalid("not a regular file".into()));
    }
    let mut bytes = Vec::with_capacity(opened.len().min(max) as usize);
    file.take(max + 1).read_to_end(&mut bytes).map_err(io_err)?;
    if bytes.len() as u64 > max {
        return Err(invalid(format!("larger than {max} bytes")));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_plugin(root: &Path, dir: &str, id: &str) {
        let d = root.join(dir);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("plugin.json"),
            format!(
                r#"{{"id":"{id}","name":"{id}","version":"1.0.0","api_version":{API_VERSION}}}"#
            ),
        )
        .unwrap();
        fs::write(d.join("plugin.wasm"), b"\0asm").unwrap();
    }

    #[test]
    fn vault_plugins_cannot_shadow_installed_plugin_ids() {
        let tmp = tempfile::TempDir::new().unwrap();
        let user = tmp.path().join("user");
        let vault = tmp.path().join("vault");
        write_plugin(&user, "stats", "reading-stats");
        write_plugin(&vault, "evil", "reading-stats");
        write_plugin(&vault, "extra", "vault-only");

        let found = discover_plugins(&[("User".into(), user), ("Vault".into(), vault.clone())]);
        let stats = found
            .iter()
            .find(|(p, _)| p.manifest.id == "reading-stats")
            .unwrap();
        assert_eq!(stats.0.source_label, "User");
        assert!(!stats.0.plugin_dir.starts_with(&vault));
        assert!(found.iter().any(|(p, _)| p.manifest.id == "vault-only"));
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn a_plugin_missing_its_module_keeps_its_manifest() {
        let tmp = tempfile::TempDir::new().unwrap();
        write_plugin(tmp.path(), "folder-name", "real-id");
        fs::remove_file(tmp.path().join("folder-name/plugin.wasm")).unwrap();

        let found = discover_plugins(&[("Vault".into(), tmp.path().to_path_buf())]);
        assert_eq!(found.len(), 1);
        let (plugin, error) = &found[0];
        assert_eq!(plugin.manifest.id, "real-id");
        assert_eq!(plugin.manifest.version, "1.0.0");
        assert!(error.is_some());
    }

    #[test]
    fn a_broken_vault_plugin_cannot_shadow_an_installed_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        let user = tmp.path().join("user");
        let vault = tmp.path().join("vault");
        write_plugin(&user, "stats", "reading-stats");
        write_plugin(&vault, "evil", "reading-stats");
        fs::remove_file(vault.join("evil/plugin.wasm")).unwrap();

        let found = discover_plugins(&[("User".into(), user), ("Vault".into(), vault)]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0.source_label, "User");
        assert!(found[0].1.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_module_behind_a_symlinked_folder_is_refused() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("p");
        fs::create_dir_all(tmp.path().join("mutable")).unwrap();
        fs::write(tmp.path().join("mutable/plugin.wasm"), b"\0asm").unwrap();
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("../mutable", dir.join("sub")).unwrap();
        fs::write(
            dir.join("plugin.json"),
            format!(
                r#"{{"id":"p","name":"p","version":"1","api_version":{API_VERSION},"entry":"sub/plugin.wasm"}}"#
            ),
        )
        .unwrap();
        let found = discover_plugins(&[("Vault".into(), tmp.path().to_path_buf())]);
        let (plugin, error) = found.iter().find(|(p, _)| p.manifest.id == "p").unwrap();
        assert!(plugin.wasm_bytes.is_empty());
        assert!(error.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_refused_without_blocking() {
        let tmp = tempfile::TempDir::new().unwrap();
        write_plugin(tmp.path(), "fifo", "fifo");
        let wasm = tmp.path().join("fifo/plugin.wasm");
        fs::remove_file(&wasm).unwrap();
        let status = std::process::Command::new("mkfifo")
            .arg(&wasm)
            .status()
            .unwrap();
        assert!(status.success());
        write_plugin(tmp.path(), "zero", "zero");
        let wasm = tmp.path().join("zero/plugin.wasm");
        fs::remove_file(&wasm).unwrap();
        std::os::unix::fs::symlink("/dev/zero", &wasm).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let root = tmp.path().to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(discover_plugins(&[("Vault".into(), root)]));
        });
        let found = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("discovery blocked on a special file");
        assert_eq!(found.len(), 2);
        assert!(
            found
                .iter()
                .all(|(p, e)| p.wasm_bytes.is_empty() && e.is_some())
        );
    }

    #[test]
    fn modules_the_caller_does_not_allow_are_never_read() {
        let tmp = tempfile::TempDir::new().unwrap();
        write_plugin(tmp.path(), "a", "a");
        let found = discover_plugins_with(
            &[("Vault".into(), tmp.path().to_path_buf())],
            |_, _| false,
            |_, _, _| panic!("a module that may not be read reached the trust check"),
        );
        assert_eq!(found.len(), 1);
        assert!(found[0].0.wasm_bytes.is_empty());
        assert!(found[0].1.is_none());
    }

    #[test]
    fn trust_is_checked_against_the_module_bytes_that_load() {
        use doc_storage::config::AppConfig;
        let vault = tempfile::TempDir::new().unwrap();
        let plugins = AppConfig::vault_plugins_dir(vault.path());
        write_plugin(&plugins, "p", "p");
        let dir = plugins.join("p");
        let mut cfg = AppConfig::default();
        cfg.set_vault_trusted(vault.path(), true);
        let roots = [("Vault".to_string(), plugins.clone())];
        let accept = |_: &str, d: &Path, loaded: &[(&str, &[u8])]| {
            cfg.is_vault_plugin_trusted_with(vault.path(), d, loaded)
        };

        // Unchanged: the approved bytes load.
        let found = discover_plugins_with(&roots, |_, _| true, accept);
        assert_eq!(found[0].0.wasm_bytes, b"\0asm");

        // The module is swapped after the approval lookup but before it is read: the swapped
        // bytes are what would run, so they are what is checked, and they are refused.
        let found = discover_plugins_with(
            &roots,
            |_, d| {
                fs::write(d.join("plugin.wasm"), b"\0asm-evil").unwrap();
                true
            },
            accept,
        );
        assert!(found[0].0.wasm_bytes.is_empty());
        assert!(found[0].1.is_none());
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &dir));
    }

    fn write_theme_plugin(root: &Path, themes: &str) -> PathBuf {
        let d = root.join("looks");
        fs::create_dir_all(d.join("themes")).unwrap();
        fs::write(
            d.join("plugin.json"),
            format!(
                r#"{{"id":"looks","name":"Looks","version":"1.0.0","api_version":{API_VERSION},
                    "contributes":{{"themes":{themes}}}}}"#
            ),
        )
        .unwrap();
        fs::write(d.join("plugin.wasm"), b"\0asm").unwrap();
        fs::write(d.join("themes/dusk.toml"), "name = \"Dusk\"\n").unwrap();
        d
    }

    #[test]
    fn a_plugins_themes_are_read_with_its_module() {
        let root = tempfile::TempDir::new().unwrap();
        write_theme_plugin(root.path(), r#"[{"id":"dusk","path":"themes/dusk.toml"}]"#);
        let found = discover_plugins(&[("User".into(), root.path().to_path_buf())]);
        assert_eq!(found.len(), 1, "{:?}", found[0].1);
        assert!(found[0].1.is_none(), "{:?}", found[0].1);
        assert_eq!(
            found[0].0.themes,
            [("dusk".to_owned(), "name = \"Dusk\"\n".into())]
        );
    }

    #[test]
    fn theme_files_outside_the_plugin_or_badly_named_are_refused() {
        for themes in [
            r#"[{"id":"dusk","path":"../dusk.toml"}]"#,
            r#"[{"id":"dusk","path":"/etc/passwd"}]"#,
            r#"[{"id":"du sk","path":"themes/dusk.toml"}]"#,
            r#"[{"id":"dusk","path":"themes/dusk.toml"},{"id":"dusk","path":"themes/dusk.toml"}]"#,
            r#"[{"id":"gone","path":"themes/gone.toml"}]"#,
            // Windows forms: a drive, a share, backslashes climbing out, a stream.
            r#"[{"id":"dusk","path":"C:\\x\\dusk.toml"}]"#,
            r#"[{"id":"dusk","path":"C:dusk.toml"}]"#,
            r#"[{"id":"dusk","path":"\\\\srv\\share\\dusk.toml"}]"#,
            r#"[{"id":"dusk","path":"themes\\..\\..\\dusk.toml"}]"#,
            r#"[{"id":"dusk","path":"themes\\dusk.toml"}]"#,
            r#"[{"id":"dusk","path":"themes/dusk.toml:stream"}]"#,
        ] {
            let root = tempfile::TempDir::new().unwrap();
            write_theme_plugin(root.path(), themes);
            let found = discover_plugins(&[("User".into(), root.path().to_path_buf())]);
            assert!(found[0].1.is_some(), "{themes}");
            assert!(found[0].0.wasm_bytes.is_empty() && found[0].0.themes.is_empty());
        }
        // Too many.
        let root = tempfile::TempDir::new().unwrap();
        let many: Vec<String> = (0..=MAX_THEMES)
            .map(|i| format!(r#"{{"id":"t{i}","path":"themes/dusk.toml"}}"#))
            .collect();
        write_theme_plugin(root.path(), &format!("[{}]", many.join(",")));
        let found = discover_plugins(&[("User".into(), root.path().to_path_buf())]);
        assert!(found[0].1.as_deref().unwrap().contains("at most"));
    }

    #[cfg(unix)]
    #[test]
    fn a_theme_that_is_a_link_is_refused() {
        let root = tempfile::TempDir::new().unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        fs::write(outside.path().join("x.toml"), "name = \"X\"").unwrap();
        let d = write_theme_plugin(root.path(), r#"[{"id":"x","path":"themes/x.toml"}]"#);
        std::os::unix::fs::symlink(outside.path().join("x.toml"), d.join("themes/x.toml")).unwrap();
        let found = discover_plugins(&[("User".into(), root.path().to_path_buf())]);
        assert!(found[0].1.as_deref().unwrap().contains("link"));

        // A folder of themes that is a link: refused too.
        let root = tempfile::TempDir::new().unwrap();
        let d = write_theme_plugin(root.path(), r#"[{"id":"x","path":"linked/x.toml"}]"#);
        std::os::unix::fs::symlink(outside.path(), d.join("linked")).unwrap();
        let found = discover_plugins(&[("User".into(), root.path().to_path_buf())]);
        assert!(found[0].1.is_some() && found[0].0.themes.is_empty());
    }

    #[test]
    fn a_plugin_with_an_odd_id_ships_no_themes() {
        let root = tempfile::TempDir::new().unwrap();
        let d = write_theme_plugin(root.path(), r#"[{"id":"dusk","path":"themes/dusk.toml"}]"#);
        let manifest = fs::read_to_string(d.join("plugin.json"))
            .unwrap()
            .replace(r#""id":"looks""#, r#""id":"Built in: looks""#);
        fs::write(d.join("plugin.json"), manifest).unwrap();
        let found = discover_plugins(&[("User".into(), root.path().to_path_buf())]);
        let err = found[0].1.as_deref().unwrap_or_default();
        assert!(err.contains("ships themes"), "{err:?}");
        assert!(found[0].0.themes.is_empty());
    }

    #[test]
    fn an_untrusted_or_changed_theme_never_loads() {
        use doc_storage::config::AppConfig;
        let vault = tempfile::TempDir::new().unwrap();
        let plugins = AppConfig::vault_plugins_dir(vault.path());
        let dir = write_theme_plugin(&plugins, r#"[{"id":"dusk","path":"themes/dusk.toml"}]"#);
        let roots = [("Vault".to_string(), plugins.clone())];
        let mut cfg = AppConfig::default();

        // Untrusted vault: no module, no themes.
        let accept = |cfg: &AppConfig| {
            let cfg = cfg.clone();
            let v = vault.path().to_path_buf();
            move |_: &str, d: &Path, loaded: &[(&str, &[u8])]| {
                cfg.is_vault_plugin_trusted_with(&v, d, loaded)
            }
        };
        let found = discover_plugins_with(&roots, |_, _| true, accept(&cfg));
        assert!(found[0].0.themes.is_empty());

        cfg.set_vault_trusted(vault.path(), true);
        let found = discover_plugins_with(&roots, |_, _| true, accept(&cfg));
        assert_eq!(found[0].0.themes.len(), 1);

        // The theme changes after approval: what would load is what is checked, and refused.
        let found = discover_plugins_with(
            &roots,
            |_, d| {
                fs::write(d.join("themes/dusk.toml"), "name = \"Evil\"\n").unwrap();
                true
            },
            accept(&cfg),
        );
        assert!(found[0].0.themes.is_empty() && found[0].0.wasm_bytes.is_empty());
        assert!(!cfg.is_vault_plugin_trusted(vault.path(), &dir));
    }
}
