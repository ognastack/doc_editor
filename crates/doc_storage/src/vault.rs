use crate::store::VaultStore;
use crate::{Result, StorageError};
use std::cmp::Ordering;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultNode {
    Dir {
        name: String,
        rel_path: PathBuf,
        children: Vec<VaultNode>,
    },
    File {
        name: String,
        stem: String,
        rel_path: PathBuf,
        abs_path: PathBuf,
    },
}

impl VaultNode {
    pub fn name(&self) -> &str {
        match self {
            VaultNode::Dir { name, .. } | VaultNode::File { name, .. } => name,
        }
    }

    pub fn rel_path(&self) -> &Path {
        match self {
            VaultNode::Dir { rel_path, .. } | VaultNode::File { rel_path, .. } => rel_path,
        }
    }

    pub fn is_dir(&self) -> bool {
        matches!(self, VaultNode::Dir { .. })
    }
}

/// Local filesystem implementation of [`VaultStore`].
#[derive(Debug, Clone)]
pub struct LocalFsStore {
    root: PathBuf,
}

/// Compatibility alias for local filesystem vaults.
pub type Vault = LocalFsStore;

/// The largest note read into memory (and so into an editor buffer).
pub const MAX_NOTE_BYTES: u64 = 64 << 20;

/// `O_NONBLOCK`, for opening a file that might be a pipe without waiting.
#[cfg(any(target_os = "linux", target_os = "android"))]
const O_NONBLOCK: i32 = 0o4000;
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
const O_NONBLOCK: i32 = 0x0004;

