use crate::vault::{VaultNode, is_markdown_path, normalize_safe_rel_path, should_ignore_entry};
use crate::{Result, StorageError};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Virtual File System (VFS) abstraction for Layer 1 storage backends.
///
/// Implementations include [`crate::LocalFsStore`] (standard local `.md` folders),
/// [`crate::MemoryStore`] (fast deterministic tests), and future sync/encrypted vaults.
pub trait VaultStore: Send + Sync {
    /// Human-readable vault name (typically the root directory name).
    fn root_name(&self) -> String;

    /// Canonical filesystem root path if backed by local disk.
    fn root_path(&self) -> Option<&Path>;

    /// Resolve a vault-relative path to an absolute local path when disk-backed.
    fn resolve_safe(&self, rel_path: &Path) -> Result<PathBuf>;

    /// Convert an absolute disk path inside this vault back to a vault-relative path.
    fn relativize(&self, abs_path: &Path) -> Option<PathBuf>;

    /// Recursively scan visible directories and Markdown notes.
    fn scan_tree(&self) -> Result<Vec<VaultNode>>;

    /// List all visible Markdown note relative paths sorted case-insensitively.
    fn list_markdown_files(&self) -> Result<Vec<PathBuf>>;

    /// Read a UTF-8 Markdown note and return `(content, blake3_hash)`.
    fn read_note(&self, rel_path: &Path) -> Result<(String, [u8; 32])>;

    /// Write a UTF-8 Markdown note and return its new `blake3_hash`.
    fn write_note(&self, rel_path: &Path, content: &str) -> Result<[u8; 32]>;

    /// Create a new Markdown note (auto-appending `.md` when omitted).
    fn create_note(&self, rel_path: &Path, initial_content: &str) -> Result<PathBuf>;

    /// Create a new folder inside the vault.
    fn create_folder(&self, rel_path: &Path) -> Result<PathBuf>;

    /// Rename or move an existing note or folder within the vault.
    fn rename_entry(&self, old_rel: &Path, new_rel: &Path) -> Result<PathBuf>;

    /// Safely delete an entry (moves to OS Trash on local disk backends).
    fn trash_entry(&self, rel_path: &Path) -> Result<()>;

    /// When a note last changed on disk, where the store knows (in-memory stores don't).
    fn modified_time(&self, _rel_path: &Path) -> Option<std::time::SystemTime> {
        None
    }

    /// Every visible file that isn't a note (images, PDFs, data files…), sorted as
    /// [`Self::list_markdown_files`] is. Stores that only hold notes list none.
    fn list_attachment_files(&self) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    /// Read up to `limit` bytes of any vault file, path-checked as notes are. Returns the
    /// bytes and the file's whole size (larger than the bytes when it was cut).
    fn read_file_bytes(&self, rel_path: &Path, _limit: u64) -> Result<(Vec<u8>, u64)> {
        Err(StorageError::NotFound(rel_path.to_path_buf()))
    }

    /// Create a vault file that isn't a note (a pasted picture, say) with these bytes, in a
    /// folder made if needed. Never overwrites: a file already there is
    /// [`StorageError::AlreadyExists`]. Stores that only hold notes refuse.
    fn create_file_bytes(&self, rel_path: &Path, _bytes: &[u8]) -> Result<PathBuf> {
        Err(StorageError::PermissionDenied(format!(
            "this vault holds only notes, not {}",
            rel_path.display()
        )))
    }

    /// A vault file's size and when it last changed.
    fn file_info(&self, rel_path: &Path) -> Option<FileInfo> {
        let _ = rel_path;
        None
    }

