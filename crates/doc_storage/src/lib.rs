pub mod activity;
pub mod agent_config;
pub mod config;
pub mod memory;
pub mod new_vault;
pub mod store;
pub mod themes;
pub mod vault;
pub mod watcher;

use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("File watcher error: {0}")]
    Notify(#[from] notify::Error),

    #[error("Trash error: {0}")]
    Trash(String),

    #[error("Path escapes vault root: {0}")]
    PathTraversal(PathBuf),

    #[error("Entry already exists: {0}")]
    AlreadyExists(PathBuf),

    #[error("Entry not found: {0}")]
    NotFound(PathBuf),

    #[error("Invalid entry name: {0}")]
    InvalidName(String),

    #[error("File is not valid UTF-8: {0}")]
    InvalidUtf8(PathBuf),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Changed on disk since it was last read; not overwriting it: {0}")]
    ChangedOnDisk(PathBuf),

    #[error("{} open note(s) have unsaved changes", .0.len())]
    UnsavedChanges(Vec<PathBuf>),
}

pub type Result<T> = std::result::Result<T, StorageError>;

pub use memory::MemoryStore;
pub use new_vault::{
    EXAMPLE_TEMPLATES, NEW_VAULT_MARKER, SOURCES_NOTE, SOURCES_NOTE_TEXT, STARTER_NOTE,
    STARTER_TEMPLATES_FOLDER, VaultNameError, VaultTemplate, canonical_or_nearest, create_vault,
    default_vault_parent, marked_vault_root, validate_vault_name,
};
pub use store::{FileInfo, ScopedVaultStore, VaultStore};
pub use vault::{
    LocalFsStore, Vault, VaultNode, atomic_write, content_hash, implicit_vault_root_for_file,
    is_markdown_path, normalize_slash_path, note_title, should_ignore_entry, user_home_dir,
    word_and_char_count,
};
