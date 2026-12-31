//! Viewing vault files that aren't notes: images, PDFs, tables, text and code.
//!
//! A file is shown in the main area in place of the editor (`s.files.main`) or in a
//! window of its own ([`WindowContent::FileViewer`]). Each shown file has a [`FileView`],
//! loaded on a worker thread (parsing a big PDF takes a while) and picked up by
//! [`AppState::poll_files`]. What to show comes from `doc_kernel::files`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use doc_kernel::files::{self, FileKind, FilePreview};
use doc_storage::{FileInfo, is_markdown_path};
use rune::Tx;

use doc_kernel::WorkspaceKernel;

use super::AppState;
use crate::windows::{WindowContent, moved_path};

/// Reads a PDF's text (each page's). The app runs the parser in a helper process it can
/// kill ([`doc_kernel::files::extract_pdf_text`] in-process is only for tests).
pub type PdfTextReader = fn(&[u8]) -> Result<Vec<String>, String>;

/// Preview workers running at most; more files opened meanwhile wait their turn.
const MAX_WORKERS: usize = 2;

/// PDF pages rendered as pictures (where the system can), at most, and how big.
pub const MAX_PDF_PAGE_IMAGES: usize = 12;
const PDF_PAGE_EDGE_PX: u32 = 1100;

/// How far a file's preview has got.
#[derive(Debug, Clone, PartialEq)]
pub enum FileLoad {
    Loading,
    Ready(FilePreview),
    /// The file couldn't be read at all (gone, not allowed).
    Failed(String),
}

/// One shown file.
pub struct FileView {
    pub rel_path: PathBuf,
    pub kind: FileKind,
    pub info: Option<FileInfo>,
    pub load: FileLoad,
    /// Show a table or PDF as plain text instead (the Raw / Text toggle).
    pub raw: bool,
    /// Show an image at its own size rather than fitted.
    pub actual_size: bool,
    /// Rendered PDF pages, where the system can render them.
    pub pages: Vec<rune::Pixels>,
    /// Bumped on each read, so the image cache reads an edited picture again.
    pub version: u64,
    rx: Option<Receiver<Loaded>>,
    /// Waiting for a worker to be free.
    queued: bool,
}

/// What the worker sends back.
struct Loaded {
    preview: FilePreview,
    pages: Vec<rune::PageImage>,
}

/// Calls the waker when dropped: after the answer is sent, and also if parsing panics.
struct WakeOnDrop(Option<rune::Waker>);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        if let Some(wake) = &self.0 {
            wake();
        }
    }
}

impl FileView {
    pub fn title(&self) -> String {
        self.rel_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.rel_path.display().to_string())
    }

    /// The table or PDF has another way to be shown (Raw / Text).
    pub fn has_raw_toggle(&self) -> bool {
        matches!(
            self.load,
            FileLoad::Ready(FilePreview::Table { .. }) | FileLoad::Ready(FilePreview::Pdf { .. })
        ) && (self.kind != FileKind::Pdf || !self.pages.is_empty())
    }
}

impl AppState {
    /// Show a vault file: a note opens in the editor; anything else is shown in the main
    /// area in place of the editor (read afresh, in case it changed).
    pub fn open_file(&mut self, rel_path: &Path) {
        if is_markdown_path(rel_path) {
            self.open_note(rel_path, None);
            return;
        }
        self.files.main = Some(rel_path.to_path_buf());
        let id = doc_storage::normalize_slash_path(rel_path);
        if self.tree.model.contains(&id) {
            self.tree.model.select(&id);
        }
        self.load_file_view(rel_path);
    }

    /// Go back from a shown file to the editor.
    pub fn close_main_file(&mut self) {
        self.files.main = None;
        if let Some(id) = self.active_buffer().map(|b| b.id.clone())
            && self.tree.model.contains(&id)
        {
            self.tree.model.select(&id);
        }
    }

    /// The file shown in the main area, when one is.
    pub fn main_file_view(&self) -> Option<&FileView> {
        self.files
            .main
            .as_ref()
            .and_then(|p| self.files.views.get(p))
    }

    /// Show a vault file in a window of its own (a note opens in a note viewer).
    pub fn open_file_window(&mut self, rel_path: &Path) {
        if is_markdown_path(rel_path) {
            self.open_note_window(rel_path);
            return;
        }
        if !self.files.views.contains_key(rel_path) {
            self.load_file_view(rel_path);
        }
        self.open_window(WindowContent::FileViewer {
            path: rel_path.to_path_buf(),
        });
    }

