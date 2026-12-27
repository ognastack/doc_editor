//! Where theme files live, reading them, and watching them for changes.
//!
//! - The user's themes: `<config_dir>/themes/*.toml`.
//! - Style snippets: `<config_dir>/styles/*.toml`, small overrides switched on one by one.
//! - A vault's own theme: `<vault>/.doc-editor/theme.toml`, used only when the user allows it.
//!
//! Only the text is read here; `doc_theme` makes sense of it.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

/// A theme file is never larger than this; a bigger one is not read.
pub const MAX_THEME_FILE_BYTES: u64 = 1024 * 1024;

/// The user's themes folder.
pub fn themes_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("themes")
}

/// The user's style snippets folder.
pub fn styles_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("styles")
}

/// The theme a vault may carry.
pub fn vault_theme_path(vault_root: &Path) -> PathBuf {
    vault_root.join(".doc-editor").join("theme.toml")
}

/// A theme file found in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeFile {
    pub path: PathBuf,
    /// The file name without `.toml`: the theme's id in its folder.
    pub stem: String,
    /// Its text, or why it couldn't be read.
    pub text: Result<String, String>,
}

/// Reads one theme file: UTF-8 text no larger than [`MAX_THEME_FILE_BYTES`].
pub fn read_theme_file(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len > MAX_THEME_FILE_BYTES {
        return Err(format!(
            "it is {} KB; theme files are at most {} KB",
            len / 1024,
            MAX_THEME_FILE_BYTES / 1024
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_THEME_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| "it isn't UTF-8 text".to_owned())
}

/// Every `*.toml` file directly in `dir`, by name; none when the folder doesn't exist.
/// Hidden files (editor backups, `.#name.toml`) are skipped.
pub fn list_theme_files(dir: &Path) -> Vec<ThemeFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<ThemeFile> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_theme_file_name(p) && p.is_file())
        .map(|path| ThemeFile {
            stem: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            text: read_theme_file(&path),
            path,
        })
        .collect();
    files.sort_by(|a, b| a.stem.cmp(&b.stem));
    files
}

fn is_theme_file_name(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    !name.starts_with('.')
        && p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
}

/// A vault's own theme, if it has one.
pub fn read_vault_theme(vault_root: &Path) -> Option<ThemeFile> {
    let path = vault_theme_path(vault_root);
    path.is_file().then(|| ThemeFile {
        stem: "theme".into(),
        text: read_theme_file(&path),
        path,
    })
}

/// A file name in `dir` for a new theme called `name`: lower case, words joined with `-`,
/// and a number added if that file exists.
pub fn new_theme_path(dir: &Path, name: &str) -> PathBuf {
    let mut slug: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "theme" } else { slug };
    (1..)
        .map(|n| {
            if n == 1 {
                dir.join(format!("{slug}.toml"))
            } else {
                dir.join(format!("{slug}-{n}.toml"))
            }
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(format!("{slug}.toml")))
}

/// Writes a new theme or snippet file, making its folder; never over an existing file.
pub fn create_theme_file(path: &Path, text: &str) -> crate::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    Ok(())
}

/// How long theme files must be quiet before a change is reported: an editor's save is often
/// several writes.
pub const THEME_DEBOUNCE: Duration = Duration::from_millis(150);

/// Watches the theme folders and a vault's theme, and says when any changed.
pub struct ThemeWatcher {
    _watcher: RecommendedWatcher,
    rx: Receiver<()>,
}

impl ThemeWatcher {
    /// Watches `dirs` (each folder's own files) for theme files changing; `wake` is called
    /// once per settled batch of changes. Folders that don't exist are skipped.
    pub fn start(
        dirs: &[PathBuf],
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> crate::Result<Self> {
        let (raw_tx, raw_rx) = mpsc::channel::<()>();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res
                && (event.need_rescan() || event.paths.iter().any(|p| is_theme_file_name(p)))
            {
                let _ = raw_tx.send(());
            }
        })?;
        for dir in dirs {
            if dir.is_dir() {
                watcher.watch(dir, RecursiveMode::NonRecursive)?;
            }
        }
        let (out_tx, out_rx) = mpsc::channel();
        thread::Builder::new()
            .name("theme-watcher-debounce".into())
            .spawn(move || debounce(raw_rx, out_tx, THEME_DEBOUNCE, wake))?;
        Ok(Self {
            _watcher: watcher,
            rx: out_rx,
        })
    }

    /// Whether theme files changed since the last call.
    pub fn take_changed(&self) -> bool {
        let mut changed = false;
        while self.rx.try_recv().is_ok() {
            changed = true;
        }
        changed
    }
}

