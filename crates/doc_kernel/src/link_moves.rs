//! Keeping links pointing where they did when notes move: a rename, a move to another
//! folder, or a whole folder renamed.
//!
//! Before the move, [`WorkspaceKernel::gather_link_fixes`] notes each link that may need
//! rewriting and the note it means: `[[links]]` to a moved note (or to a note whose name a
//! moved note takes), standard Markdown links to a moved note, and a moved note's own
//! Markdown links (relative paths that may no longer reach their notes from its new folder).
//! After it, [`retargeted_text`] rewrites only the links that no longer go where they did,
//! keeping how each was written.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use doc_markdown::note_edit::wikilink_target_edits;
use doc_markdown::note_links::{apply_edits, markdown_note_link_edits, note_destination};
use doc_markdown::{
    LinkBase, note_link_candidates, note_link_destination, parse_markdown_note_links,
    parse_wikilinks,
};
use doc_storage::{Result, is_markdown_path, normalize_slash_path, note_title};

use crate::index::{LinkKind, VaultIndex};
use crate::workspace::WorkspaceKernel;

/// A link that may need rewriting when notes move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkToFix {
    /// Where the whole link is in its note's text.
    pub range: Range<usize>,
    /// The note it meant before the move.
    pub meant: PathBuf,
    /// For a Markdown link, what its path was counted from; `None` for a `[[link]]`.
    pub base: Option<LinkBase>,
}

/// Per note (by its path before the move), the links in it that may need rewriting.
pub(crate) type LinkFixes = Vec<(PathBuf, Vec<LinkToFix>)>;

/// Where `path` is after `moves` (pairs of old and new note paths).
pub(crate) fn moved_path(moves: &[(PathBuf, PathBuf)], path: &Path) -> PathBuf {
    moves
        .iter()
        .find(|(old, _)| old == path)
        .map_or_else(|| path.to_path_buf(), |(_, new)| new.clone())
}

/// What a rename made in the app did besides moving the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkedRename {
    /// Where the note or folder is now.
    pub to: PathBuf,
    /// The notes whose links were rewritten, each with the open tab it went to, if any.
    pub updated: Vec<(PathBuf, Option<usize>)>,
    /// Notes whose links couldn't be rewritten, with why.
    pub failed: Vec<(PathBuf, String)>,
}

impl WorkspaceKernel {
    /// The links that may need rewriting if the notes in `moves` (old path, new path) moved,
    /// gathered before they move, and the notes among them that can't take an edit (an open
    /// note in conflict with its file) though a link in them points at a moved note.
    pub(crate) fn gather_link_fixes(
        &self,
        moves: &[(PathBuf, PathBuf)],
    ) -> (LinkFixes, Vec<PathBuf>) {
        let moved: HashSet<&Path> = moves.iter().map(|(old, _)| old.as_path()).collect();
        // Each moved note, and each note whose name a moved note takes (its `[[Name]]`
        // links might go to the moved note now).
        let mut watched: BTreeSet<PathBuf> = moved.iter().map(|p| p.to_path_buf()).collect();
        for (_, new) in moves {
            watched.extend(self.index.notes_with_stem(&note_title(new)).iter().cloned());
        }
        let mut sources: BTreeSet<PathBuf> = watched
            .iter()
            .flat_map(|w| self.index.backlinks_for(w))
            .map(|b| b.source_path)
            .collect();
        let new_paths: HashSet<String> = moves
            .iter()
            .map(|(_, new)| normalize_slash_path(new).to_lowercase())
            .collect();
        for c in self.index.note_connections() {
            // Backlinks leave out embeds (`![[Note]]`), which must follow the note too.
            let embeds = c.embeds.iter().any(|t| {
                self.index
                    .resolve_wikilink(t)
                    .is_some_and(|m| watched.contains(&m))
            });
            // A Markdown link that would reach a moved note's new place before the note it
            // goes to now (beside the linking note, before the vault's top).
            let taken = c.link_targets().any(|(t, kind)| {
                kind == LinkKind::Markdown
                    && note_link_candidates(c.rel_path, t)
                        .iter()
                        .any(|(p, _)| new_paths.contains(&normalize_slash_path(p).to_lowercase()))
            });
            if embeds || taken {
                sources.insert(c.rel_path.to_path_buf());
            }
        }
        // A moved note's own relative links.
        sources.extend(moved.iter().map(|p| p.to_path_buf()));

        let mut fixes = Vec::new();
        let mut conflicts = Vec::new();
        for source in &sources {
            let Ok(text) = self.current_text(source) else {
                continue;
            };
            let mut links: Vec<LinkToFix> = parse_wikilinks(&text)
                .into_iter()
                .filter(|l| !l.target.trim().is_empty())
                .filter_map(|l| {
                    let meant = self.index.resolve_wikilink(&l.target)?;
                    watched.contains(&meant).then_some(LinkToFix {
                        range: l.byte_range,
                        meant,
                        base: None,
                    })
                })
                .collect();
            // Every Markdown link that goes somewhere: which ones change is worked out after
            // the move (a moved note's own links, links the move takes over).
            links.extend(
                parse_markdown_note_links(&text)
                    .into_iter()
                    .filter_map(|l| {
                        let (meant, base) =
                            self.index.resolve_markdown_link_base(source, &l.path)?;
                        Some(LinkToFix {
                            range: l.byte_range,
                            meant,
                            base: Some(base),
                        })
                    }),
            );
            if links.is_empty() {
                continue;
            }
            // A note that can't take the edit would leave its links broken.
            let source_moves = moved.contains(source.as_path());
            if let Some(idx) = self.buffers.position_by_path(source)
                && self.buffers.buffers[idx].conflict_on_disk
                && links.iter().any(|l| {
                    moved.contains(l.meant.as_path()) || (source_moves && l.base.is_some())
                })
            {
                conflicts.push(source.clone());
            }
            fixes.push((source.clone(), links));
        }
        (fixes, conflicts)
    }