    /// Read `rel_path` again and parse it on a worker thread (here, without a waker: tests
    /// and snapshots).
    pub fn load_file_view(&mut self, rel_path: &Path) {
        let kind = files::classify(rel_path);
        let info = self
            .kernel
            .store
            .as_ref()
            .and_then(|s| s.file_info(rel_path));
        let keep = self.files.views.get(rel_path);
        let (raw, actual_size) = keep.map(|v| (v.raw, v.actual_size)).unwrap_or_default();
        self.files.view_version += 1;
        let view = FileView {
            rel_path: rel_path.to_path_buf(),
            kind,
            info,
            load: FileLoad::Loading,
            raw,
            actual_size,
            pages: Vec::new(),
            version: self.files.view_version,
            rx: None,
            queued: true,
        };
        self.files.views.insert(rel_path.to_path_buf(), view);
        self.start_file_workers();
    }

    /// Start reading queued files while fewer than [`MAX_WORKERS`] are busy.
    fn start_file_workers(&mut self) {
        let Some(store) = self.kernel.store.clone() else {
            for view in self.files.views.values_mut().filter(|v| v.queued) {
                view.queued = false;
                view.load = FileLoad::Failed("No vault is open.".into());
            }
            return;
        };
        let pdf_text = self.files.pdf_text;
        loop {
            let busy = self.files.views.values().filter(|v| v.rx.is_some()).count();
            if self.waker.is_some() && busy >= MAX_WORKERS {
                return;
            }
            let Some(view) = self.files.views.values_mut().find(|v| v.queued) else {
                return;
            };
            view.queued = false;
            let rel = view.rel_path.clone();
            let store = Arc::clone(&store);
            // Reading and parsing both happen off the UI thread: a slow disk or a big file
            // never holds up drawing.
            let work = move || match WorkspaceKernel::read_attachment_from(store.as_ref(), &rel) {
                Err(e) => Loaded {
                    preview: FilePreview::Details {
                        reason: Some(format!("This file couldn't be read: {e}")),
                    },
                    pages: Vec::new(),
                },
                Ok((kind, bytes, total)) => {
                    let render_pages = kind == FileKind::Pdf
                        && rune::PdfPreview::is_supported()
                        && bytes.len() as u64 == total;
                    let preview = files::preview_with(kind, &bytes, total, pdf_text);
                    let pages = if render_pages && matches!(preview, FilePreview::Pdf { .. }) {
                        render_pdf_pages(bytes)
                    } else {
                        Vec::new()
                    };
                    Loaded { preview, pages }
                }
            };
            match self.waker.clone() {
                None => view.finish(work()),
                Some(wake) => {
                    let (send, rx) = mpsc::channel();
                    let spawned =
                        thread::Builder::new()
                            .name("file-preview".into())
                            .spawn(move || {
                                let _wake = WakeOnDrop(Some(wake));
                                let _ = send.send(work());
                            });
                    match spawned {
                        Ok(_) => view.rx = Some(rx),
                        Err(e) => {
                            view.load = FileLoad::Failed(format!("Could not start reading: {e}"))
                        }
                    }
                }
            }
        }
    }

    /// Files changed on disk: shown ones are read again.
    pub(crate) fn reload_changed_files(&mut self, changed: &[PathBuf]) {
        if changed.iter().any(|p| self.files.views.contains_key(p)) {
            // A picture edited on disk is decoded again.
            self.preview.retained_images.borrow_mut().clear_files();
        }
        for rel in changed {
            if self.files.views.contains_key(rel) {
                self.load_file_view(rel);
            }
        }
    }

    /// Pick up finished previews, and close the main area's file if it went away. True when
    /// something to draw changed.
    pub fn poll_files(&mut self) -> bool {
        let mut changed = false;
        for view in self.files.views.values_mut() {
            let Some(rx) = &view.rx else {
                continue;
            };
            match rx.try_recv() {
                Ok(loaded) => {
                    view.finish(loaded);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    view.rx = None;
                    view.load = FileLoad::Ready(FilePreview::Details {
                        reason: Some("This file couldn't be read: it may be damaged.".into()),
                    });
                    changed = true;
                }
            }
        }
        // A file deleted (or renamed) outside the app: stop showing it, here and in windows.
        if self.files.seen_rev != self.kernel.vault_files_rev {
            self.files.seen_rev = self.kernel.vault_files_rev;
            let gone = |p: &PathBuf| !self.kernel.attachment_files.contains(p);
            if self.files.main.as_ref().is_some_and(gone) {
                self.close_main_file();
                changed = true;
            }
            // File windows close through `sync_window_kinds`, like other file windows.
        }
        changed
    }

