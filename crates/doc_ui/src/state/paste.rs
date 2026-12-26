//! Smart paste into a note's editor: a URL over selected text makes a link, formatted HTML
//! (from a browser, Word, Google Docs) becomes Markdown, and a picture is saved into the vault
//! and linked. Anything else is the editor's own plain paste. The rules are
//! `doc_markdown::paste`; saving the picture is the kernel's.

use std::path::PathBuf;

use doc_markdown::editor_ops::{EditResult, Selection};
use doc_markdown::paste::{
    Paste, html_paste, image_markdown, in_code, link_paste, place_block, single_url,
};
use rune::{ClipboardContent, Tx};

use super::AppState;

impl AppState {
    /// The note being edited: an editor window's (within `in_window_editor`) or the active tab's.
    fn editing_note_path(&self) -> Option<PathBuf> {
        match &self.windows.editing {
            Some(key) => self.windows.editors.get(key).map(|w| w.note.clone()),
            None => self.active_buffer().map(|b| b.rel_path.clone()),
        }
    }

    /// A paste into a note's editor. Returns `true` when handled here, `false` to let the
    /// editor paste the text as it is.
    pub fn smart_paste(&mut self, content: &ClipboardContent) -> bool {
        let Some(edit) = self.active_edit() else {
            return false;
        };
        let (start, end) = (edit.anchor.min(edit.focus), edit.anchor.max(edit.focus));
        let (start, end) = (start.min(edit.text.len()), end.min(edit.text.len()));
        if !edit.text.is_char_boundary(start) || !edit.text.is_char_boundary(end) {
            return false;
        }
        let selected = &edit.text[start..end];
        // In code, a paste is the copied text as it is.
        if in_code(&edit.text, start, end) {
            return false;
        }

        // 1. A picture: a screenshot, or an image copied from a page (which may bring its
        // address as text, but no words). Copied text with pictures in it is 3.
        if let Some(image) = content.image()
            && content.html().is_none_or(|h| !html_has_text(h))
            && (content.text().trim().is_empty() || single_url(content.text()).is_some())
        {
            return self.paste_image(image.png());
        }

        // 2. A web address over selected text.
        if let Some(p) = link_paste(selected, content.text()) {
            self.replace_selection_with(p);
            return true;
        }

        // 3. Formatted text.
        if let Some(html) = content.html() {
            let url = content.url();
            if let Some(md) = html_paste(html, content.text(), url) {
                let (before, after) = (&edit.text[..start], &edit.text[end..]);
                let p = place_block(&md, before, after);
                self.replace_selection_with(p);
                return true;
            }
        }
        false
    }

    /// Save a pasted picture into the vault and link it at the cursor.
    fn paste_image(&mut self, png: &[u8]) -> bool {
        if self.editing_note_path().is_none() {
            self.set_status("Open a note to paste a picture into.");
            return true;
        }
        match self.kernel.save_pasted_image(png) {
            Ok(rel) => {
                // From the vault's top, so the link keeps working when the note moves.
                let link = image_markdown(&rel.to_string_lossy().replace('\\', "/"));
                let cursor = link.len();
                self.replace_selection_with(Paste { text: link, cursor });
                self.set_status(format!("Saved the picture as {}", rel.display()));
            }
            Err(e) => self.set_status(e),
        }
        true
    }

    /// "Paste as Plain Text": the clipboard's text, exactly as copied.
    pub fn paste_plain_text(&mut self, tx: &mut Tx) {
        if self.active_edit().is_none() {
            return;
        }
        let window = self.windows.editing.clone();
        // The clipboard answers later: the paste goes to the note it was asked in, or nowhere.
        let note = self.editing_note_path();
        tx.read_clipboard(move |s: &mut AppState, content: &ClipboardContent, _| {
            let text = content.text().replace("\r\n", "\n").replace('\r', "\n");
            if text.is_empty() {
                return;
            }
            let still_there = match &window {
                Some(key) => s.in_window_editor(key, |s| s.editing_note_path()) == note,
                None => s.editing_note_path() == note,
            };
            if !still_there {
                s.set_status("The note changed before the clipboard answered: nothing pasted.");
                return;
            }
            let run = |s: &mut AppState| {
                let cursor = text.len();
                s.replace_selection_with(Paste { text, cursor });
            };
            match window {
                Some(key) => s.in_window_editor(&key, run),
                None => run(s),
            }
        });
    }

