use crate::error::{PluginHostError, Result};
use doc_plugin_api::{API_VERSION, PluginManifest};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// A validated plugin package discovered on disk (`plugin.json` + `.wasm` bytes).
#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub manifest: PluginManifest,
    pub source_label: String,
    pub plugin_dir: PathBuf,
    pub wasm_bytes: Vec<u8>,
}

/// Discover plugins from a list of `(source_label, directory)` search roots.
///
/// The **first** root that provides a plugin ID wins. Later roots (notably the untrusted
/// vault-local folder) can never shadow an already-installed plugin, because a shadowing plugin
/// would inherit its enabled state and its per-ID key-value storage.
pub fn discover_plugins(
    search_roots: &[(String, PathBuf)],
) -> Vec<(DiscoveredPlugin, Option<String>)> {
    let mut by_id: BTreeMap<String, (DiscoveredPlugin, Option<String>)> = BTreeMap::new();

    for (label, root) in search_roots {
        if !root.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let plugin_dir = entry.path();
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
                Ok(manifest) => match read_wasm(&plugin_dir, &manifest) {
                    Ok(wasm_bytes) => (
                        DiscoveredPlugin {
                            manifest,
                            source_label: label.clone(),
                            plugin_dir,
                            wasm_bytes,
                        },
                        None,
                    ),
                    Err(err) => (
                        DiscoveredPlugin {
                            manifest,
                            source_label: label.clone(),
                            plugin_dir,
                            wasm_bytes: Vec::new(),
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
                    };
                    (stub, Some(err.to_string()))
                }
            };
            if let Some((existing, _)) = by_id.get(&plugin.manifest.id) {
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
            by_id.insert(plugin.manifest.id.clone(), (plugin, error));
        }
    }

    by_id.into_values().collect()
}

pub fn load_plugin_dir(plugin_dir: &Path, source_label: &str) -> Result<DiscoveredPlugin> {
    let manifest = read_manifest(plugin_dir)?;
    let wasm_bytes = read_wasm(plugin_dir, &manifest)?;
    Ok(DiscoveredPlugin {
        manifest,
        source_label: source_label.to_string(),
        plugin_dir: plugin_dir.to_path_buf(),
        wasm_bytes,
    })
}

/// Parse and check `plugin.json`.
fn read_manifest(plugin_dir: &Path) -> Result<PluginManifest> {
    let manifest_path = plugin_dir.join("plugin.json");
    let raw = fs::read_to_string(&manifest_path)
        .map_err(|e| PluginHostError::Io(manifest_path.clone(), e))?;
    let manifest: PluginManifest = serde_json::from_str(&raw)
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
    Ok(manifest)
}

/// Read the module the manifest names, which must stay inside the plugin's folder.
fn read_wasm(plugin_dir: &Path, manifest: &PluginManifest) -> Result<Vec<u8>> {
    let entry_rel = Path::new(&manifest.entry);
    for comp in entry_rel.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => return Err(PluginHostError::InvalidEntryPath(manifest.entry.clone())),
        }
    }
    let wasm_path = plugin_dir.join(entry_rel);
    fs::read(&wasm_path).map_err(|e| PluginHostError::Io(wasm_path.clone(), e))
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
}