    /// The file kind's window sync: read the file of a window that has no view yet (restored
    /// with the session, or renamed), drop views nothing shows, and watch what is shown.
    /// Returns whether anything shown changed.
    pub(crate) fn sync_file_views(&mut self) -> bool {
        let mut changed = false;
        // A file window without a view (restored with the session, or renamed): read it.
        let missing: Vec<PathBuf> = self
            .shown_file_windows()
            .into_iter()
            .filter(|p| !self.files.views.contains_key(p))
            .collect();
        for path in missing {
            self.load_file_view(&path);
            changed = true;
        }
        // Keep views only for what is shown.
        let shown: Vec<PathBuf> = self
            .shown_file_windows()
            .into_iter()
            .chain(self.files.main.clone())
            .collect();
        let before = self.files.views.len();
        self.files.views.retain(|p, _| shown.contains(p));
        let mut paths: Vec<PathBuf> = self.files.views.keys().cloned().collect();
        paths.sort();
        if paths != self.files.watched {
            self.kernel.watch_file_contents(&paths);
            self.files.watched = paths;
        }
        if self.files.views.len() != before || self.files.views.values().any(|v| v.queued) {
            // A worker may have been freed (a dropped view's result goes nowhere).
            self.start_file_workers();
        }
        changed
    }

