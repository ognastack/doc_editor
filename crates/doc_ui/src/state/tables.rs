//! Keeping property tables and charts current. The kernel runs a ```` ```table ```` or
//! ```` ```chart ```` block whenever a note is prepared; this redraws the open notes and viewers
//! that have one when another note's properties, or a CSV file a chart reads, change.

use std::path::Path;

use doc_markdown::chart::{has_chart_block, insert_chart_block};
use doc_markdown::{has_table_block, insert_table_block, table_blocks_use};

use super::AppState;

impl AppState {
    /// Re-prepare open notes and viewer notes with a property table when any note's
    /// properties, tags or existence changed since they were last drawn, or (for tables that
    /// use `modified`) a note's modified time moved to another minute; and notes with a chart
    /// of a CSV file when the vault's other files changed. Returns whether anything was
    /// redrawn.
    pub(crate) fn refresh_property_tables(&mut self) -> bool {
        let now = (
            self.kernel.index.properties_generation(),
            self.kernel.index.modified_generation(),
            self.kernel.data_generation,
        );
        if now == self.tables_generation {
            return false;
        }
        let properties_moved = now.0 != self.tables_generation.0;
        let modified_moved = now.1 != self.tables_generation.1;
        let data_moved = now.2 != self.tables_generation.2;
        self.tables_generation = now;
        let stale = |content: &str| {
            if properties_moved && (has_table_block(content) || has_chart_block(content, false)) {
                return true;
            }
            (modified_moved
                && (table_blocks_use(content, "modified")
                    || (content.contains("modified") && has_chart_block(content, false))))
                || (data_moved && has_chart_block(content, true))
        };

        // A table or chart in an embedded part counts as one in the note it is drawn in.
        let stale_doc = |content: &str, prepared: &doc_markdown::PreparedDocument| {
            stale(content)
                || prepared
                    .embed_deps
                    .iter()
                    .any(|d| !d.blocks.is_empty() && stale(&d.blocks))
        };
        let mut changed = false;
        let open: Vec<(usize, std::path::PathBuf, String)> = self
            .kernel
            .buffers
            .buffers
            .iter()
            .enumerate()
            .filter(|(_, b)| stale_doc(&b.content, &b.prepared))
            .map(|(i, b)| (i, b.rel_path.clone(), b.content.clone()))
            .collect();
        for (idx, rel, content) in open {
            let prepared = self.prepare_document_for(&rel, &content);
            self.kernel.buffers.buffers[idx].prepared = prepared;
            changed = true;
        }

        let viewed: Vec<(String, String)> = self
            .viewer_docs
            .iter()
            .filter(|(_, d)| stale_doc(&d.content, &d.prepared))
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

    /// Insert a starter ```` ```chart ```` block at the cursor, with the cursor after `from: `.
    pub fn insert_chart(&mut self) {
        let Some(edit) = self.active_edit_mut() else {
            self.set_status("Open a note to insert a chart.");
            return;
        };
        let (text, cursor) = insert_chart_block(&edit.text, edit.anchor, edit.focus);
        edit.replace_text_recorded(&text);
        edit.anchor = cursor;
        edit.focus = cursor;
        self.on_active_buffer_changed();
    }

    /// Insert a starter ```` ```table ```` block at the cursor, with the cursor after `from: `.
    pub fn insert_property_table(&mut self) {
        let Some(edit) = self.active_edit_mut() else {
            self.set_status("Open a note to insert a property table.");
            return;
        };
        let (text, cursor) = insert_table_block(&edit.text, edit.anchor, edit.focus);
        edit.replace_text_recorded(&text);
        edit.anchor = cursor;
        edit.focus = cursor;
        self.on_active_buffer_changed();
    }
}

#[cfg(test)]
mod tests {
    use doc_markdown::PreviewSegment;
    use doc_storage::config::AppConfig;
    use tempfile::TempDir;