impl LocalFsStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root_path = root.as_ref();
        if !root_path.exists() {
            return Err(StorageError::NotFound(root_path.to_path_buf()));
        }
        let canonical = fs::canonicalize(root_path)?;
        if !canonical.is_dir() {
            return Err(StorageError::InvalidName(format!(
                "Vault path is not a directory: {}",
                canonical.display()
            )));
        }
        Ok(Self { root: canonical })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.root.display().to_string())
    }

    /// Normalize a vault-relative path and ensure it cannot escape the vault root.
    pub fn normalize_rel_path(&self, rel_path: &Path) -> Result<PathBuf> {
        normalize_safe_rel_path(rel_path)
    }

    /// Resolve a vault-relative path to an absolute path, blocking traversal attacks.
    ///
    /// Symlinks are resolved for the target itself (if present) and for its nearest existing
    /// ancestor, so neither a symlinked directory nor a dangling symlink can redirect a
    /// read or write outside the vault root.
    pub fn resolve_safe(&self, rel_path: &Path) -> Result<PathBuf> {
        let clean = self.normalize_rel_path(rel_path)?;
        let abs = self.root.join(&clean);
        let traversal = || StorageError::PathTraversal(rel_path.to_path_buf());

        // The entry itself exists (or is a symlink, possibly dangling): resolve it fully.
        if fs::symlink_metadata(&abs).is_ok() {
            let canonical = fs::canonicalize(&abs).map_err(|_| traversal())?;
            // A link to the vault itself (`self -> .`) names the vault, not an entry in it:
            // deleting or writing "it" must never reach the root folder.
            if !canonical.starts_with(&self.root) || canonical == self.root {
                return Err(traversal());
            }
            return Ok(canonical);
        }

        // Not yet created: resolve the nearest existing ancestor and re-append the missing tail.
        let mut ancestor = abs.as_path();
        let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
        while fs::symlink_metadata(ancestor).is_err() {
            let Some(name) = ancestor.file_name() else {
                return Err(traversal());
            };
            missing.push(name);
            ancestor = ancestor.parent().ok_or_else(traversal)?;
        }
        let mut resolved = fs::canonicalize(ancestor).map_err(|_| traversal())?;
        if !resolved.starts_with(&self.root) {
            return Err(traversal());
        }
        for name in missing.into_iter().rev() {
            resolved.push(name);
        }
        Ok(resolved)
    }

    /// Resolve a path for a note operation. Like [`Self::resolve_safe`], and also refuses
    /// anything the file tree hides (`.git`, `.doc-editor`, `.obsidian`, `node_modules`, …),
    /// both as asked and where symlinks really lead, so a link or a symlinked note can never
    /// read or write the vault's own settings, plugins or repository.
    fn resolve_visible(&self, rel_path: &Path) -> Result<PathBuf> {
        let hidden = |p: &Path| {
            p.components()
                .any(|c| should_ignore_entry(&c.as_os_str().to_string_lossy()))
        };
        let clean = self.normalize_rel_path(rel_path)?;
        let abs = self.resolve_safe(&clean)?;
        let real = abs.strip_prefix(&self.root).unwrap_or(&abs);
        if hidden(&clean) || hidden(real) {
            return Err(StorageError::PermissionDenied(format!(
                "hidden or ignored path: {}",
                rel_path.display()
            )));
        }
        Ok(abs)
    }

    /// Resolve a path to the entry itself, for removing or renaming it: like
    /// [`Self::resolve_visible`], except that a symlink in the last component is not followed,
    /// so deleting or renaming a link acts on the link, never on the file or folder it points
    /// to.
    fn resolve_entry(&self, rel_path: &Path) -> Result<PathBuf> {
        let clean = self.normalize_rel_path(rel_path)?;
        let Some(name) = clean.file_name() else {
            return Err(StorageError::InvalidName(rel_path.display().to_string()));
        };
        if should_ignore_entry(&name.to_string_lossy()) {
            return Err(StorageError::PermissionDenied(format!(
                "hidden or ignored path: {}",
                rel_path.display()
            )));
        }
        let parent = match clean.parent().filter(|p| !p.as_os_str().is_empty()) {
            Some(parent) => self.resolve_visible(parent)?,
            None => self.root.clone(),
        };
        Ok(parent.join(name))
    }

    /// Convert an absolute path inside the vault into a vault-relative path.
    pub fn relativize(&self, abs_path: &Path) -> Option<PathBuf> {
        // `root/../x` is not inside the vault, whatever its first components say.
        if let Ok(stripped) = abs_path.strip_prefix(&self.root)
            && let Ok(clean) = normalize_safe_rel_path(stripped)
        {
            return Some(clean);
        }
        if let Ok(canonical) = fs::canonicalize(abs_path) {
            if let Ok(stripped) = canonical.strip_prefix(&self.root) {
                return Some(stripped.to_path_buf());
            }
        }
        None
    }

    pub fn scan_tree(&self) -> Result<Vec<VaultNode>> {
        self.scan_dir(&self.root, Path::new(""))
    }

    fn scan_dir(&self, abs_dir: &Path, rel_dir: &Path) -> Result<Vec<VaultNode>> {
        let mut nodes = Vec::new();
        let entries = match fs::read_dir(abs_dir) {
            Ok(e) => e,
            Err(_) => return Ok(nodes),
        };

        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            // The path keeps the real name (a name that isn't UTF-8 must still open);
            // only what is shown is made readable.
            let os_name = entry.file_name();
            let file_name = os_name.to_string_lossy().to_string();
            if should_ignore_entry(&file_name) {
                continue;
            }
            let abs_path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let rel_path = rel_dir.join(&os_name);

            if meta.is_dir() {
                let children = self.scan_dir(&abs_path, &rel_path)?;
                nodes.push(VaultNode::Dir {
                    name: file_name,
                    rel_path,
                    children,
                });
            } else if meta.is_file() && is_markdown_path(&abs_path) {
                let stem = abs_path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| file_name.clone());
                nodes.push(VaultNode::File {
                    name: file_name,
                    stem,
                    rel_path,
                    abs_path,
                });
            }
        }

        sort_nodes(&mut nodes);
        Ok(nodes)
    }

    pub fn list_markdown_files(&self) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for entry in WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                !should_ignore_entry(&name)
            })
        {
            let Ok(entry) = entry else {
                continue;
            };
            if entry.file_type().is_file() && is_markdown_path(entry.path()) {
                if let Ok(rel) = entry.path().strip_prefix(&self.root) {
                    files.push(rel.to_path_buf());
                }
            }
        }
        files.sort_by(|a, b| {
            a.to_string_lossy()
                .to_lowercase()
                .cmp(&b.to_string_lossy().to_lowercase())
        });
        Ok(files)
    }

    /// Every visible file that isn't a note, sorted case-insensitively.
    pub fn list_attachment_files(&self) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for entry in WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                !should_ignore_entry(&name)
            })
        {
            let Ok(entry) = entry else {
                continue;
            };
            if entry.file_type().is_file()
                && !is_markdown_path(entry.path())
                && let Ok(rel) = entry.path().strip_prefix(&self.root)
            {
                files.push(rel.to_path_buf());
            }
        }
        files.sort_by(|a, b| {
            a.to_string_lossy()
                .to_lowercase()
                .cmp(&b.to_string_lossy().to_lowercase())
        });
        Ok(files)
    }

    /// Read up to `limit` bytes of a vault file (any kind); also returns its whole size.
    pub fn read_file_bytes(&self, rel_path: &Path, limit: u64) -> Result<(Vec<u8>, u64)> {
        use std::io::Read;
        let abs = self.resolve_visible(rel_path)?;
        let not_found = || StorageError::NotFound(rel_path.to_path_buf());
        // Only a regular file: opening a pipe or a device would block, or never end.
        if !fs::metadata(&abs)?.is_file() {
            return Err(not_found());
        }
        let mut open = fs::OpenOptions::new();
        open.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Should the path have become a pipe since, opening it doesn't wait for a writer.
            open.custom_flags(O_NONBLOCK);
        }
        let file = open.open(&abs)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(not_found());
        }
        let size = meta.len();
        let mut bytes = Vec::with_capacity(size.min(limit) as usize);
        file.take(limit).read_to_end(&mut bytes)?;
        Ok((bytes, size))
    }

    pub fn read_note(&self, rel_path: &Path) -> Result<(String, [u8; 32])> {
        let abs = self.resolve_visible(rel_path)?;
        if !abs.exists() {
            return Err(StorageError::NotFound(rel_path.to_path_buf()));
        }
        // Like `read_file_bytes`: a pipe or device named `x.md` must not hang the caller, and a
        // huge file must not be read whole into memory.
        let (bytes, size) = self.read_file_bytes(rel_path, MAX_NOTE_BYTES + 1)?;
        if size > MAX_NOTE_BYTES || bytes.len() as u64 > MAX_NOTE_BYTES {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "{} is larger than {} MiB",
                    rel_path.display(),
                    MAX_NOTE_BYTES >> 20
                ),
            )));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| StorageError::InvalidUtf8(rel_path.to_path_buf()))?;
        let hash = content_hash(&text);
        Ok((text, hash))
    }

    pub fn write_note(&self, rel_path: &Path, content: &str) -> Result<[u8; 32]> {
        let abs = self.resolve_visible(rel_path)?;
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        atomic_write(&abs, content.as_bytes())?;
        Ok(content_hash(content))
    }

    /// Write a file that isn't a note (see [`VaultStore::write_file_bytes`]). Notes are
    /// refused: they go through [`Self::write_note`], which the index and buffers follow.
    pub fn write_file_bytes(
        &self,
        rel_path: &Path,
        bytes: &[u8],
        create_new: bool,
    ) -> Result<PathBuf> {
        let normalized = self.normalize_rel_path(rel_path)?;
        if is_markdown_path(&normalized) {
            return Err(StorageError::InvalidName(normalized.display().to_string()));
        }
        let abs = self.resolve_visible(&normalized)?;
        // Where a link leads counts: a link to a note is a note.
        if is_markdown_path(&abs) {
            return Err(StorageError::InvalidName(normalized.display().to_string()));
        }
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        // A link could point anywhere (a note, another file): never write through it. `abs`
        // has the link already followed, so look at the entry itself.
        let entry = self.resolve_entry(&normalized)?;
        if fs::symlink_metadata(&entry).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(StorageError::PermissionDenied(format!(
                "{} is a link",
                normalized.display()
            )));
        }
        if !create_new {
            atomic_write(&abs, bytes)?;
            return Ok(normalized);
        }
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&abs)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(StorageError::AlreadyExists(normalized));
            }
            Err(e) => return Err(e.into()),
        };
        use std::io::Write;
        // A file half written (the disk filled up) isn't left behind.
        if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&abs);
            return Err(e.into());
        }
        Ok(normalized)
    }

    pub fn create_note(&self, rel_path: &Path, initial_content: &str) -> Result<PathBuf> {
        let mut normalized = self.normalize_rel_path(rel_path)?;
        if !is_markdown_path(&normalized) {
            let mut os = normalized.into_os_string();
            os.push(".md");
            normalized = PathBuf::from(os);
        }
        let abs = self.resolve_visible(&normalized)?;
        if abs.exists() {
            return Err(StorageError::AlreadyExists(normalized));
        }
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        // `create_new` closes the exists-check race: never clobber a file created meanwhile.
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&abs)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(StorageError::AlreadyExists(normalized));
            }
            Err(e) => return Err(e.into()),
        };
        // A note half written (the disk filled up) isn't left behind.
        if let Err(e) = file
            .write_all(initial_content.as_bytes())
            .and_then(|_| file.sync_all())
        {
            drop(file);
            let _ = fs::remove_file(&abs);
            return Err(e.into());
        }
        sync_parent_dir(&abs);
        Ok(normalized)
    }

    /// See [`VaultStore::create_file_bytes`]. Notes go through [`Self::create_note`].
    pub fn create_file_bytes(&self, rel_path: &Path, bytes: &[u8]) -> Result<PathBuf> {
        let normalized = self.normalize_rel_path(rel_path)?;
        if is_markdown_path(&normalized) {
            return Err(StorageError::InvalidName(format!(
                "{} is a note, not a file",
                normalized.display()
            )));
        }
        let abs = self.resolve_visible(&normalized)?;
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&abs)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(StorageError::AlreadyExists(normalized));
            }
            Err(e) => return Err(e.into()),
        };
        // A file half written (the disk filled up) isn't left behind.
        if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&abs);
            return Err(e.into());
        }
        Ok(normalized)
    }

    pub fn create_folder(&self, rel_path: &Path) -> Result<PathBuf> {
        let normalized = self.normalize_rel_path(rel_path)?;
        let abs = self.resolve_visible(&normalized)?;
        if abs.exists() {
            return Err(StorageError::AlreadyExists(normalized));
        }
        fs::create_dir_all(&abs)?;
        Ok(normalized)
    }

    pub fn rename_entry(&self, old_rel: &Path, new_rel: &Path) -> Result<PathBuf> {
        let old_clean = self.normalize_rel_path(old_rel)?;
        // A link is renamed itself, not the file it points to.
        let old_abs = self.resolve_entry(&old_clean)?;
        if fs::symlink_metadata(&old_abs).is_err() {
            return Err(StorageError::NotFound(old_clean));
        }

        let mut new_clean = self.normalize_rel_path(new_rel)?;
        if old_abs.is_file() && is_markdown_path(&old_abs) && !is_markdown_path(&new_clean) {
            let mut os = new_clean.into_os_string();
            os.push(".md");
            new_clean = PathBuf::from(os);
        }
        if old_clean == new_clean {
            return Ok(new_clean);
        }
        // A folder can't move into itself (and would leave the new parents behind).
        if new_clean.starts_with(&old_clean) {
            return Err(StorageError::InvalidName(format!(
                "can't move {} into itself",
                old_clean.display()
            )));
        }
        let new_abs = self.resolve_entry(&new_clean)?;
        // Not following links: a dangling link at the new name is still in the way.
        if fs::symlink_metadata(&new_abs).is_ok() && !is_case_only_rename(&old_abs, &new_abs) {
            return Err(StorageError::AlreadyExists(new_clean));
        }
        if let Some(parent) = new_abs.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&old_abs, &new_abs)?;
        Ok(new_clean)
    }

    pub fn trash_entry(&self, rel_path: &Path) -> Result<()> {
        // A link goes to the trash itself, never the file or folder it points to.
        let abs = self.resolve_entry(rel_path)?;
        if fs::symlink_metadata(&abs).is_err() {
            return Err(StorageError::NotFound(rel_path.to_path_buf()));
        }
        move_to_trash(&abs).map_err(|e| StorageError::Trash(e.to_string()))
    }
}

