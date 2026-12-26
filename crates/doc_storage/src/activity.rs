//! The agent activity log's files: one JSON Lines file per vault, kept in the app's data
//! directory (never in the vault, so writing notes can't change it).
//!
//! Each line is one record; this module only moves lines (the record type and its format
//! are `doc_kernel::activity`). Appends are small and go to the end of the file. When the
//! file passes [`ROTATE_AT`] bytes it becomes the one older file (`….old.jsonl`, replacing
//! the previous older file) and a new file starts, so a vault's log stays under about twice
//! that size.
//!
//! Honest limits: this is an activity record, not a tamper-proof audit. Any program running
//! as the user (an agent with shell access included) can edit or delete these files, and only
//! actions that go through the editor are recorded.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use directories::ProjectDirs;

/// Size in bytes past which the current file is rotated before the next append.
pub const ROTATE_AT: u64 = 1_000_000;

/// The most bytes read from one file (its end). A file grown past this by something other
/// than the editor is read from its last lines only.
pub const MAX_READ: u64 = 4 * 1_000_000;

/// The folder the logs go in: `agent-activity` in the app's local data directory (beside
/// the config directory: `~/.local/share/doceditor` on Linux, `Application Support` on
/// macOS, `AppData\Local` on Windows).
pub fn default_activity_dir() -> Option<PathBuf> {
    ProjectDirs::from("com", "doceditor", "DocEditor")
        .map(|dirs| dirs.data_local_dir().join("agent-activity"))
}

/// One vault's log files: the current file and the one older file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityFile {
    current: PathBuf,
    older: PathBuf,
    rotate_at: u64,
}

impl ActivityFile {
    /// The log of the vault at `vault_root`, in `dir`. Files are named after the vault's
    /// folder and a hash of its whole path (the key the vault's settings use), so two vaults
    /// with the same folder name keep separate logs, and so do two paths that differ only in
    /// case (on disks that ignore case, too).
    pub fn for_vault(dir: &Path, vault_root: &Path) -> ActivityFile {
        let key = vault_root.to_string_lossy();
        let hash = blake3::hash(key.as_bytes()).to_hex();
        let name: String = vault_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .take(40)
            .collect();
        let stem = format!("{}-{}", name.trim_matches('-'), &hash[..16]);
        let stem = stem.trim_start_matches('-');
        ActivityFile {
            current: dir.join(format!("{stem}.jsonl")),
            older: dir.join(format!("{stem}.old.jsonl")),
            rotate_at: ROTATE_AT,
        }
    }

    /// The same files, rotated past `bytes` instead of [`ROTATE_AT`] (for tests).
    pub fn with_rotate_at(mut self, bytes: u64) -> ActivityFile {
        self.rotate_at = bytes.max(1);
        self
    }

    pub fn current_path(&self) -> &Path {
        &self.current
    }

    pub fn older_path(&self) -> &Path {
        &self.older
    }

