//! Keeping links pointing where they did when notes move: a rename, a move to another
//! folder, or a whole folder renamed.
//!
//! Before the move, [`WorkspaceKernel::gather_link_fixes`] notes each link that may need
//! rewriting and the note it means: `[[links]]` to a moved note (or to a note whose name a
//! moved note takes), standard Markdown links to a moved note, and a moved note's own
//! Markdown links (relative paths that may no longer reach their notes from its new folder).
//! After it, [`retargeted_text`] rewrites only the links that no longer go where they did,
//! keeping how each was written, and checks that the text still reads as the same links.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use doc_markdown::note_edit::wikilink_target_edits;
use doc_markdown::note_links::{
    apply_edits, markdown_note_link_edits, note_destination, unescape_destination,
};
use doc_markdown::{
    LinkBase, note_link_candidates, note_link_destination, parse_markdown_note_links,
    parse_wikilinks,
};
use doc_storage::{Result, StorageError, is_markdown_path, normalize_slash_path, note_title};

use crate::index::{LinkKind, VaultIndex};
use crate::workspace::WorkspaceKernel;

/// Characters a `[[link]]` can't hold, so a note or folder can't be named with them when
/// links must follow it.
pub const NOT_IN_LINKED_NAME: [char; 5] = ['[', ']', '|', '#', '^'];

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

/// Notes moving: old path to new path.
#[derive(Debug, Clone, Default)]
pub(crate) struct Moves(HashMap<PathBuf, PathBuf>);

impl Moves {
    pub fn new(pairs: impl IntoIterator<Item = (PathBuf, PathBuf)>) -> Self {
        Self(pairs.into_iter().collect())
    }

    /// Where `path` is after the moves.
    pub fn after(&self, path: &Path) -> PathBuf {
        self.0
            .get(path)
            .cloned()
            .unwrap_or_else(|| path.to_path_buf())
    }

    pub fn moves(&self, path: &Path) -> bool {
        self.0.contains_key(path)
    }

    fn pairs(&self) -> impl Iterator<Item = (&PathBuf, &PathBuf)> {
        self.0.iter()
    }
}