impl VaultStore for LocalFsStore {
    fn root_name(&self) -> String {
        self.name()
    }

    fn root_path(&self) -> Option<&Path> {
        Some(self.root())
    }

    fn modified_time(&self, rel_path: &Path) -> Option<std::time::SystemTime> {
        let abs = LocalFsStore::resolve_visible(self, rel_path).ok()?;
        fs::metadata(abs).ok()?.modified().ok()
    }

    fn resolve_safe(&self, rel_path: &Path) -> Result<PathBuf> {
        LocalFsStore::resolve_safe(self, rel_path)
    }

    fn relativize(&self, abs_path: &Path) -> Option<PathBuf> {
        LocalFsStore::relativize(self, abs_path)
    }

    fn scan_tree(&self) -> Result<Vec<VaultNode>> {
        LocalFsStore::scan_tree(self)
    }

    fn list_markdown_files(&self) -> Result<Vec<PathBuf>> {
        LocalFsStore::list_markdown_files(self)
    }

    fn list_attachment_files(&self) -> Result<Vec<PathBuf>> {
        LocalFsStore::list_attachment_files(self)
    }

    fn read_file_bytes(&self, rel_path: &Path, limit: u64) -> Result<(Vec<u8>, u64)> {
        LocalFsStore::read_file_bytes(self, rel_path, limit)
    }