    /// Add `lines` (each one record, without a newline) at the end of the current file,
    /// rotating it first if it has grown past the limit. A last line left without its
    /// newline (the app stopped mid-write) is ended first, so it can't swallow the next.
    pub fn append(&self, lines: &[String]) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        if let Some(dir) = self.current.parent() {
            fs::create_dir_all(dir)?;
        }
        let len = fs::metadata(&self.current).map(|m| m.len()).unwrap_or(0);
        let len = if len >= self.rotate_at {
            fs::rename(&self.current, &self.older)?;
            0
        } else {
            len
        };
        let mut out = String::new();
        if len > 0 && !ends_with_newline(&self.current)? {
            out.push('\n');
        }
        for line in lines {
            out.push_str(line);
            out.push('\n');
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.current)?;
        file.write_all(out.as_bytes())?;
        file.flush()
    }

    /// The current file's text (empty if there is none yet). Bytes that aren't UTF-8 are
    /// replaced; a line they spoil won't parse, and is skipped by the reader.
    pub fn read_current(&self) -> io::Result<String> {
        read_tail(&self.current)
    }

    /// The older (rotated) file's text, empty if there is none.
    pub fn read_older(&self) -> io::Result<String> {
        read_tail(&self.older)
    }

    /// Whether there is an older file to load.
    pub fn has_older(&self) -> bool {
        self.older.is_file()
    }

    /// Delete both files.
    pub fn clear(&self) -> io::Result<()> {
        for path in [&self.current, &self.older] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

fn ends_with_newline(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

/// The file's text, or its last [`MAX_READ`] bytes from the first whole line on.
fn read_tail(path: &Path) -> io::Result<String> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let len = file.metadata()?.len();
    let cut = len > MAX_READ;
    if cut {
        file.seek(SeekFrom::Start(len - MAX_READ))?;
    }
    let mut bytes = Vec::new();
    file.take(MAX_READ).read_to_end(&mut bytes)?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if cut {
        // The first line was cut in two.
        let start = text.find('\n').map_or(text.len(), |i| i + 1);
        text.drain(..start);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn each_vault_has_its_own_file_outside_it() {
        let dir = Path::new("/data/agent-activity");
        let a = ActivityFile::for_vault(dir, Path::new("/home/me/My Notes"));
        let b = ActivityFile::for_vault(dir, Path::new("/home/me/work/My Notes"));
        let c = ActivityFile::for_vault(dir, Path::new("/home/me/my notes"));
        assert_ne!(a.current_path(), b.current_path());
        // Paths that differ only in case get names that differ by more than case, so a disk
        // that ignores case still keeps them apart.
        let lower = |f: &ActivityFile| f.current_path().to_string_lossy().to_lowercase();
        assert_ne!(lower(&a), lower(&c));
        assert!(a.current_path().starts_with(dir));
        let name = a.current_path().file_name().unwrap().to_string_lossy();
        assert!(
            name.starts_with("my-notes-") && name.ends_with(".jsonl"),
            "{name}"
        );
        assert!(a.older_path().to_string_lossy().ends_with(".old.jsonl"));
    }

    #[test]
    fn appends_rotate_past_the_limit_keeping_one_older_file() {
        let tmp = tempfile::tempdir().unwrap();
        let log =
            ActivityFile::for_vault(&tmp.path().join("logs"), Path::new("/v")).with_rotate_at(40);
        assert_eq!(log.read_current().unwrap(), "");
        assert!(!log.has_older());
        log.append(&["{\"n\":1}".into(), "{\"n\":2}".into()])
            .unwrap();
        log.append(&["{\"n\":3}".into(), "{\"n\":4}".into(), "{\"n\":5}".into()])
            .unwrap();
        // 40 bytes passed: the next append starts a new file.
        log.append(&["{\"n\":6}".into()]).unwrap();
        assert!(log.has_older());
        assert_eq!(lines(&log.read_current().unwrap()), vec!["{\"n\":6}"]);
        assert_eq!(lines(&log.read_older().unwrap()).len(), 5);
        for n in 7..=12 {
            log.append(&[format!("{{\"n\":{n}}}")]).unwrap();
        }
        // Only one older file is kept: the first five lines are gone.
        let older = log.read_older().unwrap();
        assert!(!older.contains("\"n\":1}"), "{older}");
        assert!(older.contains("\"n\":6}"), "{older}");

        log.clear().unwrap();
        assert!(!log.has_older());
        assert_eq!(log.read_current().unwrap(), "");
        log.clear().unwrap();
    }

    #[test]
    fn a_line_cut_short_does_not_swallow_the_next() {
        let tmp = tempfile::tempdir().unwrap();
        let log = ActivityFile::for_vault(tmp.path(), Path::new("/v"));
        log.append(&["{\"n\":1}".into()]).unwrap();
        // The app stopped mid-write.
        let mut f = OpenOptions::new()
            .append(true)
            .open(log.current_path())
            .unwrap();
        f.write_all(b"{\"n\":2, \"cut").unwrap();
        drop(f);
        log.append(&["{\"n\":3}".into()]).unwrap();
        assert_eq!(
            lines(&log.read_current().unwrap()),
            vec!["{\"n\":1}", "{\"n\":2, \"cut", "{\"n\":3}"]
        );
    }

    #[test]
    fn a_failed_append_is_an_error_not_a_panic() {
        let tmp = tempfile::tempdir().unwrap();
        // The log's folder can't be made: a file is in the way.
        let blocker = tmp.path().join("blocked");
        std::fs::write(&blocker, "x").unwrap();
        let log = ActivityFile::for_vault(&blocker.join("logs"), Path::new("/v"));
        assert!(log.append(&["{}".into()]).is_err());
        assert_eq!(log.read_current().unwrap_or_default(), "");
    }
}
