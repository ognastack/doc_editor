//! Line diffs for reviewing a change hunk by hunk: what an agent changed in a note, shown as a
//! unified diff, kept or undone one part at a time.
//!
//! A [`LineDiff`] compares two texts line by line (each line with its own line ending, so a
//! change from `\n` to `\r\n`, or a last line losing its newline, is a change too). Its
//! [`Hunk`]s are the runs of changed lines, each with an id that stays the same while the two
//! texts do ([`HunkId`]).
//!
//! Undoing a hunk ([`undo_hunks`]) works on the note's text *now*, which may differ from the
//! agent's text: the user may have typed elsewhere since. The agent's lines of the hunk are
//! found in the current text by diffing the agent's text against it; when they are all still
//! there, unchanged and together, they are replaced by the lines they replaced. When they
//! aren't (the user edited inside the hunk, or right where an agent's deletion was), the undo
//! is refused ([`UndoError`]) rather than guessed: the text is never corrupted.
//!
//! [`rebase`] uses the same machinery the other way round: it carries a change made to one
//! text over to a newer version of it (a proposed write, after the user typed in the note).
//!
//! Pure: no I/O, no clock.

use std::collections::HashMap;
use std::ops::Range;

use similar::{Algorithm, DiffOp, capture_diff_slices};

/// Lines of context shown around each hunk.
pub const CONTEXT: usize = 3;

/// The lines of `text`, each with its line ending (the last may have none). An empty text has
/// no lines.
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// A line without its line ending (`\n` or `\r\n`).
pub fn line_body(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// A hunk's identity: the same for the same change (its lines before and after, and how many
/// identical changes come before it), so marks made on a hunk survive the diff being computed
/// again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HunkId(pub u64);

/// One run of changed lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub id: HunkId,
    /// The lines of the old text it replaces (indices into [`LineDiff::old`]); empty for lines
    /// only added.
    pub old: Range<usize>,
    /// The lines of the new text that replace them (indices into [`LineDiff::new`]); empty
    /// for lines only removed.
    pub new: Range<usize>,
}

impl Hunk {
    pub fn added(&self) -> usize {
        self.new.len()
    }

    pub fn removed(&self) -> usize {
        self.old.len()
    }
}

/// Two texts compared line by line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineDiff {
    /// The old text's lines, with their endings.
    pub old: Vec<String>,
    /// The new text's lines, with their endings.
    pub new: Vec<String>,
    pub hunks: Vec<Hunk>,
}

impl LineDiff {
    /// Lines added and removed in all.
    pub fn stats(&self) -> (usize, usize) {
        self.hunks
            .iter()
            .fold((0, 0), |(a, r), h| (a + h.added(), r + h.removed()))
    }

    pub fn hunk(&self, id: HunkId) -> Option<&Hunk> {
        self.hunks.iter().find(|h| h.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }
}

/// FNV-1a, for hunk ids that don't depend on the platform or the build.
fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
}

fn hunk_key(old: &[String], new: &[String]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for line in old {
        fnv(&mut h, b"-");
        fnv(&mut h, line.as_bytes());
    }
    fnv(&mut h, b"|");
    for line in new {
        fnv(&mut h, b"+");
        fnv(&mut h, line.as_bytes());
    }
    h
}

/// The line diff from `old` to `new`.
pub fn diff(old: &str, new: &str) -> LineDiff {
    let old_lines = split_lines(old);
    let new_lines = split_lines(new);
    let ops = capture_diff_slices(Algorithm::Myers, &old_lines, &new_lines);
    let old: Vec<String> = old_lines.iter().map(|l| (*l).to_owned()).collect();
    let new: Vec<String> = new_lines.iter().map(|l| (*l).to_owned()).collect();

    // Runs of ops other than Equal make one hunk each.
    let mut ranges: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut open: Option<(Range<usize>, Range<usize>)> = None;
    for op in &ops {
        match *op {
            DiffOp::Equal { .. } => {
                if let Some(r) = open.take() {
                    ranges.push(r);
                }
            }
            _ => {
                let (o, n) = (op.old_range(), op.new_range());
                open = Some(match open.take() {
                    Some((ro, rn)) => (ro.start..o.end, rn.start..n.end),
                    None => (o, n),
                });
            }
        }
    }
    if let Some(r) = open.take() {
        ranges.push(r);
    }

    let mut seen: HashMap<u64, u64> = HashMap::new();
    let hunks = ranges
        .into_iter()
        .map(|(o, n)| {
            let key = hunk_key(&old[o.clone()], &new[n.clone()]);
            let nth = seen.entry(key).or_insert(0);
            let mut h = key;
            fnv(&mut h, &nth.to_le_bytes());
            *nth += 1;
            Hunk {
                id: HunkId(h),
                old: o,
                new: n,
            }
        })
        .collect();
    LineDiff { old, new, hunks }
}

