use crate::store::VaultStore;
use crate::vault::{
    VaultNode, content_hash, is_markdown_path, normalize_safe_rel_path, normalize_slash_path,
    should_ignore_entry, sort_nodes,
};
use crate::{Result, StorageError};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

#[derive(Default)]
struct MemoryInner {
    files: BTreeMap<String, String>,
    dirs: BTreeSet<String>,
}

/// Fast, deterministic in-memory [`VaultStore`] for headless kernel & plugin tests.
pub struct MemoryStore {
    name: String,
    inner: RwLock<MemoryInner>,
}

impl MemoryStore {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            inner: RwLock::new(MemoryInner::default()),
        }
    }

    pub fn with_notes<I, P, C>(name: impl Into<String>, notes: I) -> Result<Self>
    where
        I: IntoIterator<Item = (P, C)>,
        P: AsRef<Path>,
        C: AsRef<str>,
    {
        let store = Self::new(name);
        for (p, content) in notes {
            store.write_note(p.as_ref(), content.as_ref())?;
        }
        Ok(store)
    }

    fn ensure_parents(dirs: &mut BTreeSet<String>, slash_path: &str) {
        let mut parts: Vec<&str> = slash_path.split('/').collect();
        parts.pop();
        let mut acc = String::new();
        for part in parts {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            dirs.insert(acc.clone());
        }
    }

    fn build_dir_nodes(inner: &MemoryInner, prefix: &str) -> Vec<VaultNode> {
        let mut nodes = Vec::new();
        let mut seen_dirs = BTreeSet::new();

        for d in &inner.dirs {
            let rest = if prefix.is_empty() {
                d.as_str()
            } else if let Some(r) = d.strip_prefix(&format!("{prefix}/")) {
                r
            } else {
                continue;
            };
            if let Some(child_name) = rest.split('/').next() {
                if !child_name.is_empty()
                    && !should_ignore_entry(child_name)
                    && seen_dirs.insert(child_name.to_string())
                {
                    let child_prefix = if prefix.is_empty() {
                        child_name.to_string()
                    } else {
                        format!("{prefix}/{child_name}")
                    };
                    let children = Self::build_dir_nodes(inner, &child_prefix);
                    nodes.push(VaultNode::Dir {
                        name: child_name.to_string(),
                        rel_path: PathBuf::from(&child_prefix),
                        children,
                    });
                }
            }
        }

        for f in inner.files.keys() {
            let rest = if prefix.is_empty() {
                f.as_str()
            } else if let Some(r) = f.strip_prefix(&format!("{prefix}/")) {
                r
            } else {
                continue;
            };
            if !rest.contains('/') && !should_ignore_entry(rest) {
                let rel_path = PathBuf::from(f);
                if is_markdown_path(&rel_path) {
                    let stem = rel_path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| rest.to_string());
                    nodes.push(VaultNode::File {
                        name: rest.to_string(),
                        stem,
                        abs_path: rel_path.clone(),
                        rel_path,
                    });
                }
            }
        }

        sort_nodes(&mut nodes);
        nodes
    }
}

impl VaultStore for MemoryStore {
    fn root_name(&self) -> String {
        self.name.clone()
    }

    fn root_path(&self) -> Option<&Path> {
        None
    }

    fn resolve_safe(&self, rel_path: &Path) -> Result<PathBuf> {
        normalize_safe_rel_path(rel_path)
    }

    fn relativize(&self, abs_path: &Path) -> Option<PathBuf> {
        normalize_safe_rel_path(abs_path).ok()
    }

    fn scan_tree(&self) -> Result<Vec<VaultNode>> {
        let inner = self.inner.read().unwrap();
        Ok(Self::build_dir_nodes(&inner, ""))
    }

    fn list_markdown_files(&self) -> Result<Vec<PathBuf>> {
        let inner = self.inner.read().unwrap();
        let mut files: Vec<PathBuf> = inner
            .files
            .keys()
            .filter(|k| !k.split('/').any(should_ignore_entry))
            .map(PathBuf::from)
            .filter(|p| is_markdown_path(p))
            .collect();
        files.sort_by(|a, b| {
            a.to_string_lossy()
                .to_lowercase()
                .cmp(&b.to_string_lossy().to_lowercase())
        });
        Ok(files)
    }

    fn read_note(&self, rel_path: &Path) -> Result<(String, [u8; 32])> {
        let clean = normalize_safe_rel_path(rel_path)?;
        let key = normalize_slash_path(&clean);
        let inner = self.inner.read().unwrap();
        let text = inner
            .files
            .get(&key)
            .ok_or_else(|| StorageError::NotFound(clean))?;
        Ok((text.clone(), content_hash(text)))
    }

    fn file_info(&self, rel_path: &Path) -> Option<crate::store::FileInfo> {
        let key = normalize_slash_path(&normalize_safe_rel_path(rel_path).ok()?);
        let inner = self.inner.read().unwrap();
        inner.files.get(&key).map(|text| crate::store::FileInfo {
            size: text.len() as u64,
            // Unknown: callers comparing stats read the note to be sure.
            modified: None,
        })
    }

    fn write_note(&self, rel_path: &Path, content: &str) -> Result<[u8; 32]> {
        let clean = normalize_safe_rel_path(rel_path)?;
        let key = normalize_slash_path(&clean);
        let mut inner = self.inner.write().unwrap();
        Self::ensure_parents(&mut inner.dirs, &key);
        inner.files.insert(key, content.to_string());
        Ok(content_hash(content))
    }