/// What rewriting one note's links comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Retarget {
    /// Every link still goes where it did.
    Unchanged,
    /// The note's new text.
    Changed(String),
    /// A link that needs rewriting can't be (no `[[link]]` can name the note, or the result
    /// wouldn't read as the same links): the note is left as it is.
    Failed(String),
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
    /// The links that may need rewriting if the notes in `moves` moved, gathered before they
    /// move, and the notes among them that can't take an edit (an open note in conflict with
    /// its file) though a link in them points at a moved note.
    pub(crate) fn gather_link_fixes(&self, moves: &Moves) -> (LinkFixes, Vec<PathBuf>) {
        // Each moved note, and each note whose name a moved note takes (its `[[Name]]`
        // links might go to the moved note now).
        let mut watched: HashSet<PathBuf> = moves.pairs().map(|(old, _)| old.clone()).collect();
        let stems: HashSet<String> = moves.pairs().map(|(_, new)| note_title(new)).collect();
        for stem in &stems {
            watched.extend(self.index.notes_with_stem(stem).iter().cloned());
        }
        let mut sources: BTreeSet<PathBuf> = watched
            .iter()
            .flat_map(|w| self.index.backlinks_for(w))
            .map(|b| b.source_path)
            .collect();
        let new_paths: HashSet<String> = moves
            .pairs()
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
        sources.extend(moves.pairs().map(|(old, _)| old.clone()));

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
            let source_moves = moves.moves(source);
            if let Some(idx) = self.buffers.position_by_path(source)
                && self.buffers.buffers[idx].conflict_on_disk
                && links
                    .iter()
                    .any(|l| moves.moves(&l.meant) || (source_moves && l.base.is_some()))
            {
                conflicts.push(source.clone());
            }
            fixes.push((source.clone(), links));
        }
        (fixes, conflicts)
    }

    /// After `moves` were made: rewrite the links gathered in `fixes`, writing each note that
    /// changes with `write`. Returns what each write gave, and the notes whose links couldn't
    /// be rewritten, with why. Notes keep their place in the file list, so it isn't read
    /// again per note.
    pub(crate) fn apply_link_fixes<W>(
        &mut self,
        fixes: LinkFixes,
        moves: &Moves,
        mut write: impl FnMut(&mut Self, &Path, String) -> std::result::Result<W, String>,
    ) -> (Vec<W>, Vec<(PathBuf, String)>) {
        let mut done = Vec::new();
        let mut failed = Vec::new();
        self.defer_file_list = true;
        for (source, links) in fixes {
            let source_now = moves.after(&source);
            let Ok(text) = self.current_text(&source_now) else {
                continue;
            };
            match retargeted_text(&self.index, &source, &text, &links, moves) {
                Retarget::Unchanged => {}
                Retarget::Changed(next) => match write(self, &source_now, next) {
                    Ok(w) => done.push(w),
                    Err(e) => failed.push((source_now, e)),
                },
                Retarget::Failed(why) => failed.push((source_now, why)),
            }
        }
        self.defer_file_list = false;
        let _ = self.refresh_file_list();
        (done, failed)
    }

    /// Rename or move a note or folder as [`Self::rename_entry`] does, then rewrite the links
    /// that would otherwise stop going where they did (`[[links]]` and Markdown links to the
    /// notes moved, and the moved notes' own relative Markdown links), keeping how each was
    /// written. Links that still go to the same note are left as they are. A new name that a
    /// `[[link]]` can't hold ([`NOT_IN_LINKED_NAME`]) is refused before anything changes. A
    /// note whose links can't be rewritten is listed in `failed`, left as it was; the move
    /// itself still happens.
    pub fn rename_entry_with_links(
        &mut self,
        old_rel: &Path,
        new_rel: &Path,
    ) -> Result<LinkedRename> {
        let old_clean = doc_storage::vault::normalize_safe_rel_path(old_rel)?;
        let new_clean = doc_storage::vault::normalize_safe_rel_path(new_rel)?;
        let is_note = self.index.contains_note(&old_clean);
        let has_notes = is_note
            || self
                .index
                .all_notes()
                .iter()
                .any(|p| p.starts_with(&old_clean));
        // The part of the path the rename names (folders it stays in already exist).
        let named = old_clean
            .parent()
            .and_then(|parent| new_clean.strip_prefix(parent).ok())
            .unwrap_or(&new_clean);
        if has_notes
            && let Some(c) = named
                .to_string_lossy()
                .chars()
                .find(|c| NOT_IN_LINKED_NAME.contains(c))
        {
            return Err(StorageError::InvalidName(format!(
                "a name with \u{201c}{c}\u{201d} can't be used: links to it couldn't name it \
                 (avoid [ ] | # ^)"
            )));
        }
        let moves_to = |kernel: &Self, to: &Path| -> Moves {
            if is_note {
                return Moves::new([(old_clean.clone(), to.to_path_buf())]);
            }
            Moves::new(kernel.index.all_notes().into_iter().filter_map(|p| {
                let rest = p.strip_prefix(&old_clean).ok()?.to_path_buf();
                Some((p, to.join(rest)))
            }))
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
        let moves = if is_note {
            Moves::new([(old_clean.clone(), renamed.clone())])
        } else {
            Moves::new(before.pairs().map(|(old, _)| {
                let rest = old.strip_prefix(&old_clean).unwrap_or(old);
                (old.clone(), renamed.join(rest))
            }))
        };
        let mut out = LinkedRename {
            to: renamed,
            ..LinkedRename::default()
        };
        if moves.pairs().all(|(old, new)| old == new) {
            return Ok(out);
        }
        let (updated, failed) = self.apply_link_fixes(fixes, &moves, |k, source, next| {
            k.write_agent_text(source.to_path_buf(), &next)
                .map(|w| (w.rel_path, w.buffer_index))
                .map_err(|e| e.to_string())
        });
        out.updated = updated;
        out.failed = failed;
        out.updated.sort();
        out.failed.sort();
        Ok(out)
    }
}

