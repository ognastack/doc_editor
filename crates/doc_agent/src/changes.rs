//! Per-session record of files the agent changed through the editor, with revert data.

use std::path::{Path, PathBuf};

/// Lines added/removed between two texts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineStats {
    pub added: usize,
    pub removed: usize,
}

/// Cheap change size: strips the common leading and trailing lines and counts the rest.
/// Exact for the common single-region edit; an upper bound when edits are scattered.
pub fn line_stats(before: &str, after: &str) -> LineStats {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    LineStats {
        added: new.len() - prefix - suffix,
        removed: old.len() - prefix - suffix,
    }
}

/// One file the agent changed during the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentChange {
    /// Vault-relative path.
    pub rel_path: PathBuf,
    /// Content before the agent's first change in this session; `None` if the agent created it.
    pub before: Option<String>,
    /// Content after the agent's latest change.
    pub after: String,
    pub reverted: bool,
    /// Lines added/removed versus `before` (computed once per change, not per frame).
    pub stats: LineStats,
    /// Changes each time `before` or `after` does (unique in the log), so a view can keep
    /// what it computed from them until then.
    pub version: u64,
    /// The version this record started at: the same while the agent's edits continue one
    /// another, new when the record starts again (after a revert, or someone else's edit).
    pub started: u64,
    /// The text the user's review left after undoing parts of exactly the agent's text: an
    /// agent write from that text continues this record (the parts still to review stay to
    /// review) instead of starting it again.
    pub reviewed_text: Option<String>,
}

impl AgentChange {
    fn new(rel_path: &Path, before: Option<String>, after: String, version: u64) -> Self {
        let stats = line_stats(before.as_deref().unwrap_or(""), &after);
        Self {
            rel_path: rel_path.to_path_buf(),
            before,
            after,
            reverted: false,
            stats,
            version,
            started: version,
            reviewed_text: None,
        }
    }

    pub fn is_new_file(&self) -> bool {
        self.before.is_none()
    }
}

/// Files changed by the agent, in first-change order. Revert restores the content from before
/// the *first* change in the session, however many times the agent edited the file since, as
/// long as each change continued from the agent's last one. When something else (the user, or
/// another tool) changed the file in between, the record starts again from that content, so a
/// revert never discards work that wasn't the agent's.
#[derive(Debug, Clone, Default)]
pub struct ChangeLog {
    changes: Vec<AgentChange>,
    next_version: u64,
}

impl ChangeLog {
    pub fn record(&mut self, rel_path: &Path, before: Option<String>, after: String) {
        self.next_version += 1;
        let version = self.next_version;
        match self.changes.iter_mut().find(|c| c.rel_path == rel_path) {
            // The file still held what the agent left (or what the review left of it): one run
            // of agent edits.
            Some(existing)
                if !existing.reverted
                    && (before.as_deref() == Some(existing.after.as_str())
                        || (before.is_some() && before == existing.reviewed_text)) =>
            {
                existing.stats = line_stats(existing.before.as_deref().unwrap_or(""), &after);
                existing.after = after;
                existing.version = version;
                existing.reviewed_text = None;
            }
            // Reverted, or edited by someone else since: start from what the file held now.
            Some(existing) => *existing = AgentChange::new(rel_path, before, after, version),
            None => self
                .changes
                .push(AgentChange::new(rel_path, before, after, version)),
        }
    }

    /// The user's review undid parts of `rel_path`'s change, leaving `text`: when the file held
    /// exactly the agent's text (or what an earlier undo left of it), the agent's next write
    /// from `text` continues the record. Otherwise (someone else typed in it too) nothing
    /// changes, and that write starts the record again, as after any other edit.
    pub fn reviewed(&mut self, rel_path: &Path, from: &str, text: String) {
        if let Some(c) = self.changes.iter_mut().find(|c| c.rel_path == rel_path)
            && !c.reverted
            && (from == c.after || c.reviewed_text.as_deref() == Some(from))
        {
            c.reviewed_text = Some(text);
        }
    }