/// Passes on one `()` per burst of events on `raw`: after `quiet` with no new event. Ends when
/// `raw` closes (the watcher was dropped).
fn debounce(
    raw: Receiver<()>,
    out: Sender<()>,
    quiet: Duration,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    // A burst is reported at the latest this long after it began, even if it never settles.
    let max = quiet * 8;
    while raw.recv().is_ok() {
        let began = Instant::now();
        loop {
            let left = max.saturating_sub(began.elapsed());
            if left.is_zero() {
                break;
            }
            match raw.recv_timeout(quiet.min(left)) {
                Ok(()) => continue,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        if out.send(()).is_err() {
            return;
        }
        if let Some(wake) = &wake {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn lists_toml_files_by_name() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("b.toml"), "name = \"B\"").unwrap();
        fs::write(dir.path().join("a.TOML"), "name = \"A\"").unwrap();
        fs::write(dir.path().join("notes.txt"), "x").unwrap();
        fs::write(dir.path().join(".#a.toml"), "x").unwrap();
        fs::create_dir(dir.path().join("dir.toml")).unwrap();
        let files = list_theme_files(dir.path());
        let stems: Vec<&str> = files.iter().map(|f| f.stem.as_str()).collect();
        assert_eq!(stems, ["a", "b"]);
        assert_eq!(files[1].text.as_deref(), Ok("name = \"B\""));
        assert!(list_theme_files(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn a_file_that_cant_be_read_says_why() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("bad.toml"), [0xff, 0xfe, 0x00]).unwrap();
        let big = vec![b'#'; (MAX_THEME_FILE_BYTES + 10) as usize];
        fs::write(dir.path().join("big.toml"), big).unwrap();
        let files = list_theme_files(dir.path());
        assert!(files[0].text.as_ref().unwrap_err().contains("UTF-8"));
        assert!(files[1].text.as_ref().unwrap_err().contains("at most"));
    }

    #[test]
    fn reads_a_vaults_theme() {
        let vault = tempfile::tempdir().unwrap();
        assert!(read_vault_theme(vault.path()).is_none());
        let path = vault_theme_path(vault.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "name = \"Work\"").unwrap();
        let f = read_vault_theme(vault.path()).unwrap();
        assert_eq!(f.text.as_deref(), Ok("name = \"Work\""));
    }

    #[test]
    fn new_theme_files_never_replace_one() {
        let dir = tempfile::tempdir().unwrap();
        let themes = themes_dir(dir.path());
        let first = new_theme_path(&themes, "My Classic!");
        assert_eq!(first, themes.join("my-classic.toml"));
        create_theme_file(&first, "x").unwrap();
        let second = new_theme_path(&themes, "My Classic!");
        assert_eq!(second, themes.join("my-classic-2.toml"));
        assert!(create_theme_file(&first, "y").is_err());
        assert_eq!(fs::read_to_string(&first).unwrap(), "x");
        assert_eq!(new_theme_path(&themes, "  "), themes.join("theme.toml"));
    }

    #[test]
    fn a_burst_of_events_is_one_change() {
        let (raw_tx, raw_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        });
        // A long quiet period, so the burst below is one however slow the machine is.
        let t =
            thread::spawn(move || debounce(raw_rx, out_tx, Duration::from_millis(400), Some(wake)));
        for _ in 0..20 {
            raw_tx.send(()).unwrap();
        }
        assert_eq!(out_rx.recv_timeout(Duration::from_secs(10)), Ok(()));
        drop(raw_tx);
        t.join().unwrap();
        assert!(out_rx.try_recv().is_err(), "one change for the burst");
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_watcher_sees_a_theme_file_change() {
        let dir = tempfile::tempdir().unwrap();
        let dir_path = fs::canonicalize(dir.path()).unwrap();
        let watcher = ThemeWatcher::start(&[dir_path.clone()], None).unwrap();
        // Give the platform's watcher a moment to start, then change a file now and then
        // until it is seen: no timing is assumed beyond "within a while".
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = false;
        let mut n = 0;
        while Instant::now() < deadline && !seen {
            fs::write(dir_path.join("t.toml"), format!("name = \"{n}\"")).unwrap();
            n += 1;
            let wait = Instant::now() + Duration::from_secs(2);
            while Instant::now() < wait && !seen {
                thread::sleep(Duration::from_millis(50));
                seen = watcher.take_changed();
            }
        }
        assert!(seen, "a change to a theme file is reported");
    }
}