/// The text of the note that was at `source` (`text`), with its `links` (gathered before
/// `moves`) rewritten to keep meaning the notes they meant, resolved against `index` (with
/// the moves made). A link that still goes to its note is left alone (a Markdown link to a
/// moved note also needs the name's case as it is now). A `[[link]]` written with a path
/// keeps as much of the path as it had, where that still names the note. The new text must
/// read as the same links, in the same places, with only the rewritten ones changed:
/// otherwise nothing is changed and the note is reported.
pub(crate) fn retargeted_text(
    index: &VaultIndex,
    source: &Path,
    text: &str,
    links: &[LinkToFix],
    moves: &Moves,
) -> Retarget {
    let source_now = moves.after(source);
    let by_start: HashMap<(usize, bool), &LinkToFix> = links
        .iter()
        .map(|f| ((f.range.start, f.base.is_some()), f))
        .collect();
    let find = |range: &Range<usize>, markdown: bool| {
        by_start
            .get(&(range.start, markdown))
            .copied()
            .filter(|f| f.range == *range)
    };
    let mut failed: Option<String> = None;
    let mut targets: HashMap<PathBuf, Option<String>> = HashMap::new();
    // What each link should read as afterwards, by where it starts.
    let mut wiki_now: HashMap<usize, String> = HashMap::new();
    let mut edits = wikilink_target_edits(text, |l| {
        let fix = find(&l.byte_range, false)?;
        let meant = moves.after(&fix.meant);
        // Still pointing where it meant to (a case-only rename, an untouched note).
        if index.resolve_wikilink(&l.target).as_deref() == Some(meant.as_path()) {
            return None;
        }
        let target = same_form_target(index, &l.target, &meant).or_else(|| {
            targets
                .entry(meant.clone())
                .or_insert_with(|| index.link_target_for(&meant))
                .clone()
        });
        match &target {
            Some(t) => {
                wiki_now.insert(l.byte_range.start, t.clone());
            }
            None => {
                failed.get_or_insert_with(|| {
                    format!(
                        "no [[link]] can name {}: {} left as written",
                        normalize_slash_path(&meant),
                        l.raw
                    )
                });
            }
        }
        target
    });
    let mut md_now: HashMap<usize, String> = HashMap::new();
    edits.extend(markdown_note_link_edits(text, |l| {
        let fix = find(&l.byte_range, true)?;
        let base = fix.base?;
        let was_moved = moves.moves(&fix.meant);
        let meant = moves.after(&fix.meant);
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
        let dest = bases.into_iter().find_map(|b| {
            let dest = note_link_destination(l, &source_now, &meant, b);
            let url = unescape_destination(&dest, l.angle)?;
            let (path, _) = note_destination(&url)?;
            (goes_to(&path).as_deref() == Some(meant.as_path())).then_some((dest, path))
        });
        match dest {
            Some((dest, path)) => {
                md_now.insert(l.byte_range.start, path);
                Some(dest)
            }
            None => {
                failed.get_or_insert_with(|| {
                    format!(
                        "{} can't be written to reach {}",
                        l.raw,
                        normalize_slash_path(&meant)
                    )
                });
                None
            }
        }
    }));
    if let Some(why) = failed {
        return Retarget::Failed(why);
    }
    if edits.is_empty() {
        return Retarget::Unchanged;
    }
    let next = apply_edits(text, edits);
    if next == text {
        return Retarget::Unchanged;
    }
    // Read back: the same links, in order, each as it was or as rewritten.
    let want_wiki: Vec<String> = parse_wikilinks(text)
        .into_iter()
        .map(|l| {
            wiki_now
                .get(&l.byte_range.start)
                .cloned()
                .unwrap_or(l.target)
        })
        .collect();
    let want_md: Vec<String> = parse_markdown_note_links(text)
        .into_iter()
        .map(|l| md_now.get(&l.byte_range.start).cloned().unwrap_or(l.path))
        .collect();
    let got_wiki: Vec<String> = parse_wikilinks(&next)
        .into_iter()
        .map(|l| l.target)
        .collect();
    let got_md: Vec<String> = parse_markdown_note_links(&next)
        .into_iter()
        .map(|l| l.path)
        .collect();
    if got_wiki != want_wiki || got_md != want_md {
        return Retarget::Failed("its links wouldn't read the same after rewriting".into());
    }
    Retarget::Changed(next)
}

