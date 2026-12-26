//! The Tags panel (left sidebar) and the Outline tab (inspector): every `#tag` in the vault with
//! how many notes have it, and the open note's headings.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use doc_markdown::HeadingAnchor;
use rune::TextEdit;
use rune::Tx;

use super::{AppState, InspectorTab, NoteJump, SidebarMode};

/// Notes listed under an opened tag before "more".
pub const TAG_NOTES_SHOWN: usize = 50;

/// One tag in the Tags panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRow {
    /// The whole tag, lowercase, without `#` (`project/alpha`).
    pub tag: String,
    /// Its last part (`alpha`).
    pub name: String,
    /// How many parents it has.
    pub depth: usize,
    /// Notes with the tag or one nested in it.
    pub count: usize,
    pub has_children: bool,
}

#[derive(Default)]
pub struct TagsPanel {
    /// Every tag, parents before their children, each level A to Z.
    pub rows: Vec<TagRow>,
    /// What `rows` was built from: the index's generation and the templates folder.
    built: Option<(u64, PathBuf)>,
    /// Tags whose notes are listed under them.
    pub open: HashSet<String>,
    pub filter: TextEdit,
}

/// A tag as the panel shows it: its parts, without empty ones (`a//b/` is `a/b`).
pub fn tidy_tag(tag: &str) -> String {
    tag.split('/')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether `tag` (tidied) is `parent` or nested in it.
fn under(tag: &str, parent: &str) -> bool {
    tag == parent
        || tag
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Tags with their counts, parents (named or not) before children, in one pass over `tags`
/// (each tag with the notes that have it). A tag counts its own notes and its nested tags',
/// each note once; notes `keep` leaves out aren't counted, and tags left with none go.
pub fn tag_rows<'a>(
    tags: impl IntoIterator<Item = (&'a str, impl IntoIterator<Item = &'a PathBuf>)>,
    keep: impl Fn(&Path) -> bool,
) -> Vec<TagRow> {
    let mut notes: HashMap<String, HashSet<&'a PathBuf>> = HashMap::new();
    for (tag, paths) in tags {
        let tag = tidy_tag(tag);
        if tag.is_empty() {
            continue;
        }
        let kept: Vec<&PathBuf> = paths.into_iter().filter(|p| keep(p)).collect();
        // The tag itself and each parent (`a/b/c` also counts in `a/b` and `a`).
        let mut ends: Vec<usize> = tag.match_indices('/').map(|(i, _)| i).collect();
        ends.push(tag.len());
        for end in ends {
            notes
                .entry(tag[..end].to_owned())
                .or_default()
                .extend(kept.iter().copied());
        }
    }
    let mut rows: Vec<TagRow> = notes
        .into_iter()
        .filter(|(_, set)| !set.is_empty())
        .map(|(tag, set)| TagRow {
            name: tag.rsplit('/').next().unwrap_or(&tag).to_owned(),
            depth: tag.matches('/').count(),
            count: set.len(),
            has_children: false,
            tag,
        })
        .collect();
    // Parents come right before their children: `/` sorts before every other character.
    rows.sort_by_cached_key(|r| r.tag.replace('/', "\u{0}"));
    for i in 0..rows.len() {
        let next_is_child = rows
            .get(i + 1)
            .is_some_and(|n| n.tag.len() > rows[i].tag.len() && under(&n.tag, &rows[i].tag));
        rows[i].has_children = next_is_child;
    }
    rows
}

/// The rows a filter shows: tags containing it (ignoring case), with their parents so they
/// stay in place.
pub fn filter_tag_rows<'a>(rows: &'a [TagRow], filter: &str) -> Vec<&'a TagRow> {
    let q = filter.trim().trim_start_matches('#').to_lowercase();
    if q.is_empty() {
        return rows.iter().collect();
    }
    // Each match and its parents, found once each.
    let mut shown: HashSet<&str> = HashSet::new();
    for r in rows.iter().filter(|r| r.tag.contains(&q)) {
        shown.insert(&r.tag);
        for (i, _) in r.tag.match_indices('/') {
            shown.insert(&r.tag[..i]);
        }
    }
    rows.iter()
        .filter(|r| shown.contains(r.tag.as_str()))
        .collect()
}

/// The heading the cursor is under: the last one at or above its line.
pub fn current_heading(headings: &[HeadingAnchor], cursor_byte: usize) -> Option<usize> {
    headings.iter().rposition(|h| h.byte_offset <= cursor_byte)
}