    fn file_info(&self, rel_path: &Path) -> Option<crate::store::FileInfo> {
        let abs = LocalFsStore::resolve_visible(self, rel_path).ok()?;
        let meta = fs::metadata(abs).ok()?;
        meta.is_file().then(|| crate::store::FileInfo {
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    }

    fn same_file(&self, a: &Path, b: &Path) -> bool {
        match (
            LocalFsStore::resolve_visible(self, a),
            LocalFsStore::resolve_visible(self, b),
        ) {
            (Ok(a), Ok(b)) => same_file::is_same_file(a, b).unwrap_or(false),
            _ => false,
        }
    }

    fn read_note(&self, rel_path: &Path) -> Result<(String, [u8; 32])> {
        LocalFsStore::read_note(self, rel_path)
    }

    fn write_note(&self, rel_path: &Path, content: &str) -> Result<[u8; 32]> {
        LocalFsStore::write_note(self, rel_path, content)
    }

    fn create_note(&self, rel_path: &Path, initial_content: &str) -> Result<PathBuf> {
        LocalFsStore::create_note(self, rel_path, initial_content)
    }

    fn create_folder(&self, rel_path: &Path) -> Result<PathBuf> {
        LocalFsStore::create_folder(self, rel_path)
    }

    fn write_file_bytes(&self, rel_path: &Path, bytes: &[u8], create_new: bool) -> Result<PathBuf> {
        LocalFsStore::write_file_bytes(self, rel_path, bytes, create_new)
    }

    fn create_file_bytes(&self, rel_path: &Path, bytes: &[u8]) -> Result<PathBuf> {
        LocalFsStore::create_file_bytes(self, rel_path, bytes)
    }

    fn rename_entry(&self, old_rel: &Path, new_rel: &Path) -> Result<PathBuf> {
        LocalFsStore::rename_entry(self, old_rel, new_rel)
    }

    fn trash_entry(&self, rel_path: &Path) -> Result<()> {
        LocalFsStore::trash_entry(self, rel_path)
    }
}

/// Whether renaming `old` to `new` only changes the case of its name on a file system that
/// ignores case (macOS, Windows), where `new` "exists" because it is `old` itself.
fn is_case_only_rename(old: &Path, new: &Path) -> bool {
    let (Some(a), Some(b)) = (old.file_name(), new.file_name()) else {
        return false;
    };
    if old.parent() != new.parent()
        || a == b
        || a.to_string_lossy().to_lowercase() != b.to_string_lossy().to_lowercase()
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(old), fs::symlink_metadata(new)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        // The final path names the real entry, with its real case, on Windows.
        match (fs::canonicalize(old), fs::canonicalize(new)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }
}

/// Make a new or renamed entry in `path`'s folder durable (best effort, Unix only: Windows
/// can't open a folder this way).
fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Folders containing these marker directories are explicit vaults.
pub const VAULT_MARKERS: [&str; 2] = [".doc-editor", ".obsidian"];
/// Max entries scanned before an unmarked folder is considered too large to open implicitly.
pub const MAX_IMPLICIT_VAULT_ENTRIES: usize = 20_000;

/// The user's home folder, if known.
pub fn user_home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

/// Choose the vault to open for a single Markdown `file` opened from the OS (double-click,
/// "Open With", command line).
///
/// 1. The nearest ancestor (below `home`) that carries a vault marker (`.doc-editor`, `.obsidian`).
/// 2. Otherwise the file's own folder, unless that is `home` or a filesystem root, or holds more
///    than [`MAX_IMPLICIT_VAULT_ENTRIES`] entries — opening `~/Downloads/README.md` must not
///    index, watch and expose the whole Downloads or home folder as a vault.
pub fn implicit_vault_root_for_file(file: &Path, home: Option<&Path>) -> Result<PathBuf> {
    let file = fs::canonicalize(file)?;
    let parent = file
        .parent()
        .ok_or_else(|| StorageError::InvalidName("file has no parent folder".into()))?
        .to_path_buf();
    let home = home.and_then(|h| fs::canonicalize(h).ok());

    for dir in parent.ancestors() {
        if home.as_deref() == Some(dir) {
            break;
        }
        if VAULT_MARKERS.iter().any(|m| dir.join(m).is_dir()) {
            return Ok(dir.to_path_buf());
        }
    }

    if parent.parent().is_none() || home.as_deref() == Some(parent.as_path()) {
        return Err(StorageError::InvalidName(format!(
            "won't open {} as a vault; open a vault folder instead",
            parent.display()
        )));
    }
    let entries = WalkDir::new(&parent)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !should_ignore_entry(&e.file_name().to_string_lossy()))
        .take(MAX_IMPLICIT_VAULT_ENTRIES + 1)
        .count();
    if entries > MAX_IMPLICIT_VAULT_ENTRIES {
        return Err(StorageError::InvalidName(format!(
            "{} is too large to open as a vault; open a vault folder instead",
            parent.display()
        )));
    }
    Ok(parent)
}

/// Normalize a vault-relative path and reject parent/root/prefix traversal components.
pub fn normalize_safe_rel_path(rel_path: &Path) -> Result<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(StorageError::PathTraversal(rel_path.to_path_buf()));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(StorageError::InvalidName("Empty path".into()));
    }
    Ok(clean)
}

/// Crash-safe file replacement: write a hidden sibling temp file, fsync it, then rename it over
/// `path`. Readers (and sync clients) see either the old or the new content, never a truncated
/// file. Existing permissions are preserved. The temp name starts with `.` so the vault watcher
/// and scanners ignore it.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write_with(path, bytes, false)
}

/// [`atomic_write`] for a file only its owner may read (mode `0o600` on Unix), from the
/// moment its temp file exists.
pub(crate) fn atomic_write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write_with(path, bytes, true)
}