    /// Rename or move a note or folder as [`Self::rename_entry`] does, then rewrite the links
    /// that would otherwise stop going where they did (`[[links]]` and Markdown links to the
    /// notes moved, and the moved notes' own relative Markdown links), keeping how each was
    /// written. Links that still go to the same note are left as they are. A note whose
    /// links can't be rewritten (open and in conflict with its file) is listed in `failed`;
    /// the move itself still happens.
    pub fn rename_entry_with_links(
        &mut self,
        old_rel: &Path,
        new_rel: &Path,
    ) -> Result<LinkedRename> {
        let old_clean = doc_storage::vault::normalize_safe_rel_path(old_rel)?;
        let new_clean = doc_storage::vault::normalize_safe_rel_path(new_rel)?;
        let is_note = self.index.contains_note(&old_clean);
        let moves_to = |kernel: &Self, to: &Path| -> Vec<(PathBuf, PathBuf)> {
            if is_note {
                return vec![(old_clean.clone(), to.to_path_buf())];
            }
            kernel
                .index
                .all_notes()
                .into_iter()
                .filter_map(|p| {
                    let rest = p.strip_prefix(&old_clean).ok()?.to_path_buf();
                    Some((p, to.join(rest)))
                })
                .collect()
        };
        // Where the store will put it: a note keeps being a note (`Roadmap` → `Roadmap.md`).
        let expected = if is_note && !is_markdown_path(&new_clean) {
            let mut os = new_clean.clone().into_os_string();
            os.push(".md");
            PathBuf::from(os)
        } else {
            new_clean.clone()
        };
        let before = moves_to(self, &expected);
        let (fixes, _) = self.gather_link_fixes(&before);
        let renamed = self.rename_entry(old_rel, new_rel)?;
        // The new paths as the store made them.
        let moves: Vec<(PathBuf, PathBuf)> = before
            .into_iter()
            .map(|(old, _)| {
                let new = if is_note {
                    renamed.clone()
                } else {
                    renamed.join(old.strip_prefix(&old_clean).unwrap_or(&old))
                };
                (old, new)
            })
            .collect();
        let mut out = LinkedRename {
            to: renamed,
            ..LinkedRename::default()
        };
        if moves.iter().all(|(old, new)| old == new) {
            return Ok(out);
        }
        for (source, links) in fixes {
            let source_now = moved_path(&moves, &source);
            let Ok(text) = self.current_text(&source_now) else {
                continue;
            };
            let Some(next) = retargeted_text(&self.index, &source, &text, &links, &moves) else {
                continue;
            };
            match self.write_agent_text(source_now.clone(), &next) {
                Ok(w) => out.updated.push((w.rel_path, w.buffer_index)),
                Err(e) => out.failed.push((source_now, e.to_string())),
            }
        }
        Ok(out)
    }
}

