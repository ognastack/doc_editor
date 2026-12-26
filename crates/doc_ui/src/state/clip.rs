//! Web clipping: "Clip Web Page…" (download a page into a source note), "Paste as Clipping"
//! (the clipboard's HTML or text as an excerpt) and "Cite Source…" (a link to a source note
//! at the cursor). Downloading and saving are in `doc_kernel::clip`; reading the page is in
//! `doc_markdown::clip`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use doc_kernel::{
    ClipFailure, DownloadedClip, SavedClip, SourceEntry, cite_link, clip_address, fuzzy_score,
};
use doc_markdown::{clip_selection, text_to_html};
use rune::{ClipboardContent, TextEdit, Tx};

use super::{AppState, PaletteMode};

/// Key of the dialog's address field.
pub const CLIP_URL_INPUT_KEY: &str = "clip-url";

/// Rows the source picker shows at most.
pub const SOURCE_ROWS: usize = 18;

/// What the clip dialog saves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipMode {
    /// Download the page at the address.
    Page,
    /// Save this HTML (from the clipboard) as an excerpt; the address is optional.
    Selection { html: String },
}

pub type ClipResult = Result<DownloadedClip, ClipFailure>;

/// What downloads and reads a page: [`download_clipping`], or a stand-in in tests.
/// It should stop soon after the flag is set (the dialog closed).
pub type ClipFetch = fn(&str, &AtomicBool) -> ClipResult;

/// Calls the waker when dropped: after the answer is sent, and also if the download panics
/// (the dropped sender then tells [`AppState::poll_clip`] it stopped).
struct WakeOnDrop(rune::Waker);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        (self.0)();
    }
}

pub struct ClipDialog {
    pub mode: ClipMode,
    pub url: TextEdit,
    /// The address being downloaded, while a download runs.
    pub downloading: Option<String>,
    /// Why the last attempt failed.
    pub error: Option<String>,
    /// The download's answer. Dropped with the dialog: a download that finishes after the
    /// dialog closed (or the vault changed) saves nothing.
    rx: Option<Receiver<ClipResult>>,
    /// Set when the dialog goes, so a running download stops instead of finishing unseen.
    cancel: Arc<AtomicBool>,
}