fn atomic_write_with(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    // Only the start of the name: the whole of a long one (up to 255 bytes, the limit) plus the
    // suffix would be a name too long to create.
    let name: String = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into())
        .chars()
        .scan(0, |len, c| {
            *len += c.len_utf8();
            (*len <= 48).then_some(c)
        })
        .collect();
    let existing = fs::metadata(path).ok().filter(|m| m.is_file());
    // `create_new` never follows or reuses an existing entry (a symlink planted at the temp
    // name cannot redirect the write); the name also mixes in the clock so it is not guessable.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let mut attempt = 0;
    let (tmp, mut file) = loop {
        let tmp = dir.join(format!(
            ".{name}.tmp-{}-{nanos:08x}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, AtomicOrdering::Relaxed)
        ));
        let mut open = fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            // Never readable by more people than the file it replaces, even while written.
            if private {
                open.mode(0o600);
            } else if let Some(meta) = &existing {
                open.mode(meta.permissions().mode() & 0o7777);
            }
        }
        match open.open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 16 => {
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    };

    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if private {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
            }
        } else if let Some(meta) = &existing {
            fs::set_permissions(&tmp, meta.permissions())?;
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    } else {
        sync_parent_dir(path);
    }
    result
}

/// Hidden (`.git`, `.obsidian`, …) and bulky tool folders. Case-insensitive, because on macOS
/// and Windows `NODE_MODULES` is the same folder as `node_modules`.
pub fn should_ignore_entry(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("node_modules")
        || name.eq_ignore_ascii_case("target")
}

pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
        .unwrap_or(false)
}

pub fn content_hash(content: &str) -> [u8; 32] {
    *blake3::hash(content.as_bytes()).as_bytes()
}

pub fn note_title(rel_path: &Path) -> String {
    rel_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| rel_path.to_string_lossy().to_string())
}

pub fn normalize_slash_path(rel_path: &Path) -> String {
    rel_path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn word_and_char_count(text: &str) -> (usize, usize) {
    let words = text.split_whitespace().count();
    let chars = text.chars().count();
    (words, chars)
}

pub(crate) fn sort_nodes(nodes: &mut [VaultNode]) {
    nodes.sort_by(|a, b| match (a.is_dir(), b.is_dir()) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => a.name().to_lowercase().cmp(&b.name().to_lowercase()),
    });
}