    /// The files shown in file windows.
    fn shown_file_windows(&self) -> Vec<PathBuf> {
        self.windows
            .registry
            .entries()
            .iter()
            .filter_map(|e| match &e.content {
                WindowContent::FileViewer { path } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    /// A note or folder moved or went to the Trash: shown files follow (their windows
    /// follow on their own).
    pub(crate) fn main_file_follows(&mut self, event: &crate::windows::WindowEvent) {
        match event {
            crate::windows::WindowEvent::Renamed { from, to } => {
                let moved: Vec<(PathBuf, PathBuf)> = self
                    .files
                    .views
                    .keys()
                    .filter_map(|p| moved_path(p, from, to).map(|m| (p.clone(), m)))
                    .collect();
                for (old, new) in moved {
                    if let Some(mut view) = self.files.views.remove(&old) {
                        view.rel_path = new.clone();
                        self.files.views.insert(new, view);
                    }
                }
                if let Some(main) = &self.files.main
                    && let Some(m) = moved_path(main, from, to)
                {
                    self.files.main = Some(m);
                }
            }
            crate::windows::WindowEvent::Removed { path } => {
                if self
                    .files
                    .main
                    .as_ref()
                    .is_some_and(|m| m.starts_with(path))
                {
                    self.files.main = None;
                }
            }
        }
    }

    pub fn toggle_file_raw(&mut self, rel_path: &Path) {
        if let Some(v) = self.files.views.get_mut(rel_path) {
            v.raw = !v.raw;
        }
    }

    pub fn toggle_file_actual_size(&mut self, rel_path: &Path) {
        if let Some(v) = self.files.views.get_mut(rel_path) {
            v.actual_size = !v.actual_size;
        }
    }

    /// Open a vault file in the system's app for it. A file that would run as a program
    /// (a script, an app, a shortcut: a vault may come from anyone) is shown in its folder
    /// instead, so it runs only if the user starts it there.
    pub fn open_file_externally(&mut self, rel_path: &Path, tx: &mut Tx) {
        let Some(abs) = self.file_abs_path(rel_path) else {
            self.refuse_hidden_file(rel_path);
            return;
        };
        if runs_as_program(&abs) {
            let name = rel_path.file_name().unwrap_or(rel_path.as_os_str());
            match tx.reveal_path(&abs) {
                Ok(()) => self.set_status(format!(
                    "“{}” can run as a program, so it's shown in its folder instead of opened",
                    name.to_string_lossy()
                )),
                Err(e) => self.set_status(format!("Couldn't show it: {e}")),
            }
            return;
        }
        if let Err(e) = tx.open_path(&abs) {
            self.set_status(format!("Couldn't open it: {e}"));
        }
    }

    /// Show a vault file selected in the system's file manager.
    pub fn reveal_file(&mut self, rel_path: &Path, tx: &mut Tx) {
        let Some(abs) = self.file_abs_path(rel_path) else {
            self.refuse_hidden_file(rel_path);
            return;
        };
        if let Err(e) = tx.reveal_path(&abs) {
            self.set_status(format!("Couldn't show it: {e}"));
        }
    }

    /// Copy a Markdown link to the file, to paste into a note (an image link for pictures).
    pub fn copy_file_link(&mut self, rel_path: &Path, tx: &mut Tx) {
        let link = file_link(rel_path);
        tx.copy(link);
        self.set_status("Link copied: paste it into a note");
    }

    /// Says why a file wasn't handed to the system: it's gone, or in a hidden folder.
    fn refuse_hidden_file(&mut self, rel_path: &Path) {
        let name = rel_path.file_name().unwrap_or(rel_path.as_os_str());
        self.set_status(format!(
            "“{}” isn't a file the vault shows (it may be gone or in a hidden folder)",
            name.to_string_lossy()
        ));
    }

    /// Where vault file `rel_path` is, if it's one the file tree shows (never one in a hidden
    /// folder such as `.git`).
    fn file_abs_path(&self, rel_path: &Path) -> Option<PathBuf> {
        self.kernel.visible_file(rel_path)
    }
}

impl FileView {
    fn finish(&mut self, loaded: Loaded) {
        self.rx = None;
        self.load = FileLoad::Ready(loaded.preview);
        self.pages = loaded
            .pages
            .into_iter()
            .map(|p| rune::Pixels::from_rgba(p.width, p.height, p.rgba))
            .collect();
    }
}

/// The first pages of a PDF as pictures, where the system renders PDFs (macOS); none
/// elsewhere or when it fails.
fn render_pdf_pages(bytes: Vec<u8>) -> Vec<rune::PageImage> {
    let Ok(doc) = rune::PdfPreview::open(bytes.into()) else {
        return Vec::new();
    };
    (0..doc.page_count().min(MAX_PDF_PAGE_IMAGES))
        .map_while(|i| doc.rasterize(i, PDF_PAGE_EDGE_PX).ok())
        .collect()
}

/// A Markdown link to a vault file, relative to the vault, as an image for pictures. The
/// address is written as-is in `<…>`, which keeps spaces and brackets without encoding.
pub fn file_link(rel_path: &Path) -> String {
    let path = doc_storage::normalize_slash_path(rel_path);
    let name = rel_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.clone());
    let text: String = name
        .chars()
        .flat_map(|c| match c {
            '[' | ']' | '\\' | '*' | '_' | '`' => vec!['\\', c],
            c => vec![c],
        })
        .collect();
    let target = if path.contains(['<', '>', '\n']) {
        // `<…>` can't hold these: encode them instead.
        path.replace('<', "%3C")
            .replace('>', "%3E")
            .replace('\n', "")
    } else {
        path
    };
    let bang = if files::classify(rel_path) == FileKind::Image {
        "!"
    } else {
        ""
    };
    format!("{bang}[{text}](<{target}>)")
}

/// Paths shown by file windows, for tests.
/// Vault files that aren't notes, shown in the main area or in file windows.
pub struct FilesState {
    /// The vault file shown in the main area in place of the editor (not a note).
    pub main: Option<PathBuf>,
    /// Every shown file's preview: the main area's and each file window's.
    pub views: HashMap<PathBuf, FileView>,
    /// `vault_files_rev` when the shown files were last checked against the vault.
    pub seen_rev: u64,
    /// Counts file reads, so each read gets a fresh image (see `FileView::version`).
    pub view_version: u64,
    /// The shown files the watcher was last told about.
    pub watched: Vec<PathBuf>,
    /// How a PDF's text is read: the app sets a helper process (see `PdfTextReader`).
    pub pdf_text: PdfTextReader,
}

impl Default for FilesState {
    fn default() -> Self {
        Self {
            main: None,
            views: HashMap::new(),
            seen_rev: 0,
            view_version: 0,
            watched: Vec::new(),
            pdf_text: doc_kernel::files::extract_pdf_text,
        }
    }
}

/// Whether opening `path` in its default app would run it as a program: scripts, apps,
/// installers and shortcuts by their extension (on any system, as vaults travel), and on
/// Unix a file with no extension marked executable. The executable bit isn't asked of
/// files with an extension: FAT, exFAT, NTFS and SMB mounts and many git checkouts mark
/// every file so, and a PDF there should still open.
fn runs_as_program(path: &Path) -> bool {
    const RUNNABLE: &[&str] = &[
        // macOS
        "app",
        "command",
        "tool",
        "terminal",
        "workflow",
        "action",
        "scpt",
        "scptd",
        "applescript",
        "pkg",
        "mpkg",
        "webloc",
        "inetloc",
        "fileloc",
        "prefpane",
        "saver",
        // Windows
        "exe",
        "com",
        "bat",
        "cmd",
        "ps1",
        "psm1",
        "psd1",
        "vbs",
        "vbe",
        "js",
        "jse",
        "wsf",
        "wsh",
        "msi",
        "msp",
        "mst",
        "scr",
        "lnk",
        "pif",
        "cpl",
        "hta",
        "reg",
        "url",
        "inf",
        "scf",
        "appref-ms",
        "application",
        "gadget",
        "msc",
        "jnlp",
        "library-ms",
        "settingcontent-ms",
        "chm",
        "iso",
        "img",
        "vhd",
        "vhdx",
        "xll",
        "appx",
        "msix",
        "appinstaller",
        "diagcab",
        "sct",
        "wsc",
        "website",
        // Linux and anywhere
        "sh",
        "bash",
        "zsh",
        "fish",
        "csh",
        "ksh",
        "desktop",
        "run",
        "bin",
        "appimage",
        "jar",
        "py",
        "pyw",
        "pyz",
        "pl",
        "rb",
    ];
    let Some(ext) = path.extension() else {
        return marked_executable(path);
    };
    ext.to_str()
        .is_some_and(|e| RUNNABLE.iter().any(|r| r.eq_ignore_ascii_case(e)))
}

/// Whether `path` is marked executable (Unix; never elsewhere).
fn marked_executable(path: &Path) -> bool {
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    };
    #[cfg(not(unix))]
    let executable = false;
    executable
}

#[cfg(test)]
fn shown_views(s: &AppState) -> std::collections::HashMap<PathBuf, bool> {
    s.files
        .views
        .iter()
        .map(|(p, v)| (p.clone(), v.rx.is_some()))
        .collect()
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;

    fn app() -> (tempfile::TempDir, Runtime<AppState>) {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        write("Note.md", b"# Note\nSee data.");
        write(
            "data/prices.csv",
            b"item,price\napple,1.20\n\"pear, green\",0.90\n",
        );
        write("code/main.rs", b"fn main() {\n    println!(\"hi\");\n}\n");
        write("img/dot.svg", br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="red"/></svg>"#);
        write("talk.mp4", b"\0\0\0 ftypisom");
        write("notes.unknown", b"plain words after all");
        let mut s = AppState::with_config(
            crate::state::classic_config(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Note.md"), None);
        let rt = Runtime::new(
            s,
            crate::views::shell::app_view,
            (1200.0, 800.0),
            Env::default(),
        );
        (dir, rt)
    }

    fn keys(rt: &Runtime<AppState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.key).collect()
    }

    #[test]
    fn the_tree_lists_every_file_and_a_click_shows_it_instead_of_the_editor() {
        let (_dir, mut rt) = app();
        rt.frame(0.0);
        let tree: Vec<String> = rt
            .state
            .kernel
            .attachment_files
            .iter()
            .map(|p| doc_storage::normalize_slash_path(p))
            .collect();
        assert_eq!(
            tree,
            [
                "code/main.rs",
                "data/prices.csv",
                "img/dot.svg",
                "notes.unknown",
                "talk.mp4"
            ]
        );
        assert!(rt.state.tree.model.get("data/prices.csv").is_some());

        rt.update(|s, _| s.open_file(Path::new("data/prices.csv")));
        rt.frame(0.1);
        let view = rt.state.main_file_view().unwrap();
        match &view.load {
            FileLoad::Ready(FilePreview::Table { table, .. }) => {
                assert_eq!(table.rows[2], ["pear, green", "0.90"]);
            }
            other => panic!("{other:?}"),
        }
        let k = keys(&rt);
        assert!(k.iter().any(|k| k == "file-view"), "shown");
        assert!(
            !k.iter()
                .any(|k| k == "note-toolbar" || k == "center-panes-host")
                || rt
                    .elements()
                    .into_iter()
                    .filter(|e| e.key.as_deref() == Some("file-view"))
                    .any(|e| e.rect[1] < 60.0),
            "in place of the editor"
        );

        // Opening a note goes back to the editor.
        rt.update(|s, _| {
            s.open_note(Path::new("Note.md"), None);
        });
        rt.frame(0.2);
        rt.frame(3.0);
        assert!(rt.state.files.main.is_none());
        assert!(!keys(&rt).iter().any(|k| k == "file-view"));
    }

    #[test]
    fn each_kind_gets_its_viewer() {
        let (_dir, mut rt) = app();
        let ready = |rt: &mut Runtime<AppState>, path: &str| {
            rt.update(|s, _| s.open_file(Path::new(path)));
            rt.frame(1.0);
            rt.state.main_file_view().unwrap().load.clone()
        };
        assert!(matches!(
            ready(&mut rt, "code/main.rs"),
            FileLoad::Ready(FilePreview::Text {
                language: Some("rust"),
                ..
            })
        ));
        assert!(keys(&rt).iter().any(|k| k.starts_with("file-text")));
        assert_eq!(
            ready(&mut rt, "img/dot.svg"),
            FileLoad::Ready(FilePreview::Image)
        );
        // Headless runs have no image decoder: the details card says so.
        assert!(
            keys(&rt)
                .iter()
                .any(|k| k.starts_with("file-image") || k == "file-details")
        );
        assert_eq!(
            ready(&mut rt, "talk.mp4"),
            FileLoad::Ready(FilePreview::Details { reason: None })
        );
        assert!(keys(&rt).iter().any(|k| k == "file-details"));
        assert!(matches!(
            ready(&mut rt, "notes.unknown"),
            FileLoad::Ready(FilePreview::Text { language: None, .. })
        ));
        // A note path opens the note.
        rt.update(|s, _| s.open_file(Path::new("Note.md")));
        assert!(rt.state.files.main.is_none());
    }

    #[test]
    fn a_file_window_follows_renames_and_closes_with_the_trash() {
        let (_dir, mut rt) = app();
        rt.update(|s, _| {
            s.open_file(Path::new("data/prices.csv"));
            s.open_file_window(Path::new("code/main.rs"));
        });
        rt.update(|s, _| {
            s.poll_files();
            s.sync_window_kinds();
        });
        let shown = shown_views(&rt.state);
        assert!(shown.contains_key(Path::new("code/main.rs")));
        assert!(shown.contains_key(Path::new("data/prices.csv")));

        rt.update(|s, _| {
            s.notify_windows(crate::windows::WindowEvent::Renamed {
                from: "data".into(),
                to: "tables".into(),
            })
        });
        assert_eq!(
            rt.state.files.main.as_deref(),
            Some(Path::new("tables/prices.csv"))
        );
        rt.update(|s, _| {
            s.notify_windows(crate::windows::WindowEvent::Removed {
                path: "code/main.rs".into(),
            });
            s.poll_files();
            s.sync_window_kinds();
        });
        assert!(
            !rt.state
                .windows
                .registry
                .entries()
                .iter()
                .any(|e| matches!(e.content, WindowContent::FileViewer { .. })),
            "closed with its file"
        );
        assert!(!shown_views(&rt.state).contains_key(Path::new("code/main.rs")));
    }

    #[test]
    fn a_window_keeps_its_file_through_a_rename_and_closes_when_it_is_deleted_outside() {
        let (dir, mut rt) = app();
        rt.update(|s, _| s.open_file_window(Path::new("code/main.rs")));
        // Renamed as the app does it: on disk, then the windows told.
        std::fs::rename(dir.path().join("code"), dir.path().join("src")).unwrap();
        rt.update(|s, _| {
            s.kernel.refresh_file_list().unwrap();
            s.notify_windows(crate::windows::WindowEvent::Renamed {
                from: "code".into(),
                to: "src".into(),
            });
            s.poll_files();
            s.sync_window_kinds();
        });
        let view = rt.state.files.views.get(Path::new("src/main.rs"));
        assert!(
            view.is_some_and(|v| v.rel_path == Path::new("src/main.rs")),
            "the window's file moved with it"
        );

        // Deleted outside the app: its window closes.
        std::fs::remove_file(dir.path().join("src/main.rs")).unwrap();
        rt.update(|s, _| {
            s.kernel.refresh_file_list().unwrap();
            s.poll_files();
            s.sync_window_kinds();
        });
        assert!(
            !rt.state
                .windows
                .registry
                .entries()
                .iter()
                .any(|e| matches!(e.content, WindowContent::FileViewer { .. }))
        );
    }

    #[test]
    fn closing_with_a_file_shown_closes_the_file_not_the_note() {
        let (_dir, mut rt) = app();
        rt.update(|s, _| s.open_file(Path::new("data/prices.csv")));
        rt.update(|s, tx| s.execute_command(doc_kernel::core_commands::CLOSE_ACTIVE_TAB, tx));
        assert!(rt.state.files.main.is_none());
        assert_eq!(
            rt.state.kernel.buffers.buffers.len(),
            1,
            "the note stays open"
        );

        // Find goes back to the editor.
        rt.update(|s, _| s.open_file(Path::new("data/prices.csv")));
        rt.update(|s, tx| s.execute_command(doc_kernel::core_commands::OPEN_FIND, tx));
        assert!(rt.state.files.main.is_none());
    }

    #[test]
    fn a_link_to_a_vault_file_shows_it_and_latin1_tables_read() {
        let (dir, mut rt) = app();
        std::fs::write(
            dir.path().join("data/old.csv"),
            b"name,city\nJos\xe9,M\xe1laga\n",
        )
        .unwrap();
        rt.update(|s, tx| {
            s.kernel.refresh_file_list().unwrap();
            s.open_external_link("<data/old.csv>".trim_matches(['<', '>']), tx);
        });
        assert_eq!(
            rt.state.files.main.as_deref(),
            Some(Path::new("data/old.csv"))
        );
        match &rt.state.main_file_view().unwrap().load {
            FileLoad::Ready(FilePreview::Table { table, .. }) => {
                assert_eq!(table.rows[1], ["Jos\u{e9}", "M\u{e1}laga"]);
            }
            other => panic!("{other:?}"),
        }
        // Encoded addresses from other tools work too.
        rt.update(|s, tx| {
            s.close_main_file();
            s.open_external_link("code/main%2Ers", tx);
        });
        assert_eq!(
            rt.state.files.main.as_deref(),
            Some(Path::new("code/main.rs"))
        );
    }

    /// Clicking a Markdown link opens the note the link index says it goes to: beside the
    /// open note first, then from the vault's top.
    #[test]
    fn a_markdown_link_opens_the_note_the_index_resolves() {
        let (dir, mut rt) = app();
        for (name, text) in [
            ("Notes/A.md", "# A\n"),
            ("Notes/Other.md", "# beside\n"),
            ("Other.md", "# top\n"),
            ("Deep/Far Note.md", "# Far\n\n## Part\n"),
        ] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        rt.update(|s, _| {
            s.kernel.open_local_vault(dir.path(), None).unwrap();
            s.open_note(Path::new("Notes/A.md"), None);
        });
        for (url, want) in [
            ("Other.md", "Notes/Other.md"),
            ("../Other.md", "Other.md"),
            ("/Other.md", "Other.md"),
            ("../deep/far%20note.md#Part", "Deep/Far Note.md"),
            ("Deep/Far%20Note.md", "Deep/Far Note.md"),
        ] {
            rt.update(|s, tx| {
                s.open_note(Path::new("Notes/A.md"), None);
                s.open_external_link(url, tx);
            });
            let open = rt.state.active_buffer().unwrap().rel_path.clone();
            assert_eq!(open, Path::new(want), "{url}");
            let (path, _) = doc_markdown::note_links::note_destination(url).unwrap();
            assert_eq!(
                rt.state
                    .kernel
                    .index
                    .resolve_markdown_link(Path::new("Notes/A.md"), &path)
                    .as_deref(),
                Some(Path::new(want)),
                "{url}: the index agrees"
            );
        }
        // A note that isn't there: the message says where it would be.
        rt.update(|s, tx| {
            s.open_note(Path::new("Notes/A.md"), None);
            s.open_external_link("Missing%20One.md#Part", tx);
        });
        assert_eq!(
            rt.state.status_message.as_ref().map(|(m, _)| m.as_str()),
            Some("No note at Notes/Missing One.md")
        );
    }

    /// A relative Markdown link inside an embed card opens the note the index says: counted
    /// from the embedded note's folder, not the note the card is shown in.
    #[test]
    fn a_markdown_link_in_an_embed_opens_from_the_embedded_notes_folder() {
        let (dir, mut rt) = app();
        for (name, text) in [
            ("Home.md", "![[Src]]\n"),
            ("Folder/Src.md", "[o](Other.md)\n"),
            ("Folder/Other.md", "# beside\n"),
            ("Other.md", "# top\n"),
        ] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        rt.update(|s, _| {
            s.kernel.open_local_vault(dir.path(), None).unwrap();
            s.open_note(Path::new("Home.md"), None);
        });
        let raw = std::fs::read_to_string(dir.path().join("Home.md")).unwrap();
        let doc = rt.state.kernel.prepare_markdown(Path::new("Home.md"), &raw);
        let url = doc
            .segments
            .iter()
            .find_map(|seg| match seg {
                doc_markdown::PreviewSegment::Embed(e) => e.body.iter().find_map(|b| match b {
                    doc_markdown::PreviewSegment::MarkdownChunk { markdown, .. } => markdown
                        .split_once("](")
                        .and_then(|(_, r)| r.split_once(')'))
                        .map(|(u, _)| u.to_owned()),
                    _ => None,
                }),
                _ => None,
            })
            .expect("the card's link");
        rt.update(|s, tx| s.handle_preview_link(&url, tx));
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Folder/Other.md"),
            "{url}"
        );
        assert_eq!(
            rt.state
                .kernel
                .index
                .resolve_markdown_link(Path::new("Folder/Src.md"), "Other.md")
                .as_deref(),
            Some(Path::new("Folder/Other.md")),
            "the index agrees"
        );
    }

    /// Cmd/Ctrl+click on a Markdown note link opens the note in a window of its own, as it
    /// does for a `[[link]]`; the main tab stays.
    #[test]
    fn a_markdown_link_opens_a_note_window_with_the_primary_modifier() {
        let (dir, mut rt) = app();
        for (name, text) in [("Notes/A.md", "# A\n"), ("Notes/Other.md", "# Other\n")] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        rt.update(|s, tx| {
            s.kernel.open_local_vault(dir.path(), None).unwrap();
            s.open_note(Path::new("Notes/A.md"), None);
            s.follow_link_from("Other.md#Other", Some(Path::new("Notes/A.md")), true, tx);
        });
        assert_eq!(
            rt.state.active_buffer().unwrap().rel_path,
            Path::new("Notes/A.md"),
            "the main tab stays"
        );
        let shown: Vec<_> = rt
            .state
            .windows
            .registry
            .entries()
            .iter()
            .filter_map(|e| match &e.content {
                crate::windows::WindowContent::NoteViewer { note } => Some(note.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(shown, vec![PathBuf::from("Notes/Other.md")]);
    }

    #[test]
    fn links_to_files_paste_into_notes() {
        assert_eq!(
            file_link(Path::new("img/My chart (v2).png")),
            "![My chart (v2).png](<img/My chart (v2).png>)"
        );
        assert_eq!(
            file_link(Path::new("papers/[draft].pdf")),
            "[\\[draft\\].pdf](<papers/[draft].pdf>)"
        );
    }

    #[test]
    fn programs_in_the_vault_are_shown_in_their_folder_not_run() {
        let (dir, mut rt) = app();
        for name in [
            "install.command",
            "setup.sh",
            "Run.EXE",
            "report.pdf",
            "notes.CHM",
            "disk.iso",
            "run.py",
            "app.js",
            ".git/hook.png",
        ] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let tool = dir.path().join("tool");
            std::fs::write(&tool, b"#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            // As on FAT/NTFS/SMB mounts, where every file is marked executable.
            for name in ["scan.pdf", "photo.png"] {
                let path = dir.path().join(name);
                std::fs::write(&path, b"x").unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        rt.state.rebuild_file_tree();
        let root = rt.state.kernel.vault_root().unwrap().to_path_buf();
        let mut cases = vec![
            ("install.command", rune::PathAction::Reveal),
            ("setup.sh", rune::PathAction::Reveal),
            ("Run.EXE", rune::PathAction::Reveal),
            ("report.pdf", rune::PathAction::Open),
            ("notes.CHM", rune::PathAction::Reveal),
            ("disk.iso", rune::PathAction::Reveal),
            ("run.py", rune::PathAction::Reveal),
            ("app.js", rune::PathAction::Reveal),
        ];
        if cfg!(unix) {
            cases.push(("tool", rune::PathAction::Reveal));
            cases.push(("scan.pdf", rune::PathAction::Open));
            cases.push(("photo.png", rune::PathAction::Open));
        }
        for (name, action) in cases {
            rt.state.open_file(Path::new(name));
            rt.frame(0.0);
            rt.click("file-open-external");
            rt.frame(0.0);
            let asked = rt.take_path_requests();
            assert_eq!(asked.len(), 1, "{name}");
            assert_eq!(asked[0].action, action, "{name}");
            assert_eq!(asked[0].path, root.join(name), "{name}");
        }
        // A file in a hidden folder is never handed to the system, and the user is told.
        assert_eq!(rt.state.file_abs_path(Path::new(".git/hook.png")), None);
        for reveal in [false, true] {
            rt.state.status_message = None;
            rt.update(|s, tx| {
                if reveal {
                    s.reveal_file(Path::new(".git/hook.png"), tx);
                } else {
                    s.open_file_externally(Path::new(".git/hook.png"), tx);
                }
            });
            assert!(rt.take_path_requests().is_empty());
            let status = rt.state.status_message.clone().map(|(m, _)| m);
            assert!(
                status.as_deref().is_some_and(|m| m.contains("hook.png")),
                "{status:?}"
            );
        }
        assert_eq!(
            rt.state.file_abs_path(Path::new("report.pdf")),
            Some(root.join("report.pdf"))
        );
    }
}
