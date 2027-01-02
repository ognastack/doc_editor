//! Reviewing agent changes part by part: the "Review agent changes" window's state, and Keep
//! and Undo for one part (hunk) of a change, for a file, and for all.
//!
//! The window lists the files in the agent panel's change list ([`doc_agent::ChangeLog`]),
//! each with its status (pending review, reviewed, reverted), and shows the selected file's
//! change as a unified diff from the text before the agent's first change to its latest. The
//! diff is computed once per version of the change and kept ([`ReviewWindow::cache`]),
//! whether or not the window is open: its exact line counts are the ones the status bar, the
//! agent panel, the window and the activity log show ([`AppState::change_stats`]). The view
//! draws a capped window of its rows around the selected part.
//!
//! Undo puts one part back as it was in the file's text *now* (the user may have typed
//! elsewhere since), as an edit with undo history when the note is open, as a write to disk
//! otherwise, the same way the whole-file revert writes. When that part changed since, the
//! undo is refused and says so, and the text is left alone ([`doc_markdown::diff`]). A file the
//! agent created whose last part is undone goes to the Trash. Each Keep and Undo goes to the
//! activity log as the user's.
//!
//! Marks are kept per record (a change that starts again, after someone else edited the
//! note, starts unreviewed) and by the part's id, so they survive the agent's next edit to
//! other parts, and they follow a rename. An Undone mark is checked against the text: a part
//! the user brought back (Cmd+Z) is to review again.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use doc_agent::AgentChange;
use doc_agent::changes::LineStats;
use doc_kernel::{ActivityAction, ActivityEntry, ActivitySource, AgentFsError, TextStamp};
use doc_markdown::diff::{
    self as md_diff, CONTEXT, DisplayItem, FileReview, HunkId, HunkState, LineDiff,
};

use super::AppState;
use crate::windows::{WindowContent, WindowEvent};

/// Most characters of a diff line drawn unless the user asks for the whole line.
pub const MAX_LINE_CHARS: usize = 400;

/// Prefix for `ReviewWindow::full_lines` keys belonging to agent permission-card diffs.
pub(crate) const PERM_LINE_PREFIX: &str = "perm:";

/// Stable diff identifier for permission card `card_id` and its `diff_index`th diff.
pub(crate) fn permission_diff_id(card_id: u64, diff_index: usize) -> String {
    format!("{PERM_LINE_PREFIX}{card_id}:{diff_index}")
}

/// Stable `ReviewWindow::full_lines` key for one diff row under `diff_id`.
pub(crate) fn diff_line_key(diff_id: &str, old_no: Option<usize>, new_no: Option<usize>) -> String {
    format!("{diff_id}:{old_no:?}:{new_no:?}")
}

/// Extract the permission `card_id` from a `ReviewWindow::full_lines` key, if it belongs to a
/// permission-card diff.
pub(crate) fn permission_line_card_id(key: &str) -> Option<u64> {
    let rest = key.strip_prefix(PERM_LINE_PREFIX)?;
    let (card, _) = rest.split_once(':')?;
    card.parse().ok()
}

/// Rows of a file's diff drawn at once; a longer diff is drawn in windows of this many
/// around the selected part (with "Show earlier" / "Show later").
pub const MAX_DRAWN_ROWS: usize = 400;

/// Linking notes listed for a rename before showing "and N more" with a toggle to show all.
pub const MAX_RENAME_LINKS_SHOWN: usize = 50;

/// How many linking notes of a rename stay hidden behind a cap of `max` (agent instruction
/// files are always shown and never counted as hidden).
pub fn rename_hidden_count(links_in: &[PathBuf], max: usize) -> usize {
    let instructions = links_in
        .iter()
        .filter(|n| doc_kernel::is_agent_instruction_file(n))
        .count();
    let others = links_in.len() - instructions;
    others.saturating_sub(max.saturating_sub(instructions))
}

/// A file's change as the window shows it, computed once per version.
#[derive(Debug, Clone)]
pub struct CachedDiff {
    pub version: u64,
    pub diff: Arc<LineDiff>,
    pub items: Arc<Vec<DisplayItem>>,
    /// Where each hunk starts in `items`.
    pub hunk_rows: Arc<Vec<usize>>,
}

/// Where a file is in the review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Pending,
    Reviewed,
    Reverted,
}

impl FileStatus {
    pub fn label(self) -> &'static str {
        match self {
            FileStatus::Pending => "Pending review",
            FileStatus::Reviewed => "Reviewed",
            FileStatus::Reverted => "Reverted",
        }
    }
}

/// The review window's state.
#[derive(Debug, Default)]
pub struct ReviewWindow {
    /// The file shown on the right.
    pub selected: Option<PathBuf>,
    /// The selected part of that file (j/k move it), as an index into its hunks.
    pub hunk: usize,
    /// The selected part's id, so the selection stays on it when the diff is worked out
    /// again.
    pub hunk_id: Option<HunkId>,
    /// The first diff row drawn, for a diff longer than [`MAX_DRAWN_ROWS`].
    pub first_row: usize,
    /// Each file's diff, by path.
    pub cache: HashMap<PathBuf, CachedDiff>,
    /// Each file's marks, by path, for the record they were made on
    /// ([`AgentChange::started`]).
    pub marks: HashMap<PathBuf, (u64, FileReview)>,
    /// Why the last Undo of a part was refused: the file and part, and the words.
    pub refused: Option<(PathBuf, Option<HunkId>, String)>,
    /// The right side shows the selected change waiting for the user, not a file.
    pub show_proposal: bool,
    /// The first row drawn of the waiting change shown, for one longer than
    /// [`MAX_DRAWN_ROWS`].
    pub proposal_first_row: usize,
    /// The rows of each waiting change the review window has drawn, by proposal id, with the
    /// revision they were drawn for: paging through a change longer than [`MAX_DRAWN_ROWS`]
    /// grows the range, and Apply is offered once it covers every row.
    pub proposal_rows_seen: HashMap<u64, (u64, std::ops::Range<usize>)>,
    /// Long diff lines shown in full, by row key (every diff view shares these).
    pub full_lines: HashSet<String>,
    /// Rename proposals (by id) whose linking-note list is expanded past
    /// [`MAX_RENAME_LINKS_SHOWN`].
    pub rename_links_expanded: HashSet<u64>,
    /// The selected file's text stamp when its Undone marks were last checked.
    checked: Option<(PathBuf, TextStamp)>,
}