impl AppState {
    /// Whether a note is in the templates folder, however the folder is written (`Templates`,
    /// `./templates/`), as property tables and the template picker read it.
    fn in_templates(&self, rel: &Path) -> bool {
        let folder = doc_storage::normalize_slash_path(&self.kernel.config.notes.templates_folder)
            .to_lowercase();
        let folder = folder.trim_start_matches("./").trim_matches('/');
        if folder.is_empty() || folder == "." {
            return false;
        }
        let rel = doc_storage::normalize_slash_path(rel).to_lowercase();
        under(&rel, folder)
    }

    /// Bring the Tags panel's rows up to date with the index (cheap when nothing changed).
    /// Notes in the templates folder aren't counted, so templates' tags don't show as real.
    pub fn refresh_tags_panel(&mut self) -> bool {
        let built = (
            self.kernel.index.properties_generation(),
            self.kernel.config.notes.templates_folder.clone(),
        );
        if self.tags_panel.built.as_ref() == Some(&built) {
            return false;
        }
        let rows = tag_rows(self.kernel.index.tag_sets(), |p| !self.in_templates(p));
        self.tags_panel.rows = rows;
        self.tags_panel.built = Some(built);
        let still: HashSet<&String> = self.tags_panel.rows.iter().map(|r| &r.tag).collect();
        let open: HashSet<String> = self
            .tags_panel
            .open
            .iter()
            .filter(|t| still.contains(t))
            .cloned()
            .collect();
        self.tags_panel.open = open;
        true
    }

    /// A tag's notes for the panel, templates left out, in path order.
    pub fn tag_notes(&self, tag: &str) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self
            .kernel
            .index
            .tag_sets()
            .filter(|(t, _)| under(&tidy_tag(t), tag))
            .flat_map(|(_, set)| set.iter())
            .filter(|p| !self.in_templates(p))
            .collect::<HashSet<&PathBuf>>()
            .into_iter()
            .cloned()
            .collect();
        out.sort_by_cached_key(|p| doc_storage::normalize_slash_path(p).to_lowercase());
        out
    }

    /// Open or close the list of notes under a tag.
    pub fn toggle_tag(&mut self, tag: &str) {
        if !self.tags_panel.open.remove(tag) {
            self.tags_panel.open.insert(tag.to_owned());
        }
    }

    /// Show the Tags panel in the left sidebar.
    pub fn show_tags_panel(&mut self, tx: &mut Tx) {
        self.layout.sidebar_open = true;
        self.layout.sidebar_mode = SidebarMode::Tags;
        self.refresh_tags_panel();
        self.tags_panel.filter.focused = true;
        tx.focus(TAGS_FILTER_KEY, false);
        self.save_current_session();
    }

    /// Show the Outline tab in the inspector.
    pub fn show_outline(&mut self) {
        self.layout.backlinks_open = true;
        self.layout.inspector_tab = InspectorTab::Outline;
        self.save_current_session();
    }

    /// The open note's headings, from the editor's text as it is now (the prepared preview
    /// trails typing by a moment), so the marked heading and a jump match what is on screen.
    pub fn outline(&self) -> Vec<HeadingAnchor> {
        match self.active_edit() {
            Some(edit) => doc_markdown::parse_headings(&edit.text),
            None => self
                .active_buffer()
                .map(|b| b.prepared.headings.clone())
                .unwrap_or_default(),
        }
    }

    /// Jump the open note to one of its headings: the editor's cursor goes to its line, and
    /// the editor and preview scroll there.
    pub fn jump_to_heading(&mut self, line: usize, tx: &mut Tx) {
        let Some(rel) = self.active_buffer().map(|b| b.rel_path.clone()) else {
            return;
        };
        self.open_note_and_scroll(&rel, Some(NoteJump::Line(line)), tx);
    }
}

