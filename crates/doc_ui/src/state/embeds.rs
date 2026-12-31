//! Keeping embeds current. A prepared note records the notes its embeds read
//! ([`doc_markdown::EmbedDep`]); when the index changes, open notes and viewer notes whose
//! embeds now resolve to another note, or whose source's text changed, are prepared again.
//! That covers typing in the source (once typing pauses and the index takes the edit), a
//! change on disk, a rename, a delete and a note created where one was missing.

use std::path::Path;

use doc_markdown::EmbedDep;

use super::AppState;

impl AppState {
    /// Whether a document drawn with `deps` shows something else now.
    fn embeds_stale(&self, deps: &[EmbedDep]) -> bool {
        let index = &self.kernel.index;
        deps.iter().any(|d| {
            let now = index.resolve_wikilink(&d.target);
            now != d.resolved || now.is_some_and(|rel| index.note_hash(&rel) != d.hash)
        })
    }

    /// Re-prepare open notes and viewer notes whose embeds changed since they were drawn.
    /// Returns whether anything was redrawn.
    pub(crate) fn refresh_embeds(&mut self) -> bool {
        let now = self.kernel.index.generation();
        if now == self.embeds_generation {
            return false;
        }
        self.embeds_generation = now;

        let open: Vec<usize> = self
            .kernel
            .buffers
            .buffers
            .iter()
            .enumerate()
            .filter(|(_, b)| self.embeds_stale(&b.prepared.embed_deps))
            .map(|(i, _)| i)
            .collect();
        let mut changed = !open.is_empty();
        for idx in open {
            self.prepare_buffer_at(idx);
        }

        let viewed: Vec<(String, String)> = self
            .viewer_docs
            .iter()
            .filter(|(_, d)| self.embeds_stale(&d.prepared.embed_deps))
            .map(|(id, d)| (id.clone(), d.content.clone()))
            .collect();
        for (id, content) in viewed {
            let prepared = self.prepare_document_for(Path::new(&id), &content);
            if let Some(doc) = self.viewer_docs.get_mut(&id) {
                doc.prepared = prepared;
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use doc_markdown::{EmbedSegment, EmbedStatus, PreviewSegment};
    use doc_storage::config::AppConfig;
    use doc_storage::watcher::DiskEvent;
    use std::path::Path;
    use tempfile::TempDir;

    use crate::state::AppState;

    fn state(dir: &TempDir) -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s
    }

    fn card(s: &AppState, note: &str) -> EmbedSegment {
        let idx = s.kernel.buffers.position_by_path(Path::new(note)).unwrap();
        s.kernel.buffers.buffers[idx]
            .prepared
            .segments
            .iter()
            .find_map(|seg| match seg {
                PreviewSegment::Embed(e) => Some((**e).clone()),
                _ => None,
            })
            .expect("an embed card")
    }

    fn body(e: &EmbedSegment) -> String {
        e.body
            .iter()
            .filter_map(|s| match s {
                PreviewSegment::MarkdownChunk { markdown, .. } => Some(markdown.as_str()),
                _ => None,
            })
            .collect()
    }

    fn type_into(s: &mut AppState, note: &str, text: &str) {
        s.open_note(Path::new(note), None);
        let edit = s.active_edit_mut().unwrap();
        edit.replace_text_recorded(text);
        s.on_active_buffer_changed();
    }

    #[test]
    fn an_embed_follows_its_source_as_it_is_typed_changed_renamed_and_deleted() {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("Pricing.md"),
            "# Pricing\n\nRose 20%. ^q3\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Brief.md"), "# Brief\n\n![[Pricing#^q3]]\n").unwrap();
        let mut s = state(&dir);
        s.open_note(Path::new("Brief.md"), None);
        s.poll();
        assert_eq!(body(&card(&s, "Brief.md")), "Rose 20%.");

        // Typed in the source: the card follows once typing pauses.
        s.open_note(Path::new("Pricing.md"), None);
        let edit = s.active_edit_mut().unwrap();
        edit.replace_text_recorded("# Pricing\n\nRose 25%. ^q3\n");
        s.on_active_buffer_changed();
        s.poll_note_updates(true);
        s.poll();
        assert_eq!(body(&card(&s, "Brief.md")), "Rose 25%.");

        // Saved and changed on disk while the source is closed.
        s.kernel.flush_all_dirty();
        s.close_tab("Pricing.md");
        let disk = |s: &mut AppState, events: Vec<DiskEvent>| {
            let outcome = s.kernel.apply_disk_events_with(events, |_| None);
            s.apply_disk_outcome(outcome);
            s.poll();
        };
        std::fs::write(
            dir.path().join("Pricing.md"),
            "# Pricing\n\nRose 30%. ^q3\n",
        )
        .unwrap();
        disk(&mut s, vec![DiskEvent::Modified("Pricing.md".into())]);
        assert_eq!(body(&card(&s, "Brief.md")), "Rose 30%.");

        // Renamed: the embed is rewritten to follow it, and the card still shows it; so
        // when renamed back.
        s.commit_tree_rename("Pricing.md", "Plans.md");
        s.poll();
        let brief = |s: &AppState| match s.kernel.buffers.position_by_path(Path::new("Brief.md")) {
            Some(idx) => s.kernel.buffers.buffers[idx].content.clone(),
            None => std::fs::read_to_string(dir.path().join("Brief.md")).unwrap(),
        };
        assert_eq!(brief(&s), "# Brief\n\n![[Plans#^q3]]\n");
        assert_eq!(body(&card(&s, "Brief.md")), "Rose 30%.");
        s.commit_tree_rename("Plans.md", "Pricing.md");
        s.poll();
        assert_eq!(brief(&s), "# Brief\n\n![[Pricing#^q3]]\n");
        assert_eq!(body(&card(&s, "Brief.md")), "Rose 30%.");

        // Deleted on disk: missing; created again: shown again.
        std::fs::remove_file(dir.path().join("Pricing.md")).unwrap();
        disk(&mut s, vec![DiskEvent::Removed("Pricing.md".into())]);
        let e = card(&s, "Brief.md");
        assert_eq!(e.status, EmbedStatus::MissingNote);
        assert_eq!(e.url, "vault://missing/Pricing#%5Eq3");
        std::fs::write(dir.path().join("Pricing.md"), "# Back\n\nAgain. ^q3\n").unwrap();
        disk(&mut s, vec![DiskEvent::Created("Pricing.md".into())]);
        assert_eq!(body(&card(&s, "Brief.md")), "Again.");
        // A missing block says so.
        std::fs::write(dir.path().join("Pricing.md"), "# Back\n\nNo id now.\n").unwrap();
        disk(&mut s, vec![DiskEvent::Modified("Pricing.md".into())]);
        assert_eq!(
            card(&s, "Brief.md").status,
            EmbedStatus::MissingBlock("q3".into())
        );
    }