impl ReviewWindow {
    /// The marks of `change` (none if they were made on an earlier record).
    pub fn marks_for(&self, change: &AgentChange) -> Option<&FileReview> {
        self.marks
            .get(&change.rel_path)
            .filter(|(started, _)| *started == change.started)
            .map(|(_, r)| r)
    }

    fn marks_mut(&mut self, change: &AgentChange) -> &mut FileReview {
        let entry = self
            .marks
            .entry(change.rel_path.clone())
            .or_insert_with(|| (change.started, FileReview::default()));
        if entry.0 != change.started {
            *entry = (change.started, FileReview::default());
        }
        &mut entry.1
    }

    /// The state of one part of `change`.
    pub fn hunk_state(&self, change: &AgentChange, id: HunkId) -> HunkState {
        self.marks_for(change)
            .map(|r| r.state(id))
            .unwrap_or_default()
    }

    /// `change`'s status: reverted, reviewed once every part is kept or undone, else
    /// pending.
    pub fn status(&self, change: &AgentChange) -> FileStatus {
        if change.reverted {
            return FileStatus::Reverted;
        }
        match (self.cache.get(&change.rel_path), self.marks_for(change)) {
            (Some(c), Some(r)) if c.version == change.version && r.all_reviewed(&c.diff) => {
                FileStatus::Reviewed
            }
            _ => FileStatus::Pending,
        }
    }

    /// Follow a rename or move of `old` (a file, or a folder of them) to `new`: the diffs,
    /// marks and selection go with the files.
    pub fn rename_prefix(&mut self, old: &Path, new: &Path) {
        fn rekey<V>(map: &mut HashMap<PathBuf, V>, old: &Path, new: &Path) {
            let moving: Vec<PathBuf> = map
                .keys()
                .filter(|p| moved_path(p, old, new).is_some())
                .cloned()
                .collect();
            for from in moving {
                if let (Some(v), Some(to)) = (map.remove(&from), moved_path(&from, old, new)) {
                    map.insert(to, v);
                }
            }
        }
        rekey(&mut self.cache, old, new);
        rekey(&mut self.marks, old, new);
        if let Some(to) = self
            .selected
            .as_deref()
            .and_then(|p| moved_path(p, old, new))
        {
            self.selected = Some(to);
        }
        if let Some((path, _, _)) = &mut self.refused
            && let Some(to) = moved_path(path, old, new)
        {
            *path = to;
        }
        self.checked = None;
    }
}

/// Where `path` is after `old` moved to `new`, if it moved with it.
fn moved_path(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    if path == old {
        return Some(new.to_path_buf());
    }
    path.strip_prefix(old).ok().map(|rest| new.join(rest))
}

/// `change`'s diff, computed.
pub fn compute_diff(change: &AgentChange) -> CachedDiff {
    let diff = md_diff::diff(change.before.as_deref().unwrap_or(""), &change.after);
    let items = md_diff::display(&diff, CONTEXT);
    let hunk_rows = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| matches!(item, DisplayItem::HunkStart(_)).then_some(i))
        .collect();
    CachedDiff {
        version: change.version,
        diff: Arc::new(diff),
        items: Arc::new(items),
        hunk_rows: Arc::new(hunk_rows),
    }
}

/// What an undo did: the text before, and after (`None`: the file went to the Trash).
pub(crate) struct UndoDone {
    pub before: String,
    pub after: Option<String>,
}

impl AppState {
    /// Open the "Review agent changes" window (or bring it forward), showing `rel` if given,
    /// else the first file still to review.
    pub fn open_review_window(&mut self, rel: Option<&Path>) {
        if !self.has_vault() {
            self.set_status("Open a vault to review what agents changed in it");
            return;
        }
        self.sync_review_window();
        let pick = rel.map(Path::to_path_buf).or_else(|| {
            let first_pending = self
                .agent
                .changes
                .changes()
                .iter()
                .find(|c| self.review.status(c) == FileStatus::Pending)
                .map(|c| c.rel_path.clone());
            first_pending.or_else(|| self.review.selected.clone())
        });
        if let Some(rel) = pick {
            self.review_select_file(&rel);
        }
        self.open_window(WindowContent::AgentReview);
    }

    /// Show `rel` in the window, from its first part still to review.
    pub fn review_select_file(&mut self, rel: &Path) {
        self.sync_review_window();
        self.review.selected = Some(rel.to_path_buf());
        self.review.refused = None;
        self.review.show_proposal = false;
        self.review_recheck_undone(rel, true);
        let first_pending = self.agent.changes.get(rel).and_then(|change| {
            let cached = self.review.cache.get(rel)?;
            cached
                .diff
                .hunks
                .iter()
                .position(|h| self.review.hunk_state(change, h.id) == HunkState::Pending)
        });
        self.review_set_hunk(first_pending.unwrap_or(0));
    }

    /// Bring the window's state up to date with the change list: diffs for new versions
    /// (so every view's line counts are exact), none for files no longer listed; the
    /// selection kept on its part. Runs on every poll, whether or not the window is open
    /// (cheap when nothing changed).
    pub fn sync_review_window(&mut self) -> bool {
        let mut changed = false;
        let mut selected_moved = false;
        let changes = self.agent.changes.changes();
        let review = &mut self.review;
        review
            .cache
            .retain(|path, _| changes.iter().any(|c| &c.rel_path == path));
        review
            .marks
            .retain(|path, _| changes.iter().any(|c| &c.rel_path == path));
        for change in changes {
            let fresh = review
                .cache
                .get(&change.rel_path)
                .is_some_and(|c| c.version == change.version);
            if !fresh {
                review
                    .cache
                    .insert(change.rel_path.clone(), compute_diff(change));
                selected_moved |= review.selected.as_ref() == Some(&change.rel_path);
                changed = true;
            }
        }
        if review
            .selected
            .as_ref()
            .is_some_and(|sel| !changes.iter().any(|c| &c.rel_path == sel))
        {
            review.selected = changes.first().map(|c| c.rel_path.clone());
            review.hunk = 0;
            review.hunk_id = None;
            review.first_row = 0;
            selected_moved = true;
            changed = true;
        }
        if selected_moved {
            self.review_follow_selection();
        }
        if let Some(sel) = self.review.selected.clone()
            && self.review_window_showing()
        {
            changed |= self.review_recheck_undone(&sel, false);
        }
        changed
    }