/// The Tags panel's filter field.
pub const TAGS_FILTER_KEY: &str = "tags-filter";

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(tags: &[(&str, &[&str])]) -> Vec<TagRow> {
        let map: Vec<(&str, Vec<PathBuf>)> = tags
            .iter()
            .map(|(t, notes)| (*t, notes.iter().map(PathBuf::from).collect()))
            .collect();
        tag_rows(map.iter().map(|(t, n)| (*t, n.iter())), |p| {
            !p.starts_with("Templates")
        })
    }

    #[test]
    fn nested_tags_sit_under_their_parents() {
        let r = rows(&[
            ("project/alpha", &["A.md", "B.md"]),
            ("project", &["B.md", "C.md"]),
            ("project-x", &["D.md"]),
            ("area/work/q1", &["E.md"]),
            ("draft", &["Templates/Note.md"]),
        ]);
        let shown: Vec<(&str, usize, usize, bool)> = r
            .iter()
            .map(|r| (r.tag.as_str(), r.depth, r.count, r.has_children))
            .collect();
        assert_eq!(
            shown,
            [
                // A parent nobody tags directly still shows, counting its children's notes.
                ("area", 0, 1, true),
                ("area/work", 1, 1, true),
                ("area/work/q1", 2, 1, false),
                // B.md has both tags and counts once; `project-x` isn't nested in it.
                ("project", 0, 3, true),
                ("project/alpha", 1, 2, false),
                ("project-x", 0, 1, false),
                // `draft` is only on a template, so it isn't shown.
            ]
        );
        assert_eq!(r[4].name, "alpha");
    }

    #[test]
    fn odd_tags_and_many_tags() {
        // Empty parts are dropped: `a//b` sits under `a`, and `x/` is `x`.
        let r = rows(&[("a//b", &["A.md"]), ("x/", &["X.md"]), ("x", &["Y.md"])]);
        let shown: Vec<(&str, &str, usize, usize)> = r
            .iter()
            .map(|r| (r.tag.as_str(), r.name.as_str(), r.depth, r.count))
            .collect();
        assert_eq!(
            shown,
            [("a", "a", 0, 1), ("a/b", "b", 1, 1), ("x", "x", 0, 2)]
        );

        // 2,000 tags over 2,000 notes build in one pass, and a filter is quick.
        let names: Vec<String> = (0..2000).map(|i| format!("t{}/n{i}", i % 50)).collect();
        let notes: Vec<Vec<PathBuf>> = (0..2000)
            .map(|i| vec![PathBuf::from(format!("{i}.md"))])
            .collect();
        let start = std::time::Instant::now();
        let r = tag_rows(
            names
                .iter()
                .map(|n| n.as_str())
                .zip(notes.iter().map(|n| n.iter())),
            |_| true,
        );
        let shown = filter_tag_rows(&r, "t");
        assert_eq!(r.len(), 2050);
        assert_eq!(shown.len(), 2050);
        assert!(
            start.elapsed() < std::time::Duration::from_millis(150),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_filter_keeps_matches_and_their_parents() {
        let r = rows(&[
            ("project/alpha", &["A.md"]),
            ("project/beta", &["B.md"]),
            ("alphabet", &["C.md"]),
        ]);
        let tags = |f: &str| -> Vec<String> {
            filter_tag_rows(&r, f)
                .iter()
                .map(|r| r.tag.clone())
                .collect()
        };
        assert_eq!(tags("#ALPHA"), ["alphabet", "project", "project/alpha"]);
        assert_eq!(
            tags(""),
            ["alphabet", "project", "project/alpha", "project/beta"]
        );
        assert!(tags("zzz").is_empty());
    }

    #[test]
    fn the_current_heading_is_the_last_one_above_the_cursor() {
        let h = doc_markdown::parse_headings("intro\n# A\ntext\n## B\nmore\n");
        assert_eq!(current_heading(&h, 0), None);
        assert_eq!(current_heading(&h, 6), Some(0));
        assert_eq!(current_heading(&h, 14), Some(0));
        assert_eq!(current_heading(&h, 15), Some(1));
        assert_eq!(current_heading(&h, 999), Some(1));
    }

    mod e2e {
        use std::path::Path;

        use rune::{Env, Runtime};

        use crate::state::{AppState, InspectorTab, SidebarMode};
        use crate::views::shell::app_view;

        fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
            for _ in 0..3 {
                *t += 0.016;
                rt.frame(*t);
            }
        }

        fn texts(rt: &Runtime<AppState>) -> Vec<String> {
            rt.elements().into_iter().filter_map(|e| e.text).collect()
        }

        fn has(rt: &Runtime<AppState>, key: &str) -> bool {
            rt.elements().iter().any(|e| e.key.as_deref() == Some(key))
        }

        fn vault(files: &[(&str, &str)]) -> (tempfile::TempDir, AppState) {
            let dir = tempfile::TempDir::new().unwrap();
            for (path, text) in files {
                let p = dir.path().join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            let mut s = AppState::with_config(
                doc_storage::config::AppConfig::default(),
                Box::new(doc_kernel::NoopPluginRuntime),
            );
            s.persist_enabled = false;
            s.open_vault_path(dir.path().to_path_buf());
            s.kernel.config.view_mode = doc_storage::config::ViewMode::Split;
            (dir, s)
        }

        /// Through the main window: the sidebar's Tags switch lists the vault's tags, a click
        /// on a tag lists its notes, a click on a note opens it, and a new tag shows up.
        #[test]
        fn tags_list_their_notes_and_open_them() {
            let (_dir, mut s) = vault(&[
                ("Welcome.md", "# Welcome"),
                ("Acme.md", "---\ntags: [competitor]\n---\n# Acme"),
                ("Notes/Initech.md", "# Initech\n#competitor/smb and #idea"),
                (
                    "Templates/Competitor.md",
                    "---\ntags: [competitor, template-only]\n---\n",
                ),
            ]);
            s.open_note(Path::new("Welcome.md"), None);
            s.layout.sidebar_open = true;
            let mut t = 0.0;
            let mut rt = Runtime::new(s, app_view, (1400.0, 800.0), Env::default());
            frames(&mut rt, &mut t);
            rt.click("sidebar-mode-tags");
            frames(&mut rt, &mut t);
            assert_eq!(rt.state.layout.sidebar_mode, SidebarMode::Tags);
            let shown: Vec<(String, usize, usize)> = rt
                .state
                .tags_panel
                .rows
                .iter()
                .map(|r| (r.tag.clone(), r.depth, r.count))
                .collect();
            // The template's notes aren't counted, and its own tag doesn't show.
            assert_eq!(
                shown,
                [
                    ("competitor".to_owned(), 0, 2),
                    ("competitor/smb".to_owned(), 1, 1),
                    ("idea".to_owned(), 0, 1)
                ]
            );
            assert!(texts(&rt).iter().any(|x| x == "smb"), "{:?}", texts(&rt));
            assert!(!has(&rt, "tag-note:0:competitor"));

            rt.click("tag:competitor");
            frames(&mut rt, &mut t);
            assert!(has(&rt, "tag-note:1:competitor"));
            assert!(
                texts(&rt).iter().any(|x| x == "Initech"),
                "{:?}",
                texts(&rt)
            );
            // Initech is second, by path (Acme.md, Notes/Initech.md).
            rt.click("tag-note:1:competitor");
            frames(&mut rt, &mut t);
            assert_eq!(
                rt.state.active_buffer().unwrap().rel_path,
                Path::new("Notes/Initech.md")
            );

            // The filter keeps matches and their parents.
            rt.update(|s, _| s.tags_panel.filter = rune::TextEdit::new("sm"));
            frames(&mut rt, &mut t);
            assert!(has(&rt, "tag:competitor") && has(&rt, "tag:competitor/smb"));
            assert!(!has(&rt, "tag:idea"));
            rt.update(|s, _| s.tags_panel.filter = rune::TextEdit::new(""));

            // Typing a new tag into a note adds it once the note is indexed.
            rt.update(|s, _| {
                let edit = s.active_edit_mut().unwrap();
                edit.replace_text_recorded("# Initech\n#competitor/smb #research");
                s.on_active_buffer_changed();
                // The app polls every frame.
                s.poll();
            });
            frames(&mut rt, &mut t);
            assert!(has(&rt, "tag:research"), "{:?}", texts(&rt));
            assert!(!has(&rt, "tag:idea"), "a tag no note has any more goes");
        }

        /// The templates folder is left out however it is written, a tag that looks like a
        /// row key can't take another row's place, and another vault starts with no filter.
        #[test]
        fn templates_keys_and_vault_switches() {
            let (_dir, mut s) = vault(&[
                ("A.md", "#a"),
                ("B.md", "#a-note-0"),
                ("Templates/T.md", "#tmpl"),
            ]);
            for folder in ["./Templates", "templates/", "Templates"] {
                s.kernel.config.notes.templates_folder = folder.into();
                s.refresh_tags_panel();
                let tags: Vec<&str> = s.tags_panel.rows.iter().map(|r| r.tag.as_str()).collect();
                assert_eq!(tags, ["a", "a-note-0"], "templates folder {folder}");
            }
            s.layout.sidebar_open = true;
            s.layout.sidebar_mode = SidebarMode::Tags;
            s.tags_panel.open.insert("a".into());
            s.tags_panel.filter = rune::TextEdit::new("a");
            let mut t = 0.0;
            let mut rt = Runtime::new(s, app_view, (1400.0, 800.0), Env::default());
            frames(&mut rt, &mut t);
            let keys: Vec<String> = rt
                .elements()
                .into_iter()
                .filter_map(|e| e.key)
                .filter(|k| k.starts_with("tag"))
                .collect();
            let rows: Vec<&str> = keys
                .iter()
                .map(String::as_str)
                .filter(|k| k.starts_with("tag:") || k.starts_with("tag-note:"))
                .collect();
            // The tag `a-note-0` and `a`'s first note each have their own key.
            assert_eq!(rows, ["tag:a", "tag-note:0:a", "tag:a-note-0"]);
            assert!(keys.iter().all(|k| !k.contains("#dup")), "{keys:?}");

            let other = tempfile::TempDir::new().unwrap();
            std::fs::write(other.path().join("N.md"), "#zeta").unwrap();
            rt.update(|s, _| s.open_vault_path(other.path().to_path_buf()));
            assert!(rt.state.tags_panel.filter.text.is_empty());
            assert!(rt.state.tags_panel.open.is_empty());
        }

        /// The outline follows the editor's text at once, before the note is prepared again.
        #[test]
        fn the_outline_follows_typing_before_the_preview_does() {
            let note = "# A\ntext\n## B\n";
            let (_dir, mut s) = vault(&[("Plan.md", note)]);
            s.open_note(Path::new("Plan.md"), None);
            let mut t = 0.0;
            let mut rt = Runtime::new(s, app_view, (1400.0, 800.0), Env::default());
            frames(&mut rt, &mut t);
            // Ten lines pasted above B, typed (so the preview waits for a pause).
            rt.update(|s, tx| {
                let edit = s.active_edit_mut().unwrap();
                let text = note.replace("text\n", &"line\n".repeat(10));
                edit.replace_text_recorded(&text);
                s.on_active_buffer_typed(tx);
            });
            let b = rt.state.outline()[1].clone();
            assert_eq!(b.line, 12);
            rt.update(|s, tx| s.jump_to_heading(b.line, tx));
            let edit = rt.state.active_edit().unwrap();
            assert_eq!(&edit.text[edit.focus..], "## B\n");
        }

        /// Through the main window: the inspector's Outline tab lists the note's headings,
        /// marks the one the cursor is under, and a click moves the cursor there.
        #[test]
        fn the_outline_jumps_to_a_heading() {
            let note = "---\n# owner: me\n---\n# Plan\nIntro\n## Goals\ntext\n```\n# not a heading\n```\n### Later\nend\n";
            let (_dir, mut s) = vault(&[("Plan.md", note)]);
            s.open_note(Path::new("Plan.md"), None);
            let mut t = 0.0;
            let mut rt = Runtime::new(s, app_view, (1400.0, 800.0), Env::default());
            frames(&mut rt, &mut t);
            rt.update(|s, _| s.layout.backlinks_open = true);
            frames(&mut rt, &mut t);
            rt.click("inspector-tab-outline");
            frames(&mut rt, &mut t);
            assert_eq!(rt.state.layout.inspector_tab, InspectorTab::Outline);
            assert!(
                texts(&rt).iter().any(|x| x == "HEADINGS (3)"),
                "{:?}",
                texts(&rt)
            );
            assert!(has(&rt, "outline-item-2") && !has(&rt, "outline-item-3"));

            rt.click("outline-item-1");
            frames(&mut rt, &mut t);
            let edit = rt.state.active_edit().unwrap();
            assert_eq!(edit.focus, note.find("## Goals").unwrap());
            assert_eq!(
                super::current_heading(&rt.state.outline(), edit.focus),
                Some(1)
            );

            // A new heading shows once the note is prepared again.
            rt.update(|s, _| {
                let edit = s.active_edit_mut().unwrap();
                let text = format!("{}## Added\n", edit.text);
                edit.replace_text_recorded(&text);
                s.on_active_buffer_changed();
            });
            frames(&mut rt, &mut t);
            assert!(texts(&rt).iter().any(|x| x == "Added"), "{:?}", texts(&rt));

            // The command palette's View: Show Outline opens the tab too.
            rt.update(|s, tx| {
                s.layout.backlinks_open = false;
                s.execute_command(doc_kernel::core_commands::SHOW_OUTLINE, tx);
            });
            assert!(rt.state.layout.backlinks_open);
        }
    }
}
