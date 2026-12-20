//! Creating a new vault: a new, empty folder, optionally with a starter note.
//!
//! Any folder can be opened as a vault; this is how the app starts a new one for the user
//! (the "New Vault…" dialog). It never writes into a folder that already exists.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::vault::{VAULT_MARKERS, atomic_write};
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
    /// Holds an invisible formatting character (zero-width space, direction override, …)
    /// that would make the folder's name look different from what it is.
    Invisible,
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
            VaultNameError::Invisible => {
                write!(f, "A vault name can't contain invisible characters")
            }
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
    if name.chars().any(is_invisible_format_char) {
        return Err(VaultNameError::Invisible);
    }
    if name.ends_with('.') {
        return Err(VaultNameError::BadEnding);
    }
    if is_windows_device_name(name) {
        return Err(VaultNameError::Reserved);
    }
    Ok(name)
}

/// Format characters (Unicode category Cf) and other invisible marks: zero-width spaces and
/// joiners, direction marks and overrides, word joiners, the byte-order mark, soft hyphens.
fn is_invisible_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// Names Windows reserves for devices, with or without an extension: `CON`, `PRN`, `AUX`,
/// `NUL`, `CONIN$`, `CONOUT$`, and `COM`/`LPT` followed by a digit 1–9 or ¹ ² ³.
fn is_windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    else {
        return false;
    };
    let mut chars = rest.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('1'..='9' | '¹' | '²' | '³'), None)
    )
}

/// Folder created inside every new vault so the app (and a file opened from the system)
/// knows the folder is a vault. It is a hidden folder, never shown in the file tree.
pub const NEW_VAULT_MARKER: &str = ".doc-editor";

/// The nearest folder at or above `path` (which need not exist yet) that carries a vault
/// marker (`.doc-editor`, `.obsidian`), looking no higher than below `home`.
pub fn marked_vault_root(path: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let path = canonical_or_nearest(path);
    let home = home.and_then(|h| fs::canonicalize(h).ok());
    for dir in path.ancestors() {
        if home.as_deref() == Some(dir) {
            return None;
        }
        if VAULT_MARKERS.iter().any(|m| dir.join(m).is_dir()) {
            return Some(dir.to_path_buf());
        }
    }
    None
}

