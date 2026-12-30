//! Line diffs for reviewing a change hunk by hunk: what an agent changed in a note, shown as a
//! unified diff, kept or undone one part at a time.
//!
//! A [`LineDiff`] compares two texts line by line (each line with its own line ending, so a
//! change from `\n` to `\r\n`, or a last line losing its newline, is a change too). Its
//! [`Hunk`]s are the runs of changed lines, each with an id that stays the same while the two
//! texts do ([`HunkId`]): made of the change and the unchanged lines on either side of it, so
//! two identical changes in different places have different ids.
//!
//! Undoing a hunk ([`undo_hunks`]) works on the note's text *now*, which may differ from the
//! agent's text: the user may have typed elsewhere since. The agent's lines of the hunk are
//! found in the current text by diffing the agent's text against it; when they are all still
//! there, unchanged, together, and anchored to the unchanged lines around them, they are
//! replaced by the lines they replaced. When they aren't (the user edited inside the hunk, or
//! right where an agent's deletion was, or the lines could be another copy of the same text),
//! the undo is refused ([`UndoError`]) rather than guessed: the text is never corrupted, and
//! lines are never glued together (a line put back where it had no newline gets one when text
//! follows it).
//!
//! [`rebase`] uses the same machinery the other way round: it carries a change made to one
//! text over to a newer version of it (a proposed write, after the user typed in the note).
//!
//! No I/O. A diff gives up refining after [`DIFF_TIME_LIMIT`] (long rewrites would otherwise
//! hold the editor up): it is then coarser, larger runs shown replaced, never wrong.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_deadline};

/// Lines of context shown around each hunk.
pub const CONTEXT: usize = 3;

/// How long one diff may take before it settles for a coarser result.
pub const DIFF_TIME_LIMIT: Duration = Duration::from_millis(100);

/// Set once a process wants every diff worked out in full ([`run_diffs_in_full`]).
static IN_FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Work every diff in this process out in full, however long it takes, instead of settling
/// for a coarser result after [`DIFF_TIME_LIMIT`]. For reproducible renders (scenes and their
/// digests): with the limit, a slow machine can draw different parts than a fast one.
pub fn run_diffs_in_full() {
    IN_FULL.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn deadline() -> Option<Instant> {
    if IN_FULL.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    Instant::now().checked_add(DIFF_TIME_LIMIT)
}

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

/// A hunk's identity: the same for the same change in the same place (its lines before and
/// after, the unchanged line on each side, and how many identical such changes come before
/// it), so marks made on a hunk survive the diff being computed again.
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

/// A hunk's key: its lines, and the unchanged line on each side (or the text's start / end).
fn hunk_key(old: &[String], new: &[String], before: Option<&str>, after: Option<&str>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    match before {
        Some(line) => {
            fnv(&mut h, b"<");
            fnv(&mut h, line.as_bytes());
        }
        None => fnv(&mut h, b"^"),
    }
    for line in old {
        fnv(&mut h, b"-");
        fnv(&mut h, line.as_bytes());
    }
    fnv(&mut h, b"|");
    for line in new {
        fnv(&mut h, b"+");
        fnv(&mut h, line.as_bytes());
    }
    match after {
        Some(line) => {
            fnv(&mut h, b">");
            fnv(&mut h, line.as_bytes());
        }
        None => fnv(&mut h, b"$"),
    }
    h
}

/// The line diff from `old` to `new` (within [`DIFF_TIME_LIMIT`]).
pub fn diff(old: &str, new: &str) -> LineDiff {
    let old_lines = split_lines(old);
    let new_lines = split_lines(new);
    let ops = capture_diff_deadline(
        Algorithm::Myers,
        &old_lines,
        0..old_lines.len(),
        &new_lines,
        0..new_lines.len(),
        deadline(),
    );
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
            let before = n.start.checked_sub(1).map(|i| new[i].as_str());
            let after = new.get(n.end).map(String::as_str);
            let key = hunk_key(&old[o.clone()], &new[n.clone()], before, after);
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
    /// For a removed or added line paired with one on the other side (the `n`th removed line
    /// of a hunk with its `n`th added line): the byte offset in `text` where the two first
    /// differ, so a long line can be shown from there.
    pub differs_at: Option<usize>,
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

/// The byte offset where `a` and `b` first differ (at a character boundary of both), or
/// `None` when they are the same.
pub fn first_difference(a: &str, b: &str) -> Option<usize> {
    if a == b {
        return None;
    }
    let mut at = 0;
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            return Some(at);
        }
        at += x.len_utf8();
    }
    Some(at)
}