    #[test]
    fn typing_in_another_note_redraws_nothing() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Src.md"), "Text\n").unwrap();
        std::fs::write(dir.path().join("Other.md"), "x\n").unwrap();
        std::fs::write(dir.path().join("Host.md"), "![[Src]]\n").unwrap();
        let mut s = state(&dir);
        s.open_note(Path::new("Host.md"), None);
        s.poll();
        let idx = s
            .kernel
            .buffers
            .position_by_path(Path::new("Host.md"))
            .unwrap();
        let rev = s.kernel.buffers.buffers[idx].prepared.revision;
        type_into(&mut s, "Other.md", "y\n");
        s.poll_note_updates(true);
        s.poll();
        let idx = s
            .kernel
            .buffers
            .position_by_path(Path::new("Host.md"))
            .unwrap();
        assert_eq!(s.kernel.buffers.buffers[idx].prepared.revision, rev);
    }

    mod view {
        use std::path::Path;

        use rune::{Env, Runtime};

        use crate::state::AppState;
        use crate::views::shell::app_view;

        fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
            for _ in 0..3 {
                *t += 0.016;
                rt.frame(*t);
            }
        }

        fn key_starting(rt: &Runtime<AppState>, prefix: &str) -> Option<String> {
            rt.elements()
                .iter()
                .filter_map(|e| e.key.clone())
                .find(|k| k.starts_with(prefix))
        }

        fn preview_shows(rt: &Runtime<AppState>, words: &str) -> bool {
            rt.elements().iter().any(|e| {
                e.path.contains("doc-preview-content")
                    && e.text.as_deref().is_some_and(|t| t.contains(words))
            })
        }

        fn app(
            files: &[(&str, &str)],
            open: &str,
            t: &mut f64,
        ) -> (tempfile::TempDir, Runtime<AppState>) {
            let dir = tempfile::TempDir::new().unwrap();
            for (name, text) in files {
                std::fs::write(dir.path().join(name), text).unwrap();
            }
            let mut s = AppState::with_config(
                doc_storage::config::AppConfig::default(),
                Box::new(doc_kernel::NoopPluginRuntime),
            );
            s.persist_enabled = false;
            s.open_vault_path(dir.path().to_path_buf());
            s.kernel.config.view_mode = doc_storage::config::ViewMode::Split;
            s.open_note(Path::new(open), None);
            // Tall, so a long card's "Show all" is on screen.
            let mut rt = Runtime::new(s, app_view, (1400.0, 2600.0), Env::default());
            frames(&mut rt, t);
            (dir, rt)
        }

        #[test]
        fn cards_draw_fold_open_their_source_and_jump_to_the_block() {
            let long: String = (1..=40).map(|i| format!("Point {i}.\n\n")).collect();
            let mut t = 0.0;
            let (_dir, mut rt) = app(
                &[
                    (
                        "Pricing.md",
                        "# Pricing\n\n## Q3\n\nIntro.\n\nPrices rose sharply. ^q3\n",
                    ),
                    ("Long.md", &long),
                    (
                        "Brief.md",
                        "# Brief\n\n![[Pricing#^q3]]\n\n![[Long]]\n\n![[Brief]]\n\n![[Pricing#Q9]]\n",
                    ),
                ],
                "Brief.md",
                &mut t,
            );
            assert!(key_starting(&rt, "embed-Brief.md-").is_some(), "a card");
            assert!(preview_shows(&rt, "Embedded from"));
            assert!(preview_shows(&rt, "Prices rose sharply."));
            assert!(!preview_shows(&rt, "^q3"), "the marker is hidden");
            assert!(preview_shows(&rt, "A note can\u{2019}t embed itself"));
            assert!(preview_shows(
                &rt,
                "\u{201c}Pricing\u{201d} has no heading \u{201c}Q9\u{201d}"
            ));

            // A long embed folds: "Show all" opens the rest, "Show less" folds it again.
            assert!(preview_shows(&rt, "Point 3."));
            assert!(!preview_shows(&rt, "Point 39."));
            let fold = key_starting(&rt, "embed-fold-Brief.md-").expect("a fold toggle");
            assert!(preview_shows(&rt, "more lines"));
            rt.click(&fold);
            frames(&mut rt, &mut t);
            assert!(preview_shows(&rt, "Point 39."), "shown in full");
            assert!(preview_shows(&rt, "Show less"));
            rt.click(&fold);
            frames(&mut rt, &mut t);
            assert!(!preview_shows(&rt, "Point 39."), "folded again");

            // The title opens the source at the block.
            let title = key_starting(&rt, "embed-title-Brief.md-").unwrap();
            rt.click(&title);
            frames(&mut rt, &mut t);
            let buf = rt.state.active_buffer().unwrap();
            assert_eq!(buf.id, "Pricing.md");
            let line = buf.content[..buf.cursor_byte].matches('\n').count() + 1;
            assert_eq!(line, 7, "at the block's line");
            // The source's own preview hides its marker too.
            assert!(preview_shows(&rt, "Prices rose sharply."));
            assert!(!preview_shows(&rt, "^q3"));
        }

        /// The card's title, its fold and an actionable status line are buttons the keyboard
        /// reaches; a status that has nothing to do is not one.
        #[test]
        fn cards_work_from_the_keyboard() {
            let long: String = (1..=40).map(|i| format!("Point {i}.\n\n")).collect();
            let mut t = 0.0;
            let (_dir, mut rt) = app(
                &[
                    ("Long.md", &long),
                    (
                        "Brief.md",
                        "# Brief\n\n![[Long]]\n\n![[Brief]]\n\n![[Gone]]\n",
                    ),
                ],
                "Brief.md",
                &mut t,
            );
            let button = |rt: &Runtime<AppState>, prefix: &str| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.key.as_deref().is_some_and(|k| k.starts_with(prefix)))
                    .map(|e| (e.role.to_string(), e.focusable, e.label.clone()))
            };
            let (role, focusable, label) = button(&rt, "embed-title-Brief.md-").unwrap();
            assert_eq!((role.as_str(), focusable), ("button", true));
            assert_eq!(label.as_deref(), Some("Open Long"));
            let (_, _, label) = button(&rt, "embed-fold-Brief.md-").unwrap();
            let label = label.unwrap();
            assert!(
                label.starts_with("Show all ") && label.ends_with(" of Long"),
                "{label}"
            );
            // "Gone" can be made; a note embedding itself has nothing to press.
            let statuses: Vec<_> = rt
                .elements()
                .into_iter()
                .filter(|e| {
                    e.key
                        .as_deref()
                        .is_some_and(|k| k.starts_with("embed-status-"))
                })
                .map(|e| (e.role.to_string(), e.label.clone()))
                .collect();
            assert_eq!(statuses.len(), 2, "{statuses:?}");
            assert!(
                statuses
                    .iter()
                    .any(|(r, l)| r == "button"
                        && l.as_deref() == Some("Create \u{201c}Gone\u{201d}"))
            );
            assert!(statuses.iter().any(|(r, _)| r != "button"));

            rt.focus_by_role("button", &label);
            rt.frame(t + 0.1);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            t += 0.2;
            frames(&mut rt, &mut t);
            assert!(preview_shows(&rt, "Point 39."), "Return shows it all");
            // Shown in full, it folds from its top as well.
            assert!(key_starting(&rt, "embed-fold-top-Brief.md-").is_some());
        }

        #[test]
        fn a_same_note_heading_link_jumps_within_the_note() {
            let mut t = 0.0;
            let (_dir, rt) = app(
                &[("Doc.md", "# Doc\n\nSee [[#Later]].\n\n## Later\n\nText\n")],
                "Doc.md",
                &mut t,
            );
            let doc = &rt.state.active_buffer().unwrap().prepared;
            let doc_markdown::PreviewSegment::MarkdownChunk { markdown, .. } = &doc.segments[0]
            else {
                panic!()
            };
            assert!(
                markdown.contains("(vault://note/Doc.md#Later)"),
                "{markdown}"
            );
        }
    }
}