    /// Exact lines added and removed by `change` (from its diff, once worked out; until then
    /// the change list's quick count).
    pub fn change_stats(&self, change: &AgentChange) -> LineStats {
        match self.review.cache.get(&change.rel_path) {
            Some(c) if c.version == change.version => {
                let (added, removed) = c.diff.stats();
                LineStats { added, removed }
            }
            _ => change.stats,
        }
    }

    /// [`Self::change_stats`] summed over the changes not reverted.
    pub fn change_totals(&self) -> LineStats {
        self.agent
            .changes
            .changes()
            .iter()
            .filter(|c| !c.reverted)
            .fold(LineStats::default(), |sum, c| {
                let s = self.change_stats(c);
                LineStats {
                    added: sum.added + s.added,
                    removed: sum.removed + s.removed,
                }
            })
    }

    /// The selected file's change and its diff, if both are there.
    pub fn review_selected(&self) -> Option<(&AgentChange, &CachedDiff)> {
        let rel = self.review.selected.as_ref()?;
        Some((self.agent.changes.get(rel)?, self.review.cache.get(rel)?))
    }

    /// Select part `i` of the selected file, and draw the rows around it.
    fn review_set_hunk(&mut self, i: usize) {
        self.review.hunk = i;
        self.review.hunk_id = self
            .review_selected()
            .and_then(|(_, c)| c.diff.hunks.get(i).map(|h| h.id));
        self.review_scroll_to_hunk();
    }

    /// After the selected file's diff was worked out again: the same part selected (by id),
    /// or the nearest one, and the rows drawn around it.
    fn review_follow_selection(&mut self) {
        let Some((_, cached)) = self.review_selected() else {
            self.review.hunk = 0;
            self.review.first_row = 0;
            return;
        };
        let hunks = &cached.diff.hunks;
        let at = self
            .review
            .hunk_id
            .and_then(|id| hunks.iter().position(|h| h.id == id))
            .unwrap_or_else(|| self.review.hunk.min(hunks.len().saturating_sub(1)));
        self.review_set_hunk(at);
    }

    /// Select the next (`step` 1) or previous (-1) part of the selected file.
    pub fn review_move_hunk(&mut self, step: isize) {
        let Some((_, cached)) = self.review_selected() else {
            return;
        };
        let count = cached.diff.hunks.len();
        if count == 0 {
            return;
        }
        let at = self.review.hunk.min(count - 1) as isize;
        self.review_set_hunk((at + step).clamp(0, count as isize - 1) as usize);
    }

    /// Draw the rows around the selected part, when the diff is too long to draw at once.
    fn review_scroll_to_hunk(&mut self) {
        let first = self.review_selected().map(|(_, cached)| {
            let row = cached.hunk_rows.get(self.review.hunk).copied().unwrap_or(0);
            let len = cached.items.len();
            if len <= MAX_DRAWN_ROWS {
                0
            } else {
                row.saturating_sub(MAX_DRAWN_ROWS / 4)
                    .min(len - MAX_DRAWN_ROWS)
            }
        });
        self.review.first_row = first.unwrap_or(0);
    }

    /// Draw the previous or next rows of a long diff.
    pub fn review_page(&mut self, forward: bool) {
        let proposal = self
            .proposals
            .selected
            .filter(|_| self.review.show_proposal)
            .and_then(|id| self.proposals.get(id))
            .map(|p| p.items.len());
        let len = match proposal {
            Some(len) => len,
            None => match self.review_selected() {
                Some((_, cached)) => cached.items.len(),
                None => return,
            },
        };
        let page = MAX_DRAWN_ROWS * 3 / 4;
        if proposal.is_some() {
            // The page being left was seen too.
            self.note_proposal_rows_drawn();
        }
        let row = if proposal.is_some() {
            &mut self.review.proposal_first_row
        } else {
            &mut self.review.first_row
        };
        let first = (*row).min(len.saturating_sub(MAX_DRAWN_ROWS));
        *row = if forward {
            (first + page).min(len.saturating_sub(MAX_DRAWN_ROWS))
        } else {
            first.saturating_sub(page)
        };
        if proposal.is_some() {
            self.note_proposal_rows_drawn();
        }
    }

    /// Show a long diff line in full, or cut again.
    pub fn review_toggle_full_line(&mut self, key: &str) {
        if !self.review.full_lines.remove(key) {
            self.review.full_lines.insert(key.to_owned());
        }
    }

    /// Show all linking notes of rename proposal `id`, or collapse back to
    /// [`MAX_RENAME_LINKS_SHOWN`].
    pub fn review_toggle_rename_links(&mut self, id: u64) {
        if !self.review.rename_links_expanded.remove(&id) {
            self.review.rename_links_expanded.insert(id);
        }
    }

    /// Parts of `rel` marked undone whose lines are back in its text (the user's own undo
    /// brought them back) are to review again. With `force`, checked whatever the text's
    /// stamp. Returns whether a mark changed.
    fn review_recheck_undone(&mut self, rel: &Path, force: bool) -> bool {
        let Some(change) = self.agent.changes.get(rel).cloned() else {
            return false;
        };
        if change.reverted
            || !self
                .review
                .marks_for(&change)
                .is_some_and(FileReview::has_undone)
        {
            return false;
        }
        let stamp = self.kernel.text_stamp(rel);
        let unchanged = self
            .review
            .checked
            .as_ref()
            .is_some_and(|(p, s)| p == rel && *s == stamp);
        if unchanged && !force {
            return false;
        }
        self.review.checked = Some((rel.to_path_buf(), stamp));
        let (Ok(Some(current)), Some(cached)) =
            (self.kernel.file_text_now(rel), self.review.cache.get(rel))
        else {
            return false;
        };
        let present = md_diff::hunks_present(&cached.diff, &current);
        self.review.marks_mut(&change).recheck_undone(&present)
    }

