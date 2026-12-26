//! The agent activity log's files: one JSON Lines file per vault, kept in the app's data
//! directory (never in the vault, so writing notes can't change it).
//!
//! Each line is one record; this module only moves lines (the record type and its format
//! are `doc_kernel::activity`). A batch of lines is written to the end of the file in one
//! write; if that fails part way, the file is cut back to where it was, so a retry never
//! duplicates lines. When the file passes [`ROTATE_AT`] bytes it becomes the one older file
//! (`….old.jsonl`, replacing the previous older file) and a new file starts, so a vault's log
//! stays under about twice that size.
//!
//! The files are private: the folder is made (or set) owner-only (`0o700` on Unix) and the
//! files `0o600`. Anything at a log's path that isn't a plain file (a symlink, a folder, on
//! Windows a reparse point) is refused and left alone: the log is never written, rotated,
//! read or deleted through it. Two app processes take an advisory lock (`….lock`) around a
//! rotation and an append, so neither loses the other's lines; where the disk can't lock, the
//! write goes ahead without it.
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

/// A failed append: why, and how many of the batch's lines are in the file all the same
/// (0 unless the file couldn't be cut back after a write that failed part way).
#[derive(Debug)]
pub struct AppendError {
    pub landed: usize,
    pub error: io::Error,
}

impl std::fmt::Display for AppendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl From<io::Error> for AppendError {
    fn from(error: io::Error) -> Self {
        AppendError { landed: 0, error }
    }
}

/// One vault's log files: the current file and the one older file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityFile {
    current: PathBuf,
    older: PathBuf,
    lock: PathBuf,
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
            lock: dir.join(format!("{stem}.lock")),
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

    /// Add `lines` (each one record, without a newline) at the end of the current file, in
    /// one write, rotating it first if it has grown past the limit. A last line left without
    /// its newline (the app stopped mid-write) is ended first, so it can't swallow the next.
    /// On failure the file is cut back to its length before the write where the disk allows
    /// it; [`AppendError::landed`] says how many lines stayed when it doesn't.
    pub fn append(&self, lines: &[String]) -> Result<(), AppendError> {
        if lines.is_empty() {
            return Ok(());
        }
        let dir = self.current.parent().unwrap_or(Path::new("."));
        ensure_private_dir(dir)?;
        let _lock = self.lock();
        let len = plain_file_len(&self.current)?.unwrap_or(0);
        if len >= self.rotate_at {
            plain_file_len(&self.older)?;
            fs::rename(&self.current, &self.older)?;
        }
        let mut file = open_plain(&self.current, true)?;
        let start = file.metadata()?.len();
        let mut buf = Vec::with_capacity(lines.iter().map(|l| l.len() + 1).sum::<usize>() + 1);
        if start > 0 && !ends_with_newline(&mut file, start)? {
            buf.push(b'\n');
        }
        let lead = buf.len();
        for line in lines {
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
        }
        write_batch(&mut file, &buf, lead, |f| f.set_len(start))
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
        matches!(plain_file_len(&self.older), Ok(Some(_)))
    }

    /// Delete both files. Refused, deleting neither, if either path holds something that
    /// isn't a plain file.
    pub fn clear(&self) -> io::Result<()> {
        let _lock = self.lock();
        let present = [
            plain_file_len(&self.current)?.is_some(),
            plain_file_len(&self.older)?.is_some(),
        ];
        for (path, present) in [&self.current, &self.older].into_iter().zip(present) {
            if present {
                match fs::remove_file(path) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// The advisory lock two app processes share around a rotation and an append, if the
    /// lock file can be opened and locked (best effort: without it the write still goes
    /// ahead). Released when dropped.
    fn lock(&self) -> Option<File> {
        let file = open_plain(&self.lock, true).ok()?;
        file.lock().ok()?;
        Some(file)
    }
}

/// Write `buf` (a batch of whole lines, after `lead` bytes that end an earlier cut line) with
/// `sink`. If a write fails part way, `cut_back` returns the file to its length before; if it
/// can't, the lines fully written are counted as landed, so they aren't written again.
fn write_batch<W: Write>(
    sink: &mut W,
    buf: &[u8],
    lead: usize,
    cut_back: impl FnOnce(&mut W) -> io::Result<()>,
) -> Result<(), AppendError> {
    let mut written = 0;
    let result = loop {
        if written == buf.len() {
            break sink.flush();
        }
        match sink.write(&buf[written..]) {
            Ok(0) => break Err(io::Error::from(io::ErrorKind::WriteZero)),
            Ok(n) => written += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => break Err(e),
        }
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            let landed = match cut_back(sink) {
                Ok(()) => 0,
                Err(_) => buf[lead.min(written)..written]
                    .iter()
                    .filter(|b| **b == b'\n')
                    .count(),
            };
            Err(AppendError { landed, error })
        }
    }
}

/// Why something at a log's path is left alone.
fn not_plain(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "{} is not a plain file (a link, a folder…); leaving it alone",
            path.display()
        ),
    )
}