    /// Drop the record of `rel_path` (its review is done).
    pub fn remove(&mut self, rel_path: &Path) {
        self.changes.retain(|c| c.rel_path != rel_path);
    }

    /// Follow a rename or move (of the file itself or of a folder containing it), so Revert
    /// acts on the file's new location.
    /// A record already at a destination (a file the agent changed that was since deleted or
    /// reverted away) is dropped, so each path has one record.
    pub fn rename_prefix(&mut self, old: &Path, new: &Path) {
        let mut moved = Vec::with_capacity(self.changes.len());
        for c in &mut self.changes {
            let to = if c.rel_path == old {
                Some(new.to_path_buf())
            } else {
                c.rel_path.strip_prefix(old).ok().map(|rest| new.join(rest))
            };
            moved.push(to.is_some());
            if let Some(to) = to {
                c.rel_path = to;
            }
        }
        let destinations: Vec<PathBuf> = self
            .changes
            .iter()
            .zip(&moved)
            .filter(|(_, m)| **m)
            .map(|(c, _)| c.rel_path.clone())
            .collect();
        let mut moved = moved.into_iter();
        self.changes.retain(|c| {
            let was_moved = moved.next().unwrap_or(false);
            was_moved || !destinations.contains(&c.rel_path)
        });
    }

    pub fn changes(&self) -> &[AgentChange] {
        &self.changes
    }

    pub fn get(&self, rel_path: &Path) -> Option<&AgentChange> {
        self.changes.iter().find(|c| c.rel_path == rel_path)
    }

    pub fn mark_reverted(&mut self, rel_path: &Path) {
        if let Some(c) = self.changes.iter_mut().find(|c| c.rel_path == rel_path) {
            c.reverted = true;
        }
    }

    pub fn active_count(&self) -> usize {
        self.changes.iter().filter(|c| !c.reverted).count()
    }