/// The unified diff to draw: each hunk's changed lines with up to `context` unchanged lines
/// around them, and gaps for the unchanged lines between. Hunks closer than twice the context
/// share the lines between them.
pub fn display(d: &LineDiff, context: usize) -> Vec<DisplayItem> {
    let mut items = Vec::new();
    let row =
        |kind, old_no: Option<usize>, new_no: Option<usize>, line: &str, other: Option<&str>| {
            let text = line_body(line);
            DisplayItem::Line(DiffRow {
                kind,
                old_no: old_no.map(|n| n + 1),
                new_no: new_no.map(|n| n + 1),
                differs_at: other.and_then(|o| first_difference(text, line_body(o))),
                text: text.to_owned(),
                no_newline: !line.ends_with('\n'),
            })
        };
    // Unchanged lines map old index → new index by a constant shift between hunks.
    let context_line = |old_i: usize, new_i: usize| {
        row(
            RowKind::Context,
            Some(old_i),
            Some(new_i),
            &d.old[old_i],
            None,
        )
    };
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
        for (n, o) in h.old.clone().enumerate() {
            let paired = h.new.clone().nth(n).map(|j| d.new[j].as_str());
            items.push(row(RowKind::Removed, Some(o), None, &d.old[o], paired));
        }
        for (n, j) in h.new.clone().enumerate() {
            let paired = h.old.clone().nth(n).map(|o| d.old[o].as_str());
            items.push(row(RowKind::Added, None, Some(j), &d.new[j], paired));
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
    /// These hunks' lines changed since (or lines were added where an agent removed some, or
    /// they can't be told apart from another copy of the same lines): they can only be
    /// reverted by hand.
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

/// A line as the agent's text and the current one are matched: the same text, except that
/// the agent's last line, when it had no newline, also matches that line with one (the user
/// typed on after it).
#[derive(Debug, Clone, Copy)]
struct MatchLine<'a> {
    text: &'a str,
    /// The agent's last line, without a newline.
    open_end: bool,
}

impl MatchLine<'_> {
    fn matches_open(open: &str, line: &str) -> bool {
        line.strip_suffix('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .is_some_and(|l| l == open)
    }
}

impl PartialEq for MatchLine<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
            || (self.open_end && Self::matches_open(self.text, other.text))
            || (other.open_end && Self::matches_open(other.text, self.text))
    }
}

impl Eq for MatchLine<'_> {}

impl Hash for MatchLine<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Lines that match have the same body.
        line_body(self.text).hash(state);
    }
}

impl PartialOrd for MatchLine<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MatchLine<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        if self == other {
            return std::cmp::Ordering::Equal;
        }
        (line_body(self.text), self.text).cmp(&(line_body(other.text), other.text))
    }
}