/// Whether `m` (from `symlink_metadata`, or an open file) is a plain file: not a symlink or
/// folder, and on Windows not a reparse point.
fn is_plain(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    m.file_type().is_file()
}

/// The length of the plain file at `path`; `None` if nothing is there; an error if
/// something that isn't a plain file is.
fn plain_file_len(path: &Path) -> io::Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(m) if is_plain(&m) => Ok(Some(m.len())),
        Ok(_) => Err(not_plain(path)),
        Err(e) if is_missing(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Nothing at the path (or a parent of it isn't a folder).
fn is_missing(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Open the plain file at `path` for reading, and with `append` for appending too (made
/// owner-only if it is new). Never follows a symlink at the path: on Unix the open itself
/// refuses one (`O_NOFOLLOW`); on Windows the link itself is opened and then refused.
fn open_plain(path: &Path, append: bool) -> io::Result<File> {
    plain_file_len(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    if append {
        options.append(true).create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(path) {
        Ok(f) => f,
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(not_plain(path)),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !is_plain(&meta) {
        return Err(not_plain(path));
    }
    #[cfg(unix)]
    if append {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(file)
}

/// Make the log folder if it is missing, owner-only; an existing one is set owner-only.
/// Refused if something other than a folder is at its path (a symlink included).
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err(not_plain(dir)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = dir.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
            // Made by another process in the meantime: it must still be a folder.
            if !fs::symlink_metadata(dir)?.file_type().is_dir() {
                return Err(not_plain(dir));
            }
        }
        Err(e) => return Err(e),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::symlink_metadata(dir)?.permissions().mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

fn ends_with_newline(file: &mut File, len: u64) -> io::Result<bool> {
    file.seek(SeekFrom::Start(len - 1))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

/// The file's text, or its last [`MAX_READ`] bytes from the first whole line on. Empty if
/// there is no file; an error if what is there isn't a plain file.
fn read_tail(path: &Path) -> io::Result<String> {
    if plain_file_len(path)?.is_none() {
        return Ok(String::new());
    }
    let mut file = match open_plain(path, false) {
        Ok(f) => f,
        Err(e) if is_missing(&e) => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let len = file.metadata()?.len();
    let bytes = tail_bytes(&mut file, len, MAX_READ)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The bytes of `src` (`len` long) from the first line that starts in its last `max` bytes:
/// all of it when it is no longer. The byte before the cut is read too, so a line that starts
/// right at the cut is kept whole.
fn tail_bytes<R: Read + Seek>(src: &mut R, len: u64, max: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if len <= max {
        src.take(max).read_to_end(&mut bytes)?;
        return Ok(bytes);
    }
    src.seek(SeekFrom::Start(len - max - 1))?;
    src.take(max + 1).read_to_end(&mut bytes)?;
    let start = bytes
        .iter()
        .position(|b| *b == b'\n')
        .map_or(bytes.len(), |i| i + 1);
    bytes.drain(..start);
    Ok(bytes)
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
        let err = log.append(&["{}".into()]).unwrap_err();
        assert_eq!(err.landed, 0);
        // Nothing to read there, and what was in the way is untouched.
        assert_eq!(log.read_current().unwrap(), "");
        assert!(!log.has_older());
        assert_eq!(std::fs::read_to_string(&blocker).unwrap(), "x");
    }

    /// A writer that takes `room` bytes in all (a few at a time), then fails like a full disk.
    struct FullDisk {
        written: Vec<u8>,
        room: usize,
    }

    impl Write for FullDisk {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = buf.len().min(self.room - self.written.len()).min(7);
            if n == 0 {
                return Err(io::Error::other("no space left on device"));
            }
            self.written.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_write_that_fails_part_way_is_cut_back_or_counted() {
        let buf = b"\n{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n";
        // Cut back: nothing of the batch stays, so it can all be written again.
        let mut disk = FullDisk {
            written: b"{\"n\":0".to_vec(),
            room: 25,
        };
        let start = disk.written.len();
        let err = write_batch(&mut disk, buf, 1, |d| {
            d.written.truncate(start);
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.landed, 0);
        assert_eq!(disk.written, b"{\"n\":0");
        // Can't be cut back: the lines that are whole in the file are counted (the leading
        // newline that ended the earlier line isn't one of them).
        let mut disk = FullDisk {
            written: b"{\"n\":0".to_vec(),
            room: 25,
        };
        let err =
            write_batch(&mut disk, buf, 1, |_| Err(io::Error::other("read only"))).unwrap_err();
        // 19 bytes went in: the newline, two whole lines, and the start of the third.
        assert_eq!(
            err.landed,
            2,
            "{:?}",
            String::from_utf8_lossy(&disk.written)
        );
        assert_eq!(err.error.to_string(), "no space left on device");
        // Room for it all: written whole.
        let mut disk = FullDisk {
            written: Vec::new(),
            room: 1000,
        };
        write_batch(&mut disk, buf, 1, |_| unreachable!()).unwrap();
        assert_eq!(disk.written, buf);
    }

    #[test]
    fn a_long_file_is_read_from_its_first_whole_line() {
        let text = b"aaaa\nbbbb\ncccc\n";
        // The cut lands right on the start of a line: that line is kept.
        let mut src = io::Cursor::new(text.to_vec());
        let got = tail_bytes(&mut src, text.len() as u64, 10).unwrap();
        assert_eq!(got, b"bbbb\ncccc\n");
        // The cut lands inside a line: that line is dropped.
        let mut src = io::Cursor::new(text.to_vec());
        let got = tail_bytes(&mut src, text.len() as u64, 8).unwrap();
        assert_eq!(got, b"cccc\n");
        // Short enough: all of it.
        let mut src = io::Cursor::new(text.to_vec());
        let got = tail_bytes(&mut src, text.len() as u64, 100).unwrap();
        assert_eq!(got, text);
    }

    /// Something that isn't a plain file at a log's path (here a symlink to a victim file) is
    /// refused for every use, and the victim never changes.
    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_logs_path_is_refused_and_its_target_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let victim = tmp.path().join("victim.txt");
        std::fs::write(&victim, "precious\n").unwrap();
        let logs = tmp.path().join("logs");
        let log = ActivityFile::for_vault(&logs, Path::new("/v")).with_rotate_at(1);
        std::fs::create_dir_all(&logs).unwrap();
        std::os::unix::fs::symlink(&victim, log.current_path()).unwrap();
        assert!(log.append(&["{}".into()]).is_err());
        assert!(log.read_current().is_err());
        assert!(log.clear().is_err());
        assert!(log.current_path().is_symlink());
        // The older file's path too: a rotation won't replace it.
        std::fs::remove_file(log.current_path()).unwrap();
        log.append(&["{}".into()]).unwrap();
        std::os::unix::fs::symlink(&victim, log.older_path()).unwrap();
        assert!(!log.has_older());
        assert!(log.read_older().is_err());
        assert!(log.append(&["{}".into()]).is_err(), "no rotation onto it");
        assert!(log.clear().is_err());
        assert!(
            log.current_path().exists(),
            "a refused clear deletes nothing"
        );
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious\n");
        // A symlinked folder is refused as well.
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let linked = tmp.path().join("linked");
        std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
        let log = ActivityFile::for_vault(&linked, Path::new("/v"));
        assert!(log.append(&["{}".into()]).is_err());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    /// A folder (or anything else that isn't a plain file) at the log's path is refused on
    /// every system.
    #[test]
    fn a_folder_at_the_logs_path_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let log = ActivityFile::for_vault(tmp.path(), Path::new("/v"));
        std::fs::create_dir_all(log.current_path().join("inside")).unwrap();
        assert!(log.append(&["{}".into()]).is_err());
        assert!(log.read_current().is_err());
        assert!(log.clear().is_err());
        assert!(log.current_path().join("inside").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_and_files_are_its_owners_only() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("data/logs");
        let log = ActivityFile::for_vault(&logs, Path::new("/v"));
        log.append(&["{}".into()]).unwrap();
        assert_eq!(mode(&logs), 0o700);
        assert_eq!(mode(log.current_path()), 0o600);
        // A folder and file left open by an earlier version are made private.
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(log.current_path(), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        log.append(&["{}".into()]).unwrap();
        assert_eq!(mode(&logs), 0o700);
        assert_eq!(mode(log.current_path()), 0o600);
    }
}