/// The text of the note that was at `source` (`text`), with its `links` (gathered before
/// `moves`) rewritten to keep meaning the notes they meant, resolved against `index` (with
/// the moves made); `None` if nothing in it changes. A link that still goes to its note is
/// left alone (a Markdown link to a moved note also needs the name's case as it is now).
pub(crate) fn retargeted_text(
    index: &VaultIndex,
    source: &Path,
    text: &str,
    links: &[LinkToFix],
    moves: &[(PathBuf, PathBuf)],
) -> Option<String> {
    let source_now = moved_path(moves, source);
    let mut targets: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut edits = wikilink_target_edits(text, |l| {
        let fix = links
            .iter()
            .find(|f| f.base.is_none() && f.range == l.byte_range)?;
        let meant = moved_path(moves, &fix.meant);
        // Still pointing where it meant to (a case-only rename, an untouched note).
        if index.resolve_wikilink(&l.target).as_deref() == Some(meant.as_path()) {
            return None;
        }
        targets
            .entry(meant.clone())
            .or_insert_with(|| index.link_target_for(&meant))
            .clone()
    });
    edits.extend(markdown_note_link_edits(text, |l| {
        let fix = links.iter().find(|f| f.range == l.byte_range)?;
        let base = fix.base?;
        let was_moved = moves.iter().any(|(old, _)| *old == fix.meant);
        let meant = moved_path(moves, &fix.meant);
        let goes_to = |path: &str| index.resolve_markdown_link(&source_now, path);
        let exact = || {
            note_link_candidates(&source_now, &l.path)
                .iter()
                .any(|(p, _)| *p == meant)
        };
        if goes_to(&l.path).as_deref() == Some(meant.as_path()) && (!was_moved || exact()) {
            return None;
        }
        // Written from the same place as before if that reaches the note, else from the
        // note's folder, else from the top.
        let mut bases = vec![base];
        for b in [LinkBase::NoteFolder, LinkBase::VaultTop, LinkBase::Absolute] {
            if !bases.contains(&b) {
                bases.push(b);
            }
        }
        bases.into_iter().find_map(|b| {
            let dest = note_link_destination(l, &source_now, &meant, b);
            let (path, _) = note_destination(&dest)?;
            (goes_to(&path).as_deref() == Some(meant.as_path())).then_some(dest)
        })
    }));
    if edits.is_empty() {
        return None;
    }
    let next = apply_edits(text, edits);
    (next != text).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::PlannedChange;
    use crate::graph::GraphFilter;
    use std::fs;
    use tempfile::TempDir;

    fn kernel_with(files: &[(&str, &str)]) -> (TempDir, WorkspaceKernel) {
        let dir = TempDir::new().unwrap();
        for (rel, content) in files {
            let p = dir.path().join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();
        (dir, k)
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn read(dir: &TempDir, rel: &str) -> String {
        fs::read_to_string(dir.path().join(rel)).unwrap()
    }

    const LINKER: &str = "# Linker\n\
        Plain [one](../Other.md), heading [two](../sub/Other%20Note.md#Heading),\n\
        angle [three](<../Other Note.md>) and web [site](https://example.com/Other.md).\n";

    fn vault() -> (TempDir, WorkspaceKernel) {
        kernel_with(&[
            ("Notes/Linker.md", LINKER),
            ("Other.md", "# Other\n"),
            ("Other Note.md", "# Other Note\n"),
            ("sub/Other Note.md", "# Heading\n"),
        ])
    }

    #[test]
    fn markdown_links_count_in_backlinks_outgoing_and_the_graph() {
        let (_d, k) = vault();
        let back = |n: &str| k.index.backlinks_for(Path::new(n));
        assert_eq!(back("Other.md").len(), 1);
        assert_eq!(back("Other.md")[0].source_path, p("Notes/Linker.md"));
        assert_eq!(back("Other.md")[0].raw_link, "[one](../Other.md)");
        assert_eq!(back("Other Note.md").len(), 1);
        assert_eq!(back("sub/Other Note.md").len(), 1);
        let out = k.index.outgoing_for(Path::new("Notes/Linker.md"));
        let got: Vec<_> = out
            .iter()
            .map(|l| {
                (
                    l.raw_target.as_str(),
                    l.kind,
                    l.heading.as_deref(),
                    l.resolved_path.clone(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("../Other.md", LinkKind::Markdown, None, Some(p("Other.md"))),
                (
                    "../sub/Other Note.md",
                    LinkKind::Markdown,
                    Some("Heading"),
                    Some(p("sub/Other Note.md"))
                ),
                (
                    "../Other Note.md",
                    LinkKind::Markdown,
                    None,
                    Some(p("Other Note.md"))
                ),
            ],
            "the web link isn't a note link"
        );
        let graph = k.vault_graph(&GraphFilter::default());
        let id = |n: &str| graph.node(&crate::graph::VaultGraph::note_id(Path::new(n)));
        let linker = id("Notes/Linker.md").unwrap();
        for target in ["Other.md", "Other Note.md", "sub/Other Note.md"] {
            let t = id(target).unwrap();
            assert!(
                graph.edges.iter().any(|e| e.from == linker && e.to == t),
                "{target}"
            );
        }
    }

    #[test]
    fn a_link_beside_the_note_wins_over_one_from_the_top() {
        let (_d, k) = kernel_with(&[
            ("A/Note.md", "[x](Other.md) [y](/Other.md) [z](A/Other.md)"),
            ("A/Other.md", ""),
            ("Other.md", ""),
        ]);
        let out: Vec<_> = k
            .index
            .outgoing_for(Path::new("A/Note.md"))
            .into_iter()
            .map(|l| l.resolved_path.unwrap())
            .collect();
        assert_eq!(out, [p("A/Other.md"), p("Other.md"), p("A/Other.md")]);
    }

    #[test]
    fn checking_links_reports_a_markdown_link_to_a_missing_note() {
        let (_d, k) = vault();
        let text = "[ok](../Other.md) [gone](../Othr.md#Top) [web](https://x.org/a.md)";
        let issues = k.lint_links_in(text, Some(Path::new("Notes/Linker.md")));
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].raw, "[gone](../Othr.md#Top)");
        assert!(
            issues[0]
                .suggestions
                .contains(&"[gone](../Other.md#Top)".to_owned()),
            "{:?}",
            issues[0].suggestions
        );
        // Without the note, paths count from the vault's top.
        assert_eq!(k.lint_links("[a](Other.md) [b](Nope.md)").len(), 1);
    }

    #[test]
    fn renaming_rewrites_markdown_links_keeping_their_style() {
        let (dir, mut k) = vault();
        k.api_rename("sub/Other Note.md", "sub/Renamed Note")
            .unwrap();
        k.api_rename("Other Note.md", "Fresh Idea").unwrap();
        let r = k.api_rename("Other.md", "Elsewhere/Moved").unwrap();
        assert_eq!(r.updated.len(), 1);
        assert_eq!(
            read(&dir, "Notes/Linker.md"),
            "# Linker\n\
             Plain [one](../Elsewhere/Moved.md), heading [two](../sub/Renamed%20Note.md#Heading),\n\
             angle [three](<../Fresh Idea.md>) and web [site](https://example.com/Other.md).\n"
        );
        assert_eq!(
            k.index.backlinks_for(Path::new("Elsewhere/Moved.md")).len(),
            1
        );
    }

    #[test]
    fn a_moved_note_keeps_its_own_relative_links_and_its_backlinks() {
        let (dir, mut k) = kernel_with(&[
            (
                "Projects/Plan.md",
                "[spec](Spec.md) [top](../Index.md) [w](https://a.org)\n[[Index]]\n",
            ),
            ("Projects/Spec.md", "Back to [the plan](./Plan.md#Goals).\n"),
            ("Index.md", "See [plan](Projects/Plan.md).\n"),
        ]);
        let preview = k
            .preview_rename("Projects/Plan.md", "Archive/2026/Plan")
            .unwrap();
        let PlannedChange::Rename { links_in, .. } = &preview else {
            panic!()
        };
        assert_eq!(links_in, &[p("Index.md"), p("Projects/Spec.md")]);
        k.api_rename("Projects/Plan.md", "Archive/2026/Plan")
            .unwrap();
        assert_eq!(
            read(&dir, "Archive/2026/Plan.md"),
            "[spec](../../Projects/Spec.md) [top](../../Index.md) [w](https://a.org)\n[[Index]]\n"
        );
        assert_eq!(
            read(&dir, "Projects/Spec.md"),
            "Back to [the plan](../Archive/2026/Plan.md#Goals).\n"
        );
        assert_eq!(
            read(&dir, "Index.md"),
            "See [plan](Archive/2026/Plan.md).\n"
        );
        for l in k.index.outgoing_for(Path::new("Archive/2026/Plan.md")) {
            assert!(l.resolved_path.is_some(), "{l:?}");
        }
        assert_eq!(
            k.index
                .backlinks_for(Path::new("Archive/2026/Plan.md"))
                .len(),
            2
        );
    }

    #[test]
    fn a_rename_that_keeps_links_working_changes_no_other_note() {
        let (dir, mut k) = kernel_with(&[
            ("A/Note.md", "[x](Other.md) [y](../B/Far.md)"),
            ("A/Other.md", ""),
            ("B/Far.md", "[back](../A/Note.md)"),
        ]);
        // Same folder: its own relative links still reach their notes.
        let r = k.api_rename("A/Note.md", "Renamed").unwrap();
        assert_eq!(read(&dir, "A/Renamed.md"), "[x](Other.md) [y](../B/Far.md)");
        assert_eq!(read(&dir, "B/Far.md"), "[back](../A/Renamed.md)");
        assert_eq!(r.updated.len(), 1);
    }

    #[test]
    fn a_link_the_new_name_would_take_over_keeps_its_note() {
        let (dir, mut k) = kernel_with(&[
            ("Sub/A.md", "[x](B.md)"),
            ("B.md", "# top B"),
            ("Sub/Old.md", ""),
        ]);
        assert_eq!(
            k.index.resolve_markdown_link(Path::new("Sub/A.md"), "B.md"),
            Some(p("B.md"))
        );
        k.api_rename("Sub/Old.md", "B").unwrap();
        assert_eq!(read(&dir, "Sub/A.md"), "[x](../B.md)");
    }

    #[test]
    fn a_rename_rewriting_a_link_in_agent_instructions_says_so() {
        let (_d, k) = kernel_with(&[
            ("CLAUDE.md", "Read [the plan](Plan.md).\n"),
            ("Plan.md", ""),
        ]);
        let plan = k.preview_rename("Plan", "Roadmap").unwrap();
        let PlannedChange::Rename { links_in, .. } = &plan else {
            panic!()
        };
        assert_eq!(links_in, &[p("CLAUDE.md")]);
        assert!(k.plan_touches_agent_instructions(&plan));
    }

    #[test]
    fn renaming_in_the_app_rewrites_links_to_notes_and_folders() {
        let (dir, mut k) = kernel_with(&[
            (
                "Home.md",
                "[a](Notes/A.md) [[A]] [[Notes/B]] [b](<Notes/B.md#Part>)\n",
            ),
            ("Notes/A.md", "[b](B.md) [home](../Home.md)\n"),
            ("Notes/B.md", ""),
        ]);
        // A note: both kinds of link follow it.
        let r = k
            .rename_entry_with_links(Path::new("Notes/A.md"), Path::new("Notes/Alpha"))
            .unwrap();
        assert_eq!(r.to, p("Notes/Alpha.md"));
        assert_eq!(r.updated.len(), 1);
        assert_eq!(
            read(&dir, "Home.md"),
            "[a](Notes/Alpha.md) [[Alpha]] [[Notes/B]] [b](<Notes/B.md#Part>)\n"
        );
        // A folder: links into it follow (a `[[link]]` as `doc rename` writes it: the shortest
        // name only it has); links inside it, and out of it, still work.
        let r = k
            .rename_entry_with_links(Path::new("Notes"), Path::new("Work"))
            .unwrap();
        assert_eq!(r.to, p("Work"));
        assert_eq!(
            read(&dir, "Home.md"),
            "[a](Work/Alpha.md) [[Alpha]] [[B]] [b](<Work/B.md#Part>)\n"
        );
        assert_eq!(
            read(&dir, "Work/Alpha.md"),
            "[b](B.md) [home](../Home.md)\n"
        );
        assert_eq!(r.updated, [(p("Home.md"), None)]);
        assert!(r.failed.is_empty());
    }

    #[test]
    fn a_wikilink_only_vault_renames_as_before() {
        let (dir, mut k) = kernel_with(&[
            ("A.md", "[[Old]] [[Old#Part|alias]] ![[Old]]"),
            ("Old.md", "[[A]]"),
        ]);
        let r = k.api_rename("Old", "New").unwrap();
        assert_eq!(r.updated.len(), 1);
        assert_eq!(read(&dir, "A.md"), "[[New]] [[New#Part|alias]] ![[New]]");
        assert_eq!(read(&dir, "New.md"), "[[A]]");
    }
}