/// Where each line of `from` (the agent's text) is in `to` (the current text), when it is
/// there unchanged (by a line diff).
fn line_map(from: &[String], to: &[&str]) -> Vec<Option<usize>> {
    let last = from.len().checked_sub(1);
    let from_lines: Vec<MatchLine> = from
        .iter()
        .enumerate()
        .map(|(i, l)| MatchLine {
            text: l,
            open_end: Some(i) == last && !l.ends_with('\n'),
        })
        .collect();
    let to_lines: Vec<MatchLine> = to
        .iter()
        .map(|l| MatchLine {
            text: l,
            open_end: false,
        })
        .collect();
    let mut map = vec![None; from.len()];
    let ops = capture_diff_deadline(
        Algorithm::Myers,
        &from_lines,
        0..from_lines.len(),
        &to_lines,
        0..to_lines.len(),
        deadline(),
    );
    for op in ops {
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

/// Whether lines `range` of `lines` occur anywhere else in them too.
fn repeated(lines: &[String], range: &Range<usize>) -> bool {
    let block = &lines[range.clone()];
    let len = block.len();
    (0..=lines.len().saturating_sub(len))
        .filter(|p| *p != range.start)
        .any(|p| lines[p] == block[0] && lines[p..p + len] == *block)
}

/// Where the lines `range` of the agent's text `new` are in the current text, if they are
/// all there, unchanged and together, and tied to where they were: the unchanged line on at
/// least one side of them is still right next to them (on both sides when the same lines
/// occur elsewhere in the agent's text too, so a copy is never taken for them). For an empty
/// range (lines only removed), the point where they were, if the lines on both sides of it
/// are still there and still next to each other; at the text's start or end, the line on
/// its one side (with `strict_edges`, also still at the start or end: nothing typed there).
fn locate(
    range: &Range<usize>,
    new: &[String],
    map: &[Option<usize>],
    current_len: usize,
    strict_edges: bool,
) -> Option<Range<usize>> {
    if range.is_empty() {
        let at = range.start;
        let before = at.checked_sub(1).map(|i| map[i]);
        let after = (at < map.len()).then(|| map[at]);
        return match (before, after) {
            (Some(Some(b)), Some(Some(a))) if a == b + 1 => Some(a..a),
            (Some(Some(b)), None) if !strict_edges || b + 1 == current_len => Some(b + 1..b + 1),
            (None, Some(Some(a))) if !strict_edges || a == 0 => Some(a..a),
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
    let span = start..start + range.len();
    let before_held = match range.start.checked_sub(1) {
        Some(i) => span.start > 0 && map[i] == Some(span.start - 1),
        None => span.start == 0,
    };
    let after_held = if range.end < map.len() {
        map[range.end] == Some(span.end)
    } else {
        span.end == current_len
    };
    let held = if repeated(new, range) {
        before_held && after_held
    } else {
        before_held || after_held
    };
    held.then_some(span)
}

/// The line ending to give a line put back before others: `\r\n` when the text around it
/// uses it.
fn ending_like<'a>(mut near: impl Iterator<Item = &'a str>) -> &'static str {
    if near.any(|l| l.ends_with("\r\n")) {
        "\r\n"
    } else {
        "\n"
    }
}

/// Undo `ids` (hunks of `d`, the change from `d.old` to `d.new`) in `current`, the text as it
/// is now: each hunk's new lines are put back to its old lines. All or nothing: when any of
/// them can't be found intact in `current`, nothing is undone and the error lists them. An id
/// given twice counts once.
pub fn undo_hunks(d: &LineDiff, ids: &[HunkId], current: &str) -> Result<String, UndoError> {
    for id in ids {
        d.hunk(*id).ok_or(UndoError::Unknown(*id))?;
    }
    let hunks: Vec<&Hunk> = d.hunks.iter().filter(|h| ids.contains(&h.id)).collect();
    let cur = split_lines(current);
    let map = line_map(&d.new, &cur);
    let mut spans: Vec<(Range<usize>, &Hunk)> = Vec::with_capacity(hunks.len());
    let mut changed = Vec::new();
    for h in hunks {
        match locate(&h.new, &d.new, &map, cur.len(), false) {
            Some(span) => spans.push((span, h)),
            None => changed.push(h.id),
        }
    }
    if !changed.is_empty() {
        return Err(UndoError::Changed(changed));
    }
    spans.sort_by_key(|(span, _)| (span.start, span.end));
    let nl = ending_like(cur.iter().copied().chain(d.old.iter().map(String::as_str)));
    let mut out = String::with_capacity(current.len());
    // A line is never glued onto one that had no newline: it gets one first.
    let push = |out: &mut String, line: &str| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(nl);
        }
        out.push_str(line);
    };
    let mut at = 0;
    for (span, h) in spans {
        for line in &cur[at..span.start] {
            push(&mut out, line);
        }
        for line in &d.old[h.old.clone()] {
            push(&mut out, line);
        }
        // The agent's last line had no newline, and the user gave it one: keep it.
        let user_newline = !span.is_empty()
            && !d.new[h.new.end - 1].ends_with('\n')
            && cur[span.end - 1].ends_with('\n');
        if user_newline && !h.old.is_empty() && !out.ends_with('\n') {
            out.push_str(nl);
        }
        at = span.end;
    }
    for line in &cur[at..] {
        push(&mut out, line);
    }
    Ok(out)
}