    /// Lines added and removed across the changes not reverted.
    pub fn active_totals(&self) -> LineStats {
        self.changes
            .iter()
            .filter(|c| !c.reverted)
            .fold(LineStats::default(), |sum, c| LineStats {
                added: sum.added + c.stats.added,
                removed: sum.removed + c.stats.removed,
            })
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn clear(&mut self) {
        self.changes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_between_agent_edits_is_never_reverted_away() {
        let mut log = ChangeLog::default();
        let p = Path::new("Note.md");
        log.record(p, Some("v0".into()), "v1".into());
        // The user edits, then the agent edits again on top of the user's text.
        log.record(p, Some("v1 + mine".into()), "v1 + mine + v2".into());
        let c = log.get(p).unwrap();
        assert_eq!(c.before.as_deref(), Some("v1 + mine"));
        assert_eq!(c.after, "v1 + mine + v2");

        // A file the agent created, then the user wrote in: reverting must not trash it.
        let q = Path::new("New.md");
        log.record(q, None, "draft".into());
        log.record(q, Some("draft + mine".into()), "draft + mine + more".into());
        assert!(!log.get(q).unwrap().is_new_file());
    }

    #[test]
    fn renaming_onto_an_old_record_leaves_one_record() {
        let mut log = ChangeLog::default();
        log.record(Path::new("A.md"), None, "a".into());
        log.record(Path::new("B.md"), Some("b0".into()), "b1".into());
        log.mark_reverted(Path::new("A.md"));
        log.rename_prefix(Path::new("B.md"), Path::new("A.md"));
        assert_eq!(log.changes().len(), 1);
        let c = log.get(Path::new("A.md")).unwrap();
        assert!(!c.reverted);
        assert_eq!(c.after, "b1");

        // Folder moves keep every file inside, and drop what they land on.
        log.record(Path::new("Dir/x.md"), Some("x0".into()), "x1".into());
        log.record(Path::new("Other/x.md"), Some("o0".into()), "o1".into());
        log.rename_prefix(Path::new("Dir"), Path::new("Other"));
        assert_eq!(log.changes().len(), 2);
        assert_eq!(log.get(Path::new("Other/x.md")).unwrap().after, "x1");
    }

    #[test]
    fn totals_count_only_changes_not_reverted() {
        let mut log = ChangeLog::default();
        log.record(Path::new("a.md"), Some("x\n".into()), "x\ny\nz\n".into());
        log.record(Path::new("b.md"), None, "new\n".into());
        log.record(Path::new("c.md"), Some("1\n2\n".into()), "1\n".into());
        assert_eq!(log.active_count(), 3);
        assert_eq!(
            log.active_totals(),
            LineStats {
                added: 3,
                removed: 1
            }
        );
        log.mark_reverted(Path::new("b.md"));
        assert_eq!(log.active_count(), 2);
        assert_eq!(
            log.active_totals(),
            LineStats {
                added: 2,
                removed: 1
            }
        );
    }

    #[test]
    fn line_stats_count_the_changed_region() {
        assert_eq!(line_stats("a\nb\nc", "a\nb\nc"), LineStats::default());
        assert_eq!(
            line_stats("a\nb\nc", "a\nB\nB2\nc"),
            LineStats {
                added: 2,
                removed: 1
            }
        );
        assert_eq!(
            line_stats("", "x\ny"),
            LineStats {
                added: 2,
                removed: 0
            }
        );
        assert_eq!(
            line_stats("x\ny", ""),
            LineStats {
                added: 0,
                removed: 2
            }
        );
        // Repeated lines must not be counted twice as prefix and suffix
        assert_eq!(
            line_stats("a\na", "a"),
            LineStats {
                added: 0,
                removed: 1
            }
        );
    }

    #[test]
    fn change_log_keeps_the_first_before_image() {
        let mut log = ChangeLog::default();
        let p = Path::new("Note.md");
        log.record(p, Some("v0".into()), "v1".into());
        let first = log.get(p).unwrap().version;
        log.record(p, Some("v1".into()), "v2".into());
        let c = log.get(p).unwrap();
        assert_eq!((c.before.as_deref(), c.after.as_str()), (Some("v0"), "v2"));
        assert!(c.version > first, "a new version for the new text");

        log.mark_reverted(p);
        assert_eq!(log.active_count(), 0);
        // A new change after a revert starts a fresh record
        log.record(p, Some("v0".into()), "v3".into());
        let c = log.get(p).unwrap();
        assert!(!c.reverted);
        assert_eq!(c.after, "v3");

        log.rename_prefix(Path::new("Note.md"), Path::new("Archive/Note.md"));
        assert!(log.get(Path::new("Archive/Note.md")).is_some());
        assert_eq!(
            log.get(Path::new("Archive/Note.md")).unwrap().stats.added,
            1
        );

        log.record(Path::new("New.md"), None, "fresh".into());
        assert!(log.get(Path::new("New.md")).unwrap().is_new_file());
        assert_eq!(log.changes().len(), 2);
    }

    #[test]
    fn an_agent_write_after_a_part_was_undone_continues_the_record() {
        let mut log = ChangeLog::default();
        let p = Path::new("Plan.md");
        log.record(p, Some("a\nb\nc\n".into()), "A\nb\nC\n".into());
        let started = log.get(p).unwrap().started;
        // The review undid the first part, on exactly the agent's text.
        log.reviewed(p, "A\nb\nC\n", "a\nb\nC\n".into());
        log.record(p, Some("a\nb\nC\n".into()), "a\nb\nC\nD\n".into());
        let c = log.get(p).unwrap();
        assert_eq!(c.started, started, "the same record");
        assert_eq!(c.before.as_deref(), Some("a\nb\nc\n"));
        assert_eq!(c.reviewed_text, None);

        // Undone after the user typed too: their text isn't the agent's to continue from.
        log.reviewed(p, "mine\na\nb\nC\nD\n", "mine\na\nb\nc\nD\n".into());
        assert_eq!(log.get(p).unwrap().reviewed_text, None);
    }
}
