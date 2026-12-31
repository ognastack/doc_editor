//! File access served to an external coding agent (ACP `fs/read_text_file` /
//! `fs/write_text_file`).
//!
//! The agent addresses files by absolute path. Every path is confined to the open vault:
//! - it must lie under the vault root (symlinks resolved, `..` rejected);
//! - hidden or ignored components (`.git`, `.doc-editor`, `.obsidian`, `node_modules`, …) are
//!   refused, the same policy Wasm plugins get;
//! - reads of an open note return the editor buffer, including unsaved edits;
//! - writes to an open note become a buffer edit (dirty, autosaved, undoable in the UI) instead of
//!   a disk write that would race the user's typing.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use doc_markdown::editor_ops::snap_char_boundary;
use doc_plugin_api::PluginEvent;
use doc_storage::vault::normalize_safe_rel_path;
use doc_storage::{
    StorageError, is_markdown_path, normalize_slash_path, should_ignore_entry, word_and_char_count,
};

use crate::agent_access::{AccessRefusal, AgentOp};
use crate::workspace::WorkspaceKernel;

/// What [`WorkspaceKernel::text_stamp`] gives: compare two to tell whether a file's text may
/// have changed between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextStamp {
    /// Its open buffer's length, last edit and whether it is unsaved.
    open: Option<(usize, Option<Instant>, bool)>,
    /// The file's modification time on disk.
    modified: Option<std::time::SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentFsError {
    NoVault,
    NotAbsolute(PathBuf),
    OutsideVault(PathBuf),
    Hidden(PathBuf),
    NotFound(PathBuf),
    NotText(PathBuf),
    /// The note has unresolved external changes (reload or overwrite it first).
    Conflict(PathBuf),
    /// The file changed since the agent's edit; reverting would discard those changes.
    Changed(PathBuf),
    /// The file no longer exists at this path (renamed or deleted).
    Gone(PathBuf),
    /// The user lets agents write only in some folders, and `path` is in none of them.
    NotAllowed {
        path: PathBuf,
        /// The allowed folders, as the user entered them.
        folders: Vec<String>,
    },
    /// The vault's access level doesn't allow it (off, or read only for a write).
    Refused(AccessRefusal),
    Io(String),
}

impl fmt::Display for AgentFsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoVault => write!(f, "no vault is open"),
            Self::NotAbsolute(p) => write!(f, "path must be absolute: {}", p.display()),
            Self::OutsideVault(p) => write!(f, "path is outside the vault: {}", p.display()),
            Self::Hidden(p) => write!(
                f,
                "hidden or ignored paths are not accessible: {}",
                p.display()
            ),
            Self::NotFound(p) => write!(f, "file not found: {}", p.display()),
            Self::NotText(p) => write!(f, "not a UTF-8 text file: {}", p.display()),
            Self::Conflict(p) => write!(
                f,
                "{} has unresolved external changes; reload or overwrite it in the editor first",
                p.display()
            ),
            Self::Changed(p) => write!(
                f,
                "{} changed after the agent edited it; revert would discard those changes",
                p.display()
            ),
            Self::Gone(p) => write!(f, "{} no longer exists (renamed or deleted)", p.display()),
            Self::NotAllowed { path, folders } => {
                f.write_str(&crate::agent_access::not_allowed_message(path, folders))
            }
            Self::Refused(why) => why.fmt(f),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for AgentFsError {}

/// Result of an agent write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWrite {
    pub rel_path: PathBuf,
    /// Previous content; `None` when the agent created the file.
    pub before: Option<String>,
    /// Index of the open buffer that received the edit (the UI must sync its editor view).
    pub buffer_index: Option<usize>,
}