/// Undo every hunk of `d` in `current` (all or nothing).
pub fn undo_all(d: &LineDiff, current: &str) -> Result<String, UndoError> {
    let ids: Vec<HunkId> = d.hunks.iter().map(|h| h.id).collect();
    undo_hunks(d, &ids, current)
}

/// The hunks of `d` whose new lines are in `current` as an undo would find them: not undone
/// (or brought back since, by the user's own undo). A removal at the text's start or end
/// counts only while nothing is there.
pub fn hunks_present(d: &LineDiff, current: &str) -> Vec<HunkId> {
    let cur = split_lines(current);
    let map = line_map(&d.new, &cur);
    d.hunks
        .iter()
        .filter(|h| locate(&h.new, &d.new, &map, cur.len(), true).is_some())
        .map(|h| h.id)
        .collect()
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

    /// Hunks marked undone whose lines are back (`present`, from [`hunks_present`]: the user
    /// undid the undo) are to review again. Returns whether any mark changed.
    pub fn recheck_undone(&mut self, present: &[HunkId]) -> bool {
        let before = self.marks.len();
        self.marks
            .retain(|id, state| !(*state == HunkState::Undone && present.contains(id)));
        self.marks.len() != before
    }

    /// Whether some hunk is marked undone.
    pub fn has_undone(&self) -> bool {
        self.marks.values().any(|s| *s == HunkState::Undone)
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
        // Right next to it, on one side.
        let current = "# T\nONE\nTWO\nthree\nfour\n";
        assert_eq!(
            undo_all(&d, current).unwrap(),
            "# T\nONE\ntwo\nthree\nfour\n"
        );
        // On both sides: nothing ties the lines to where they were any more.
        let current = "# T\nONE\nTWO\nTHREE\nfour\n";
        assert!(matches!(undo_all(&d, current), Err(UndoError::Changed(_))));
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

    #[test]
    fn lines_put_back_are_never_glued_together() {
        // The old text had no newline at its end, and the user typed below the agent's lines.
        let d = diff("a\nb", "a\nb\nc\n");
        assert_eq!(undo_all(&d, "a\nb\nc\nd\n").unwrap(), "a\nb\nd\n");
        assert_eq!(undo_all(&d, "a\nb\nc\n").unwrap(), "a\nb");
        // The agent removed a last line that had no newline; the user typed below.
        let d = diff("a\nb\nc", "a\nb\n");
        assert_eq!(undo_all(&d, "a\nb\nmine\n").unwrap(), "a\nb\nc\nmine\n");
        // CRLF text gets a CRLF.
        let d = diff("a\r\nb", "a\r\nb\r\nc\r\n");
        assert_eq!(
            undo_all(&d, "a\r\nb\r\nc\r\nd\r\n").unwrap(),
            "a\r\nb\r\nd\r\n"
        );
        // A rebase of a change that ends with no newline, onto text typed below.
        assert_eq!(
            rebase("a\nz\n", "a\nz\nadded", "a\nz\nmine\n").unwrap(),
            "a\nz\nadded\nmine\n"
        );
    }

    #[test]
    fn a_last_line_with_no_newline_is_found_when_the_user_typed_below_it() {
        let d = diff("hello", "hello world");
        assert_eq!(undo_all(&d, "hello world\nmore").unwrap(), "hello\nmore");
        // The user only gave it a newline: that stays.
        assert_eq!(undo_all(&d, "hello world\n").unwrap(), "hello\n");
        assert_eq!(undo_all(&d, "hello world").unwrap(), "hello");
    }

    #[test]
    fn lines_that_could_be_a_copy_are_not_undone() {
        // The agent changed b to B; the note has another B, unchanged. The user deleted two
        // lines, leaving one B: which one is it? Not guessed.
        let d = diff("a\nb\nc\nB\n", "a\nB\nc\nB\n");
        assert_eq!(d.hunks.len(), 1);
        assert!(matches!(undo_all(&d, "a\nB\n"), Err(UndoError::Changed(_))));
        // Both its neighbours are still there: it is the agent's.
        assert_eq!(
            undo_all(&d, "a\nB\nc\nB\nmine\n").unwrap(),
            "a\nb\nc\nB\nmine\n"
        );
        // A blank line the agent added, among the note's other blank lines.
        let d = diff("# T\n\none\n\ntwo\n", "# T\n\none\n\n\ntwo\n");
        let current = "# T\n\none\n\ntwo\n";
        // The user already deleted a blank line: the one left could be theirs.
        assert!(undo_all(&d, current).is_err());
        assert_eq!(
            undo_all(&d, "# T\n\none\n\n\ntwo\n").unwrap(),
            "# T\n\none\n\ntwo\n"
        );
    }

    #[test]
    fn an_id_given_twice_is_undone_once() {
        let d = diff("a\nb\nc\n", "a\nB\nc\n");
        let id = d.hunks[0].id;
        assert_eq!(undo_hunks(&d, &[id, id], "a\nB\nc\n").unwrap(), "a\nb\nc\n");
    }

    #[test]
    fn identical_changes_in_different_places_keep_their_own_ids() {
        let base = "one\nx\ntwo\nthree\nx\nfour\n";
        let a = diff(base, "one\ny\ntwo\nthree\ny\nfour\n");
        assert_eq!(a.hunks.len(), 2);
        assert_ne!(a.hunks[0].id, a.hunks[1].id);
        // The agent puts the first one back: the second keeps its id.
        let b = diff(base, "one\nx\ntwo\nthree\ny\nfour\n");
        assert_eq!(b.hunks.len(), 1);
        assert_eq!(b.hunks[0].id, a.hunks[1].id);
        assert_ne!(b.hunks[0].id, a.hunks[0].id);
    }

    #[test]
    fn hunks_present_tells_an_undone_part_from_one_brought_back() {
        let d = diff("a\nb\nc\nd\ne\n", "a\nB\nc\nd\n");
        let (change, removal) = (d.hunks[0].id, d.hunks[1].id);
        assert_eq!(hunks_present(&d, "a\nB\nc\nd\n"), vec![change, removal]);
        let undone = undo_hunks(&d, &[change, removal], "a\nB\nc\nd\n").unwrap();
        assert!(hunks_present(&d, &undone).is_empty());
        let mut r = FileReview::default();
        r.mark_undone(&[change, removal]);
        // The user's Cmd+Z brought the first part back.
        let present = hunks_present(&d, "a\nB\nc\nd\ne\n");
        assert_eq!(present, vec![change]);
        assert!(r.recheck_undone(&present));
        assert_eq!(r.state(change), HunkState::Pending);
        assert_eq!(r.state(removal), HunkState::Undone);
        assert!(!r.recheck_undone(&present));
    }

    #[test]
    fn long_rewrites_are_diffed_in_bounded_time_and_still_undo_exactly() {
        let before: String = (0..20_000)
            .map(|n| format!("line {n} of the old\n"))
            .collect();
        let after: String = (0..20_000)
            .map(|n| format!("row {} of the new\n", n * 7 % 20_000))
            .collect();
        let start = Instant::now();
        let d = diff(&before, &after);
        // Generous for slow, unoptimised test builds: without the limit this takes seconds
        // even optimised.
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(undo_all(&d, &after).unwrap(), before);
    }

    #[test]
    fn rows_say_where_a_changed_line_first_differs() {
        let long = "x".repeat(1000);
        let d = diff(&format!("{long}a\n"), &format!("{long}b\n"));
        let at: Vec<Option<usize>> = display(&d, 0)
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Line(r) => Some(r.differs_at),
                _ => None,
            })
            .collect();
        assert_eq!(at, vec![Some(1000), Some(1000)]);
        assert_eq!(first_difference("é1", "é2"), Some(2));
        assert_eq!(first_difference("ab", "abc"), Some(2));
        assert_eq!(first_difference("ab", "ab"), None);
    }
}
