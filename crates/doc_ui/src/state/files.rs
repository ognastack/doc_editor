//! Viewing vault files that aren't notes: images, PDFs, tables, text and code.
//!
//! A file is shown in the main area in place of the editor ([`AppState::main_file`]) or in a
//! window of its own ([`WindowContent::FileViewer`]). Each shown file has a [`FileView`],
//! loaded on a worker thread (parsing a big PDF takes a while) and picked up by
//! [`AppState::poll_files`]. What to show comes from `doc_kernel::files`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use doc_kernel::files::{self, FileKind, FilePreview};
use doc_storage::{FileInfo, is_markdown_path};
use rune::Tx;

use super::AppState;
use crate::windows::{WindowContent, moved_path};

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
    rx: Option<Receiver<Loaded>>,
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
        self.main_file = Some(rel_path.to_path_buf());
        let id = doc_storage::normalize_slash_path(rel_path);
        if self.file_tree.contains(&id) {
            self.file_tree.select(&id);
        }
        self.load_file_view(rel_path);
    }

    /// Go back from a shown file to the editor.
    pub fn close_main_file(&mut self) {
        self.main_file = None;
    }

    /// The file shown in the main area, when one is.
    pub fn main_file_view(&self) -> Option<&FileView> {
        self.main_file.as_ref().and_then(|p| self.file_views.get(p))
    }

    /// Show a vault file in a window of its own (a note opens in a note viewer).
    pub fn open_file_window(&mut self, rel_path: &Path) {
        if is_markdown_path(rel_path) {
            self.open_note_window(rel_path);
            return;
        }
        if !self.file_views.contains_key(rel_path) {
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
        let keep = self.file_views.get(rel_path);
        let (raw, actual_size) = keep.map(|v| (v.raw, v.actual_size)).unwrap_or_default();
        let mut view = FileView {
            rel_path: rel_path.to_path_buf(),
            kind,
            info,
            load: FileLoad::Loading,
            raw,
            actual_size,
            pages: Vec::new(),
            rx: None,
        };
        match self.kernel.read_attachment(rel_path) {
            Err(e) => view.load = FileLoad::Failed(format!("This file couldn't be read: {e}")),
            Ok((kind, bytes, total)) => {
                let render_pages = kind == FileKind::Pdf
                    && rune::PdfPreview::is_supported()
                    && bytes.len() as u64 == total;
                let work = move || {
                    let preview = files::preview(kind, &bytes, total);
                    let pages = if render_pages {
                        render_pdf_pages(bytes)
                    } else {
                        Vec::new()
                    };
                    Loaded { preview, pages }
                };
                match self.waker.clone() {
                    None => {
                        let loaded = work();
                        view.finish(loaded);
                    }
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
                                view.load =
                                    FileLoad::Failed(format!("Could not start reading: {e}"))
                            }
                        }
                    }
                }
            }
        }
        self.file_views.insert(rel_path.to_path_buf(), view);
    }

    /// Pick up finished previews, follow files that went away, and drop views nothing shows.
    /// True when something to draw changed.
    pub fn poll_files(&mut self) -> bool {
        let mut changed = false;
        for view in self.file_views.values_mut() {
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
        // A file deleted outside the app: stop showing it in the main area.
        if self.files_seen_rev != self.kernel.vault_files_rev {
            self.files_seen_rev = self.kernel.vault_files_rev;
            if let Some(main) = &self.main_file
                && !self.kernel.attachment_files.iter().any(|p| p == main)
            {
                self.main_file = None;
                changed = true;
            }
        }
        // Keep views only for what is shown.
        let shown: Vec<PathBuf> = self
            .windows
            .entries()
            .iter()
            .filter_map(|e| match &e.content {
                WindowContent::FileViewer { path } => Some(path.clone()),
                _ => None,
            })
            .chain(self.main_file.clone())
            .collect();
        self.file_views.retain(|p, _| shown.contains(p));
        changed
    }

    /// A note or folder moved or went to the Trash: the main area's file follows.
    pub(crate) fn main_file_follows(&mut self, event: &crate::windows::WindowEvent) {
        let Some(main) = &self.main_file else {
            return;
        };
        match event {
            crate::windows::WindowEvent::Renamed { from, to } => {
                if let Some(moved) = moved_path(main, from, to) {
                    let old = main.clone();
                    if let Some(mut view) = self.file_views.remove(&old) {
                        view.rel_path = moved.clone();
                        self.file_views.insert(moved.clone(), view);
                    }
                    self.main_file = Some(moved);
                }
            }
            crate::windows::WindowEvent::Removed { path } => {
                if main.starts_with(path) {
                    self.main_file = None;
                }
            }
        }
    }

    pub fn toggle_file_raw(&mut self, rel_path: &Path) {
        if let Some(v) = self.file_views.get_mut(rel_path) {
            v.raw = !v.raw;
        }
    }

    pub fn toggle_file_actual_size(&mut self, rel_path: &Path) {
        if let Some(v) = self.file_views.get_mut(rel_path) {
            v.actual_size = !v.actual_size;
        }
    }

    /// Open a vault file in the system's app for it.
    pub fn open_file_externally(&mut self, rel_path: &Path, tx: &mut Tx) {
        let Some(abs) = self.file_abs_path(rel_path) else {
            return;
        };
        if let Err(e) = tx.open_path(&abs) {
            self.set_status(format!("Couldn't open it: {e}"));
        }
    }

    /// Show a vault file selected in the system's file manager.
    pub fn reveal_file(&mut self, rel_path: &Path, tx: &mut Tx) {
        let Some(abs) = self.file_abs_path(rel_path) else {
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

    fn file_abs_path(&self, rel_path: &Path) -> Option<PathBuf> {
        self.kernel.store.as_ref()?.resolve_safe(rel_path).ok()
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

/// A Markdown link to a vault file, relative to the vault (spaces and brackets escaped), as
/// an image for pictures.
pub fn file_link(rel_path: &Path) -> String {
    let path = doc_storage::normalize_slash_path(rel_path);
    let name = rel_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.clone());
    let target: String = path
        .chars()
        .map(|c| match c {
            ' ' => "%20".to_owned(),
            '(' => "%28".to_owned(),
            ')' => "%29".to_owned(),
            '<' => "%3C".to_owned(),
            '>' => "%3E".to_owned(),
            c => c.to_string(),
        })
        .collect();
    let text = name.replace('[', "\\[").replace(']', "\\]");
    if files::classify(rel_path) == FileKind::Image {
        format!("![{text}]({target})")
    } else {
        format!("[{text}]({target})")
    }
}

/// Paths shown by file windows, for tests.
#[cfg(test)]
fn shown_views(s: &AppState) -> std::collections::HashMap<PathBuf, bool> {
    s.file_views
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
            doc_storage::config::AppConfig::default(),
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
        assert!(rt.state.file_tree.get("data/prices.csv").is_some());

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
        assert!(rt.state.main_file.is_none());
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
        assert!(keys(&rt).iter().any(|k| k == "file-text"));
        assert_eq!(
            ready(&mut rt, "img/dot.svg"),
            FileLoad::Ready(FilePreview::Image)
        );
        // Headless runs have no image decoder: the details card says so.
        assert!(
            keys(&rt)
                .iter()
                .any(|k| k == "file-image" || k == "file-details")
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
        assert!(rt.state.main_file.is_none());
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
            rt.state.main_file.as_deref(),
            Some(Path::new("tables/prices.csv"))
        );
        rt.update(|s, _| {
            s.notify_windows(crate::windows::WindowEvent::Removed {
                path: "code/main.rs".into(),
            });
            s.poll_files();
        });
        assert!(
            !rt.state
                .windows
                .entries()
                .iter()
                .any(|e| matches!(e.content, WindowContent::FileViewer { .. })),
            "closed with its file"
        );
        assert!(!shown_views(&rt.state).contains_key(Path::new("code/main.rs")));
    }

    #[test]
    fn links_to_files_paste_into_notes() {
        assert_eq!(
            file_link(Path::new("img/My chart (v2).png")),
            "![My chart (v2).png](img/My%20chart%20%28v2%29.png)"
        );
        assert_eq!(
            file_link(Path::new("papers/[draft].pdf")),
            "[\\[draft\\].pdf](papers/[draft].pdf)"
        );
    }
}