/// What a row of the unified diff shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Context,
    Removed,
    Added,
}

/// One line of the unified diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: RowKind,
    /// 1-based line numbers in the old and new texts (a removed line has no new number, an
    /// added one no old number).
    pub old_no: Option<usize>,
    pub new_no: Option<usize>,
    /// The line without its ending.
    pub text: String,
    /// The line ends the text with no newline.
    pub no_newline: bool,
}

/// A piece of the unified diff, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayItem {
    /// The start of hunk `index` (into [`LineDiff::hunks`]): where its actions go.
    HunkStart(usize),
    Line(DiffRow),
    /// Unchanged lines left out.
    Gap(usize),
}

/// The unified diff to draw: each hunk's changed lines with up to `context` unchanged lines
/// around them, and gaps for the unchanged lines between. Hunks closer than twice the context
/// share the lines between them.
pub fn display(d: &LineDiff, context: usize) -> Vec<DisplayItem> {
    let mut items = Vec::new();
    let row = |kind, old_no: Option<usize>, new_no: Option<usize>, line: &str| {
        DisplayItem::Line(DiffRow {
            kind,
            old_no: old_no.map(|n| n + 1),
            new_no: new_no.map(|n| n + 1),
            text: line_body(line).to_owned(),
            no_newline: !line.ends_with('\n'),
        })
    };
    // Unchanged lines map old index → new index by a constant shift between hunks.
    let context_line =
        |old_i: usize, new_i: usize| row(RowKind::Context, Some(old_i), Some(new_i), &d.old[old_i]);
    let (mut old_at, mut new_at) = (0usize, 0usize);
    for (i, h) in d.hunks.iter().enumerate() {
        // Unchanged lines from (old_at, new_at) to the hunk.
        let gap = h.old.start - old_at;
        let lead = if i == 0 { 0 } else { context };
        if gap > lead + context {
            for k in 0..lead {
                items.push(context_line(old_at + k, new_at + k));
            }
            items.push(DisplayItem::Gap(gap - lead - context));
            for k in (gap - context)..gap {
                items.push(context_line(old_at + k, new_at + k));
            }
        } else {
            for k in 0..gap {
                items.push(context_line(old_at + k, new_at + k));
            }
        }
        items.push(DisplayItem::HunkStart(i));
        for o in h.old.clone() {
            items.push(row(RowKind::Removed, Some(o), None, &d.old[o]));
        }
        for n in h.new.clone() {
            items.push(row(RowKind::Added, None, Some(n), &d.new[n]));
        }
        old_at = h.old.end;
        new_at = h.new.end;
    }
    if !d.hunks.is_empty() {
        let tail = d.old.len() - old_at;
        for k in 0..tail.min(context) {
            items.push(context_line(old_at + k, new_at + k));
        }
        if tail > context {
            items.push(DisplayItem::Gap(tail - context));
        }
    }
    items
}

/// Why an undo (or a rebase) can't be done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoError {
    /// These hunks' lines changed since (or lines were added where an agent removed some):
    /// they can only be reverted by hand.
    Changed(Vec<HunkId>),
    /// No such hunk in the diff.
    Unknown(HunkId),
}

impl std::fmt::Display for UndoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UndoError::Changed(ids) if ids.len() == 1 => {
                f.write_str("this part changed since; revert it by hand")
            }
            UndoError::Changed(ids) => {
                write!(f, "{} parts changed since; revert them by hand", ids.len())
            }
            UndoError::Unknown(_) => f.write_str("that part of the change is gone"),
        }
    }
}

/// Where each line of `from` is in `to`, when it is there unchanged (by a line diff).
fn line_map(from: &[String], to: &[&str]) -> Vec<Option<usize>> {
    let from_refs: Vec<&str> = from.iter().map(String::as_str).collect();
    let mut map = vec![None; from.len()];
    for op in capture_diff_slices(Algorithm::Myers, &from_refs, to) {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = op
        {
            for k in 0..len {
                map[old_index + k] = Some(new_index + k);
            }
        }
    }
    map
}