    fn create_note(&self, rel_path: &Path, initial_content: &str) -> Result<PathBuf> {
        let mut clean = normalize_safe_rel_path(rel_path)?;
        if !is_markdown_path(&clean) {
            let mut os = clean.into_os_string();
            os.push(".md");
            clean = PathBuf::from(os);
        }
        let key = normalize_slash_path(&clean);
        let mut inner = self.inner.write().unwrap();
        if inner.files.contains_key(&key) {
            return Err(StorageError::AlreadyExists(clean));
        }
        Self::ensure_parents(&mut inner.dirs, &key);
        inner.files.insert(key, initial_content.to_string());
        Ok(clean)
    }

    fn create_folder(&self, rel_path: &Path) -> Result<PathBuf> {
        let clean = normalize_safe_rel_path(rel_path)?;
        let key = normalize_slash_path(&clean);
        let mut inner = self.inner.write().unwrap();
        if inner.dirs.contains(&key) {
            return Err(StorageError::AlreadyExists(clean));
        }
        Self::ensure_parents(&mut inner.dirs, &key);
        inner.dirs.insert(key);
        Ok(clean)
    }

    fn rename_entry(&self, old_rel: &Path, new_rel: &Path) -> Result<PathBuf> {
        let old_clean = normalize_safe_rel_path(old_rel)?;
        let old_key = normalize_slash_path(&old_clean);
        let mut inner = self.inner.write().unwrap();

        if let Some(content) = inner.files.get(&old_key).cloned() {
            let mut new_clean = normalize_safe_rel_path(new_rel)?;
            if is_markdown_path(&old_clean) && !is_markdown_path(&new_clean) {
                let mut os = new_clean.into_os_string();
                os.push(".md");
                new_clean = PathBuf::from(os);
            }
            let new_key = normalize_slash_path(&new_clean);
            if old_key == new_key {
                return Ok(new_clean);
            }
            if inner.files.contains_key(&new_key) {
                return Err(StorageError::AlreadyExists(new_clean));
            }
            inner.files.remove(&old_key);
            Self::ensure_parents(&mut inner.dirs, &new_key);
            inner.files.insert(new_key, content);
            return Ok(new_clean);
        }

        if inner.dirs.contains(&old_key) {
            let new_clean = normalize_safe_rel_path(new_rel)?;
            let new_key = normalize_slash_path(&new_clean);
            if old_key == new_key {
                return Ok(new_clean);
            }
            if inner.dirs.contains(&new_key) {
                return Err(StorageError::AlreadyExists(new_clean));
            }
            let prefix = format!("{old_key}/");
            let moving_files: Vec<(String, String)> = inner
                .files
                .iter()
                .filter(|(k, _)| k.starts_with(&prefix))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for (k, v) in moving_files {
                inner.files.remove(&k);
                let suffix = &k[prefix.len()..];
                inner.files.insert(format!("{new_key}/{suffix}"), v);
            }
            let moving_dirs: Vec<String> = inner
                .dirs
                .iter()
                .filter(|d| *d == &old_key || d.starts_with(&prefix))
                .cloned()
                .collect();
            for d in moving_dirs {
                inner.dirs.remove(&d);
                if d == old_key {
                    inner.dirs.insert(new_key.clone());
                } else {
                    let suffix = &d[prefix.len()..];
                    inner.dirs.insert(format!("{new_key}/{suffix}"));
                }
            }
            return Ok(new_clean);
        }

        Err(StorageError::NotFound(old_clean))
    }

    fn trash_entry(&self, rel_path: &Path) -> Result<()> {
        let clean = normalize_safe_rel_path(rel_path)?;
        let key = normalize_slash_path(&clean);
        let mut inner = self.inner.write().unwrap();

        if inner.files.remove(&key).is_some() {
            return Ok(());
        }
        if inner.dirs.remove(&key) {
            let prefix = format!("{key}/");
            inner.files.retain(|k, _| !k.starts_with(&prefix));
            inner.dirs.retain(|d| !d.starts_with(&prefix));
            return Ok(());
        }
        Err(StorageError::NotFound(clean))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ScopedVaultStore;
    use std::sync::Arc;

    #[test]
    fn memory_store_crud_and_scoped_permissions() {
        let store = Arc::new(
            MemoryStore::with_notes(
                "TestVault",
                [
                    ("Welcome.md", "# Welcome"),
                    ("Design/Arch.md", "# Architecture"),
                ],
            )
            .unwrap(),
        );

        let files = store.list_markdown_files().unwrap();
        assert_eq!(files.len(), 2);
        let tree = store.scan_tree().unwrap();
        assert!(tree[0].is_dir());
        assert_eq!(tree[0].name(), "Design");

        let renamed = store
            .rename_entry(Path::new("Welcome.md"), Path::new("Home"))
            .unwrap();
        assert_eq!(renamed, PathBuf::from("Home.md"));

        // Read-only plugin scope denies writes
        let ro = ScopedVaultStore::new(store.clone(), true, false);
        assert!(ro.read_note(Path::new("Home.md")).is_ok());
        assert!(matches!(
            ro.write_note(Path::new("Home.md"), "hacked"),
            Err(StorageError::PermissionDenied(_))
        ));

        // No-read plugin scope denies reads
        let none = ScopedVaultStore::new(store, false, false);
        assert!(matches!(
            none.list_markdown_files(),
            Err(StorageError::PermissionDenied(_))
        ));
    }
}