    /// Keep one part as the agent made it.
    pub fn review_keep_hunk(&mut self, rel: &Path, id: HunkId) {
        let Some((change, hunk)) = self.review_hunk(rel, id) else {
            return;
        };
        if self.review.hunk_state(&change, id) != HunkState::Pending {
            return;
        }
        self.review.marks_mut(&change).keep(id);
        let mut entry = self.review_entry(ActivityAction::PartKept, &change, None, None);
        (entry.added, entry.removed) = (hunk.added(), hunk.removed());
        self.log_activity(entry);
        self.flush_activity();
        self.review.refused = None;
        self.review_after_mark(&change);
    }

    /// Undo one part: put its lines back as they were, in the file's text now. Refused (and
    /// said) when that part changed since. A file the agent created that this leaves empty
    /// goes to the Trash.
    pub fn review_undo_hunk(&mut self, rel: &Path, id: HunkId) {
        let Some((change, hunk)) = self.review_hunk(rel, id) else {
            return;
        };
        if change.reverted {
            return;
        }
        self.review_recheck_undone(rel, true);
        if self.review.hunk_state(&change, id) == HunkState::Undone {
            return;
        }
        let Some(cached) = self.review.cache.get(rel).cloned() else {
            return;
        };
        match self.review_apply_undo(&change, &cached.diff, &[id]) {
            Ok(done) => {
                self.review.marks_mut(&change).mark_undone(&[id]);
                let mut entry = self.review_entry(
                    ActivityAction::PartUndone,
                    &change,
                    Some(&done.before),
                    done.after.as_deref(),
                );
                (entry.added, entry.removed) = (hunk.removed(), hunk.added());
                self.log_activity(entry);
                self.flush_activity();
                self.review.refused = None;
                let all_undone = self
                    .review
                    .marks_for(&change)
                    .is_some_and(|r| r.all_undone(&cached.diff));
                if all_undone || done.after.is_none() {
                    self.agent.changes.mark_reverted(rel);
                }
                self.set_status(match done.after {
                    Some(_) => format!("Undid part of {}", rel.display()),
                    None => format!(
                        "Undid the last part of {}: the file went to the Trash",
                        rel.display()
                    ),
                });
                self.review_after_mark(&change);
            }
            Err(why) => {
                self.set_status(format!("Not undone: {why}"));
                self.review.refused = Some((rel.to_path_buf(), Some(id), why));
            }
        }
    }

    /// Keep every part of a file not yet reviewed. It stays in the list (as reviewed) until
    /// Keep all.
    pub fn review_keep_file(&mut self, rel: &Path) {
        self.sync_review_window();
        let Some(change) = self.agent.changes.get(rel).cloned() else {
            return;
        };
        let Some(cached) = self.review.cache.get(rel).cloned() else {
            return;
        };
        if change.reverted || self.review.status(&change) == FileStatus::Reviewed {
            return;
        }
        self.review.marks_mut(&change).keep_all(&cached.diff);
        let mut entry = self.review_entry(
            ActivityAction::Kept,
            &change,
            change.before.as_deref(),
            Some(&change.after),
        );
        (entry.added, entry.removed) = cached.diff.stats();
        self.log_activity(entry);
        self.flush_activity();
        self.review.refused = None;
        self.set_status(format!("Kept {}", rel.display()));
        self.review_after_mark(&change);
    }

    /// Revert a whole file: [`Self::agent_revert_change`]. A refusal shows in the window too.
    pub fn review_revert_file(&mut self, rel: &Path) {
        self.agent_revert_change(rel);
        let reverted = self.agent.changes.get(rel).is_none_or(|c| c.reverted);
        self.review.refused = (!reverted).then(|| {
            let why = self
                .status_message
                .as_ref()
                .map(|(m, _)| m.clone())
                .unwrap_or_else(|| "Not reverted".to_owned());
            (rel.to_path_buf(), None, why)
        });
    }

    /// The parts of `change` still to undo (not undone, or brought back since), and its diff.
    fn review_rest(&mut self, change: &AgentChange) -> (CachedDiff, Vec<HunkId>) {
        self.sync_review_window();
        self.review_recheck_undone(&change.rel_path, true);
        let cached = self
            .review
            .cache
            .get(&change.rel_path)
            .cloned()
            .unwrap_or_else(|| compute_diff(change));
        let ids: Vec<HunkId> = cached
            .diff
            .hunks
            .iter()
            .filter(|h| self.review.hunk_state(change, h.id) != HunkState::Undone)
            .map(|h| h.id)
            .collect();
        (cached, ids)
    }

    /// Put back every part of `change` still to undo, in the file's text now (all or
    /// nothing), marking them undone.
    pub(crate) fn review_undo_rest(&mut self, change: &AgentChange) -> Result<UndoDone, String> {
        let (cached, ids) = self.review_rest(change);
        let done = self.review_apply_undo(change, &cached.diff, &ids)?;
        self.review.marks_mut(change).mark_undone(&ids);
        Ok(done)
    }

    /// Whether undoing the rest of `change`, a file the agent created, would leave it empty:
    /// all that is left in it is the agent's (some parts were undone already).
    pub(crate) fn review_rest_leaves_nothing(&mut self, change: &AgentChange) -> bool {
        let (cached, ids) = self.review_rest(change);
        let Ok(Some(current)) = self.kernel.file_text_now(&change.rel_path) else {
            return false;
        };
        md_diff::undo_hunks(&cached.diff, &ids, &current).is_ok_and(|next| next.is_empty())
    }

