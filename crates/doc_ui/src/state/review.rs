//! Reviewing agent changes part by part: the "Review agent changes" window's state, and Keep
//! and Undo for one part (hunk) of a change, for a file, and for all.
//!
//! The window lists the files in the agent panel's change list ([`doc_agent::ChangeLog`]),
//! each with its status (pending review, reviewed, reverted), and shows the selected file's
//! change as a unified diff from the text before the agent's first change to its latest. The
//! diff is computed once per version of the change and kept ([`ReviewWindow::cache`]); the
//! view draws a capped window of its rows around the selected part.
//!
//! Undo puts one part back as it was in the note's text *now* (the user may have typed
//! elsewhere since), as an edit with undo history when the note is open, as a write to disk
//! otherwise, the same way the whole-file revert writes. When that part changed since, the
//! undo is refused and says so, and the text is left alone ([`doc_markdown::diff`]). Each Keep
//! and Undo goes to the activity log as the user's.
//!
//! Marks are kept per record (a change that starts again, after someone else edited the
//! note, starts unreviewed) and by the part's id, so they survive the agent's next edit to
//! other parts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use doc_agent::AgentChange;
use doc_kernel::{ActivityAction, ActivityEntry, ActivitySource};
use doc_markdown::diff::{
    self as md_diff, CONTEXT, DisplayItem, FileReview, HunkId, HunkState, LineDiff,
};

use super::AppState;
use crate::windows::{WindowContent, WindowEvent};

/// Rows of a file's diff drawn at once; a longer diff is drawn in windows of this many
/// around the selected part (with "Show earlier" / "Show later").
pub const MAX_DRAWN_ROWS: usize = 400;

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
        let first_pending = self.agent.changes.get(rel).and_then(|change| {
            let cached = self.review.cache.get(rel)?;
            cached
                .diff
                .hunks
                .iter()
                .position(|h| self.review.hunk_state(change, h.id) == HunkState::Pending)
        });
        self.review.hunk = first_pending.unwrap_or(0);
        self.review_scroll_to_hunk();
    }

    /// Bring the window's state up to date with the change list: diffs for new versions,
    /// none for files no longer listed. Runs on every poll (cheap when nothing changed).
    pub fn sync_review_window(&mut self) -> bool {
        let mut changed = false;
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
            review.first_row = 0;
            changed = true;
        }
        changed
    }

    /// The selected file's change and its diff, if both are there.
    pub fn review_selected(&self) -> Option<(&AgentChange, &CachedDiff)> {
        let rel = self.review.selected.as_ref()?;
        Some((self.agent.changes.get(rel)?, self.review.cache.get(rel)?))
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
        self.review.hunk = (at + step).clamp(0, count as isize - 1) as usize;
        self.review_scroll_to_hunk();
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
        let Some((_, cached)) = self.review_selected() else {
            return;
        };
        let len = cached.items.len();
        let page = MAX_DRAWN_ROWS * 3 / 4;
        let first = self.review.first_row;
        self.review.first_row = if forward {
            (first + page).min(len.saturating_sub(MAX_DRAWN_ROWS))
        } else {
            first.saturating_sub(page)
        };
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

    /// Undo one part: put its lines back as they were, in the note's text now. Refused (and
    /// said) when that part changed since.
    pub fn review_undo_hunk(&mut self, rel: &Path, id: HunkId) {
        let Some((change, hunk)) = self.review_hunk(rel, id) else {
            return;
        };
        if self.review.hunk_state(&change, id) == HunkState::Undone || change.reverted {
            return;
        }
        let Some(cached) = self.review.cache.get(rel).cloned() else {
            return;
        };
        match self.review_apply_undo(&change, &cached.diff, &[id]) {
            Ok((current, next)) => {
                self.review.marks_mut(&change).mark_undone(&[id]);
                let mut entry = self.review_entry(
                    ActivityAction::PartUndone,
                    &change,
                    Some(&current),
                    Some(&next),
                );
                (entry.added, entry.removed) = (hunk.removed(), hunk.added());
                self.log_activity(entry);
                self.flush_activity();
                self.review.refused = None;
                let all_undone = self
                    .review
                    .marks_for(&change)
                    .is_some_and(|r| r.all_undone(&cached.diff));
                if all_undone {
                    self.agent.changes.mark_reverted(rel);
                }
                self.set_status(format!("Undid part of {}", rel.display()));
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
        (entry.added, entry.removed) = (change.stats.added, change.stats.removed);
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

    /// Put back every part of `change` not yet undone, in the note's text now (all or
    /// nothing), marking them undone. `Ok` with the text before and after.
    pub(crate) fn review_undo_rest(
        &mut self,
        change: &AgentChange,
    ) -> Result<(String, String), String> {
        self.sync_review_window();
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
        let done = self.review_apply_undo(change, &cached.diff, &ids)?;
        self.review.marks_mut(change).mark_undone(&ids);
        Ok(done)
    }

    /// Undo `ids` of `diff` in `change`'s note as it is now, writing the result the way the
    /// whole-file revert does (an edit with undo history in an open note). `Ok` with the text
    /// before and after.
    fn review_apply_undo(
        &mut self,
        change: &AgentChange,
        diff: &LineDiff,
        ids: &[HunkId],
    ) -> Result<(String, String), String> {
        let rel = &change.rel_path;
        let current = self.kernel.api_read(rel).map_err(|e| format!("{e}"))?;
        let next = md_diff::undo_hunks(diff, ids, &current).map_err(|e| e.to_string())?;
        if next == current {
            return Ok((current, next));
        }
        let open = self
            .kernel
            .agent_revert(rel, Some(&next), &current)
            .map_err(|e| e.to_string())?;
        match open {
            Some(idx) => self.sync_buffer_view(idx),
            None => self.reload_viewer_docs(&[rel.to_path_buf()], true),
        }
        self.refresh_all_previews();
        Ok((current, next))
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
            self.review.hunk = next;
            self.review_scroll_to_hunk();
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

    /// The window's keys: j / k and the arrow keys move between parts.
    pub(crate) fn review_window_key(&mut self, _key: &str, ev: &rune::KeyEvent) -> bool {
        use rune::Key;
        if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt || self.review.show_proposal {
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

    /// How many files are still to review.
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
}