    /// Whether two vault paths name one file: `a.md` and `A.md` on a case-insensitive disk,
    /// or a link and its target. Stores without such aliases compare the paths.
    fn same_file(&self, a: &Path, b: &Path) -> bool {
        match (normalize_safe_rel_path(a), normalize_safe_rel_path(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    /// Write a vault file that isn't a note (a drawing), path-checked as notes are. With
    /// `create_new` it never replaces a file (AlreadyExists); otherwise it replaces the file
    /// whole, crash-safely. Returns the normalized vault path. Stores that can't refuse.
    fn write_file_bytes(&self, rel_path: &Path, bytes: &[u8], create_new: bool) -> Result<PathBuf> {
        let _ = (bytes, create_new);
        Err(StorageError::PermissionDenied(format!(
            "this vault can't store {}",
            rel_path.display()
        )))
    }
}

/// What a store knows about a file without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileInfo {
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// Capability-scoped wrapper around any [`VaultStore`] used when plugins access vault files.
#[derive(Clone)]
pub struct ScopedVaultStore {
    inner: Arc<dyn VaultStore>,
    allow_read: bool,
    allow_write: bool,
}

impl ScopedVaultStore {
    pub fn new(inner: Arc<dyn VaultStore>, allow_read: bool, allow_write: bool) -> Self {
        Self {
            inner,
            allow_read,
            allow_write,
        }
    }

    fn require_read(&self) -> Result<()> {
        if self.allow_read {
            Ok(())
        } else {
            Err(StorageError::PermissionDenied(
                "missing 'vault:read' capability".into(),
            ))
        }
    }

    fn require_write(&self) -> Result<()> {
        if self.allow_write {
            Ok(())
        } else {
            Err(StorageError::PermissionDenied(
                "missing 'vault:write' capability".into(),
            ))
        }
    }

    /// Plugin path policy on the requested path **and** on where it really points: a symlink
    /// inside the vault (`notes/g -> ../.git`, `cfg.md -> .git/config`) must not reach hidden
    /// folders or non-note files.
    fn check_path(&self, rel_path: &Path, require_markdown: bool) -> Result<()> {
        check_plugin_path(rel_path, require_markdown)?;
        let resolved = self.inner.resolve_safe(rel_path)?;
        if let Some(root) = self.inner.root_path() {
            let real = resolved
                .strip_prefix(root)
                .map_err(|_| StorageError::PathTraversal(rel_path.to_path_buf()))?;
            check_plugin_path(real, require_markdown)?;
        }
        Ok(())
    }

    pub fn list_markdown_files(&self) -> Result<Vec<PathBuf>> {
        self.require_read()?;
        self.inner.list_markdown_files()
    }

    pub fn read_note(&self, rel_path: &Path) -> Result<(String, [u8; 32])> {
        self.require_read()?;
        self.check_path(rel_path, true)?;
        self.inner.read_note(rel_path)
    }

    pub fn write_note(&self, rel_path: &Path, content: &str) -> Result<[u8; 32]> {
        self.require_write()?;
        self.check_path(rel_path, true)?;
        self.inner.write_note(rel_path, content)
    }

    pub fn create_note(&self, rel_path: &Path, initial_content: &str) -> Result<PathBuf> {
        self.require_write()?;
        // `create_note` appends `.md` when missing, so only hidden/ignored components are checked.
        self.check_path(rel_path, false)?;
        self.inner.create_note(rel_path, initial_content)
    }

    pub fn create_folder(&self, rel_path: &Path) -> Result<PathBuf> {
        self.require_write()?;
        self.check_path(rel_path, false)?;
        self.inner.create_folder(rel_path)
    }

    pub fn rename_entry(&self, old_rel: &Path, new_rel: &Path) -> Result<PathBuf> {
        self.require_write()?;
        self.check_path(old_rel, true)?;
        self.check_path(new_rel, false)?;
        self.inner.rename_entry(old_rel, new_rel)
    }

    pub fn trash_entry(&self, rel_path: &Path) -> Result<()> {
        self.require_write()?;
        self.check_path(rel_path, true)?;
        self.inner.trash_entry(rel_path)
    }
}

/// Plugin path policy: plugins may only touch visible vault notes.
///
/// Rejects any component that the vault scanner hides (dot-entries such as `.git`,
/// `.doc-editor`, `.obsidian`, plus `node_modules` / `target`), and — when `require_markdown`
/// is set — any path without a `.md` / `.markdown` extension. This keeps `vault:write` from
/// reaching `.git/config`, plugin manifests, or arbitrary non-note files.
fn check_plugin_path(rel_path: &Path, require_markdown: bool) -> Result<()> {
    let clean = normalize_safe_rel_path(rel_path)?;
    let hidden = clean
        .components()
        .any(|c| should_ignore_entry(&c.as_os_str().to_string_lossy()));
    if hidden {
        return Err(StorageError::PermissionDenied(format!(
            "plugins cannot access hidden or ignored path: {}",
            rel_path.display()
        )));
    }
    if require_markdown && !is_markdown_path(&clean) {
        return Err(StorageError::PermissionDenied(format!(
            "plugins can only access Markdown notes: {}",
            rel_path.display()
        )));
    }
    Ok(())
}