impl Drop for ClipDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl ClipDialog {
    pub fn new(mode: ClipMode, url: &str) -> Self {
        let mut edit = TextEdit::new(url);
        edit.focused = true;
        Self {
            mode,
            url: edit,
            downloading: None,
            error: None,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// `text` if it is a single web address (what a copied link looks like).
fn copied_address(text: &str) -> Option<String> {
    let t = text.trim();
    let lower = t.to_ascii_lowercase();
    let web = lower.starts_with("https://") || lower.starts_with("http://");
    (web && !t.contains(char::is_whitespace)).then(|| t.to_owned())
}

impl AppState {
    /// Open "Clip Web Page…", with the address from the clipboard when it holds one.
    pub fn open_clip_dialog(&mut self, tx: &mut Tx) {
        if !self.has_vault() {
            self.set_status("Open a vault to clip web pages into.");
            return;
        }
        self.close_transient_overlays();
        // One clip at a time: an open dialog (a download running, a pasted selection) is
        // kept, never replaced.
        if let Some(dialog) = &mut self.dialogs.clip {
            dialog.url.focused = true;
            tx.focus(CLIP_URL_INPUT_KEY, false);
            return;
        }
        self.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, ""));
        tx.focus(CLIP_URL_INPUT_KEY, false);
        tx.read_clipboard(|s: &mut AppState, content: &ClipboardContent, _| {
            let Some(address) = copied_address(content.text()) else {
                return;
            };
            if let Some(dialog) = &mut s.dialogs.clip
                && dialog.mode == ClipMode::Page
                && dialog.downloading.is_none()
                && dialog.url.text.trim().is_empty()
            {
                dialog.url = TextEdit::new(&address);
                dialog.url.focused = true;
                dialog.error = None;
                dialog.url.anchor = 0;
                dialog.url.focus = address.len();
            }
        });
    }

    /// "Paste as Clipping": the clipboard's HTML (or its text) becomes an excerpt. A dialog
    /// asks for the page's address (prefilled when the clipboard says where it came from).
    pub fn paste_as_clipping(&mut self, tx: &mut Tx) {
        if !self.has_vault() {
            self.set_status("Open a vault to clip into.");
            return;
        }
        if self.dialogs.clip.is_some() {
            self.set_status("Finish or cancel the clipping that is open first.");
            return;
        }
        self.close_transient_overlays();
        tx.read_clipboard(|s: &mut AppState, content: &ClipboardContent, tx| {
            // The vault may have closed, or another clip begun, while the clipboard was read.
            if !s.has_vault() || s.dialogs.clip.is_some() {
                return;
            }
            let html = match content.html() {
                Some(html) if !html.trim().is_empty() => html.to_owned(),
                _ => text_to_html(content.text()),
            };
            if html.trim().is_empty() {
                s.set_status("The clipboard has no text to clip.");
                return;
            }
            let url = content.url().and_then(copied_address).unwrap_or_default();
            s.open_selection_clip(html, &url);
            tx.focus(CLIP_URL_INPUT_KEY, false);
        });
    }

    /// Show the dialog for saving `html` as an excerpt.
    pub fn open_selection_clip(&mut self, html: String, url: &str) {
        self.dialogs.clip = Some(ClipDialog::new(ClipMode::Selection { html }, url));
    }

    pub fn close_clip_dialog(&mut self) {
        self.dialogs.clip = None;
    }

    /// Clip: download the page (in the background), or save the pasted excerpt.
    pub fn submit_clip_dialog(&mut self) {
        let Some(dialog) = &mut self.dialogs.clip else {
            return;
        };
        if dialog.downloading.is_some() {
            return;
        }
        dialog.error = None;
        let typed = dialog.url.text.trim().to_owned();
        match dialog.mode.clone() {
            ClipMode::Page => {
                let url = match clip_address(&typed) {
                    Ok(url) => url,
                    Err(_) if typed.is_empty() => {
                        dialog.error = Some("Paste the address of a web page.".into());
                        return;
                    }
                    Err(e) => {
                        dialog.error = Some(e.to_string());
                        return;
                    }
                };
                // Clipped before: open that note, nothing to download.
                if let Some(existing) = self.kernel.find_source(&url) {
                    self.clip_saved(SavedClip {
                        path: existing,
                        existed: true,
                    });
                    return;
                }
                self.start_clip_download(url);
            }
            ClipMode::Selection { html } => {
                let url = if typed.is_empty() {
                    None
                } else {
                    match clip_address(&typed) {
                        Ok(url) => Some(url),
                        Err(e) => {
                            dialog.error = Some(e.to_string());
                            return;
                        }
                    }
                };
                let clip = match clip_selection(&html, url.as_deref()) {
                    Ok(clip) => clip,
                    Err(e) => {
                        dialog.error = Some(format!("Not clipped: {e}"));
                        return;
                    }
                };
                let now = self.now();
                match self.kernel.save_excerpt(&clip, url.as_deref(), now) {
                    Ok(saved) => self.clip_saved(saved),
                    Err(e) => self.clip_error(format!("Not saved: {e}")),
                }
            }
        }
    }

    /// Download `url` on a thread; [`Self::poll_clip`] picks up the answer. Without a waker
    /// (tests, snapshots) it runs here.
    fn start_clip_download(&mut self, url: String) {
        let fetch = self.clip_fetch;
        let Some(wake) = self.waker.clone() else {
            let result = fetch(&url, &AtomicBool::new(false));
            if let Some(dialog) = &mut self.dialogs.clip {
                dialog.downloading = Some(url);
            }
            self.finish_clip_download(result);
            return;
        };
        let (send, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(dialog) = &mut self.dialogs.clip {
            dialog.downloading = Some(url.clone());
            dialog.rx = Some(rx);
            // An earlier download still running for this dialog stops.
            let old = std::mem::replace(&mut dialog.cancel, Arc::clone(&cancel));
            old.store(true, Ordering::Relaxed);
        }
        let spawned = thread::Builder::new()
            .name("web-clip".into())
            .spawn(move || {
                let _wake = WakeOnDrop(wake);
                let _ = send.send(fetch(&url, &cancel));
            });
        if let Err(e) = spawned {
            self.clip_error(format!("Could not start the download: {e}"));
        }
    }

    /// Take a finished download, if one is waiting. True when something changed.
    pub fn poll_clip(&mut self) -> bool {
        let Some(rx) = self.dialogs.clip.as_ref().and_then(|d| d.rx.as_ref()) else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Err(ClipFailure::Download(
                doc_web_network_error("the download stopped"),
            )),
        };
        self.finish_clip_download(result);
        true
    }

    /// A download finished: save the page as a source note (or show why it failed).
    pub fn finish_clip_download(&mut self, result: ClipResult) {
        let Some(dialog) = &mut self.dialogs.clip else {
            return;
        };
        dialog.rx = None;
        if dialog.downloading.take().is_none() {
            return;
        }
        match result {
            Ok(page) => {
                let now = self.now();
                match self
                    .kernel
                    .save_clipping(&page.clipping, Some(&page.url), now)
                {
                    Ok(saved) => self.clip_saved(saved),
                    Err(e) => self.clip_error(format!("Not saved: {e}")),
                }
            }
            Err(e) => self.clip_error(format!("Not clipped: {e}")),
        }
    }

    fn clip_error(&mut self, message: String) {
        if let Some(dialog) = &mut self.dialogs.clip {
            dialog.downloading = None;
            dialog.rx = None;
            dialog.error = Some(message);
        }
    }

    /// The clipping is in the vault: close the dialog and open its note.
    fn clip_saved(&mut self, saved: SavedClip) {
        self.dialogs.clip = None;
        if !saved.existed {
            self.rebuild_file_tree();
        }
        self.open_note(&saved.path, None);
        let name = saved.path.display();
        self.set_status(if saved.existed {
            format!("Already clipped: {name}")
        } else {
            format!("Clipped to {name}")
        });
    }

    /// Source notes matching the picker's query, best first.
    pub fn source_picker_items(&self) -> Vec<SourceEntry> {
        let query = self.palette.query.text.trim();
        // Read the vault once while the picker is open, not on every frame and key.
        let sources = self
            .dialogs
            .sources
            .borrow_mut()
            .get_or_insert_with(|| self.kernel.list_sources())
            .clone();
        if query.is_empty() {
            return sources.into_iter().take(SOURCE_ROWS).collect();
        }
        let mut scored: Vec<(i64, SourceEntry)> = sources
            .into_iter()
            .filter_map(|src| {
                let by_title = fuzzy_score(&src.title, query).map(|(s, _)| s);
                let by_url = src
                    .url
                    .as_deref()
                    .and_then(|u| fuzzy_score(u, query))
                    .map(|(s, _)| s - 1);
                by_title.max(by_url).map(|score| (score, src))
            })
            .collect();
        // Stable: equal scores keep newest-first order.
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        scored
            .into_iter()
            .map(|(_, s)| s)
            .take(SOURCE_ROWS)
            .collect()
    }

    /// "Cite Source…": pick a source note; its link goes in at the cursor.
    pub fn open_source_picker(&mut self, tx: &mut Tx) {
        if self.dialogs.clip.is_some() {
            return;
        }
        if self.active_buffer().is_none() {
            self.set_status("Open a note to cite a source in.");
            return;
        }
        self.close_transient_overlays();
        self.dialogs.sources.replace(None);
        self.dialogs.cite_as_footnote = false;
        self.open_palette(PaletteMode::SourcePicker, tx);
    }

    /// "Cite Source as Footnote…": as Cite Source, with the link going in a new footnote.
    pub fn open_source_footnote_picker(&mut self, tx: &mut Tx) {
        self.open_source_picker(tx);
        if self.palette.mode.is_some() {
            self.dialogs.cite_as_footnote = true;
        }
    }

    /// Put a link to `source` at the cursor of the active note.
    pub fn cite_source(&mut self, source: &SourceEntry) {
        self.close_palette();
        if self.active_buffer().is_none() {
            self.set_status("Open a note to cite a source in.");
            return;
        }
        match cite_link(source) {
            Some(link) if std::mem::take(&mut self.dialogs.cite_as_footnote) => {
                self.apply_block_edit(|t, s| {
                    doc_markdown::callout::insert_footnote(t, s, Some(&link))
                });
                self.set_status(format!("Cited {} in a footnote", source.title));
            }
            Some(link) => {
                self.insert_text_in_active(&link);
                // Also seen in Preview, where the inserted link is not on screen.
                self.set_status(format!("Cited {}", source.title));
            }
            None => self.set_status(format!(
                "Can't link to {}: rename it without [ ] | # ^",
                source.path.display()
            )),
        }
    }
}

fn doc_web_network_error(message: &str) -> doc_kernel::clip::FetchError {
    doc_kernel::clip::FetchError::Network(message.to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use chrono::NaiveDate;
    use doc_markdown::Clipping;
    use doc_storage::config::AppConfig;
    use tempfile::TempDir;

    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.clock_override = NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(14, 32, 0);
        s
    }

    fn vault(files: &[(&str, &str)]) -> (TempDir, AppState) {
        let dir = TempDir::new().unwrap();
        for (path, text) in files {
            let full = dir.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        (dir, s)
    }

    fn page(title: &str, url: &str) -> DownloadedClip {
        DownloadedClip {
            url: url.into(),
            clipping: Clipping {
                title: title.into(),
                author: None,
                site: Some("Tech News".into()),
                published: None,
                excerpt: None,
                markdown: "Prices went up.\n".into(),
            },
        }
    }

    fn status(s: &AppState) -> &str {
        s.status_message.as_ref().map(|(m, _)| m.as_str()).unwrap()
    }

    fn downloading(s: &mut AppState, url: &str) {
        let mut dialog = ClipDialog::new(ClipMode::Page, url);
        dialog.downloading = Some(url.into());
        s.dialogs.clip = Some(dialog);
    }

    #[test]
    fn only_a_lone_web_address_is_taken_from_the_clipboard() {
        assert_eq!(
            copied_address("  https://a.example/x \n").as_deref(),
            Some("https://a.example/x")
        );
        assert_eq!(copied_address("see https://a.example"), None);
        assert_eq!(copied_address("ftp://a.example"), None);
        assert_eq!(copied_address(""), None);
    }

    #[test]
    fn a_finished_download_becomes_an_open_source_note() {
        let (dir, mut s) = vault(&[("Home.md", "# Home")]);
        downloading(&mut s, "https://news.example/acme");
        s.finish_clip_download(Ok(page("Acme raises prices", "https://news.example/acme")));
        assert!(s.dialogs.clip.is_none());
        let path = Path::new("Sources/Acme raises prices.md");
        assert_eq!(s.active_buffer().unwrap().rel_path, path);
        let text = std::fs::read_to_string(dir.path().join(path)).unwrap();
        assert!(text.contains("url: 'https://news.example/acme'"));
        assert!(text.contains("Prices went up."));
        assert!(status(&s).starts_with("Clipped to"));

        // Asking for the same page again opens its note without downloading.
        s.open_note(Path::new("Home.md"), None);
        s.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, "news.example/acme/#more"));
        s.submit_clip_dialog();
        assert!(s.dialogs.clip.is_none());
        assert_eq!(s.active_buffer().unwrap().rel_path, path);
        assert!(status(&s).starts_with("Already clipped"));
    }