/// `path` with symlinks resolved, or, if it doesn't exist yet, its nearest existing ancestor
/// resolved with the rest appended.
pub fn canonical_or_nearest(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut current = path;
    loop {
        if let Ok(canonical) = fs::canonicalize(current) {
            return rest
                .iter()
                .rev()
                .fold(canonical, |acc: PathBuf, part| acc.join(part));
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                current = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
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
         - [ ] Start a note from a template with `Cmd/Ctrl+Shift+N` (they are in \
         `Templates/`, and you can edit them or add your own)\n\
         - [ ] Open today's note with `Cmd/Ctrl+Shift+D`, and capture a thought from \
         anywhere with `Cmd/Ctrl+Shift+Space`\n\
         - [ ] Clip a web page into [[{SOURCES_STEM}]] with `Cmd/Ctrl+Shift+L`, and cite \
         it in a note with **Cite Source…**\n\
         - [ ] Run any command from the command palette (`Cmd/Ctrl+P`)\n\
         \n\
         Switch between vaults with `Cmd/Ctrl+Shift+O`. You can rename or delete this note \
         whenever you like.\n",
        STARTER_STEM = "Welcome",
        SOURCES_STEM = "Sources",
    )
}

/// The starter vault's list of web clippings (`Sources.md`).
pub const SOURCES_NOTE: &str = "Sources.md";

/// The text of [`SOURCES_NOTE`]: a live table of the source notes.
pub const SOURCES_NOTE_TEXT: &str = "# Sources\n\
\n\
Web pages you clip with **Clip Web Page…** (`Cmd/Ctrl+Shift+L`) or **Paste as Clipping** \
are saved as notes in `Sources/`, with the page's address, author and dates as properties. \
Use **Cite Source…** to link to one from any note.\n\
\n\
```table\n\
from: Sources, #source\n\
columns: name, site, author, clipped\n\
sort: clipped desc\n\
```\n";

/// Example note templates, as (file name, text): put in the templates folder of a new starter
/// vault, or of any vault on request. Placeholders are those of `doc_markdown::template`.
pub const EXAMPLE_TEMPLATES: &[(&str, &str)] = &[
    (
        "Meeting.md",
        "---\ntemplate-folder: Meetings\ntags: [meeting]\n---\n# {{title}}\n\n**Date:** {{date}}\n**Attendees:** \n\n## Agenda\n- {{cursor}}\n\n## Notes\n\n## Action items\n- [ ] \n",
    ),
    (
        "Competitor.md",
        "---\ntemplate-folder: Competitors\ntags: [competitor]\nwebsite: \nsegment: \npricing: \n---\n# {{title}}\n\n> Added {{date}}\n\n## Summary\n{{cursor}}\n\n## Product\n\n## Pricing\n\n## Strengths\n\n## Weaknesses\n\n## Sources\n- \n",
    ),
    (
        "Research Question.md",
        "---\ntemplate-folder: Research\ntags: [research]\nstatus: open\n---\n# {{title}}\n\n## Question\n{{cursor}}\n\n## What I know\n\n## Findings\n\n## Sources\n- \n\n## Conclusion\n",
    ),
    (
        "Daily.md",
        "# {{date:dddd, MMMM D, YYYY}}\n\n## Focus\n- {{cursor}}\n\n## Log\n\n## Notes\n",
    ),
];

/// Folder the example templates go in when a vault is created (the default templates folder).
pub const STARTER_TEMPLATES_FOLDER: &str = "Templates";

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
    let filled = fs::create_dir(root.join(NEW_VAULT_MARKER)).and_then(|()| {
        if template == VaultTemplate::Starter {
            atomic_write(&root.join(STARTER_NOTE), starter_note(name).as_bytes())?;
            atomic_write(&root.join(SOURCES_NOTE), SOURCES_NOTE_TEXT.as_bytes())?;
            let templates = root.join(STARTER_TEMPLATES_FOLDER);
            fs::create_dir(&templates)?;
            for (file, text) in EXAMPLE_TEMPLATES {
                atomic_write(&templates.join(file), text.as_bytes())?;
            }
        }
        Ok(())
    });
    if let Err(e) = filled {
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
    fn invisible_and_spoofing_characters_are_refused() {
        for name in [
            "\u{200B}",
            "\u{3000}\u{200B}\u{3000}",
            "Work\u{2060}",
            "\u{FEFF}Notes",
            "\u{202E}gpj.exe",
            "a\u{00AD}b",
        ] {
            assert_eq!(
                validate_vault_name(name),
                Err(VaultNameError::Invisible),
                "{name:?}"
            );
        }
        // Visible non-Latin text and emoji are fine.
        assert_eq!(validate_vault_name("日本語のノート"), Ok("日本語のノート"));
        assert_eq!(validate_vault_name("Ideas 💡"), Ok("Ideas 💡"));
    }

    #[test]
    fn every_windows_device_name_is_refused() {
        for name in ["COM¹", "lpt²", "Com3.md", "CONIN$", "conout$", "AUX .txt"] {
            assert_eq!(
                validate_vault_name(name),
                Err(VaultNameError::Reserved),
                "{name:?}"
            );
        }
        for name in ["COM10", "LPT", "Comet", "Connection"] {
            assert!(validate_vault_name(name).is_ok(), "{name:?}");
        }
    }

    #[test]
    fn a_new_vault_is_found_from_a_file_deep_inside_it() {
        let home = TempDir::new().unwrap();
        let root = create_vault(home.path(), "Thesis", VaultTemplate::Empty).unwrap();
        let chapters = root.join("Chapters");
        fs::create_dir(&chapters).unwrap();
        let note = chapters.join("one.md");
        fs::write(&note, "# One").unwrap();
        let found = crate::implicit_vault_root_for_file(&note, None).unwrap();
        assert_eq!(found, fs::canonicalize(&root).unwrap());
        // And a folder inside it, even one not made yet, is inside a vault.
        assert_eq!(
            marked_vault_root(&chapters.join("Later/Deeper"), Some(home.path())),
            Some(fs::canonicalize(&root).unwrap())
        );
        assert_eq!(marked_vault_root(home.path(), Some(home.path())), None);
    }

    #[test]
    fn a_starter_vault_gets_a_welcome_note() {
        let dir = TempDir::new().unwrap();
        let root = create_vault(dir.path(), " Thesis ", VaultTemplate::Starter).unwrap();
        assert_eq!(root, dir.path().join("Thesis"));
        let note = fs::read_to_string(root.join(STARTER_NOTE)).unwrap();
        assert!(note.starts_with("# Thesis\n"));
        assert!(root.join(NEW_VAULT_MARKER).is_dir());
        // The welcome note, the sources note, the marker and the example templates.
        assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
        let sources = fs::read_to_string(root.join(SOURCES_NOTE)).unwrap();
        assert!(sources.contains("```table\nfrom: Sources, #source\n"));
        assert_eq!(
            fs::read_dir(root.join(STARTER_TEMPLATES_FOLDER))
                .unwrap()
                .count(),
            EXAMPLE_TEMPLATES.len()
        );
    }

    #[test]
    fn an_empty_vault_is_an_empty_folder() {
        let dir = TempDir::new().unwrap();
        let root = create_vault(dir.path(), "Empty", VaultTemplate::Empty).unwrap();
        let entries: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from(NEW_VAULT_MARKER)]);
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