    use super::*;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn preview(s: &AppState, note: &str) -> String {
        let idx = s.kernel.buffers.position_by_path(Path::new(note)).unwrap();
        s.kernel.buffers.buffers[idx]
            .prepared
            .segments
            .iter()
            .filter_map(|seg| match seg {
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
    fn a_table_follows_other_notes_as_they_change() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("Leads")).unwrap();
        std::fs::write(dir.path().join("Leads/Acme.md"), "---\nstage: new\n---\n").unwrap();
        std::fs::write(
            dir.path().join("Board.md"),
            "# Board\n\n```table\nfrom: Leads\ncolumns: name, stage\n```\n",
        )
        .unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Board.md"), None);
        s.poll();
        assert!(preview(&s, "Board.md").contains("| new |"));

        // Another note's property changes: the board redraws on the next poll.
        type_into(&mut s, "Leads/Acme.md", "---\nstage: won\n---\n");
        assert!(s.poll());
        assert!(preview(&s, "Board.md").contains("| won |"));

        // Text alone changes nothing a table shows, so nothing is redrawn.
        type_into(
            &mut s,
            "Leads/Acme.md",
            "---\nstage: won\n---\nCalled them.",
        );
        let before = s.tables_generation;
        s.poll();
        assert_eq!(s.tables_generation, before);
    }

    /// A table in an embedded section follows the notes it lists as a table in the note
    /// itself would.
    #[test]
    fn a_table_in_an_embed_follows_other_notes() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("Leads")).unwrap();
        std::fs::write(dir.path().join("Leads/Acme.md"), "---\nstage: new\n---\n").unwrap();
        std::fs::write(
            dir.path().join("Board.md"),
            "# Board\n\n```table\nfrom: Leads\ncolumns: name, stage\n```\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Brief.md"), "# Brief\n\n![[Board]]\n").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Brief.md"), None);
        s.poll();
        let embedded = |s: &AppState| {
            let idx = s
                .kernel
                .buffers
                .position_by_path(Path::new("Brief.md"))
                .unwrap();
            let card = s.kernel.buffers.buffers[idx]
                .prepared
                .segments
                .iter()
                .find_map(|seg| match seg {
                    PreviewSegment::Embed(e) => Some(e.clone()),
                    _ => None,
                })
                .unwrap();
            card.body
                .iter()
                .filter_map(|seg| match seg {
                    PreviewSegment::MarkdownChunk { markdown, .. } => Some(markdown.clone()),
                    _ => None,
                })
                .collect::<String>()
        };
        assert!(embedded(&s).contains("| new |"), "{}", embedded(&s));
        type_into(&mut s, "Leads/Acme.md", "---\nstage: won\n---\n");
        s.open_note(Path::new("Brief.md"), None);
        s.poll();
        assert!(embedded(&s).contains("| won |"), "{}", embedded(&s));
    }

    #[test]
    fn insert_property_table_puts_a_starter_block_at_the_cursor() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Board.md"), "# Board").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Board.md"), None);
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 7;
        edit.focus = 7;
        s.insert_property_table();
        let buf = s.active_buffer().unwrap();
        assert!(buf.content.starts_with("# Board\n\n```table\nfrom: \n"));
        let edit = s.active_edit_mut().unwrap();
        assert_eq!(&edit.text[..edit.focus], "# Board\n\n```table\nfrom: ");
        // An empty `from:` is the whole vault, so the table shows at once.
        let md = preview(&s, "Board.md");
        assert!(md.contains("| [Board](vault://note/Board.md) |"), "{md}");
    }

    #[test]
    fn a_chart_follows_notes_and_its_csv_file() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("Leads")).unwrap();
        std::fs::write(dir.path().join("Leads/Acme.md"), "---\nstage: new\n---\n").unwrap();
        std::fs::write(dir.path().join("Leads/Globex.md"), "---\nstage: new\n---\n").unwrap();
        std::fs::write(
            dir.path().join("sales.csv"),
            "month,revenue\nJan,10\nFeb,20\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("Board.md"),
            "# Board\n\n```chart\nfrom: Leads\nx: stage\n```\n\n```chart\ntype: line\ndata: sales.csv\n```\n",
        )
        .unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Board.md"), None);
        s.poll();
        let md = preview(&s, "Board.md");
        assert!(
            md.contains("```mermaid\nxychart-beta\n    x-axis [\"new\"]"),
            "{md}"
        );
        assert!(md.contains("    line [10, 20]\n"), "{md}");

        // A lead moves on: the chart redraws on the next poll.
        type_into(&mut s, "Leads/Acme.md", "---\nstage: won\n---\n");
        assert!(s.poll());
        let md = preview(&s, "Board.md");
        assert!(md.contains("x-axis [\"new\", \"won\"]"), "{md}");

        // The CSV file changes outside the app: the watcher's event redraws it.
        std::fs::write(
            dir.path().join("sales.csv"),
            "month,revenue\nJan,10\nFeb,35\n",
        )
        .unwrap();
        let outcome = s.kernel.apply_disk_events_with(
            vec![doc_storage::watcher::DiskEvent::Modified(
                "sales.csv".into(),
            )],
            |_| None,
        );
        s.apply_disk_outcome(outcome);
        s.poll();
        assert!(preview(&s, "Board.md").contains("    line [10, 35]\n"));
    }

    #[test]
    fn insert_chart_puts_a_starter_chart_at_the_cursor() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("Board.md"), "# Board").unwrap();
        let mut s = state();
        s.open_vault_path(dir.path().to_path_buf());
        s.open_note(Path::new("Board.md"), None);
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 7;
        edit.focus = 7;
        s.run_format_command(doc_kernel::core_commands::INSERT_CHART);
        let edit = s.active_edit_mut().unwrap();
        assert_eq!(
            &edit.text[..edit.focus],
            "# Board\n\n```chart\ntype: bar\nfrom: "
        );
        // An empty `from:` is the whole vault: one note, counted.
        let md = preview(&s, "Board.md");
        assert!(md.contains("x-axis [\"Board\"]"), "{md}");
    }

    /// What a chart block puts in the preview is a chart the Mermaid renderer draws, at the
    /// limits too: the most points with several series, and odd labels.
    #[test]
    fn chart_sources_are_drawable_by_the_renderer() {
        use doc_markdown::chart::{
            ChartKind, ChartRow, ChartSpec, Measure, chart_data, chart_mermaid,
        };
        let odd = [
            "Acme \"EU\"",
            "R&D #1; x",
            "C:\\new",
            "a <br> b",
            "50% %% c",
            "x --> y",
            "日本",
            "``` fence",
            "k: v",
            "[brackets]",
        ];
        for kind in [ChartKind::Bar, ChartKind::Line, ChartKind::Pie] {
            for series in [1usize, 2, 8] {
                if kind == ChartKind::Pie && series > 1 {
                    continue;
                }
                let measures: Vec<Measure> = (0..series)
                    .map(|i| Measure::Field(format!("s{i}")))
                    .collect();
                let rows: Vec<ChartRow> = (0..300)
                    .map(|i| ChartRow {
                        label: format!("{} {i}", odd[i % odd.len()]),
                        values: (0..series)
                            .map(|j| Some(format!("{}", (i * (j + 1)) as f64 / 7.0)))
                            .collect(),
                    })
                    .collect();
                let spec = ChartSpec {
                    kind,
                    title: Some("A \"title\": with %% things".into()),
                    limit: Some(200),
                    ..ChartSpec::default()
                };
                let data = chart_data(&spec, "name", &measures, &rows);
                let src = chart_mermaid(&spec, &data);
                assert!(
                    rune_kit::mermaid::supported(&src),
                    "{kind:?} with {series} series doesn't draw:\n{src}"
                );
            }
        }
    }
}