    #[test]
    fn failures_stay_in_the_dialog() {
        let (_dir, mut s) = vault(&[]);
        s.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, "  "));
        s.submit_clip_dialog();
        let error = s.dialogs.clip.as_ref().unwrap().error.clone().unwrap();
        assert_eq!(error, "Paste the address of a web page.");

        s.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, "mailto:a@b.example"));
        s.submit_clip_dialog();
        assert!(s.dialogs.clip.as_ref().unwrap().error.is_some());

        downloading(&mut s, "https://down.example");
        s.finish_clip_download(Err(ClipFailure::Download(doc_web_network_error(
            "no route",
        ))));
        let dialog = s.dialogs.clip.as_ref().unwrap();
        assert!(dialog.downloading.is_none());
        assert!(dialog.error.as_deref().unwrap().starts_with("Not clipped:"));
    }

    fn fake_page(url: &str, _: &AtomicBool) -> ClipResult {
        Ok(page("Fetched page", url))
    }

    fn slow_page(url: &str, _: &AtomicBool) -> ClipResult {
        std::thread::sleep(std::time::Duration::from_millis(150));
        Ok(page("Slow page", url))
    }

    fn panicking_page(_: &str, _: &AtomicBool) -> ClipResult {
        panic!("the reader crashed")
    }

    /// A waker counting its calls, so the download runs on its thread.
    fn threaded(s: &mut AppState, fetch: ClipFetch) -> Arc<AtomicUsize> {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        s.waker = Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        s.clip_fetch = fetch;
        wakes
    }

    fn poll_until(s: &mut AppState, done: impl Fn(&AppState) -> bool) {
        for _ in 0..200 {
            s.poll_clip();
            if done(s) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the download never finished");
    }

    #[test]
    fn a_download_runs_on_a_thread_and_wakes_the_ui() {
        let (_dir, mut s) = vault(&[]);
        let wakes = threaded(&mut s, fake_page);
        s.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, "news.example/a"));
        s.submit_clip_dialog();
        assert!(s.dialogs.clip.as_ref().unwrap().downloading.is_some());
        // Enter again while it runs does nothing.
        s.submit_clip_dialog();
        poll_until(&mut s, |s| s.dialogs.clip.is_none());
        assert_eq!(
            s.active_buffer().unwrap().rel_path,
            Path::new("Sources/Fetched page.md")
        );
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_crashed_download_is_reported_and_still_wakes() {
        let (_dir, mut s) = vault(&[]);
        let wakes = threaded(&mut s, panicking_page);
        s.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, "news.example/a"));
        s.submit_clip_dialog();
        poll_until(&mut s, |s| {
            s.dialogs
                .clip
                .as_ref()
                .is_some_and(|d| d.downloading.is_none())
        });
        let error = s.dialogs.clip.as_ref().unwrap().error.clone().unwrap();
        assert!(error.contains("the download stopped"), "{error}");
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_download_after_the_dialog_closed_or_the_vault_changed_saves_nothing() {
        let (dir, mut s) = vault(&[]);
        threaded(&mut s, slow_page);
        s.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, "news.example/a"));
        s.submit_clip_dialog();
        s.close_clip_dialog();
        // A new dialog for another page doesn't receive the old answer.
        s.dialogs.clip = Some(ClipDialog::new(ClipMode::Page, "news.example/b"));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!s.poll_clip());
        assert!(s.dialogs.clip.as_ref().unwrap().error.is_none());

        s.submit_clip_dialog();
        let other = TempDir::new().unwrap();
        s.open_vault_path(other.path().to_path_buf());
        assert!(s.dialogs.clip.is_none());
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!s.poll_clip());
        assert!(!dir.path().join("Sources").exists());
        assert!(!other.path().join("Sources").exists());
    }

    #[test]
    fn an_open_clip_is_never_replaced() {
        let (_dir, mut s) = vault(&[]);
        downloading(&mut s, "https://news.example/acme");
        let mut rt = rune::Runtime::new(
            std::mem::replace(&mut s, state()),
            |_, _| rune::el(),
            (800.0, 600.0),
            rune::Env::default(),
        );
        rt.update(|s: &mut AppState, tx| {
            s.paste_as_clipping(tx);
            s.open_clip_dialog(tx);
        });
        let s = rt.state;
        let dialog = s.dialogs.clip.as_ref().unwrap();
        assert_eq!(dialog.mode, ClipMode::Page);
        assert_eq!(
            dialog.downloading.as_deref(),
            Some("https://news.example/acme")
        );
    }

    #[test]
    fn a_pasted_selection_is_saved_as_an_excerpt() {
        let (dir, mut s) = vault(&[]);
        s.open_selection_clip(
            "<h2>Pricing</h2><p>Plans start at <b>$10</b>.</p>".into(),
            "",
        );
        s.submit_clip_dialog();
        assert!(s.dialogs.clip.is_none(), "{:?}", s.status_message);
        let rel = s.active_buffer().unwrap().rel_path.clone();
        assert!(rel.starts_with("Sources"), "{rel:?}");
        let text = std::fs::read_to_string(dir.path().join(&rel)).unwrap();
        assert!(text.contains("clip: 'excerpt'"), "{text}");
        assert!(text.contains("**$10**"), "{text}");
        assert!(!text.contains("url:"));
    }

    #[test]
    fn the_starter_sources_note_lists_clippings_but_is_not_one() {
        let dir = TempDir::new().unwrap();
        let root =
            doc_storage::create_vault(dir.path(), "Work", doc_storage::VaultTemplate::Starter)
                .unwrap();
        let mut s = state();
        s.open_vault_path(root.clone());
        assert!(s.kernel.list_sources().is_empty());
        downloading(&mut s, "https://news.example/acme");
        s.finish_clip_download(Ok(page("Acme raises prices", "https://news.example/acme")));
        let sources = s.kernel.list_sources();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].path, Path::new("Sources/Acme raises prices.md"));
        // Its table lists the clipping (refreshed as the poll loop would).
        s.open_note(Path::new("Sources.md"), None);
        s.refresh_property_tables();
        let idx = s
            .kernel
            .buffers
            .position_by_path(Path::new("Sources.md"))
            .unwrap();
        let md: String = s.kernel.buffers.buffers[idx]
            .prepared
            .segments
            .iter()
            .filter_map(|seg| match seg {
                doc_markdown::PreviewSegment::MarkdownChunk { markdown, .. } => {
                    Some(markdown.as_str())
                }
                _ => None,
            })
            .collect();
        assert!(md.contains("Acme raises prices"), "{md}");
        assert!(md.contains("Tech News"), "{md}");
        assert!(!md.contains("| [Sources]"), "{md}");
    }

    #[test]
    fn cite_source_puts_a_link_at_the_cursor() {
        let (_dir, mut s) = vault(&[
            (
                "Sources/Acme.md",
                "---\ntitle: \"Acme raises prices\"\nclipped: \"2026-12-01\"\ntags: [source]\n---\n",
            ),
            (
                "Sources/Beta.md",
                "---\ntitle: \"Beta launches\"\nclipped: \"2026-12-10\"\ntags: [source]\n---\n",
            ),
            ("Report.md", "Prices: "),
        ]);
        s.open_note(Path::new("Report.md"), None);
        let titles: Vec<String> = s
            .source_picker_items()
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert_eq!(titles, ["Beta launches", "Acme raises prices"]);
        s.palette.query = TextEdit::new("acme");
        let picked = s.source_picker_items().remove(0);
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 8;
        edit.focus = 8;
        s.cite_source(&picked);
        assert_eq!(
            s.active_buffer().unwrap().content,
            "Prices: [[Sources/Acme|Acme raises prices]]"
        );
    }
}