    /// Undo `ids` of `diff` in `change`'s file as it is now (its open buffer, else the file on
    /// disk, whatever kind of text file it is), writing the result the way the whole-file
    /// revert does (an edit with undo history in an open note). A file the agent created that
    /// this leaves empty goes to the Trash instead, only while it holds exactly the text just
    /// read.
    fn review_apply_undo(
        &mut self,
        change: &AgentChange,
        diff: &LineDiff,
        ids: &[HunkId],
    ) -> Result<UndoDone, String> {
        let rel = &change.rel_path;
        let current = match self.kernel.file_text_now(rel) {
            Ok(Some(text)) => text,
            Ok(None) => return Err(AgentFsError::Gone(rel.clone()).to_string()),
            Err(e) => return Err(e.to_string()),
        };
        let next = md_diff::undo_hunks(diff, ids, &current).map_err(|e| e.to_string())?;
        if change.is_new_file() && next.is_empty() {
            self.kernel
                .agent_revert(rel, None, &current)
                .map_err(|e| e.to_string())?;
            self.after_created_file_trashed(rel);
            return Ok(UndoDone {
                before: current,
                after: None,
            });
        }
        if next != current {
            let open = self
                .kernel
                .agent_revert(rel, Some(&next), &current)
                .map_err(|e| e.to_string())?;
            match open {
                Some(idx) => self.sync_buffer_view(idx),
                None => self.reload_viewer_docs(&[rel.to_path_buf()], true),
            }
            self.refresh_all_previews();
            // The agent's next write from this text goes on with the same record.
            self.agent.changes.reviewed(rel, &current, next.clone());
        }
        Ok(UndoDone {
            before: current,
            after: Some(next),
        })
    }

    fn review_hunk(&mut self, rel: &Path, id: HunkId) -> Option<(AgentChange, md_diff::Hunk)> {
        self.sync_review_window();
        let change = self.agent.changes.get(rel)?.clone();
        let hunk = self.review.cache.get(rel)?.diff.hunk(id)?.clone();
        Some((change, hunk))
    }

    /// The log's entry for the user's review action on `change`.
    fn review_entry(
        &self,
        action: ActivityAction,
        change: &AgentChange,
        before: Option<&str>,
        after: Option<&str>,
    ) -> ActivityEntry {
        ActivityEntry::change(
            self.activity_now(),
            ActivitySource::User,
            action,
            &change.rel_path,
            before,
            after,
        )
    }

    /// After a mark: select the file's next part still to review.
    fn review_after_mark(&mut self, change: &AgentChange) {
        if self.review.selected.as_deref() != Some(change.rel_path.as_path()) {
            return;
        }
        let next = self.review.cache.get(&change.rel_path).and_then(|c| {
            let hunks = &c.diff.hunks;
            let from = self.review.hunk.min(hunks.len());
            let pending =
                |h: &md_diff::Hunk| self.review.hunk_state(change, h.id) == HunkState::Pending;
            hunks[from..]
                .iter()
                .position(pending)
                .map(|i| from + i)
                .or_else(|| hunks[..from].iter().position(pending))
        });
        if let Some(next) = next {
            self.review_set_hunk(next);
        }
    }

    /// The id of part `i` of `rel`'s change, if it has one.
    pub fn review_hunk_id(&mut self, rel: &Path, i: usize) -> Option<HunkId> {
        self.sync_review_window();
        self.review
            .cache
            .get(rel)
            .and_then(|c| c.diff.hunks.get(i).map(|h| h.id))
    }

    /// The window's keys: j / k and the arrow keys move between parts; not with a modifier
    /// held (those are shortcuts), nor while a waiting change is shown. (The window has no
    /// text field for them to type into.)
    pub(crate) fn review_window_key(&mut self, _key: &str, ev: &rune::KeyEvent) -> bool {
        use rune::Key;
        if !ev.mods.is_empty() || self.review.show_proposal {
            return false;
        }
        let step = match &ev.key {
            Key::Text(t) if t == "j" => 1,
            Key::Text(t) if t == "k" => -1,
            Key::Down => 1,
            Key::Up => -1,
            _ => return false,
        };
        self.review_move_hunk(step);
        true
    }

    /// Open the selected file's note.
    pub fn review_open_note(&mut self, rel: &Path, tx: &mut rune::Tx) {
        self.open_note_and_scroll(rel, None, tx);
    }

    /// How many files are still to review (the status bar's chip says so).
    pub fn review_pending_count(&self) -> usize {
        self.agent
            .changes
            .changes()
            .iter()
            .filter(|c| self.review.status(c) == FileStatus::Pending)
            .count()
    }

    /// A file the agent created and the review just reverted went to the Trash: the same
    /// cleanup as a manual delete.
    pub(crate) fn after_created_file_trashed(&mut self, rel: &Path) {
        self.notify_windows(WindowEvent::Removed {
            path: rel.to_path_buf(),
        });
        self.sync_viewer_docs();
        let id = doc_storage::normalize_slash_path(rel);
        self.tab_views.remove(&id);
        self.recompute_find_matches();
        self.sync_plugins_after_change();
        self.save_current_session();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::{ApiAccess, AppConfig};

    fn state_with(files: &[(&str, &str)]) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        for (rel, content) in files {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.set_api_access(ApiAccess::ReadWrite);
        (dir, s)
    }

    const BEFORE: &str = "# Plan\none\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
    const AFTER: &str = "# Plan\nONE\ntwo\nthree\nfour\nfive\nsix\nseven\nEIGHT\n";

    /// The agent panel's agent writes `content` to `rel`.
    fn agent_writes(s: &mut AppState, rel: &str, content: &str) {
        let root = s.kernel.agent_vault_root().unwrap();
        let write = s.kernel.agent_write(&root.join(rel), content).unwrap();
        s.agent
            .changes
            .record(&write.rel_path, write.before, content.to_owned());
        if let Some(idx) = write.buffer_index {
            s.sync_buffer_view(idx);
        }
    }

    fn ids(s: &mut AppState, rel: &str) -> Vec<HunkId> {
        s.sync_review_window();
        s.review.cache[Path::new(rel)]
            .diff
            .hunks
            .iter()
            .map(|h| h.id)
            .collect()
    }

    fn buffer(s: &AppState, rel: &str) -> String {
        let idx = s.kernel.buffers.position_by_path(Path::new(rel)).unwrap();
        s.kernel.buffers.buffers[idx].content.clone()
    }

    #[test]
    fn undoing_a_part_in_an_open_note_can_itself_be_undone() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        assert!(s.open_note(Path::new("Plan.md"), None));
        agent_writes(&mut s, "Plan.md", AFTER);
        let ids = ids(&mut s, "Plan.md");
        assert_eq!(ids.len(), 2);
        s.open_review_window(Some(Path::new("Plan.md")));
        assert!(s.activity_window_showing() || s.review_window_showing());

        s.review_undo_hunk(Path::new("Plan.md"), ids[1]);
        let undone = AFTER.replace("EIGHT", "eight");
        assert_eq!(buffer(&s, "Plan.md"), undone);
        assert_eq!(s.tab_views["Plan.md"].edit.text, undone);
        let change = s.agent.changes.get(Path::new("Plan.md")).unwrap().clone();
        assert_eq!(s.review.hunk_state(&change, ids[1]), HunkState::Undone);
        assert_eq!(s.review.status(&change), FileStatus::Pending);
        // The next part to review is selected.
        assert_eq!(s.review.hunk, 0);

        // Cmd+Z in the editor brings the agent's part back.
        s.active_edit_mut().unwrap().undo();
        s.on_active_buffer_changed();
        assert_eq!(buffer(&s, "Plan.md"), AFTER);
    }