/// Where the lines `range` of the new text are in the current text, if they are all there,
/// unchanged and together. For an empty range (lines only removed), the point where they
/// were, if the lines on both sides of it are still there and still next to each other.
fn locate(range: &Range<usize>, map: &[Option<usize>], current_len: usize) -> Option<Range<usize>> {
    if range.is_empty() {
        let at = range.start;
        let before = at.checked_sub(1).map(|i| map[i]);
        let after = (at < map.len()).then(|| map[at]);
        return match (before, after) {
            (Some(Some(b)), Some(Some(a))) if a == b + 1 => Some(a..a),
            (Some(Some(b)), None) => Some(b + 1..b + 1),
            (None, Some(Some(a))) => Some(a..a),
            // The new text was empty: only an empty current text is where it was.
            (None, None) if current_len == 0 => Some(0..0),
            _ => None,
        };
    }
    let start = map[range.start]?;
    for (k, i) in range.clone().enumerate() {
        if map[i] != Some(start + k) {
            return None;
        }
    }
    Some(start..start + range.len())
}

/// Undo `ids` (hunks of `d`, the change from `d.old` to `d.new`) in `current`, the text as it
/// is now: each hunk's new lines are put back to its old lines. All or nothing: when any of
/// them can't be found intact in `current`, nothing is undone and the error lists them.
pub fn undo_hunks(d: &LineDiff, ids: &[HunkId], current: &str) -> Result<String, UndoError> {
    let mut hunks = Vec::with_capacity(ids.len());
    for id in ids {
        hunks.push(d.hunk(*id).ok_or(UndoError::Unknown(*id))?);
    }
    let cur = split_lines(current);
    let map = line_map(&d.new, &cur);
    let mut spans: Vec<(Range<usize>, &Hunk)> = Vec::with_capacity(hunks.len());
    let mut changed = Vec::new();
    for h in hunks {
        match locate(&h.new, &map, cur.len()) {
            Some(span) => spans.push((span, h)),
            None => changed.push(h.id),
        }
    }
    if !changed.is_empty() {
        return Err(UndoError::Changed(changed));
    }
    spans.sort_by_key(|(span, _)| (span.start, span.end));
    let mut out = String::with_capacity(current.len());
    let mut at = 0;
    for (span, h) in spans {
        for line in &cur[at..span.start] {
            out.push_str(line);
        }
        for line in &d.old[h.old.clone()] {
            out.push_str(line);
        }
        at = span.end;
    }
    for line in &cur[at..] {
        out.push_str(line);
    }
    Ok(out)
}

/// Undo every hunk of `d` in `current` (all or nothing).
pub fn undo_all(d: &LineDiff, current: &str) -> Result<String, UndoError> {
    let ids: Vec<HunkId> = d.hunks.iter().map(|h| h.id).collect();
    undo_hunks(d, &ids, current)
}

/// Carry the change from `base` to `changed` over to `current` (a later version of `base`):
/// `changed` itself when `current` is still `base`, else `current` with each of the change's
/// hunks made where its lines still are. Refused, listing the hunks (of `diff(base, changed)`),
/// when some of them overlap what changed since.
pub fn rebase(base: &str, changed: &str, current: &str) -> Result<String, UndoError> {
    if current == base {
        return Ok(changed.to_owned());
    }
    // Undoing the change from `changed` back to `base` puts `changed`'s lines where `base`'s
    // are in `current`.
    let back = diff(changed, base);
    undo_all(&back, current).map_err(|e| match e {
        // Name the hunks of the forward change, which is what the caller shows.
        UndoError::Changed(ids) => {
            let forward = diff(base, changed);
            let named: Vec<HunkId> = ids
                .iter()
                .filter_map(|id| {
                    let h = back.hunk(*id)?;
                    forward
                        .hunks
                        .iter()
                        .find(|f| f.old == h.new && f.new == h.old)
                        .map(|f| f.id)
                })
                .collect();
            UndoError::Changed(if named.is_empty() { ids } else { named })
        }
        other => other,
    })
}

/// Where a hunk is in the review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HunkState {
    #[default]
    Pending,
    /// Kept as the agent made it.
    Kept,
    /// Put back as it was.
    Undone,
}

/// The review marks of one file's hunks. Marks are by [`HunkId`], so they survive the diff
/// being computed again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileReview {
    marks: HashMap<HunkId, HunkState>,
}