    /// Put `p.text` in place of the editor's selection, as one undo step.
    fn replace_selection_with(&mut self, p: Paste) {
        self.apply_block_edit(|text: &str, sel: Selection| {
            let sel = sel.normalized(text);
            let mut out = String::with_capacity(text.len() + p.text.len());
            out.push_str(&text[..sel.start]);
            out.push_str(&p.text);
            out.push_str(&text[sel.end..]);
            let at = sel.start + p.cursor;
            EditResult {
                text: out,
                selection: Selection { start: at, end: at },
            }
        });
    }
}

/// Whether copied HTML holds words besides its pictures (a web page's selection, not just an
/// image copied from it).
fn html_has_text(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    // Word and Outlook put a stylesheet before the picture: its text isn't the copy's.
    let mut cleaned = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    'outer: while !rest.is_empty() {
        for tag in ["<style", "<script", "<head", "<title"] {
            if rest.starts_with(tag) {
                let close = format!("</{}>", &tag[1..]);
                rest = rest.find(&close).map_or("", |e| &rest[e + close.len()..]);
                continue 'outer;
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        cleaned.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    let mut in_tag = false;
    let mut in_entity = false;
    for c in cleaned.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            // Entities (`&nbsp;`, `&#160;`) are spaces here, not words.
            '&' if !in_tag => in_entity = true,
            ';' if in_entity => in_entity = false,
            c if !in_tag && !in_entity && c.is_alphanumeric() => return true,
            c if in_entity && c.is_whitespace() => in_entity = false,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::views::shell::app_view;
    use crate::views::window::secondary_window_view;

    /// A 2×2 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x02, 0x00, 0x00, 0x00, 0xfd,
        0xd4, 0x9a, 0x73, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x44, 0x0c, 0x60, 0xf2, 0x3f, 0x00, 0x1b, 0xf2, 0x03, 0xfd, 0xf3, 0xe7,
        0x4b, 0xb1, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
        for _ in 0..2 {
            *t += 0.016;
            rt.frame(*t);
        }
    }

    fn state_with(files: &[(&str, &str)], open: &str) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::TempDir::new().unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Editor;
        s.open_note(Path::new(open), None);
        (dir, s)
    }

    /// The app's main window with a clipboard, the editor focused and `sel` selected.
    fn main_runtime(
        s: AppState,
        sel: (usize, usize),
        t: &mut f64,
    ) -> (Runtime<AppState>, rune::clipboard::MemoryClipboard) {
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        rt.use_clipboard(&board);
        frames(&mut rt, t);
        rt.click("doc-editor");
        select(&mut rt, sel, t);
        (rt, board)
    }

    fn select(rt: &mut Runtime<AppState>, (anchor, focus): (usize, usize), t: &mut f64) {
        rt.update(move |s, _| {
            let edit = s.active_edit_mut().unwrap();
            edit.anchor = anchor;
            edit.focus = focus;
        });
        frames(rt, t);
    }

    /// Ctrl/Cmd+V, as the platform sends it.
    fn paste(rt: &mut Runtime<AppState>, t: &mut f64) {
        rt.update(|_, tx| tx.request_paste());
        frames(rt, t);
    }

    fn note(rt: &Runtime<AppState>) -> String {
        rt.state.active_buffer().unwrap().content.clone()
    }

    #[test]
    fn a_url_pasted_over_words_links_them_and_undo_takes_it_back() {
        let (_dir, s) = state_with(&[("Plan.md", "See the pricing page.\n")], "Plan.md");
        let mut t = 0.0;
        let (mut rt, board) = main_runtime(s, (8, 20), &mut t);
        board.set_content(ClipboardContent::new("https://acme.example/pricing"));
        paste(&mut rt, &mut t);
        assert_eq!(
            note(&rt),
            "See the [pricing page](https://acme.example/pricing).\n"
        );
        let edit = rt.state.active_edit().unwrap();
        assert_eq!(
            edit.focus,
            "See the [pricing page](https://acme.example/pricing)".len()
        );

        // One undo step.
        rt.key(KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        frames(&mut rt, &mut t);
        assert_eq!(note(&rt), "See the pricing page.\n");

        // With nothing selected, a URL is pasted as it is.
        select(&mut rt, (0, 0), &mut t);
        paste(&mut rt, &mut t);
        assert_eq!(
            note(&rt),
            "https://acme.example/pricingSee the pricing page.\n"
        );
    }

    #[test]
    fn formatted_text_pastes_as_markdown_and_code_as_it_was() {
        let (_dir, s) = state_with(&[("Plan.md", "Intro: \n")], "Plan.md");
        let mut t = 0.0;
        let (mut rt, board) = main_runtime(s, (7, 7), &mut t);
        board.set_content(
            ClipboardContent::new("Findings\nAcme is cheap.\nOne\nTwo").with_html(
                "<h3>Findings</h3><p>Acme is <b>cheap</b>.</p><ul><li>One</li><li>Two</li></ul>",
            ),
        );
        paste(&mut rt, &mut t);
        assert_eq!(
            note(&rt),
            "Intro: \n\n### Findings\n\nAcme is **cheap**.\n\n- One\n- Two\n",
            "the heading starts a line of its own"
        );

        // A code editor's styled copy keeps its text exactly.
        let end = note(&rt).len();
        select(&mut rt, (end, end), &mut t);
        board.set_content(
            ClipboardContent::new("    let x = 1;")
                .with_html("<div style=\"color:#ccc\"><span>    let x</span> = 1;</div>"),
        );
        paste(&mut rt, &mut t);
        assert!(
            note(&rt).ends_with("- Two\n    let x = 1;"),
            "{:?}",
            note(&rt)
        );
    }

    #[test]
    fn a_pasted_picture_is_saved_beside_the_vault_and_shown() {
        let (dir, s) = state_with(&[("Research/Acme.md", "Chart:\n")], "Research/Acme.md");
        let mut t = 0.0;
        let (mut rt, board) = main_runtime(s, (7, 7), &mut t);
        board.set_content(
            ClipboardContent::new("").with_image(rune::ClipboardImage::from_png(PNG).unwrap()),
        );
        paste(&mut rt, &mut t);
        let text = note(&rt);
        let link = text.strip_prefix("Chart:\n").unwrap();
        let rel = link
            .strip_prefix("![](")
            .and_then(|l| l.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{text:?}"));
        assert!(rel.starts_with("Attachments/Pasted-image-"), "{rel}");
        assert_eq!(std::fs::read(dir.path().join(rel)).unwrap(), PNG);
        assert!(
            rt.state
                .kernel
                .attachment_files
                .iter()
                .any(|f| f == Path::new(rel)),
            "the file list knows it"
        );
        // The preview resolves the link to the saved file.
        let prepared = doc_markdown::bridge::prepare_for_preview(
            &text,
            |_| None,
            |raw| {
                rt.state
                    .kernel
                    .resolve_note_asset(Path::new("Research/Acme.md"), raw)
            },
        )
        .rendered_markdown;
        let shown = prepared
            .split_once("![](")
            .and_then(|(_, r)| r.split_once(')'))
            .map(|(u, _)| u)
            .unwrap_or_else(|| panic!("{prepared}"));
        assert_eq!(std::fs::read(shown).unwrap(), PNG, "{shown}");
    }

    #[test]
    fn in_code_a_paste_is_the_copied_text() {
        let (_dir, s) = state_with(&[("Plan.md", "```\n\n```\nRun `cargo` now\n")], "Plan.md");
        let mut t = 0.0;
        let (mut rt, board) = main_runtime(s, (4, 4), &mut t);
        board.set_content(
            ClipboardContent::new("Run x\nHead").with_html("<p>Run <b>x</b></p><h1>Head</h1>"),
        );
        paste(&mut rt, &mut t);
        assert_eq!(
            note(&rt),
            "```\nRun x\nHead\n```\nRun `cargo` now\n",
            "the fence keeps the text"
        );
        // A URL over inline code replaces it, as a plain paste does.
        let text = note(&rt);
        let at = text.find("cargo").unwrap();
        select(&mut rt, (at, at + 5), &mut t);
        board.set_content(ClipboardContent::new("https://x.example"));
        paste(&mut rt, &mut t);
        assert!(
            note(&rt).contains("Run `https://x.example` now"),
            "{}",
            note(&rt)
        );
    }

    #[test]
    fn a_word_picture_with_a_stylesheet_is_saved() {
        let (dir, s) = state_with(&[("Plan.md", "")], "Plan.md");
        let mut t = 0.0;
        let (mut rt, board) = main_runtime(s, (0, 0), &mut t);
        board.set_content(
            ClipboardContent::new("")
                .with_html(
                    "<style>p.MsoNormal{margin:0}</style><p>&#160;<img src=clip_image001.png></p>",
                )
                .with_image(rune::ClipboardImage::from_png(PNG).unwrap()),
        );
        paste(&mut rt, &mut t);
        let text = note(&rt);
        let rel = text
            .strip_prefix("![](")
            .and_then(|l| l.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{text:?}"));
        assert_eq!(std::fs::read(dir.path().join(rel)).unwrap(), PNG);
    }

    #[test]
    fn a_plain_paste_answered_after_switching_notes_goes_nowhere() {
        let (_dir, s) = state_with(&[("Plan.md", ""), ("B.md", "")], "Plan.md");
        let mut t = 0.0;
        let (mut rt, board) = main_runtime(s, (0, 0), &mut t);
        board.set_content(ClipboardContent::new("a\rb"));
        rt.update(|s, tx| {
            s.paste_plain_text(tx);
            // Before the clipboard answers, another note becomes active.
            s.open_note(Path::new("B.md"), None);
        });
        frames(&mut rt, &mut t);
        frames(&mut rt, &mut t);
        assert_eq!(note(&rt), "", "B.md is untouched");
        rt.update(|s, _| {
            s.open_note(Path::new("Plan.md"), None);
        });
        frames(&mut rt, &mut t);
        assert_eq!(note(&rt), "");
        // Asked and answered in the same note: a lone \r is a line break.
        rt.update(|s, tx| s.paste_plain_text(tx));
        frames(&mut rt, &mut t);
        frames(&mut rt, &mut t);
        assert_eq!(note(&rt), "a\nb");
    }

    #[test]
    fn paste_as_plain_text_skips_the_conversion() {
        let (_dir, s) = state_with(&[("Plan.md", "")], "Plan.md");
        let mut t = 0.0;
        let (mut rt, board) = main_runtime(s, (0, 0), &mut t);
        board.set_content(
            ClipboardContent::new("Title\r\nbody").with_html("<h1>Title</h1><p>body</p>"),
        );
        // The app's key capture (installed by doc_app, not the view), as the platform calls it.
        let ev = KeyEvent {
            key: Key::Command('v'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        };
        let mut taken = false;
        rt.update(|s, tx| taken = crate::shortcuts::on_key_capture(s, &ev, tx));
        assert!(taken);
        frames(&mut rt, &mut t);
        // The clipboard answers on a later frame.
        frames(&mut rt, &mut t);
        assert_eq!(note(&rt), "Title\nbody");

        // Elsewhere (the vault search field) the key is left alone.
        rt.update(|s, tx| s.execute_command(doc_kernel::core_commands::FOCUS_VAULT_SEARCH, tx));
        frames(&mut rt, &mut t);
        rt.update(|_, tx| assert!(!tx.focus_within("doc-editor")));
        rt.update(|s, tx| taken = crate::shortcuts::on_key_capture(s, &ev, tx));
        assert!(!taken);
    }

    #[test]
    fn a_note_window_pastes_smartly_too() {
        let (_dir, mut s) = state_with(&[("Plan.md", "Read the docs\n")], "Plan.md");
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        s.sync_window_editors();
        let board = rune::clipboard::memory();
        let mut t = 0.0;
        let mut rt = Runtime::new(s, secondary_window_view, (900.0, 700.0), Env::default());
        rt.use_clipboard(&board);
        rt.set_window_key(Some(&key));
        frames(&mut rt, &mut t);
        rt.click(&format!("window-editor-{key}"));
        let k = key.clone();
        rt.update(move |s, _| {
            let edit = s.window_edit_mut(&k).unwrap();
            edit.anchor = 9;
            edit.focus = 13;
        });
        frames(&mut rt, &mut t);
        board.set_content(ClipboardContent::new("https://docs.example"));
        paste(&mut rt, &mut t);
        assert_eq!(
            rt.state.window_edit_mut(&key).unwrap().text,
            "Read the [docs](https://docs.example)\n"
        );
        assert_eq!(
            rt.state.kernel.buffers.buffers[0].content, "Read the [docs](https://docs.example)\n",
            "the note's buffer has it"
        );
    }

    #[test]
    fn html_text_is_told_from_a_lone_picture() {
        assert!(!html_has_text("<meta charset='utf-8'><img src=\"a.png\">"));
        assert!(!html_has_text("<p>&nbsp;<img src=a.png></p>"));
        assert!(html_has_text("<p>Revenue <img src=a.png></p>"));
        assert!(!html_has_text(
            "<style>p.MsoNormal{margin:0}</style><p>&#160;<img src=clip_image001.png></p>"
        ));
    }
}