    #[test]
    fn undoing_a_part_of_a_note_on_disk_writes_it() {
        // The vault opens on its first note: Plan.md stays on disk.
        let (dir, mut s) = state_with(&[("Aaa.md", "first\n"), ("Plan.md", BEFORE)]);
        agent_writes(&mut s, "Plan.md", AFTER);
        assert!(
            s.kernel
                .buffers
                .position_by_path(Path::new("Plan.md"))
                .is_none()
        );
        let ids = ids(&mut s, "Plan.md");
        s.review_undo_hunk(Path::new("Plan.md"), ids[0]);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Plan.md")).unwrap(),
            AFTER.replace("ONE", "one")
        );
        // Undoing the other part too reverts the file.
        s.review_undo_hunk(Path::new("Plan.md"), ids[1]);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Plan.md")).unwrap(),
            BEFORE
        );
        let change = s.agent.changes.get(Path::new("Plan.md")).unwrap();
        assert!(change.reverted);
        assert_eq!(s.review.status(change), FileStatus::Reverted);
    }

    #[test]
    fn undo_keeps_what_the_user_typed_elsewhere_and_refuses_a_changed_part() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        assert!(s.open_note(Path::new("Plan.md"), None));
        agent_writes(&mut s, "Plan.md", AFTER);
        let ids = ids(&mut s, "Plan.md");
        let idx = s
            .kernel
            .buffers
            .position_by_path(Path::new("Plan.md"))
            .unwrap();
        // The user types at the top, and changes the agent's last line.
        let typed = format!("intro\n{}", AFTER.replace("EIGHT", "EIGHT!"));
        s.kernel.replace_buffer_content(idx, typed.clone());
        s.sync_buffer_view(idx);

        s.review_undo_hunk(Path::new("Plan.md"), ids[0]);
        let expected = typed.replace("ONE", "one");
        assert_eq!(buffer(&s, "Plan.md"), expected, "the user's lines stay");

        s.review_undo_hunk(Path::new("Plan.md"), ids[1]);
        assert_eq!(buffer(&s, "Plan.md"), expected, "refused: nothing changed");
        let (path, hunk, why) = s.review.refused.clone().unwrap();
        assert_eq!((path.as_path(), hunk), (Path::new("Plan.md"), Some(ids[1])));
        assert_eq!(why, "this part changed since; revert it by hand");
        let change = s.agent.changes.get(Path::new("Plan.md")).unwrap().clone();
        assert_eq!(s.review.hunk_state(&change, ids[1]), HunkState::Pending);
    }

    #[test]
    fn keep_file_marks_it_reviewed_and_keep_all_clears_the_list() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE), ("Other.md", "a\n")]);
        agent_writes(&mut s, "Plan.md", AFTER);
        agent_writes(&mut s, "Other.md", "a\nb\n");
        let ids = ids(&mut s, "Plan.md");
        s.review_keep_hunk(Path::new("Plan.md"), ids[0]);
        let change = s.agent.changes.get(Path::new("Plan.md")).unwrap().clone();
        assert_eq!(s.review.status(&change), FileStatus::Pending);
        s.review_keep_hunk(Path::new("Plan.md"), ids[1]);
        assert_eq!(s.review.status(&change), FileStatus::Reviewed);
        assert_eq!(s.review_pending_count(), 1);
        // Reviewed, still listed.
        assert_eq!(s.agent.changes.changes().len(), 2);
        s.review_keep_file(Path::new("Other.md"));
        assert_eq!(s.review_pending_count(), 0);
        s.agent_keep_changes();
        assert!(s.agent.changes.is_empty());
        s.sync_review_window();
        assert!(s.review.cache.is_empty() && s.review.marks.is_empty());
    }

    #[test]
    fn revert_file_works_after_the_user_typed_elsewhere_and_after_a_part_was_undone() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        assert!(s.open_note(Path::new("Plan.md"), None));
        agent_writes(&mut s, "Plan.md", AFTER);
        let ids = ids(&mut s, "Plan.md");
        s.review_undo_hunk(Path::new("Plan.md"), ids[0]);
        let idx = s
            .kernel
            .buffers
            .position_by_path(Path::new("Plan.md"))
            .unwrap();
        let typed = format!("{}mine\n", buffer(&s, "Plan.md"));
        s.kernel.replace_buffer_content(idx, typed);
        s.sync_buffer_view(idx);
        s.review_revert_file(Path::new("Plan.md"));
        assert_eq!(buffer(&s, "Plan.md"), format!("{BEFORE}mine\n"));
        assert!(s.agent.changes.get(Path::new("Plan.md")).unwrap().reverted);
        assert!(s.review.refused.is_none());
    }

    #[test]
    fn a_new_file_is_reverted_to_the_trash_and_a_refusal_is_shown() {
        let (dir, mut s) = state_with(&[]);
        agent_writes(&mut s, "New.md", "# New\n");
        s.review_revert_file(Path::new("New.md"));
        assert!(!dir.path().join("New.md").exists());

        agent_writes(&mut s, "Two.md", "# Two\n");
        // Edited since by someone else: a new file isn't trashed over their text.
        std::fs::write(dir.path().join("Two.md"), "# Two\nmine\n").unwrap();
        s.review_revert_file(Path::new("Two.md"));
        assert!(dir.path().join("Two.md").exists());
        let (path, hunk, why) = s.review.refused.clone().unwrap();
        assert_eq!((path.as_path(), hunk), (Path::new("Two.md"), None));
        assert!(why.starts_with("Not reverted"), "{why}");
    }

    #[test]
    fn review_actions_are_logged_as_the_users() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE), ("Other.md", "a\n")]);
        agent_writes(&mut s, "Plan.md", AFTER);
        agent_writes(&mut s, "Other.md", "a\nb\n");
        let ids = ids(&mut s, "Plan.md");
        s.review_keep_hunk(Path::new("Plan.md"), ids[0]);
        s.review_undo_hunk(Path::new("Plan.md"), ids[1]);
        s.review_keep_file(Path::new("Other.md"));
        s.review_revert_file(Path::new("Other.md"));
        let file = s.kernel.activity.load_current();
        let got: Vec<_> = file
            .entries
            .iter()
            .map(|e| {
                (
                    e.action,
                    e.note.as_str(),
                    e.added,
                    e.removed,
                    e.source.clone(),
                )
            })
            .collect();
        let you = ActivitySource::User;
        assert_eq!(
            got,
            vec![
                (ActivityAction::PartKept, "Plan.md", 1, 1, you.clone()),
                (ActivityAction::PartUndone, "Plan.md", 1, 1, you.clone()),
                (ActivityAction::Kept, "Other.md", 1, 0, you.clone()),
                (ActivityAction::Reverted, "Other.md", 0, 1, you),
            ]
        );
        assert_eq!(
            crate::state::activity::action_label(ActivityAction::PartUndone),
            "undid part of"
        );
    }

    #[test]
    fn j_and_k_move_between_parts_and_long_diffs_are_drawn_in_windows() {
        let before: String = (0..3000).map(|n| format!("line {n}\n")).collect();
        let after: String = (0..3000)
            .map(|n| {
                if n % 300 == 5 {
                    format!("LINE {n}\n")
                } else {
                    format!("line {n}\n")
                }
            })
            .collect();
        let (_dir, mut s) = state_with(&[("Long.md", &before)]);
        agent_writes(&mut s, "Long.md", &after);
        s.open_review_window(Some(Path::new("Long.md")));
        assert_eq!(s.review.hunk, 0);
        s.review_move_hunk(-1);
        assert_eq!(s.review.hunk, 0);
        for _ in 0..20 {
            s.review_move_hunk(1);
        }
        assert_eq!(s.review.hunk, 9);
        let (_, cached) = s.review_selected().unwrap();
        // 10 parts with their context and gaps: short enough to draw at once.
        assert!(cached.items.len() < MAX_DRAWN_ROWS);

        // A change of every line is drawn a window at a time, around the selected part.
        let rewritten: String = (0..3000).map(|n| format!("new {n}\n")).collect();
        agent_writes(&mut s, "Long.md", &rewritten);
        s.review_select_file(Path::new("Long.md"));
        let (_, cached) = s.review_selected().unwrap();
        assert!(cached.items.len() > MAX_DRAWN_ROWS);
        assert_eq!(s.review.first_row, 0);
        s.review_page(true);
        assert!(s.review.first_row > 0);
        s.review_page(false);
        assert_eq!(s.review.first_row, 0);
    }

    #[test]
    fn revert_after_the_user_brought_an_undone_part_back_reverts_it_too() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        assert!(s.open_note(Path::new("Plan.md"), None));
        agent_writes(&mut s, "Plan.md", AFTER);
        let ids = ids(&mut s, "Plan.md");
        s.review_undo_hunk(Path::new("Plan.md"), ids[0]);
        // Cmd+Z in the editor: the agent's first part is back.
        s.active_edit_mut().unwrap().undo();
        s.on_active_buffer_changed();
        assert_eq!(buffer(&s, "Plan.md"), AFTER);
        s.review_revert_file(Path::new("Plan.md"));
        assert_eq!(buffer(&s, "Plan.md"), BEFORE, "no agent line is left");
        assert!(s.agent.changes.get(Path::new("Plan.md")).unwrap().reverted);
    }

    #[test]
    fn an_undone_mark_shows_pending_again_once_the_part_is_back() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        assert!(s.open_note(Path::new("Plan.md"), None));
        agent_writes(&mut s, "Plan.md", AFTER);
        let ids = ids(&mut s, "Plan.md");
        s.open_review_window(Some(Path::new("Plan.md")));
        s.review_undo_hunk(Path::new("Plan.md"), ids[0]);
        let change = s.agent.changes.get(Path::new("Plan.md")).unwrap().clone();
        assert_eq!(s.review.hunk_state(&change, ids[0]), HunkState::Undone);
        s.active_edit_mut().unwrap().undo();
        s.on_active_buffer_changed();
        // The window's next poll looks at the text again.
        assert!(s.sync_review_window());
        assert_eq!(s.review.hunk_state(&change, ids[0]), HunkState::Pending);
    }

    #[test]
    fn marks_and_revert_follow_a_rename() {
        let (dir, mut s) = state_with(&[("Aaa.md", "first\n"), ("Plan.md", BEFORE)]);
        agent_writes(&mut s, "Plan.md", AFTER);
        let ids = ids(&mut s, "Plan.md");
        s.review_undo_hunk(Path::new("Plan.md"), ids[0]);
        s.commit_tree_rename("Plan.md", "Renamed.md");
        s.sync_review_window();
        let change = s
            .agent
            .changes
            .get(Path::new("Renamed.md"))
            .unwrap()
            .clone();
        assert_eq!(s.review.hunk_state(&change, ids[0]), HunkState::Undone);
        s.review_revert_file(Path::new("Renamed.md"));
        assert!(s.review.refused.is_none(), "{:?}", s.review.refused);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Renamed.md")).unwrap(),
            BEFORE
        );
    }

    #[test]
    fn files_that_are_not_notes_are_undone_and_reverted() {
        let before = "{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}\n";
        let after = "{\n  \"a\": 10,\n  \"b\": 2,\n  \"c\": 30\n}\n";
        let (dir, mut s) = state_with(&[("Aaa.md", "x\n"), ("data.json", before)]);
        agent_writes(&mut s, "data.json", after);
        let ids = ids(&mut s, "data.json");
        assert_eq!(ids.len(), 2);
        s.review_undo_hunk(Path::new("data.json"), ids[0]);
        assert!(s.review.refused.is_none(), "{:?}", s.review.refused);
        let read = || std::fs::read_to_string(dir.path().join("data.json")).unwrap();
        assert_eq!(read(), after.replace("10", "1"));
        s.review_revert_file(Path::new("data.json"));
        assert!(s.review.refused.is_none(), "{:?}", s.review.refused);
        assert_eq!(read(), before);
    }

    #[test]
    fn undoing_the_only_part_of_a_new_file_moves_it_to_the_trash() {
        let (dir, mut s) = state_with(&[("Aaa.md", "x\n")]);
        agent_writes(&mut s, "New.md", "# New\nbody\n");
        let new_ids = ids(&mut s, "New.md");
        assert_eq!(new_ids.len(), 1);
        s.review_undo_hunk(Path::new("New.md"), new_ids[0]);
        assert!(!dir.path().join("New.md").exists(), "not left behind empty");
        let change = s.agent.changes.get(Path::new("New.md")).unwrap();
        assert!(change.reverted);
        assert_eq!(s.review.status(change), FileStatus::Reverted);

        // A new file the user typed in too: undoing the agent's part keeps their text.
        agent_writes(&mut s, "Two.md", "agent\n");
        std::fs::write(dir.path().join("Two.md"), "agent\nmine\n").unwrap();
        let ids = ids(&mut s, "Two.md");
        s.review_undo_hunk(Path::new("Two.md"), ids[0]);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Two.md")).unwrap(),
            "mine\n"
        );
    }

    #[test]
    fn an_agent_write_after_an_undo_keeps_the_other_parts_to_review() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        assert!(s.open_note(Path::new("Plan.md"), None));
        agent_writes(&mut s, "Plan.md", AFTER);
        let ids = ids(&mut s, "Plan.md");
        s.review_undo_hunk(Path::new("Plan.md"), ids[0]);
        // The agent writes again, on top of what the undo left.
        let next = format!("{}nine\n", buffer(&s, "Plan.md"));
        agent_writes(&mut s, "Plan.md", &next);
        let change = s.agent.changes.get(Path::new("Plan.md")).unwrap().clone();
        assert_eq!(change.before.as_deref(), Some(BEFORE), "the same record");
        s.sync_review_window();
        let d = &s.review.cache[Path::new("Plan.md")].diff;
        // EIGHT (not reviewed yet) and the new line are still to review.
        assert_eq!(d.hunks.len(), 1);
        assert_eq!(d.stats(), (2, 1));
        assert_eq!(s.review.status(&change), FileStatus::Pending);
    }

    #[test]
    fn the_selection_stays_on_its_part_when_the_diff_changes() {
        let before: String = (0..2000).map(|n| format!("line {n}\n")).collect();
        let edit =
            |text: &str, n: usize| text.replace(&format!("line {n}\n"), &format!("LINE {n}\n"));
        let after = edit(&edit(&before, 100), 1500);
        let (_dir, mut s) = state_with(&[("Long.md", &before)]);
        agent_writes(&mut s, "Long.md", &after);
        s.open_review_window(Some(Path::new("Long.md")));
        s.review_move_hunk(1);
        assert_eq!(s.review.hunk, 1);
        let id = s.review.hunk_id;
        // The agent adds a part above: the selection stays on the same part.
        agent_writes(&mut s, "Long.md", &edit(&after, 10));
        s.sync_review_window();
        assert_eq!(s.review.hunk, 2);
        assert_eq!(s.review.hunk_id, id);
        // A much shorter diff: the rows drawn are within it.
        s.review.first_row = 10_000;
        agent_writes(&mut s, "Long.md", &edit(&before, 1));
        s.sync_review_window();
        let (_, cached) = s.review_selected().unwrap();
        assert!(s.review.first_row < cached.items.len().max(1));
        assert_eq!(s.review.hunk, 0);
    }

    #[test]
    fn line_counts_are_the_diffs_everywhere() {
        // Two scattered edits: the quick count spans everything between them.
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        agent_writes(&mut s, "Plan.md", AFTER);
        let change = s.agent.changes.get(Path::new("Plan.md")).unwrap().clone();
        assert!(change.stats.added > 2, "the quick count is an upper bound");
        // Filled on the poll, with no window open.
        s.sync_review_window();
        assert!(!s.review_window_showing());
        let exact = s.change_stats(&change);
        assert_eq!((exact.added, exact.removed), (2, 2));
        assert_eq!(s.change_totals(), exact);
        s.agent_keep_changes();
        let kept = s.kernel.activity.load_current().entries.pop().unwrap();
        assert_eq!((kept.added, kept.removed), (2, 2));
    }

    #[test]
    fn rename_links_expanded_toggles_and_is_pruned_on_finish() {
        let (_dir, mut s) = state_with(&[("Plan.md", BEFORE)]);
        s.set_api_access(doc_storage::config::ApiAccess::ReadWrite);
        s.set_asks_before_changes(true);
        assert!(
            s.propose_api_change_for_scene("note.rename", r#"{"note": "Plan", "to": "Plan2"}"#)
        );
        let id = s.proposals.items[0].id;
        s.review_toggle_rename_links(id);
        assert!(s.review.rename_links_expanded.contains(&id));
        s.review_toggle_rename_links(id);
        assert!(!s.review.rename_links_expanded.contains(&id));
        s.review_toggle_rename_links(id);
        assert!(s.review.rename_links_expanded.contains(&id));
        s.reject_proposal(id);
        assert!(!s.review.rename_links_expanded.contains(&id));
    }
}