impl FileReview {
    pub fn state(&self, id: HunkId) -> HunkState {
        self.marks.get(&id).copied().unwrap_or_default()
    }

    /// Keep a hunk: reviewed, the text as it is.
    pub fn keep(&mut self, id: HunkId) {
        self.marks.insert(id, HunkState::Kept);
    }

    /// Mark hunks undone (once their undo was applied to the text).
    pub fn mark_undone(&mut self, ids: &[HunkId]) {
        for id in ids {
            self.marks.insert(*id, HunkState::Undone);
        }
    }

    /// Keep every hunk not yet reviewed.
    pub fn keep_all(&mut self, d: &LineDiff) {
        for h in &d.hunks {
            self.marks.entry(h.id).or_insert(HunkState::Kept);
        }
    }

    /// The hunks of `d` not yet reviewed.
    pub fn pending<'a>(&'a self, d: &'a LineDiff) -> impl Iterator<Item = &'a Hunk> + 'a {
        d.hunks
            .iter()
            .filter(|h| self.state(h.id) == HunkState::Pending)
    }

    /// Every hunk of `d` is kept or undone.
    pub fn all_reviewed(&self, d: &LineDiff) -> bool {
        self.pending(d).next().is_none()
    }

    /// Every hunk of `d` is undone.
    pub fn all_undone(&self, d: &LineDiff) -> bool {
        !d.hunks.is_empty()
            && d.hunks
                .iter()
                .all(|h| self.state(h.id) == HunkState::Undone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(d: &LineDiff) -> Vec<HunkId> {
        d.hunks.iter().map(|h| h.id).collect()
    }

    #[test]
    fn hunks_are_runs_of_changed_lines() {
        let d = diff("a\nb\nc\nd\ne\n", "a\nB\nc\nd\nE\nf\n");
        assert_eq!(d.hunks.len(), 2);
        assert_eq!(
            (d.hunks[0].old.clone(), d.hunks[0].new.clone()),
            (1..2, 1..2)
        );
        assert_eq!(
            (d.hunks[1].old.clone(), d.hunks[1].new.clone()),
            (4..5, 4..6)
        );
        assert_eq!(d.stats(), (3, 2));
        assert!(diff("same\n", "same\n").is_empty());
    }

    #[test]
    fn empty_texts_and_created_files() {
        assert!(diff("", "").is_empty());
        // A file the agent created: everything is added.
        let d = diff("", "# New\n\nbody\n");
        assert_eq!(d.hunks.len(), 1);
        assert_eq!(d.stats(), (3, 0));
        assert_eq!(undo_all(&d, "# New\n\nbody\n").unwrap(), "");
        // Emptied by the agent.
        let d = diff("x\ny\n", "");
        assert_eq!(d.stats(), (0, 2));
        assert_eq!(undo_all(&d, "").unwrap(), "x\ny\n");
        // ... but the user typed in it since: the deletion's place is gone.
        assert!(matches!(
            undo_all(&d, "typed\n"),
            Err(UndoError::Changed(_))
        ));
    }

    #[test]
    fn a_trailing_newline_is_part_of_the_line() {
        let d = diff("a\nb", "a\nb\n");
        assert_eq!(d.stats(), (1, 1));
        let rows = display(&d, CONTEXT);
        assert!(rows.iter().any(|r| matches!(
            r,
            DisplayItem::Line(DiffRow {
                kind: RowKind::Removed,
                no_newline: true,
                ..
            })
        )));
        assert_eq!(undo_all(&d, "a\nb\n").unwrap(), "a\nb");

        // Text added after a last line with no newline changes that line too.
        let d = diff("a", "a\nb");
        assert_eq!(d.stats(), (2, 1));
        assert_eq!(undo_all(&d, "a\nb").unwrap(), "a");
        let d = diff("a\n", "a\nb");
        assert_eq!(d.stats(), (1, 0));
        assert_eq!(undo_all(&d, "a\nb").unwrap(), "a\n");
    }

    #[test]
    fn crlf_lines_keep_their_endings() {
        let before = "one\r\ntwo\r\nthree\r\n";
        let after = "one\r\nTWO\r\nthree\r\n";
        let d = diff(before, after);
        assert_eq!(d.stats(), (1, 1));
        let rows = display(&d, CONTEXT);
        let texts: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                DisplayItem::Line(l) => Some(l.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["one", "two", "TWO", "three"]);
        // The user typed below, with CRLF too.
        let current = "one\r\nTWO\r\nthree\r\nmine\r\n";
        assert_eq!(
            undo_all(&d, current).unwrap(),
            "one\r\ntwo\r\nthree\r\nmine\r\n"
        );
        // A line-ending change alone is a change.
        let d = diff("a\nb\n", "a\r\nb\n");
        assert_eq!(d.stats(), (1, 1));
        assert_eq!(undo_all(&d, "a\r\nb\n").unwrap(), "a\nb\n");
    }

    #[test]
    fn unicode_lines() {
        let d = diff("café\n日本\n🎉\n", "café\n日本語\n🎉\n");
        assert_eq!(d.stats(), (1, 1));
        let current = "Ünïcode\ncafé\n日本語\n🎉\n";
        assert_eq!(undo_all(&d, current).unwrap(), "Ünïcode\ncafé\n日本\n🎉\n");
    }

    #[test]
    fn adjacent_hunks_are_undone_one_at_a_time() {
        // Changed lines with one unchanged line between: two hunks.
        let before = "a\nb\nc\nd\n";
        let after = "A\nb\nC\nd\n";
        let d = diff(before, after);
        assert_eq!(d.hunks.len(), 2);
        let (h0, h1) = (d.hunks[0].id, d.hunks[1].id);
        assert_eq!(undo_hunks(&d, &[h0], after).unwrap(), "a\nb\nC\nd\n");
        assert_eq!(undo_hunks(&d, &[h1], after).unwrap(), "A\nb\nc\nd\n");
        // A removal right after a replacement is one hunk (no unchanged line between).
        let d = diff("a\nb\nc\n", "A\nc\n");
        assert_eq!(d.hunks.len(), 1);
        assert_eq!(undo_all(&d, "A\nc\n").unwrap(), "a\nb\nc\n");
    }

    #[test]
    fn user_edits_before_and_after_a_hunk_are_kept() {
        let before = "# T\none\ntwo\nthree\nfour\n";
        let after = "# T\none\nTWO\nthree\nfour\n";
        let d = diff(before, after);
        // Before the hunk.
        let current = "# Title\nzero\none\nTWO\nthree\nfour\n";
        assert_eq!(
            undo_all(&d, current).unwrap(),
            "# Title\nzero\none\ntwo\nthree\nfour\n"
        );
        // After it.
        let current = "# T\none\nTWO\nthree\nfour\nfive\n";
        assert_eq!(
            undo_all(&d, current).unwrap(),
            "# T\none\ntwo\nthree\nfour\nfive\n"
        );
        // Right next to it, on both sides.
        let current = "# T\nONE\nTWO\nTHREE\nfour\n";
        assert_eq!(
            undo_all(&d, current).unwrap(),
            "# T\nONE\ntwo\nTHREE\nfour\n"
        );
    }

    #[test]
    fn a_user_edit_inside_a_hunk_refuses_the_undo() {
        let before = "a\nb\nc\nd\n";
        let after = "a\nX\nY\nd\n";
        let d = diff(before, after);
        let id = d.hunks[0].id;
        for current in [
            "a\nX\nY!\nd\n",      // a line of the hunk edited
            "a\nX\nmine\nY\nd\n", // a line typed inside it
            "a\nY\nd\n",          // one of its lines deleted
        ] {
            assert_eq!(
                undo_hunks(&d, &[id], current),
                Err(UndoError::Changed(vec![id])),
                "{current:?}"
            );
        }
        // A line typed where the agent deleted lines: their place is taken.
        let d = diff("a\nb\nc\n", "a\nc\n");
        assert!(matches!(
            undo_all(&d, "a\nmine\nc\n"),
            Err(UndoError::Changed(_))
        ));
        assert_eq!(undo_all(&d, "a\nc\nmine\n").unwrap(), "a\nb\nc\nmine\n");
    }

    #[test]
    fn undo_is_all_or_nothing_across_hunks() {
        let d = diff("a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");
        let both = ids(&d);
        let current = "A\nb\nc\nd\nE!\n";
        assert_eq!(
            undo_hunks(&d, &both, current),
            Err(UndoError::Changed(vec![both[1]]))
        );
        assert_eq!(
            undo_hunks(&d, &both[..1], current).unwrap(),
            "a\nb\nc\nd\nE!\n"
        );
        assert_eq!(
            undo_hunks(&d, &[HunkId(7)], current),
            Err(UndoError::Unknown(HunkId(7)))
        );
    }

    #[test]
    fn hunks_undone_in_any_order_end_at_the_old_text() {
        let before = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let after = "1\nTWO\n3\n4\n5\n6\n7\nEIGHT\nnine-ish\n9\n";
        let d = diff(before, after);
        assert!(d.hunks.len() >= 2);
        let all = ids(&d);
        let mut forward = after.to_owned();
        for id in &all {
            forward = undo_hunks(&d, &[*id], &forward).unwrap();
        }
        let mut backward = after.to_owned();
        for id in all.iter().rev() {
            backward = undo_hunks(&d, &[*id], &backward).unwrap();
        }
        assert_eq!(forward, before);
        assert_eq!(backward, before);
        // With the user's line in between, still.
        let mut typed = format!("{after}user\n");
        for id in all.iter().rev() {
            typed = undo_hunks(&d, &[*id], &typed).unwrap();
        }
        assert_eq!(typed, format!("{before}user\n"));
    }

    #[test]
    fn hunk_ids_are_stable_and_distinct() {
        let a = diff("x\na\nx\na\n", "x\nb\nx\nb\n");
        let b = diff("x\na\nx\na\n", "x\nb\nx\nb\n");
        assert_eq!(ids(&a), ids(&b));
        // The same change twice: two ids.
        assert_ne!(a.hunks[0].id, a.hunks[1].id);
        // A hunk keeps its id when another one changes.
        let c = diff("x\na\nx\na\n", "x\nb\nx\nc\n");
        assert_eq!(c.hunks[0].id, a.hunks[0].id);
    }

    #[test]
    fn display_shows_context_and_gaps() {
        let before: String = (1..=20).map(|n| format!("{n}\n")).collect();
        let after: String = (1..=20)
            .map(|n| match n {
                2 => "two\n".to_owned(),
                15 => "fifteen\n".to_owned(),
                n => format!("{n}\n"),
            })
            .collect();
        let d = diff(&before, &after);
        let items = display(&d, 3);
        let gaps: Vec<usize> = items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Gap(n) => Some(*n),
                _ => None,
            })
            .collect();
        // 1, [2], 3-5 shown; 6-11 left out; 12-14, [15], 16-18; 19-20 left out.
        assert_eq!(gaps, vec![6, 2]);
        assert_eq!(
            items
                .iter()
                .filter(|i| matches!(i, DisplayItem::HunkStart(_)))
                .count(),
            2
        );
        let first = items.iter().find_map(|i| match i {
            DisplayItem::Line(l) if l.kind == RowKind::Removed => Some(l.clone()),
            _ => None,
        });
        assert_eq!(
            first.map(|l| (l.old_no, l.new_no, l.text)),
            Some((Some(2), None, "2".to_owned()))
        );
        assert!(display(&diff("a\n", "a\n"), 3).is_empty());
    }

    #[test]
    fn rebase_carries_a_change_over_to_newer_text() {
        let base = "# Plan\nstep one\nstep two\n";
        let changed = "# Plan\nstep one\nstep 2\n";
        assert_eq!(rebase(base, changed, base).unwrap(), changed);
        let current = "# My plan\nstep one\nstep two\n";
        assert_eq!(
            rebase(base, changed, current).unwrap(),
            "# My plan\nstep one\nstep 2\n"
        );
        // The user changed the same line: refused.
        let current = "# Plan\nstep one\nstep two!\n";
        let err = rebase(base, changed, current).unwrap_err();
        assert_eq!(
            err,
            UndoError::Changed(vec![diff(base, changed).hunks[0].id])
        );
        // A new file proposal against a file that appeared since.
        assert!(rebase("", "new\n", "someone else's\n").is_err());
    }

    #[test]
    fn review_marks_follow_hunk_ids() {
        let d = diff("a\nb\nc\n", "A\nb\nC\n");
        let mut r = FileReview::default();
        assert_eq!(r.pending(&d).count(), 2);
        r.keep(d.hunks[0].id);
        assert_eq!(r.state(d.hunks[0].id), HunkState::Kept);
        assert!(!r.all_reviewed(&d));
        r.mark_undone(&[d.hunks[1].id]);
        assert!(r.all_reviewed(&d));
        assert!(!r.all_undone(&d));
        let mut s = FileReview::default();
        s.keep_all(&d);
        assert!(s.all_reviewed(&d));
        // The same diff computed again keeps the marks.
        assert!(r.all_reviewed(&diff("a\nb\nc\n", "A\nb\nC\n")));
    }
}
