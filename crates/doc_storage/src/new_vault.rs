//! Creating a new vault: a new, empty folder, optionally with a starter note.
//!
//! Any folder can be opened as a vault; this is how the app starts a new one for the user
//! (the "New Vault…" dialog). It never writes into a folder that already exists.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::vault::atomic_write;
use crate::{Result, StorageError};

/// What a new vault starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VaultTemplate {
    /// An empty folder.
    Empty,
    /// A `Welcome.md` note on how to get started.
    #[default]
    Starter,
}

/// Name of the starter note a [`VaultTemplate::Starter`] vault gets.
pub const STARTER_NOTE: &str = "Welcome.md";

/// Longest vault name, in bytes (the common file-name limit).
const MAX_NAME_BYTES: usize = 255;

/// Why a vault name can't be used as a folder name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultNameError {
    Empty,
    TooLong,
    /// Starts with `.`: the folder would be hidden (and `.` / `..` are not names).
    Hidden,
    /// Holds a character folders can't have on some system (shown to the user).
    BadChar(char),
    /// Ends with a space or a dot, which Windows drops.
    BadEnding,
    /// A name Windows reserves for devices (`CON`, `NUL`, `COM1`, …).
    Reserved,
}

impl fmt::Display for VaultNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultNameError::Empty => write!(f, "Enter a name for the vault"),
            VaultNameError::TooLong => write!(f, "That name is too long"),
            VaultNameError::Hidden => write!(f, "A vault name can't start with a dot"),
            VaultNameError::BadChar(c) if c.is_control() => {
                write!(f, "A vault name can't contain control characters")
            }
            VaultNameError::BadChar(c) => write!(f, "A vault name can't contain “{c}”"),
            VaultNameError::BadEnding => {
                write!(f, "A vault name can't end with a space or a dot")
            }
            VaultNameError::Reserved => write!(f, "That name is reserved by the system"),
        }
    }
}

/// Check `name` as a folder name that works on every supported system, and return it
/// trimmed of surrounding whitespace.
pub fn validate_vault_name(name: &str) -> std::result::Result<&str, VaultNameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(VaultNameError::Empty);
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(VaultNameError::TooLong);
    }
    if name.starts_with('.') {
        return Err(VaultNameError::Hidden);
    }
    if let Some(c) = name.chars().find(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(VaultNameError::BadChar(c));
    }
    if name.ends_with('.') {
        return Err(VaultNameError::BadEnding);
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0');
    if reserved {
        return Err(VaultNameError::Reserved);
    }
    Ok(name)
}

/// Where new vaults go unless the user picks somewhere else: `Documents/Doc Editor` in the
/// home folder (or `Doc Editor` in the home folder when it has no `Documents`).
pub fn default_vault_parent(home: &Path) -> PathBuf {
    let documents = home.join("Documents");
    if documents.is_dir() {
        documents.join("Doc Editor")
    } else {
        home.join("Doc Editor")
    }
}

/// The starter note's text for a vault called `name`.
pub fn starter_note(name: &str) -> String {
    format!(
        "# {name}\n\
         \n\
         Welcome to your new vault. A vault is a plain folder of Markdown notes: everything \
         here is a `.md` file you can open in any editor, back up, or put under version \
         control.\n\
         \n\
         ## Getting started\n\
         \n\
         - [ ] Create a note with `Cmd/Ctrl+N`, or a folder with **New Folder in Vault**\n\
         - [ ] Link notes with `[[wikilinks]]`, like [[{STARTER_STEM}]]\n\
         - [ ] Find any note with the quick switcher (`Cmd/Ctrl+O`)\n\
         - [ ] Run any command from the command palette (`Cmd/Ctrl+P`)\n\
         \n\
         Switch between vaults with `Cmd/Ctrl+Shift+O`. You can rename or delete this note \
         whenever you like.\n",
        STARTER_STEM = "Welcome"
    )
}