/// Strip Windows' verbatim prefix (`\\?\C:\…` → `C:\…`) that `canonicalize` adds, so agents get
/// and send ordinary paths. No-op elsewhere.
pub fn simplify_verbatim(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        // `\\?\UNC\server\share\…` → `\\server\share\…`
        if let Some(unc) = rest.strip_prefix(r"UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        // `\\?\C:\…` → `C:\…`
        if rest.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

fn is_hidden_rel(rel: &Path) -> bool {
    rel.components()
        .any(|c| should_ignore_entry(&c.as_os_str().to_string_lossy()))
}

/// Windows paths are case-insensitive (drive letters and folder names alike); agents may send a
/// different case than the canonical vault root.
#[cfg(windows)]
fn strip_root_case_insensitive(abs: &Path, root: &Path) -> Option<PathBuf> {
    strip_root_ignoring_case(&abs.to_string_lossy(), &root.to_string_lossy()).map(PathBuf::from)
}

#[cfg(not(windows))]
fn strip_root_case_insensitive(_abs: &Path, _root: &Path) -> Option<PathBuf> {
    None
}

/// `abs` without its leading `root`, matching components without regard to case or to `/`
/// versus `\\`; the rest keeps its own case, joined with `\\`. Compared component by
/// component: lowercasing can change a string's byte length (`İ`, `K`), so offsets into a
/// lowercased copy don't fit the original. `None` unless something follows the root.
#[cfg_attr(not(windows), allow(dead_code))]
fn strip_root_ignoring_case(abs: &str, root: &str) -> Option<String> {
    let parts = |s: &str| {
        s.split(['/', '\\'])
            .filter(|c| !c.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (abs, root) = (parts(abs), parts(root));
    if abs.len() <= root.len() {
        return None;
    }
    let same = |a: &str, b: &str| {
        a.chars()
            .flat_map(char::to_lowercase)
            .eq(b.chars().flat_map(char::to_lowercase))
    };
    if !abs.iter().zip(&root).all(|(a, r)| same(a, r)) {
        return None;
    }
    Some(abs[root.len()..].join("\\"))
}

/// Keep `limit` lines starting at 1-based `line` (both optional), preserving line endings.
fn slice_lines(content: &str, line: Option<u32>, limit: Option<u32>) -> String {
    if line.is_none() && limit.is_none() {
        return content.to_string();
    }
    let skip = line.map_or(0, |l| l.saturating_sub(1) as usize);
    let take = limit.map_or(usize::MAX, |l| l as usize);
    content
        .split_inclusive('\n')
        .skip(skip)
        .take(take)
        .collect()
}

/// What [`WorkspaceKernel::agent_read_marked`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRead {
    /// The lines asked for.
    pub text: String,
    pub rel_path: PathBuf,
    /// The whole file's short hash (see [`crate::activity::short_hash`]).
    pub whole_hash: String,
    pub provenance: crate::NoteProvenance,
}

impl WorkspaceKernel {
    /// The vault root as agents should see it (session `cwd`).
    pub fn agent_vault_root(&self) -> Option<PathBuf> {
        self.vault_root().map(simplify_verbatim)
    }

    /// Map an agent's absolute path to a vault-relative path, enforcing the access policy.
    ///
    /// The returned path is the *resolved* one: symlinks are followed (and must stay inside the
    /// vault and out of hidden folders), and existing components carry their on-disk case and
    /// Unicode form, so `welcome.md` or an NFC/NFD variant of `Café.md` maps to the same open
    /// buffer as the file tree's `Welcome.md` / `Café.md`.
    pub fn agent_rel_path(&self, abs: &Path) -> Result<PathBuf, AgentFsError> {
        self.agent_rel_paths(abs).map(|(_, resolved)| resolved)
    }

    /// [`Self::agent_rel_path`], with the vault path as the agent asked for it (before
    /// symlinks are followed) first: `(as asked, resolved)`.
    pub fn agent_rel_paths(&self, abs: &Path) -> Result<(PathBuf, PathBuf), AgentFsError> {
        let store = self.store.as_ref().ok_or(AgentFsError::NoVault)?;
        let root = store.root_path().ok_or(AgentFsError::NoVault)?;
        if !abs.is_absolute() {
            return Err(AgentFsError::NotAbsolute(abs.to_path_buf()));
        }
        let outside = || AgentFsError::OutsideVault(abs.to_path_buf());
        let simple_root = simplify_verbatim(root);
        let rel = abs
            .strip_prefix(root)
            .or_else(|_| abs.strip_prefix(&simple_root))
            .map(Path::to_path_buf)
            .ok()
            .or_else(|| strip_root_case_insensitive(abs, &simple_root))
            .or_else(|| store.relativize(abs))
            .ok_or_else(outside)?;
        let lexical = normalize_safe_rel_path(&rel).map_err(|_| outside())?;
        if is_hidden_rel(&lexical) {
            return Err(AgentFsError::Hidden(lexical));
        }
        // Symlink-aware confinement, then the same policy on where the path really points.
        let resolved = store.resolve_safe(&lexical).map_err(|_| outside())?;
        let canonical = resolved
            .strip_prefix(root)
            .map(Path::to_path_buf)
            .map_err(|_| outside())?;
        let canonical = normalize_safe_rel_path(&canonical).map_err(|_| outside())?;
        if is_hidden_rel(&canonical) {
            return Err(AgentFsError::Hidden(canonical));
        }
        Ok((lexical, canonical))
    }

    /// The text of vault file `rel` now, for any text file (not only notes): its open buffer,
    /// unsaved edits included, else the file on disk; `None` when there is no such file. The
    /// same reads the agent's own reads and writes make.
    pub fn file_text_now(&self, rel: &Path) -> Result<Option<String>, AgentFsError> {
        if let Some(idx) = self.buffers.position_by_path(rel) {
            return Ok(Some(self.buffers.buffers[idx].content.clone()));
        }
        let store = self.store.as_ref().ok_or(AgentFsError::NoVault)?;
        match store.read_note(rel) {
            Ok((text, _)) => Ok(Some(text)),
            Err(StorageError::NotFound(_)) => Ok(None),
            Err(StorageError::InvalidUtf8(_)) => Err(AgentFsError::NotText(rel.to_path_buf())),
            Err(e) => Err(AgentFsError::Io(e.to_string())),
        }
    }

    /// A cheap stamp of vault file `rel`'s text: it changes whenever the text may have (its
    /// open buffer edited, the file written). Equal stamps mean there is no need to read the
    /// text again.
    pub fn text_stamp(&self, rel: &Path) -> TextStamp {
        let open = self.buffers.position_by_path(rel).map(|idx| {
            let b = &self.buffers.buffers[idx];
            (b.content.len(), b.last_edit_at, b.dirty)
        });
        let modified = self.store.as_ref().and_then(|s| s.modified_time(rel));
        TextStamp { open, modified }
    }

    /// Serve `fs/read_text_file`: the open buffer (with unsaved edits) or the file on disk.
    pub fn agent_read(
        &self,
        abs: &Path,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<String, AgentFsError> {
        self.agent_read_marked(abs, line, limit).map(|r| r.text)
    }

    /// [`Self::agent_read`], with the file's vault path and where its text came from (worked
    /// out from the whole file, before the lines asked for are cut out).
    pub fn agent_read_marked(
        &self,
        abs: &Path,
        line: Option<u32>,
        limit: Option<u32>,
    ) -> Result<AgentRead, AgentFsError> {
        self.check_agent_op(AgentOp::Read)
            .map_err(AgentFsError::Refused)?;
        let rel = self.agent_rel_path(abs)?;
        let content = match self.buffers.position_by_path(&rel) {
            Some(idx) => self.buffers.buffers[idx].content.clone(),
            None => {
                let store = self.store.as_ref().ok_or(AgentFsError::NoVault)?;
                match store.read_note(&rel) {
                    Ok((text, _)) => text,
                    Err(StorageError::NotFound(_)) => return Err(AgentFsError::NotFound(rel)),
                    Err(StorageError::InvalidUtf8(_)) => return Err(AgentFsError::NotText(rel)),
                    Err(e) => return Err(AgentFsError::Io(e.to_string())),
                }
            }
        };
        let provenance = self.note_provenance_of_text(&rel, &content);
        Ok(AgentRead {
            text: slice_lines(&content, line, limit),
            whole_hash: crate::activity::short_hash(&content),
            rel_path: rel,
            provenance,
        })
    }

    /// Serve `fs/write_text_file`. Open notes are edited in their buffer; other files are written
    /// to disk (atomically) and re-indexed. Refused unless the vault's access level allows
    /// writing, and outside the allowed folders when writes are limited to them (see
    /// [`Self::check_agent_write`]). The write goes to the path that was checked.
    pub fn agent_write(&mut self, abs: &Path, content: &str) -> Result<AgentWrite, AgentFsError> {
        self.check_agent_op(AgentOp::Write)
            .map_err(AgentFsError::Refused)?;
        let rel = self.agent_rel_path(abs)?;
        self.check_agent_write(&rel)?;
        self.write_agent_text(rel, content)
    }

    /// Write `content` to vault path `rel` (already confined by [`Self::agent_rel_path`]) as an
    /// agent's edit, to exactly that path, without the access checks: the caller has made them
    /// on this `rel`.
    pub(crate) fn write_agent_text(
        &mut self,
        rel: PathBuf,
        content: &str,
    ) -> Result<AgentWrite, AgentFsError> {
        if let Some(idx) = self.buffers.position_by_path(&rel) {
            if self.buffers.buffers[idx].conflict_on_disk {
                // Neither side would be safe: autosave is paused for this note, and the user's
                // reload/overwrite choice would silently drop one version.
                return Err(AgentFsError::Conflict(rel));
            }
            let before = self.buffers.buffers[idx].content.clone();
            self.replace_buffer_content(idx, content.to_string());
            return Ok(AgentWrite {
                rel_path: rel,
                before: Some(before),
                buffer_index: Some(idx),
            });
        }
        let store = self.store.clone().ok_or(AgentFsError::NoVault)?;
        let before = match store.read_note(&rel) {
            Ok((text, _)) => Some(text),
            Err(StorageError::NotFound(_)) => None,
            Err(StorageError::InvalidUtf8(_)) => return Err(AgentFsError::NotText(rel)),
            Err(e) => return Err(AgentFsError::Io(e.to_string())),
        };
        self.write_disk_note(&rel, content)?;
        Ok(AgentWrite {
            rel_path: rel,
            before,
            buffer_index: None,
        })
    }

    /// Undo an agent change: restore `before`, or move a file the agent created to the Trash.
    ///
    /// `expected` is the content the agent left. The revert is refused when the file no longer
    /// holds exactly that (the user or another tool edited it since), when it was renamed or
    /// deleted, or when its open buffer has an unresolved disk conflict, so a revert can never
    /// silently discard newer work or resurrect a moved file.
    /// Returns the index of the open buffer that was restored, if any.
    pub fn agent_revert(
        &mut self,
        rel: &Path,
        before: Option<&str>,
        expected: &str,
    ) -> Result<Option<usize>, AgentFsError> {
        // `./Note.md` is the open `Note.md`: its buffer, not the file behind its back.
        let rel = &self.canonical_note_path(rel);
        let open = self.buffers.position_by_path(rel);
        let current = match open {
            Some(idx) => {
                let buf = &self.buffers.buffers[idx];
                if buf.conflict_on_disk {
                    return Err(AgentFsError::Conflict(rel.to_path_buf()));
                }
                buf.content.clone()
            }
            None => {
                let store = self.store.as_ref().ok_or(AgentFsError::NoVault)?;
                match store.read_note(rel) {
                    Ok((text, _)) => text,
                    Err(StorageError::NotFound(_)) => {
                        return Err(AgentFsError::Gone(rel.to_path_buf()));
                    }
                    Err(e) => return Err(AgentFsError::Io(e.to_string())),
                }
            }
        };
        if current != expected {
            return Err(AgentFsError::Changed(rel.to_path_buf()));
        }
        match before {
            Some(text) => match open {
                Some(idx) => {
                    self.replace_buffer_content(idx, text.to_string());
                    Ok(Some(idx))
                }
                None => {
                    self.write_disk_note(rel, text)?;
                    Ok(None)
                }
            },
            None => {
                self.trash_entry(rel)
                    .map_err(|e| AgentFsError::Io(e.to_string()))?;
                Ok(None)
            }
        }
    }

    fn write_disk_note(&mut self, rel: &Path, content: &str) -> Result<(), AgentFsError> {
        let store = self.store.clone().ok_or(AgentFsError::NoVault)?;
        let hash = store
            .write_note(rel, content)
            .map_err(|e| AgentFsError::Io(e.to_string()))?;
        self.sync_tracker.record_saved(rel.to_path_buf(), hash);
        if is_markdown_path(rel) {
            self.index.upsert_note(rel.to_path_buf(), content);
        }
        if !self.defer_file_list {
            let _ = self.refresh_file_list();
        }
        Ok(())
    }

    /// Replace an open buffer's text as an edit (dirty → autosaved), re-indexing it and keeping
    /// the cursor on a valid character. Returns `false` if nothing changed.
    pub fn replace_buffer_content(&mut self, idx: usize, content: String) -> bool {
        let Some(buf) = self.buffers.buffers.get(idx) else {
            return false;
        };
        if buf.content == content {
            return false;
        }
        let rel = buf.rel_path.clone();
        self.index.upsert_note(rel.clone(), &content);
        let prepared = self.prepare_markdown(&rel, &content);
        let (words, chars) = word_and_char_count(&content);
        let buf = &mut self.buffers.buffers[idx];
        buf.cursor_byte = snap_char_boundary(&content, buf.cursor_byte);
        buf.selection_anchor = snap_char_boundary(&content, buf.selection_anchor);
        buf.content = content;
        buf.prepared = prepared;
        buf.dirty = true;
        buf.last_edit_at = Some(Instant::now());
        self.events.emit(PluginEvent::NoteChanged {
            rel_path: normalize_slash_path(&rel),
            word_count: words,
            char_count: chars,
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_stripped_by_component_whatever_the_case() {
        let strip = strip_root_ignoring_case;
        assert_eq!(
            strip(r"c:\V\Notes\A.md", r"C:\v").as_deref(),
            Some(r"Notes\A.md")
        );
        assert_eq!(strip("C:/v/A.md", r"C:\v\").as_deref(), Some("A.md"));
        // Characters whose lowercase has another byte length, in the root or after it.
        assert_eq!(
            strip(r"C:\v\İİİİİİ.md", r"c:\V").as_deref(),
            Some("İİİİİİ.md")
        );
        // U+212A KELVIN SIGN lowercases to a one-byte `k`.
        assert_eq!(
            strip("C:\\v\\\u{212A}.md", r"c:\V").as_deref(),
            Some("\u{212A}.md")
        );
        assert_eq!(
            strip("C:\\v\\abc\u{212A}\u{212A}\u{212A}.md", r"c:\V").as_deref(),
            Some("abc\u{212A}\u{212A}\u{212A}.md")
        );
        assert_eq!(strip(r"C:\İ\x.md", r"C:\i̇").as_deref(), Some("x.md"));
        // Not under the root, or the root itself.
        assert_eq!(strip(r"C:\vault2\A.md", r"C:\vault"), None);
        assert_eq!(strip(r"C:\v", r"c:\V"), None);
        assert_eq!(strip(r"D:\v\A.md", r"C:\v"), None);
    }
    use std::fs;
    use tempfile::TempDir;

    fn kernel_with(files: &[(&str, &str)]) -> (TempDir, WorkspaceKernel, PathBuf) {
        let dir = TempDir::new().unwrap();
        for (rel, content) in files {
            let p = dir.path().join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();
        // These tests are about what a write does; the access level has its own tests.
        let vault = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_api_access_for(&vault, doc_storage::config::ApiAccess::ReadWrite);
        let root = k.agent_vault_root().unwrap();
        (dir, k, root)
    }

    #[test]
    fn paths_are_confined_to_visible_vault_files() {
        let (dir, k, root) = kernel_with(&[("Note.md", "x"), (".git/config", "[core]")]);
        assert_eq!(
            k.agent_rel_path(&root.join("Note.md")).unwrap(),
            PathBuf::from("Note.md")
        );
        assert_eq!(
            k.agent_rel_path(&root.join("new/Deep.md")).unwrap(),
            PathBuf::from("new/Deep.md")
        );
        assert!(matches!(
            k.agent_rel_path(Path::new("Note.md")),
            Err(AgentFsError::NotAbsolute(_))
        ));
        assert!(matches!(
            k.agent_rel_path(&root.join("../escape.md")),
            Err(AgentFsError::OutsideVault(_))
        ));
        // An absolute path on every system (`/etc/hosts` isn't one on Windows), beside the vault.
        let outside = root.parent().unwrap().join("outside.md");
        assert!(matches!(
            k.agent_rel_path(&outside),
            Err(AgentFsError::OutsideVault(_))
        ));
        assert!(matches!(
            k.agent_rel_path(&root.join(".git/config")),
            Err(AgentFsError::Hidden(_))
        ));
        #[cfg(unix)]
        {
            let outside = TempDir::new().unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
            assert!(matches!(
                k.agent_rel_path(&root.join("link/x.md")),
                Err(AgentFsError::OutsideVault(_))
            ));
        }
    }

    #[test]
    fn file_text_now_reads_any_text_file_and_says_when_there_is_none() {
        let (dir, k, _root) = kernel_with(&[
            ("Note.md", "note\n"),
            ("data.json", "{}\n"),
            ("notes.txt", "plain\n"),
        ]);
        fs::write(dir.path().join("bin.dat"), [0xff_u8, 0xfe, 0x00]).unwrap();
        // Files the note index doesn't list are read too.
        assert_eq!(
            k.file_text_now(Path::new("data.json")).unwrap().as_deref(),
            Some("{}\n")
        );
        assert_eq!(
            k.file_text_now(Path::new("notes.txt")).unwrap().as_deref(),
            Some("plain\n")
        );
        assert_eq!(k.file_text_now(Path::new("Missing.md")).unwrap(), None);
        assert!(matches!(
            k.file_text_now(Path::new("bin.dat")),
            Err(AgentFsError::NotText(_))
        ));
    }

    #[test]
    fn reads_see_unsaved_buffer_text_and_honour_line_ranges() {
        let (_dir, mut k, root) = kernel_with(&[("Note.md", "one\ntwo\nthree\n")]);
        assert_eq!(
            k.agent_read(&root.join("Note.md"), Some(2), Some(1))
                .unwrap(),
            "two\n"
        );
        k.open_note(Path::new("Note.md")).unwrap();
        k.update_active_content_with("unsaved\ntext".into(), 0, 0, |_| None);
        assert_eq!(
            k.agent_read(&root.join("Note.md"), None, None).unwrap(),
            "unsaved\ntext"
        );
        assert!(matches!(
            k.agent_read(&root.join("Missing.md"), None, None),
            Err(AgentFsError::NotFound(_))
        ));
    }

    #[test]
    fn writes_edit_open_buffers_or_disk_and_revert_cleanly() {
        let (dir, mut k, root) =
            kernel_with(&[("Open.md", "# Open\n"), ("Closed.md", "closed [[Open]]\n")]);
        k.open_note(Path::new("Open.md")).unwrap();

        // Open note → buffer edit, disk untouched until autosave
        let w = k
            .agent_write(&root.join("Open.md"), "# Open\nagent line\n")
            .unwrap();
        assert_eq!(w.buffer_index, Some(0));
        assert_eq!(w.before.as_deref(), Some("# Open\n"));
        let buf = &k.buffers.buffers[0];
        assert!(buf.dirty);
        assert_eq!(buf.content, "# Open\nagent line\n");
        assert_eq!(
            fs::read_to_string(dir.path().join("Open.md")).unwrap(),
            "# Open\n"
        );

        // Closed note → disk write, re-indexed (link removed)
        assert_eq!(k.index.backlink_count(Path::new("Open.md")), 1);
        let w = k
            .agent_write(&root.join("Closed.md"), "no links now\n")
            .unwrap();
        assert_eq!(
            (w.buffer_index, w.before.as_deref()),
            (None, Some("closed [[Open]]\n"))
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("Closed.md")).unwrap(),
            "no links now\n"
        );
        assert_eq!(k.index.backlink_count(Path::new("Open.md")), 0);

        // New file
        let w = k
            .agent_write(&root.join("Ideas/New.md"), "fresh\n")
            .unwrap();
        assert_eq!(w.before, None);
        assert!(k.vault_files.contains(&PathBuf::from("Ideas/New.md")));

        // Revert all three
        assert_eq!(
            k.agent_revert(
                Path::new("Open.md"),
                Some("# Open\n"),
                "# Open\nagent line\n"
            )
            .unwrap(),
            Some(0)
        );
        assert_eq!(k.buffers.buffers[0].content, "# Open\n");
        k.agent_revert(
            Path::new("Closed.md"),
            Some("closed [[Open]]\n"),
            "no links now\n",
        )
        .unwrap();
        assert_eq!(k.index.backlink_count(Path::new("Open.md")), 1);
        assert_eq!(
            fs::read_to_string(dir.path().join("Closed.md")).unwrap(),
            "closed [[Open]]\n"
        );
        assert!(k.agent_write(&root.join(".obsidian/x.md"), "nope").is_err());
    }

    #[test]
    fn verbatim_prefixes_are_simplified() {
        assert_eq!(
            simplify_verbatim(Path::new(r"\\?\C:\Users\me\Vault")),
            PathBuf::from(r"C:\Users\me\Vault")
        );
        assert_eq!(
            simplify_verbatim(Path::new(r"\\?\UNC\server\share\Vault")),
            PathBuf::from(r"\\server\share\Vault")
        );
        assert_eq!(
            simplify_verbatim(Path::new("/Users/me")),
            PathBuf::from("/Users/me")
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_into_hidden_folders_are_refused() {
        let (dir, k, root) = kernel_with(&[("notes/a.md", "a"), (".git/config", "[core]")]);
        std::os::unix::fs::symlink(dir.path().join(".git"), dir.path().join("notes/g")).unwrap();
        std::os::unix::fs::symlink(dir.path().join(".git/config"), dir.path().join("cfg.md"))
            .unwrap();
        for p in ["notes/g/config", "notes/g/hooks/post-checkout", "cfg.md"] {
            assert!(
                matches!(
                    k.agent_rel_path(&root.join(p)),
                    Err(AgentFsError::Hidden(_))
                ),
                "{p} must resolve into .git and be refused"
            );
        }
        // A symlink to a visible note is fine and maps to the real note
        std::os::unix::fs::symlink(dir.path().join("notes/a.md"), dir.path().join("alias.md"))
            .unwrap();
        assert_eq!(
            k.agent_rel_path(&root.join("alias.md")).unwrap(),
            PathBuf::from("notes/a.md")
        );
    }

    #[test]
    fn case_variants_map_to_the_open_buffer_on_case_insensitive_filesystems() {
        let (dir, mut k, root) = kernel_with(&[("Welcome.md", "disk\n")]);
        if !dir.path().join("WELCOME.md").exists() {
            return; // case-sensitive filesystem: different names are different files
        }
        k.open_note(Path::new("Welcome.md")).unwrap();
        k.update_active_content_with("unsaved\n".into(), 0, 0, |_| None);
        assert_eq!(
            k.agent_rel_path(&root.join("welcome.md")).unwrap(),
            PathBuf::from("Welcome.md")
        );
        assert_eq!(
            k.agent_read(&root.join("welcome.md"), None, None).unwrap(),
            "unsaved\n"
        );
        let w = k.agent_write(&root.join("WELCOME.md"), "agent\n").unwrap();
        assert_eq!(
            w.buffer_index,
            Some(0),
            "edit lands in the open tab, not on disk"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("Welcome.md")).unwrap(),
            "disk\n"
        );
        assert!(matches!(
            k.agent_rel_path(&root.join("NODE_MODULES/x.js")),
            Err(AgentFsError::Hidden(_))
        ));
    }

    #[test]
    fn conflicted_buffers_and_diverged_files_are_never_overwritten() {
        let (dir, mut k, root) = kernel_with(&[("Note.md", "v0\n"), ("Other.md", "o0\n")]);
        k.open_note(Path::new("Note.md")).unwrap();
        k.buffers.buffers[0].conflict_on_disk = true;
        assert!(matches!(
            k.agent_write(&root.join("Note.md"), "agent\n"),
            Err(AgentFsError::Conflict(_))
        ));
        assert!(matches!(
            k.agent_revert(Path::new("Note.md"), Some("v0\n"), "v0\n"),
            Err(AgentFsError::Conflict(_))
        ));
        // The same note under another spelling is still the open, conflicted one.
        assert!(matches!(
            k.agent_revert(Path::new("./Note.md"), Some("v0\n"), "v0\n"),
            Err(AgentFsError::Conflict(_))
        ));

        // Agent edits a closed note, then the user edits it too: revert must refuse.
        k.agent_write(&root.join("Other.md"), "o1\n").unwrap();
        fs::write(dir.path().join("Other.md"), "o2 user\n").unwrap();
        assert!(matches!(
            k.agent_revert(Path::new("Other.md"), Some("o0\n"), "o1\n"),
            Err(AgentFsError::Changed(_))
        ));
        assert_eq!(
            fs::read_to_string(dir.path().join("Other.md")).unwrap(),
            "o2 user\n"
        );

        // Renamed away: revert must not resurrect the old path.
        fs::rename(dir.path().join("Other.md"), dir.path().join("Moved.md")).unwrap();
        assert!(matches!(
            k.agent_revert(Path::new("Other.md"), Some("o0\n"), "o2 user\n"),
            Err(AgentFsError::Gone(_))
        ));
        assert!(!dir.path().join("Other.md").exists());
    }
}