/// Move `abs` to the system Trash.
fn move_to_trash(abs: &Path) -> std::result::Result<(), trash::Error> {
    // macOS trashes through Finder by default, which keeps "Put Back". Finder doesn't answer on
    // headless machines (CI), so tests move the file to the Trash directly; what they check is
    // which path is trashed, not how.
    #[cfg(all(test, target_os = "macos"))]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut ctx = trash::TrashContext::default();
        ctx.set_delete_method(DeleteMethod::NsFileManager);
        ctx.delete(abs)
    }
    #[cfg(not(all(test, target_os = "macos")))]
    {
        trash::delete(abs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_vault_itself_is_never_the_vault() {
        let base = TempDir::new().unwrap();
        let vault_dir = base.path().join("vault");
        fs::create_dir_all(&vault_dir).unwrap();
        fs::write(vault_dir.join("Keep.md"), "keep").unwrap();
        std::os::unix::fs::symlink(".", vault_dir.join("self_link")).unwrap();
        std::os::unix::fs::symlink(".", vault_dir.join("self_link.md")).unwrap();
        let vault = Vault::open(&vault_dir).unwrap();

        assert!(vault.resolve_safe(Path::new("self_link")).is_err());
        assert!(vault.write_note(Path::new("self_link.md"), "x").is_err());
        // Trashing the link removes the link, never the vault it points to.
        vault.trash_entry(Path::new("self_link")).unwrap();
        assert!(vault_dir.is_dir());
        assert_eq!(
            fs::read_to_string(vault_dir.join("Keep.md")).unwrap(),
            "keep"
        );
        assert!(fs::symlink_metadata(vault_dir.join("self_link")).is_err());
        // No temp file was left next to the vault.
        let beside: Vec<_> = fs::read_dir(base.path()).unwrap().collect();
        assert_eq!(beside.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_renamed_trashed_and_replaced_themselves_not_their_targets() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        fs::write(root.join("real.md"), "real").unwrap();
        fs::create_dir_all(root.join("Drawings")).unwrap();
        fs::write(root.join("data.csv"), "a,b").unwrap();
        std::os::unix::fs::symlink(root.join("real.md"), root.join("alias.md")).unwrap();
        std::os::unix::fs::symlink(root.join("real.md"), root.join("alias2.md")).unwrap();
        std::os::unix::fs::symlink(root.join("data.csv"), root.join("Drawings/alias.svg")).unwrap();
        let vault = Vault::open(root).unwrap();

        vault.trash_entry(Path::new("alias.md")).unwrap();
        assert_eq!(fs::read_to_string(root.join("real.md")).unwrap(), "real");
        assert!(fs::symlink_metadata(root.join("alias.md")).is_err());

        vault
            .rename_entry(Path::new("alias2.md"), Path::new("b.md"))
            .unwrap();
        assert_eq!(fs::read_to_string(root.join("real.md")).unwrap(), "real");
        assert!(
            fs::symlink_metadata(root.join("b.md"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        assert!(matches!(
            vault.write_file_bytes(Path::new("Drawings/alias.svg"), b"x", false),
            Err(StorageError::PermissionDenied(_))
        ));
        assert_eq!(fs::read_to_string(root.join("data.csv")).unwrap(), "a,b");

        // A dangling link at the new name is in the way, too.
        fs::write(root.join("c.md"), "c").unwrap();
        std::os::unix::fs::symlink(root.join("nowhere.md"), root.join("d.md")).unwrap();
        assert!(matches!(
            vault.rename_entry(Path::new("c.md"), Path::new("d.md")),
            Err(StorageError::AlreadyExists(_))
        ));
    }

    #[test]
    fn renames_refuse_a_folder_into_itself_and_names_differing_by_case_stay_apart() {
        let dir = TempDir::new().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault.create_note(Path::new("a/n.md"), "n").unwrap();
        assert!(matches!(
            vault.rename_entry(Path::new("a"), Path::new("a/b/c")),
            Err(StorageError::InvalidName(_))
        ));
        assert!(!dir.path().join("a/b").exists());

        // On a file system that tells case apart, `x.md` and `X.md` are two notes.
        vault.create_note(Path::new("x.md"), "lower").unwrap();
        if vault.create_note(Path::new("X.md"), "upper").is_ok() {
            assert!(matches!(
                vault.rename_entry(Path::new("x.md"), Path::new("X.md")),
                Err(StorageError::AlreadyExists(_))
            ));
            assert_eq!(
                fs::read_to_string(dir.path().join("X.md")).unwrap(),
                "upper"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn reading_a_note_never_waits_on_a_pipe_or_reads_a_huge_file() {
        let dir = TempDir::new().unwrap();
        let fifo = dir.path().join("trap.md");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success());
        let vault = Vault::open(dir.path()).unwrap();
        if made {
            assert!(vault.read_note(Path::new("trap.md")).is_err());
        }
        let big = fs::File::create(dir.path().join("big.md")).unwrap();
        big.set_len(MAX_NOTE_BYTES + 1).unwrap();
        assert!(vault.read_note(Path::new("big.md")).is_err());
    }

    #[test]
    fn relativize_never_returns_a_path_out_of_the_vault() {
        let dir = TempDir::new().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let root = vault.root().to_path_buf();
        assert_eq!(
            vault.relativize(&root.join("a/./b.md")),
            Some(PathBuf::from("a/b.md"))
        );
        assert_eq!(vault.relativize(&root.join("../x.md")), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_tree_keeps_names_that_are_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let dir = TempDir::new().unwrap();
        let name = std::ffi::OsStr::from_bytes(b"caf\xe9.md");
        fs::write(dir.path().join(name), "x").unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let tree = vault.scan_tree().unwrap();
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].rel_path(), Path::new(name));
        assert_eq!(vault.list_markdown_files().unwrap(), [PathBuf::from(name)]);
    }

    #[test]
    fn notes_with_long_names_can_be_saved() {
        let dir = TempDir::new().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        // 250 bytes: a valid name, but too long once a temp suffix is added to all of it.
        let name = format!("{}.md", "é".repeat(124));
        assert_eq!(name.len(), 251);
        vault.create_note(Path::new(&name), "one").unwrap();
        vault.write_note(Path::new(&name), "two").unwrap();
        assert_eq!(vault.read_note(Path::new(&name)).unwrap().0, "two");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_writes_never_expose_a_private_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("secret.md");
        fs::write(&path, "a").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        // Watch the folder from another thread for the temp file and its mode.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = {
            let (dir, stop) = (dir.path().to_path_buf(), stop.clone());
            std::thread::spawn(move || {
                let mut modes = Vec::new();
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    for e in fs::read_dir(&dir).unwrap().flatten() {
                        if e.file_name().to_string_lossy().contains(".tmp-")
                            && let Ok(m) = e.metadata()
                        {
                            modes.push(m.permissions().mode() & 0o777);
                        }
                    }
                }
                modes
            })
        };
        let big = "x".repeat(4 << 20);
        for _ in 0..20 {
            atomic_write(&path, big.as_bytes()).unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let modes = seen.join().unwrap();
        assert!(modes.iter().all(|m| *m == 0o600), "{modes:?}");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn other_files_are_written_but_never_over_notes_or_out_of_the_vault() {
        let dir = TempDir::new().unwrap();
        let store = LocalFsStore::open(dir.path()).unwrap();
        let rel = store
            .write_file_bytes(Path::new("Drawings/a.svg"), b"<svg/>", true)
            .unwrap();
        assert_eq!(rel, Path::new("Drawings/a.svg"));
        assert_eq!(
            fs::read(dir.path().join("Drawings/a.svg")).unwrap(),
            b"<svg/>"
        );
        assert!(matches!(
            store.write_file_bytes(Path::new("Drawings/a.svg"), b"x", true),
            Err(StorageError::AlreadyExists(_))
        ));
        store
            .write_file_bytes(Path::new("Drawings/a.svg"), b"<svg>2</svg>", false)
            .unwrap();
        assert_eq!(
            fs::read(dir.path().join("Drawings/a.svg")).unwrap(),
            b"<svg>2</svg>"
        );
        assert!(
            store
                .write_file_bytes(Path::new("n.md"), b"x", false)
                .is_err()
        );
        assert!(
            store
                .write_file_bytes(Path::new("../out.svg"), b"x", false)
                .is_err()
        );
        assert!(
            store
                .write_file_bytes(Path::new(".hidden/x.svg"), b"x", false)
                .is_err()
        );
        assert!(!dir.path().join("../out.svg").exists());
        #[cfg(unix)]
        {
            fs::write(dir.path().join("n.md"), "note").unwrap();
            std::os::unix::fs::symlink(dir.path().join("n.md"), dir.path().join("Drawings/l.svg"))
                .unwrap();
            assert!(
                store
                    .write_file_bytes(Path::new("Drawings/l.svg"), b"x", false)
                    .is_err()
            );
            assert_eq!(fs::read_to_string(dir.path().join("n.md")).unwrap(), "note");
        }
    }

    #[test]
    fn files_are_created_but_never_overwritten() {
        let dir = TempDir::new().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let p = vault
            .create_file_bytes(Path::new("Attachments/a.png"), b"png")
            .unwrap();
        assert_eq!(p, Path::new("Attachments/a.png"));
        assert_eq!(
            fs::read(dir.path().join("Attachments/a.png")).unwrap(),
            b"png"
        );
        assert!(matches!(
            vault.create_file_bytes(Path::new("Attachments/a.png"), b"new"),
            Err(StorageError::AlreadyExists(_))
        ));
        assert_eq!(
            fs::read(dir.path().join("Attachments/a.png")).unwrap(),
            b"png"
        );
        assert!(
            vault
                .create_file_bytes(Path::new("../out.png"), b"x")
                .is_err()
        );
        assert!(
            vault
                .create_file_bytes(Path::new(".git/x.png"), b"x")
                .is_err()
        );
        assert!(vault.create_file_bytes(Path::new("Note.md"), b"x").is_err());
    }

    #[test]
    fn crud_tree_and_path_traversal_guard() {
        let dir = TempDir::new().unwrap();
        let vault = Vault::open(dir.path()).unwrap();

        fs::create_dir_all(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/ignored.md"), "nope").unwrap();

        let p1 = vault.create_note(Path::new("Alpha"), "# Alpha").unwrap();
        assert_eq!(p1, PathBuf::from("Alpha.md"));

        vault.create_folder(Path::new("Subfolder")).unwrap();
        let p2 = vault
            .create_note(Path::new("Subfolder/Beta.md"), "# Beta\n\nhello world")
            .unwrap();
        assert_eq!(p2, PathBuf::from("Subfolder/Beta.md"));

        assert!(matches!(
            vault.resolve_safe(Path::new("../escape.md")),
            Err(StorageError::PathTraversal(_))
        ));
        assert!(matches!(
            vault.resolve_safe(Path::new("/etc/passwd")),
            Err(StorageError::PathTraversal(_))
        ));

        let tree = vault.scan_tree().unwrap();
        assert_eq!(tree.len(), 2);
        assert!(tree[0].is_dir());
        assert_eq!(tree[0].name(), "Subfolder");
        assert!(!tree[1].is_dir());
        assert_eq!(tree[1].name(), "Alpha.md");

        let (text, h1) = vault.read_note(&p2).unwrap();
        assert_eq!(text, "# Beta\n\nhello world");
        assert_eq!(word_and_char_count(&text), (4, 19));
        let h2 = vault.write_note(&p2, "# Beta\n\nupdated").unwrap();
        assert_ne!(h1, h2);

        let renamed = vault.rename_entry(&p1, Path::new("AlphaRenamed")).unwrap();
        assert_eq!(renamed, PathBuf::from("AlphaRenamed.md"));
        assert_eq!(vault.list_markdown_files().unwrap().len(), 2);
    }

    #[test]
    fn single_file_opens_pick_a_sensible_vault_root() {
        let home = TempDir::new().unwrap();
        let h = home.path();
        // Marked vault: a note deep inside opens the marked root
        fs::create_dir_all(h.join("Notes/.obsidian")).unwrap();
        fs::create_dir_all(h.join("Notes/Projects/x")).unwrap();
        fs::write(h.join("Notes/Projects/x/a.md"), "a").unwrap();
        assert_eq!(
            implicit_vault_root_for_file(&h.join("Notes/Projects/x/a.md"), Some(h)).unwrap(),
            fs::canonicalize(h.join("Notes")).unwrap()
        );
        // Unmarked small folder: its own folder
        fs::create_dir_all(h.join("Downloads/readme")).unwrap();
        fs::write(h.join("Downloads/readme/README.md"), "r").unwrap();
        assert_eq!(
            implicit_vault_root_for_file(&h.join("Downloads/readme/README.md"), Some(h)).unwrap(),
            fs::canonicalize(h.join("Downloads/readme")).unwrap()
        );
        // A note directly in home is refused rather than indexing the whole home folder
        fs::write(h.join("todo.md"), "t").unwrap();
        assert!(matches!(
            implicit_vault_root_for_file(&h.join("todo.md"), Some(h)),
            Err(StorageError::InvalidName(_))
        ));
    }

    #[test]
    fn writes_are_atomic_and_leave_no_temp_files() {
        let dir = TempDir::new().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault.create_note(Path::new("A"), "one").unwrap();
        assert!(matches!(
            vault.create_note(Path::new("A.md"), "two"),
            Err(StorageError::AlreadyExists(_))
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path().join("A.md"), fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        vault.write_note(Path::new("A.md"), "updated").unwrap();
        assert_eq!(vault.read_note(Path::new("A.md")).unwrap().0, "updated");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join("A.md"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(
                mode & 0o777,
                0o600,
                "permissions preserved across atomic replace"
            );
        }
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_redirect_writes_outside_vault() {
        let base = TempDir::new().unwrap();
        let vault_dir = base.path().join("vault");
        let outside = base.path().join("outside");
        fs::create_dir_all(&vault_dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, vault_dir.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.join("ghost.md"), vault_dir.join("dangling.md"))
            .unwrap();
        let vault = Vault::open(&vault_dir).unwrap();

        // New file below a symlinked directory pointing outside the vault
        assert!(matches!(
            vault.write_note(Path::new("link/pwned.md"), "x"),
            Err(StorageError::PathTraversal(_))
        ));
        assert!(matches!(
            vault.create_note(Path::new("link/deep/new"), "x"),
            Err(StorageError::PathTraversal(_))
        ));
        // Dangling symlink whose target lies outside the vault
        assert!(matches!(
            vault.write_note(Path::new("dangling.md"), "x"),
            Err(StorageError::PathTraversal(_))
        ));
        assert!(!outside.join("pwned.md").exists());
        assert!(!outside.join("ghost.md").exists());

        // Ordinary nested creation still works
        vault.write_note(Path::new("a/b/c.md"), "ok").unwrap();
        assert!(vault_dir.join("a/b/c.md").exists());
    }

    #[test]
    fn note_operations_never_reach_hidden_folders() {
        let base = TempDir::new().unwrap();
        fs::create_dir_all(base.path().join(".doc-editor/plugins/p")).unwrap();
        fs::write(base.path().join(".doc-editor/plugins/p/notes.md"), "x").unwrap();
        fs::write(base.path().join("Visible.md"), "ok").unwrap();
        let vault = Vault::open(base.path()).unwrap();
        let denied = |r: Result<()>| matches!(r, Err(StorageError::PermissionDenied(_)));

        assert!(denied(
            vault
                .read_note(Path::new(".doc-editor/plugins/p/notes.md"))
                .map(drop)
        ));
        assert!(denied(
            vault.write_note(Path::new(".git/config.md"), "x").map(drop)
        ));
        assert!(denied(
            vault
                .create_note(Path::new("node_modules/x"), "x")
                .map(drop)
        ));
        assert!(denied(
            vault.create_folder(Path::new(".obsidian/new")).map(drop)
        ));
        assert!(denied(
            vault
                .rename_entry(Path::new("Visible.md"), Path::new(".hidden/Visible.md"))
                .map(drop)
        ));
        assert!(denied(vault.trash_entry(Path::new(".doc-editor"))));
        assert!(!base.path().join(".git").exists());
        assert_eq!(vault.read_note(Path::new("Visible.md")).unwrap().0, "ok");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_into_hidden_folders_are_refused() {
        let base = TempDir::new().unwrap();
        fs::create_dir_all(base.path().join(".git")).unwrap();
        fs::write(base.path().join(".git/config"), "[core]").unwrap();
        std::os::unix::fs::symlink(base.path().join(".git/config"), base.path().join("cfg.md"))
            .unwrap();
        std::os::unix::fs::symlink(base.path().join(".git"), base.path().join("g")).unwrap();
        let vault = Vault::open(base.path()).unwrap();

        assert!(matches!(
            vault.read_note(Path::new("cfg.md")),
            Err(StorageError::PermissionDenied(_))
        ));
        assert!(matches!(
            vault.write_note(Path::new("g/new.md"), "x"),
            Err(StorageError::PermissionDenied(_))
        ));
        assert_eq!(
            fs::read_to_string(base.path().join(".git/config")).unwrap(),
            "[core]"
        );
    }

    #[cfg(unix)]
    #[test]
    fn scoped_store_follows_symlinks_before_applying_the_plugin_policy() {
        use crate::store::ScopedVaultStore;
        use std::sync::Arc;

        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/config"), "[core]").unwrap();
        fs::write(dir.path().join("script.sh"), "echo hi").unwrap();
        std::os::unix::fs::symlink(dir.path().join(".git/config"), dir.path().join("cfg.md"))
            .unwrap();
        std::os::unix::fs::symlink(dir.path().join("script.sh"), dir.path().join("run.md"))
            .unwrap();
        std::os::unix::fs::symlink(dir.path().join(".git"), dir.path().join("g")).unwrap();
        let scoped = ScopedVaultStore::new(Arc::new(Vault::open(dir.path()).unwrap()), true, true);

        for p in ["cfg.md", "run.md", "g/x.md"] {
            assert!(
                matches!(
                    scoped.write_note(Path::new(p), "x"),
                    Err(StorageError::PermissionDenied(_))
                ),
                "{p}"
            );
            assert!(scoped.read_note(Path::new(p)).is_err(), "{p}");
        }
        assert_eq!(
            fs::read_to_string(dir.path().join(".git/config")).unwrap(),
            "[core]"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("script.sh")).unwrap(),
            "echo hi"
        );
    }

    #[test]
    fn scoped_store_limits_plugins_to_visible_markdown() {
        use crate::store::ScopedVaultStore;
        use std::sync::Arc;

        let dir = TempDir::new().unwrap();
        let scoped = ScopedVaultStore::new(Arc::new(Vault::open(dir.path()).unwrap()), true, true);

        for bad in [
            ".git/config",
            ".doc-editor/plugins/x/plugin.json",
            "notes/.env",
        ] {
            assert!(
                matches!(
                    scoped.write_note(Path::new(bad), "x"),
                    Err(StorageError::PermissionDenied(_))
                ),
                "write to {bad} must be denied"
            );
        }
        assert!(matches!(
            scoped.write_note(Path::new("script.sh"), "x"),
            Err(StorageError::PermissionDenied(_))
        ));
        assert!(matches!(
            scoped.create_note(Path::new(".git/hooks/pre-commit"), "x"),
            Err(StorageError::PermissionDenied(_))
        ));
        assert!(matches!(
            scoped.read_note(Path::new(".env.md")),
            Err(StorageError::PermissionDenied(_))
        ));
        assert!(!dir.path().join(".git").exists());

        scoped.write_note(Path::new("Notes/ok.md"), "fine").unwrap();
        assert_eq!(
            scoped.read_note(Path::new("Notes/ok.md")).unwrap().0,
            "fine"
        );
    }

    #[test]
    fn attachments_are_listed_read_with_a_limit_and_kept_inside_the_vault() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("img")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::write(root.join("Note.md"), "# Note").unwrap();
        fs::write(root.join("img/Chart.PNG"), [1u8, 2, 3, 4, 5]).unwrap();
        fs::write(root.join("data.csv"), "a,b\n1,2\n").unwrap();
        fs::write(root.join(".hidden/secret.txt"), "x").unwrap();
        let store = LocalFsStore::open(root).unwrap();
        assert_eq!(
            store.list_attachment_files().unwrap(),
            [PathBuf::from("data.csv"), PathBuf::from("img/Chart.PNG")]
        );
        let (bytes, size) = store
            .read_file_bytes(Path::new("img/Chart.PNG"), 3)
            .unwrap();
        assert_eq!((bytes, size), (vec![1, 2, 3], 5));
        let info = VaultStore::file_info(&store, Path::new("data.csv")).unwrap();
        assert_eq!(info.size, 8);
        assert!(store.read_file_bytes(Path::new("../outside"), 10).is_err());
        assert!(
            store.read_file_bytes(Path::new("img"), 10).is_err(),
            "a folder"
        );
    }
}
