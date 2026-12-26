//! End-to-end tests for callouts and footnotes through the app's real views: the slash menu
//! and commands insert them, the preview draws callouts as boxes (folding ones open and close
//! on a click) and lists footnotes under the note, and a footnote's number scrolls to it.
//! The rules themselves are `doc_markdown::callout`.

#[cfg(test)]
mod tests {
    use std::path::Path;

    use doc_kernel::core_commands;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::state::AppState;
    use crate::views::shell::app_view;

    fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
        for _ in 0..3 {
            *t += 0.016;
            rt.frame(*t);
        }
    }

    fn vault(files: &[(&str, &str)], open: &str) -> (tempfile::TempDir, AppState) {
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
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Split;
        s.open_note(Path::new(open), None);
        (dir, s)
    }

    fn runtime(s: AppState, t: &mut f64) -> Runtime<AppState> {
        let mut rt = Runtime::new(s, app_view, (1400.0, 900.0), Env::default());
        frames(&mut rt, t);
        rt
    }

    fn has_key(rt: &Runtime<AppState>, key: &str) -> bool {
        rt.elements().iter().any(|e| e.key.as_deref() == Some(key))
    }

    /// Whether the preview (not the editor beside it) shows `words`.
    fn preview_shows(rt: &Runtime<AppState>, words: &str) -> bool {
        rt.elements().iter().any(|e| {
            e.path.contains("doc-preview-content")
                && e.text.as_deref().is_some_and(|t| t.contains(words))
        })
    }

    fn note(rt: &Runtime<AppState>) -> String {
        rt.state.active_buffer().unwrap().content.clone()
    }

    #[test]
    fn callouts_render_as_boxes_and_folded_ones_open_on_a_click() {
        let text = "# Plan\n\n> [!warning] Budget is tight\n> Spend less on ads.\n\n> [!faq]- Why now?\n> Because the market moved.\n\n> plain quote\n";
        let (_dir, s) = vault(&[("Plan.md", text)], "Plan.md");
        let mut t = 0.0;
        let mut rt = runtime(s, &mut t);
        let id = rt.state.active_buffer().unwrap().id.clone();

        assert!(
            has_key(&rt, &format!("callout-{id}-1")),
            "the warning is a box"
        );
        assert!(preview_shows(&rt, "Budget is tight"));
        assert!(preview_shows(&rt, "Spend less on ads."));
        assert!(!preview_shows(&rt, "[!warning]"), "the marker isn't shown");
        // The folded one shows its title only.
        let folded = format!("callout-{id}-2");
        assert!(has_key(&rt, &folded));
        assert!(preview_shows(&rt, "Why now?"));
        assert!(!preview_shows(&rt, "Because the market moved."));
        rt.click(&format!("callout-title-{id}-2"));
        frames(&mut rt, &mut t);
        assert!(preview_shows(&rt, "Because the market moved."), "opened");
        rt.click(&format!("callout-title-{id}-2"));
        frames(&mut rt, &mut t);
        assert!(
            !preview_shows(&rt, "Because the market moved."),
            "folded again"
        );
        // Opened, then a callout added above it: it stays open (its key isn't its position).
        rt.click(&format!("callout-title-{id}-2"));
        frames(&mut rt, &mut t);
        rt.update(|s, _| {
            s.apply_block_edit(|t, sel| doc_markdown::editor_ops::EditResult {
                text: format!("> [!info] New\n> x\n\n{t}"),
                selection: sel,
            })
        });
        frames(&mut rt, &mut t);
        assert!(has_key(&rt, &format!("callout-{id}-3")), "it moved down");
        assert!(
            preview_shows(&rt, "Because the market moved."),
            "still open"
        );
        rt.click(&format!("callout-title-{id}-3"));
        frames(&mut rt, &mut t);
        assert!(!preview_shows(&rt, "Because the market moved."));
        rt.update(|s, _| {
            s.apply_block_edit(|t, sel| doc_markdown::editor_ops::EditResult {
                text: t.replacen("> [!info] New\n> x\n\n", "", 1),
                selection: sel,
            })
        });
        frames(&mut rt, &mut t);
        // A plain quote stays a quote.
        assert!(preview_shows(&rt, "plain quote"));
        assert_eq!(note(&rt), text, "drawing never edits the note");
    }

    #[test]
    fn a_task_in_a_callout_toggles_its_line_in_the_note() {
        let text = "> [!todo] This week\n> - [ ] Call Acme\n> - [ ] Send the deck\n";
        let (_dir, mut s) = vault(&[("Plan.md", text)], "Plan.md");
        let doc = s.active_buffer().unwrap().prepared.clone();
        let doc_markdown::PreviewSegment::Callout { body, .. } = &doc.segments[0] else {
            panic!("{:#?}", doc.segments)
        };
        let doc_markdown::PreviewSegment::MarkdownChunk { markdown, task_map } = &body[0] else {
            panic!()
        };
        let second = markdown.rfind("[ ]").unwrap();
        s.toggle_preview_checkbox(markdown, task_map, second);
        assert_eq!(
            s.active_buffer().unwrap().content,
            "> [!todo] This week\n> - [ ] Call Acme\n> - [x] Send the deck\n"
        );
    }

    #[test]
    fn footnotes_are_listed_under_the_note_and_their_number_scrolls_there() {
        let filler: String = (1..=60)
            .map(|i| format!("Paragraph {i} of the report.\n\n"))
            .collect();
        let text = format!(
            "# Report\n\nAcme grew 40%[^growth] last year.\n\n{filler}[^growth]: Their annual report, page 12.\n"
        );
        let text = text.as_str();
        let (_dir, s) = vault(&[("Report.md", text)], "Report.md");
        let mut t = 0.0;
        let mut rt = runtime(s, &mut t);
        let id = rt.state.active_buffer().unwrap().id.clone();
        assert!(has_key(&rt, &format!("preview-footnotes-{id}")));
        assert!(preview_shows(&rt, "Footnotes"));
        assert!(preview_shows(&rt, "Their annual report, page 12."));
        assert!(
            !preview_shows(&rt, "[^growth]"),
            "{:?}",
            rt.state.active_buffer().unwrap().prepared.segments
        );
        assert!(
            preview_shows(&rt, "¹"),
            "the reference is a superscript number"
        );

        // Clicking the number scrolls the preview down to the footnote.
        assert!(has_key(&rt, "footnote-row-1"));
        let before = rt.scroll_offset_f64("doc-preview-scroll").unwrap().1;
        // The number is a link run inside a paragraph, not an element of its own: follow it
        // through the handler the paragraph's link click calls.
        rt.update(|s, tx| s.handle_preview_link("doc-footnote:1", tx));
        for _ in 0..40 {
            frames(&mut rt, &mut t);
        }
        let after = rt.scroll_offset_f64("doc-preview-scroll").unwrap().1;
        assert!(after > before + 200.0, "scrolled from {before} to {after}");
    }

    /// Type `/`, a query and Enter in the main editor, as the slash menu tests do.
    fn slash(rt: &mut Runtime<AppState>, query: &str, t: &mut f64) {
        for ch in format!("/{query}").chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
            frames(rt, t);
        }
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        frames(rt, t);
    }

    #[test]
    fn the_slash_menu_inserts_callouts_and_footnotes() {
        let (_dir, mut s) = vault(&[("Plan.md", "Intro\n")], "Plan.md");
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Editor;
        let mut t = 0.0;
        let mut rt = runtime(s, &mut t);
        rt.click("doc-editor");
        rt.update(|s, _| {
            let edit = s.active_edit_mut().unwrap();
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
        });
        frames(&mut rt, &mut t);
        slash(&mut rt, "callout", &mut t);
        for ch in "Remember this".chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
        }
        frames(&mut rt, &mut t);
        assert_eq!(note(&rt), "Intro\n> [!note] Note\n> Remember this");

        // A footnote from the palette: the mark at the cursor, the definition at the end.
        rt.update(|s, _| {
            let edit = s.active_edit_mut().unwrap();
            edit.focus = "Intro".len();
            edit.anchor = edit.focus;
        });
        rt.update(|s, tx| s.execute_command(core_commands::INSERT_FOOTNOTE, tx));
        frames(&mut rt, &mut t);
        for ch in "Source".chars() {
            rt.key(KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
        }
        frames(&mut rt, &mut t);
        assert_eq!(
            note(&rt),
            "Intro[^1]\n> [!note] Note\n> Remember this\n\n[^1]: Source\n",
            "typing goes into the new footnote"
        );
    }

    #[test]
    fn cite_source_as_footnote_puts_the_link_in_a_footnote() {
        let (_dir, s) = vault(
            &[
                (
                    "Sources/Acme.md",
                    "---\ntitle: \"Acme raises prices\"\nclipped: \"2026-12-01\"\ntags: [source]\n---\n",
                ),
                ("Report.md", "Prices went up."),
            ],
            "Report.md",
        );
        let mut t = 0.0;
        let mut rt = runtime(s, &mut t);
        rt.update(|s, _| {
            let edit = s.active_edit_mut().unwrap();
            edit.focus = "Prices went up".len();
            edit.anchor = edit.focus;
        });
        rt.update(|s, tx| s.execute_command(core_commands::CITE_SOURCE_FOOTNOTE, tx));
        frames(&mut rt, &mut t);
        rt.click("src-item-0");
        frames(&mut rt, &mut t);
        assert_eq!(
            note(&rt),
            "Prices went up[^1].\n\n[^1]: [[Sources/Acme|Acme raises prices]]\n"
        );
        assert!(rt.state.palette.mode.is_none());
        // A plain Cite Source afterwards links in place again.
        rt.update(|s, tx| s.execute_command(core_commands::CITE_SOURCE, tx));
        frames(&mut rt, &mut t);
        rt.click("src-item-0");
        frames(&mut rt, &mut t);
        assert!(
            note(&rt).contains("[^1][[Sources/Acme|Acme raises prices]]"),
            "{}",
            note(&rt)
        );
    }
}