/// For a `[[link]]` written with a path (`[[Notes/B]]`): as many trailing parts of `meant`'s
/// path as it had (`[[Work/B]]`), if that names `meant`.
fn same_form_target(index: &VaultIndex, written: &str, meant: &Path) -> Option<String> {
    let written = written.trim().replace('\\', "/");
    if !written.contains('/') {
        return None;
    }
    let with_md = written.to_lowercase().ends_with(".md");
    let parts = written.split('/').filter(|p| !p.is_empty()).count();
    let slash = normalize_slash_path(meant);
    let stem = slash
        .strip_suffix(".md")
        .or_else(|| slash.strip_suffix(".markdown"))
        .unwrap_or(&slash);
    let all: Vec<&str> = stem.split('/').collect();
    let keep = parts.min(all.len());
    let mut candidate = all[all.len() - keep..].join("/");
    if with_md {
        candidate.push_str(".md");
    }
    if candidate.contains(NOT_IN_LINKED_NAME) {
        return None;
    }
    (index.resolve_wikilink(&candidate).as_deref() == Some(meant)).then_some(candidate)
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
    fn what_the_preview_shows_as_code_or_a_wikilink_is_left_as_it_was() {
        let home = "    [indented](Old.md)\n\n<!-- [c](Old.md) -->\n\n<pre>\n[p](Old.md)\n</pre>\n\n\
                    `span\n[s](Old.md)`\n\n[[1]](Old.md) [the\nplan](Old.md \"t (x)\")\n";
        let (dir, mut k) = kernel_with(&[("Home.md", home), ("Old.md", ""), ("1.md", "")]);
        assert_eq!(k.index.backlinks_for(Path::new("Old.md")).len(), 1);
        k.rename_entry_with_links(Path::new("Old.md"), Path::new("New"))
            .unwrap();
        // Only the real link changed: the one wrapped over two lines, with a title.
        assert_eq!(
            read(&dir, "Home.md"),
            home.replace("plan](Old.md", "plan](New.md")
        );
    }

    #[test]
    fn escapes_entities_and_table_cells_are_rewritten_as_the_preview_reads_them() {
        let (dir, mut k) = kernel_with(&[
            (
                "Home.md",
                "[a](Old\\_Name.md) [b](A&amp;B.md)\n\n| [c](Old\\_Name.md) | x |\n|---|---|\n| y | z |\n",
            ),
            ("Old_Name.md", ""),
            ("A&B.md", ""),
        ]);
        // Two links, one of them in a table cell.
        assert_eq!(k.index.backlinks_for(Path::new("Old_Name.md")).len(), 2);
        assert_eq!(k.index.backlinks_for(Path::new("A&B.md")).len(), 1);
        k.rename_entry_with_links(Path::new("Old_Name.md"), Path::new("p `r` (1)"))
            .unwrap();
        k.rename_entry_with_links(Path::new("A&B.md"), Path::new("C&D"))
            .unwrap();
        let home = read(&dir, "Home.md");
        assert_eq!(
            home,
            "[a](p%20%60r%60%20%281%29.md) [b](C%26D.md)\n\n\
             | [c](p%20%60r%60%20%281%29.md) | x |\n|---|---|\n| y | z |\n"
        );
        assert_eq!(k.index.backlinks_for(Path::new("p `r` (1).md")).len(), 2);
        assert_eq!(k.index.backlinks_for(Path::new("C&D.md")).len(), 1);
    }

    #[test]
    fn a_name_links_cant_hold_is_refused_before_anything_changes() {
        let (dir, mut k) = kernel_with(&[("Home.md", "[[A]] [a](A.md)\n"), ("A.md", "")]);
        for bad in ["A#1", "A|b", "A^c", "[A]", "Sub]/A"] {
            let e = k
                .rename_entry_with_links(Path::new("A.md"), Path::new(bad))
                .unwrap_err();
            assert!(e.to_string().contains("can't be used"), "{e}");
        }
        assert!(dir.path().join("A.md").exists());
        assert_eq!(read(&dir, "Home.md"), "[[A]] [a](A.md)\n");
    }

    #[test]
    fn every_note_that_couldnt_be_rewritten_is_reported_and_left_alone() {
        let (dir, mut k) = kernel_with(&[
            ("One.md", "[[A]]\n"),
            ("Two.md", "[a](A.md)\n"),
            ("Three.md", "[[A]]\n"),
            ("A.md", ""),
        ]);
        for n in ["One.md", "Two.md"] {
            k.open_note(Path::new(n)).unwrap();
            let idx = k.buffers.position_by_path(Path::new(n)).unwrap();
            k.buffers.buffers[idx].conflict_on_disk = true;
        }
        let r = k
            .rename_entry_with_links(Path::new("A.md"), Path::new("B"))
            .unwrap();
        let failed: Vec<&Path> = r.failed.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(failed, [Path::new("One.md"), Path::new("Two.md")]);
        assert_eq!(r.updated.len(), 1);
        assert_eq!(read(&dir, "One.md"), "[[A]]\n");
        assert_eq!(read(&dir, "Three.md"), "[[B]]\n");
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
        // A folder: links into it follow (a `[[link]]` written with a path keeps the path
        // form); links inside it, and out of it, still work.
        let r = k
            .rename_entry_with_links(Path::new("Notes"), Path::new("Work"))
            .unwrap();
        assert_eq!(r.to, p("Work"));
        assert_eq!(
            read(&dir, "Home.md"),
            "[a](Work/Alpha.md) [[Alpha]] [[Work/B]] [b](<Work/B.md#Part>)\n"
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