/// Create a vault called `name` inside `parent` and return its folder.
///
/// `parent` is created if missing (the default location may not exist yet). The vault's own
/// folder must not exist: an existing folder is refused with [`StorageError::AlreadyExists`]
/// whatever it holds, so nothing is ever written into it. If writing the starter note fails,
/// the new folder is removed again.
pub fn create_vault(parent: &Path, name: &str, template: VaultTemplate) -> Result<PathBuf> {
    let name = validate_vault_name(name).map_err(|e| StorageError::InvalidName(e.to_string()))?;
    fs::create_dir_all(parent)?;
    let root = parent.join(name);
    match fs::create_dir(&root) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(StorageError::AlreadyExists(root));
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(StorageError::PermissionDenied(parent.display().to_string()));
        }
        Err(e) => return Err(e.into()),
    }
    if template == VaultTemplate::Starter
        && let Err(e) = atomic_write(&root.join(STARTER_NOTE), starter_note(name).as_bytes())
    {
        // The folder is ours and new; don't leave a half-made vault behind.
        let _ = fs::remove_dir_all(&root);
        return Err(e.into());
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn names_that_work_everywhere_are_accepted_and_trimmed() {
        assert_eq!(validate_vault_name("  Thesis  "), Ok("Thesis"));
        assert_eq!(validate_vault_name("Work 2026"), Ok("Work 2026"));
        assert_eq!(validate_vault_name("Notes.v2"), Ok("Notes.v2"));
        assert_eq!(
            validate_vault_name("Cuaderno de campo"),
            Ok("Cuaderno de campo")
        );
        assert_eq!(validate_vault_name("Console"), Ok("Console"));
        assert_eq!(validate_vault_name("COM0"), Ok("COM0"));
    }

    #[test]
    fn names_that_break_on_some_system_are_refused() {
        assert_eq!(validate_vault_name("   "), Err(VaultNameError::Empty));
        assert_eq!(validate_vault_name(".notes"), Err(VaultNameError::Hidden));
        assert_eq!(validate_vault_name(".."), Err(VaultNameError::Hidden));
        assert_eq!(
            validate_vault_name("a/b"),
            Err(VaultNameError::BadChar('/'))
        );
        assert_eq!(
            validate_vault_name("a\\b"),
            Err(VaultNameError::BadChar('\\'))
        );
        assert_eq!(
            validate_vault_name("Q: 1"),
            Err(VaultNameError::BadChar(':'))
        );
        assert_eq!(
            validate_vault_name("a\u{7}b"),
            Err(VaultNameError::BadChar('\u{7}'))
        );
        assert_eq!(
            validate_vault_name("Draft."),
            Err(VaultNameError::BadEnding)
        );
        assert_eq!(validate_vault_name("con"), Err(VaultNameError::Reserved));
        assert_eq!(
            validate_vault_name("NUL.txt"),
            Err(VaultNameError::Reserved)
        );
        assert_eq!(validate_vault_name("lpt3"), Err(VaultNameError::Reserved));
        assert_eq!(
            validate_vault_name(&"x".repeat(256)),
            Err(VaultNameError::TooLong)
        );
    }

    #[test]
    fn a_starter_vault_gets_a_welcome_note() {
        let dir = TempDir::new().unwrap();
        let root = create_vault(dir.path(), " Thesis ", VaultTemplate::Starter).unwrap();
        assert_eq!(root, dir.path().join("Thesis"));
        let note = fs::read_to_string(root.join(STARTER_NOTE)).unwrap();
        assert!(note.starts_with("# Thesis\n"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn an_empty_vault_is_an_empty_folder() {
        let dir = TempDir::new().unwrap();
        let root = create_vault(dir.path(), "Empty", VaultTemplate::Empty).unwrap();
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_missing_parent_is_created() {
        let dir = TempDir::new().unwrap();
        let parent = dir.path().join("Documents/Doc Editor");
        let root = create_vault(&parent, "First", VaultTemplate::Empty).unwrap();
        assert!(root.is_dir());
    }

    #[test]
    fn an_existing_folder_is_never_written_into() {
        let dir = TempDir::new().unwrap();
        let existing = dir.path().join("Thesis");
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("mine.md"), "keep").unwrap();
        let err = create_vault(dir.path(), "Thesis", VaultTemplate::Starter).unwrap_err();
        assert!(matches!(err, StorageError::AlreadyExists(p) if p == existing));
        assert!(!existing.join(STARTER_NOTE).exists());
        assert_eq!(
            fs::read_to_string(existing.join("mine.md")).unwrap(),
            "keep"
        );

        // An empty existing folder is refused too: opening it is "Open Folder as Vault…".
        fs::create_dir(dir.path().join("Blank")).unwrap();
        assert!(matches!(
            create_vault(dir.path(), "Blank", VaultTemplate::Empty),
            Err(StorageError::AlreadyExists(_))
        ));
    }

    #[test]
    fn a_bad_name_creates_nothing() {
        let dir = TempDir::new().unwrap();
        assert!(matches!(
            create_vault(dir.path(), "../escape", VaultTemplate::Starter),
            Err(StorageError::InvalidName(_))
        ));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_default_location_prefers_documents() {
        let home = TempDir::new().unwrap();
        assert_eq!(
            default_vault_parent(home.path()),
            home.path().join("Doc Editor")
        );
        fs::create_dir(home.path().join("Documents")).unwrap();
        assert_eq!(
            default_vault_parent(home.path()),
            home.path().join("Documents/Doc Editor")
        );
    }
}
