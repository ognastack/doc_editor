//! Block IDs: `^id` markers that name one block of a note, so `[[Note#^id]]` can link to it
//! and `![[Note#^id]]` embed it.
//!
//! The rules follow Obsidian's:
//! - a paragraph takes its ID at the end of its last line and a list item at the end of
//!   its own, after white space (`Prices rose 20%. ^q3-price`); a list item's ID covers the
//!   items nested under it; an embed on a line of its own takes it on the line under it;
//! - a table, quote, callout, code block or whole list takes it on a line of its own right
//!   after the block, with at most one blank line between;
//! - an ID is letters, digits and `-` (`[^1]` is a footnote, never an ID; one at a line's
//!   end has a letter or `-`, so `mc ^2` stays text), and a `^id` in code (fenced or
//!   indented) is text.

use std::ops::Range;

use crate::fence::{FenceLine, FenceTracker, code_spans};
use crate::metadata::frontmatter_end_offset;
use crate::sections::heading_spans;

/// The longest block ID taken.
const MAX_ID_LEN: usize = 64;

/// What kind of block an ID names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    /// One list item and the items nested under it.
    ListItem,
    /// A whole list (its ID on a line after it).
    List,
    Quote,
    Callout,
    Table,
    Code,
}

/// A `^id` in a note and the block it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockId {
    pub id: String,
    /// The marker's line, from 1.
    pub line: usize,
    /// The marker's bytes: ` ^id` at the end of a line (with the white space before it), or
    /// the whole `^id` line.
    pub marker: Range<usize>,
    /// The block's bytes, from its first line's start to its last line's end (no line
    /// break). A marker at the end of a line is inside it.
    pub block: Range<usize>,
    pub kind: BlockKind,
}

/// Whether `id` can be a block ID: 1 to 64 ASCII letters, digits or `-`.
pub fn is_valid_block_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    /// Front matter, a heading (and a setext underline): never part of a block.
    Skip,
    Code,
    Blank,
    Quote,
    Table,
    Item,
    /// A `^id` line of its own.
    Marker,
    Text,
}

#[derive(Debug, Clone, Copy)]
struct Line<'a> {
    /// Where the line starts, where its text ends, and where the next line starts.
    start: usize,
    end: usize,
    text: &'a str,
    kind: LineKind,
    /// Spaces before its text (a tab as four).
    indent: usize,
}

/// A block of lines (indices into the lines, both inclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Block {
    kind: BlockKind,
    first: usize,
    last: usize,
}

fn indent_of(line: &str) -> usize {
    let mut n = 0;
    for b in line.bytes() {
        match b {
            b' ' => n += 1,
            b'\t' => n += 4,
            _ => break,
        }
    }
    n
}

/// Whether `t` (a line without its indent) starts a list item: `- `, `* `, `+ `, `1. `, `1) `.
fn is_list_item(t: &str) -> bool {
    let b = t.as_bytes();
    if b.len() >= 2 && matches!(b[0], b'-' | b'*' | b'+') && matches!(b[1], b' ' | b'\t') {
        return true;
    }
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    (1..=9).contains(&digits)
        && b.len() > digits + 1
        && matches!(b[digits], b'.' | b')')
        && matches!(b[digits + 1], b' ' | b'\t')
}

/// The ID of a `^id` line of its own (up to three spaces before it).
fn standalone_marker(line: &str) -> Option<&str> {
    if indent_of(line) > 3 {
        return None;
    }
    let id = line.trim().strip_prefix('^')?;
    is_valid_block_id(id).then_some(id)
}

/// A ` ^id` at the end of `line`, after white space and some text, outside code spans: the
/// marker's start (where the white space before it starts) and the ID.
fn trailing_marker(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_end();
    let caret = t.rfind('^')?;
    let id = &t[caret + 1..];
    // `e = mc ^2` is an exponent: an ID at a line's end has a letter or `-` in it.
    if !is_valid_block_id(id) || caret == 0 || id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let before = &t[..caret];
    if !before.ends_with([' ', '\t']) || before.trim().is_empty() {
        return None;
    }
    if code_spans(line).iter().any(|r| r.contains(&caret)) {
        return None;
    }
    Some((before.trim_end().len(), id))
}

/// The lines of `source`, front matter (ending at `body`) skipped.
fn lines_of(source: &str, body: usize) -> Vec<Line<'_>> {
    let headings = heading_spans(source);
    // Headings in order: walked along with the lines.
    let mut heading = 0usize;
    let mut fences = FenceTracker::new();
    let mut out: Vec<Line> = Vec::new();
    let mut offset = 0;
    // Whether a list is open: a line indented four spaces after a blank line goes on with
    // its item there, and is indented code anywhere else.
    let mut list_open = false;
    for raw in source.split_inclusive('\n') {
        let text = raw.trim_end_matches(['\r', '\n']);
        let start = offset;
        offset += raw.len();
        let indent = indent_of(text);
        while heading < headings.len() && headings[heading].body_start <= start {
            heading += 1;
        }
        let in_heading = headings
            .get(heading)
            .is_some_and(|h| start >= h.range.start && start < h.body_start);
        let kind = if start < body {
            LineKind::Skip
        } else if fences.classify(text) != FenceLine::Outside {
            LineKind::Code
        } else if in_heading {
            LineKind::Skip
        } else if text.trim().is_empty() {
            LineKind::Blank
        } else if indent >= 4
            && !list_open
            && out.last().is_none_or(|p| {
                matches!(p.kind, LineKind::Blank | LineKind::Skip)
                    || (p.kind == LineKind::Code && p.indent >= 4)
            })
        {
            LineKind::Code
        } else if standalone_marker(text).is_some() {
            LineKind::Marker
        } else {
            let t = text.trim_start();
            if indent <= 3 && t.starts_with('>') {
                LineKind::Quote
            } else if t.starts_with('|') {
                LineKind::Table
            } else if is_list_item(t) {
                LineKind::Item
            } else {
                LineKind::Text
            }
        };
        match kind {
            LineKind::Item => list_open = true,
            LineKind::Blank | LineKind::Code => {}
            _ if indent == 0 => list_open = false,
            _ => {}
        }
        out.push(Line {
            start,
            end: start + text.len(),
            text,
            kind,
            indent,
        });
    }
    out
}

/// The blocks of a note, top-level ones and every list item (nested ones too).
fn blocks_of(lines: &[Line]) -> Vec<Block> {
    let mut out = Vec::new();
    let run = |from: usize, kind: LineKind| {
        let mut j = from;
        while j + 1 < lines.len() && lines[j + 1].kind == kind {
            j += 1;
        }
        j
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        match line.kind {
            LineKind::Code => {
                let last = run(i, LineKind::Code);
                out.push(Block {
                    kind: BlockKind::Code,
                    first: i,
                    last,
                });
                i = last + 1;
            }
            LineKind::Quote => {
                let last = run(i, LineKind::Quote);
                let callout = line.text.trim_start()[1..].trim_start().starts_with("[!");
                out.push(Block {
                    kind: if callout {
                        BlockKind::Callout
                    } else {
                        BlockKind::Quote
                    },
                    first: i,
                    last,
                });
                i = last + 1;
            }
            LineKind::Table => {
                let last = run(i, LineKind::Table);
                out.push(Block {
                    kind: BlockKind::Table,
                    first: i,
                    last,
                });
                i = last + 1;
            }
            LineKind::Text => {
                let last = run(i, LineKind::Text);
                out.push(Block {
                    kind: BlockKind::Paragraph,
                    first: i,
                    last,
                });
                i = last + 1;
            }
            LineKind::Item => {
                let last = list_end(lines, i);
                out.push(Block {
                    kind: BlockKind::List,
                    first: i,
                    last,
                });
                out.extend(list_items(lines, i, last));
                i = last + 1;
            }
            LineKind::Skip | LineKind::Blank | LineKind::Marker => i += 1,
        }
    }
    out
}

/// The last line of the list starting at `first`: items, lines indented past the left
/// edge, text run on from the line before (lazy continuation), and blank lines before more
/// of them.
fn list_end(lines: &[Line], first: usize) -> usize {
    let belongs = |l: &Line, after_text: bool| {
        l.kind == LineKind::Item
            || (l.kind != LineKind::Blank && l.kind != LineKind::Skip && l.indent > 0)
            || (after_text && l.kind == LineKind::Text)
    };
    let mut last = first;
    let mut j = first + 1;
    while j < lines.len() {
        let l = lines[j];
        if l.kind == LineKind::Blank {
            // Blank lines belong only when more of the list follows them.
            let next = (j..lines.len()).find(|&k| lines[k].kind != LineKind::Blank);
            match next {
                Some(k) if belongs(&lines[k], false) => {
                    j = k;
                    continue;
                }
                _ => break,
            }
        }
        let after_text = j == last + 1;
        if l.kind == LineKind::Marker || !belongs(&l, after_text) {
            break;
        }
        last = j;
        j += 1;
    }
    last
}

/// The items of the list on lines `first..=last`, nested ones too, each with the lines it
/// holds: lines indented past its own, items nested in it, and text run on from the line
/// before. One pass, the open items on a stack (their indents rise from bottom to top).
fn list_items(lines: &[Line], first: usize, last: usize) -> Vec<Block> {
    let mut out = Vec::new();
    // (index into `out`, the item's indent)
    let mut open: Vec<(usize, usize)> = Vec::new();
    // The last line every open item holds.
    let mut held = first;
    for j in first..=last {
        let l = lines[j];
        if l.kind == LineKind::Blank {
            continue;
        }
        let after_text = j == held + 1 && l.kind == LineKind::Text;
        while let Some(&(at, indent)) = open.last() {
            let belongs = l.kind != LineKind::Skip
                && l.kind != LineKind::Marker
                && (l.indent > indent || after_text);
            if belongs {
                break;
            }
            out[at] = Block {
                last: held,
                ..out[at]
            };
            open.pop();
        }
        held = j;
        if l.kind == LineKind::Item {
            out.push(Block {
                kind: BlockKind::ListItem,
                first: j,
                last: j,
            });
            open.push((out.len() - 1, l.indent));
        }
    }
    for (at, _) in open {
        out[at].last = held;
    }
    out
}

fn block_id(lines: &[Line], b: &Block, id: &str, marker: Range<usize>, line: usize) -> BlockId {
    BlockId {
        id: id.to_owned(),
        line: line + 1,
        marker,
        block: lines[b.first].start..lines[b.last].end,
        kind: b.kind,
    }
}

/// Every block ID in `source`, in order.
pub fn parse_block_ids(source: &str) -> Vec<BlockId> {
    ids_in(source, frontmatter_end_offset(source))
}

/// The block IDs of `source` after byte `body`.
fn ids_in(source: &str, body: usize) -> Vec<BlockId> {
    let lines = lines_of(source, body);
    let blocks = blocks_of(&lines);
    let mut out = Vec::new();
    for b in &blocks {
        // The line that carries an ID at its end: a list item's own line, a paragraph's or
        // a quote's last.
        let carriers = match b.kind {
            BlockKind::ListItem => b.first..=b.first,
            BlockKind::Paragraph | BlockKind::Quote | BlockKind::Callout => b.last..=b.last,
            _ => continue,
        };
        for carrier in carriers {
            let l = lines[carrier];
            if let Some((at, id)) = trailing_marker(l.text) {
                out.push(block_id(&lines, b, id, l.start + at..l.end, carrier));
            }
        }
    }
    for (k, l) in lines.iter().enumerate() {
        if l.kind != LineKind::Marker {
            continue;
        }
        let Some(id) = standalone_marker(l.text) else {
            continue;
        };
        // The block just before, with at most one blank line between.
        let Some(mut p) = k.checked_sub(1) else {
            continue;
        };
        if lines[p].kind == LineKind::Blank {
            match p.checked_sub(1) {
                Some(q) => p = q,
                None => continue,
            }
        }
        // The outermost block ending there (a list rather than its last item).
        let Some(b) = blocks
            .iter()
            .filter(|b| b.last == p)
            .min_by_key(|b| b.first)
        else {
            continue;
        };
        out.push(block_id(&lines, b, id, l.start..l.end, k));
    }
    out.sort_by_key(|b| b.marker.start);
    out
}

/// The block ID `id` names in `source`: the same ID exactly, else in another case.
pub fn block_range(source: &str, id: &str) -> Option<BlockId> {
    let id = id.trim().trim_start_matches('^');
    let ids = parse_block_ids(source);
    ids.iter()
        .find(|b| b.id == id)
        .or_else(|| ids.iter().find(|b| b.id.eq_ignore_ascii_case(id)))
        .cloned()
}

/// The block around byte `at`, for "Copy Block Link".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockAt {
    pub kind: BlockKind,
    /// As [`BlockId::block`].
    pub range: Range<usize>,
    /// Its ID, if it has one.
    pub id: Option<String>,
    /// The line an ID goes at the end of (a paragraph's last, a list item's own), or `None`
    /// when it goes on a line of its own after the block.
    pub id_line_end: Option<usize>,
}

/// The innermost block holding byte `at` (a nested list item rather than its list), or
/// `None` on a heading, a blank line or front matter.
pub fn block_at(source: &str, at: usize) -> Option<BlockAt> {
    let lines = lines_of(source, frontmatter_end_offset(source));
    let row = lines
        .iter()
        .rposition(|l| l.start <= at)
        .filter(|&i| at <= lines[i].end || i + 1 == lines.len() || at < lines[i + 1].start)?;
    let blocks = blocks_of(&lines);
    let b = blocks
        .iter()
        .filter(|b| b.first <= row && row <= b.last)
        .min_by_key(|b| b.last - b.first)?;
    // A list item's ID goes on its own line: picking the list item there, not the list.
    let b = if b.kind == BlockKind::List {
        blocks
            .iter()
            .filter(|c| c.kind == BlockKind::ListItem && c.first <= row && row <= c.last)
            .min_by_key(|c| c.last - c.first)
            .unwrap_or(b)
    } else {
        b
    };
    let range = lines[b.first].start..lines[b.last].end;
    let id = parse_block_ids(source)
        .into_iter()
        .find(|i| i.block == range && i.kind == b.kind)
        .map(|i| i.id);
    // An embed on a line of its own would stop being one with ` ^id` after it.
    let lone_embed = b.first == b.last && {
        let t = lines[b.first].text.trim();
        t.starts_with("![[") && t.ends_with("]]")
    };
    let id_line_end = match b.kind {
        BlockKind::ListItem => Some(lines[b.first].end),
        BlockKind::Paragraph if !lone_embed => Some(lines[b.last].end),
        _ => None,
    };
    Some(BlockAt {
        kind: b.kind,
        range,
        id,
        id_line_end,
    })
}

/// A new ID for a block with text `text`: six lowercase letters and digits from a hash of
/// the text (the same text gets the same ID), hashed again while `taken` says it is in use.
pub fn generate_block_id(text: &str, taken: impl Fn(&str) -> bool) -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    for salt in 0u64.. {
        // FNV-1a, 64 bits.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ salt;
        for b in text.bytes().chain(salt.to_le_bytes()) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let mut id = String::with_capacity(6);
        for _ in 0..6 {
            id.push(ALPHABET[(h % 36) as usize] as char);
            h /= 36;
        }
        if !taken(&id) {
            return id;
        }
    }
    unreachable!("some salt gives a free ID")
}

/// Give the block around byte `at` an ID: its own if it has one (the text unchanged), else
/// a new one, written as the block's kind takes it. Line breaks stay as the note's are
/// (CRLF too). `None` where there is no block (a heading, a blank line).
pub fn add_block_id(source: &str, at: usize) -> Option<(String, String)> {
    let block = block_at(source, at)?;
    if let Some(id) = block.id {
        return Some((source.to_owned(), id));
    }
    let existing = parse_block_ids(source);
    let id = generate_block_id(&source[block.range.clone()], |c| {
        existing.iter().any(|b| b.id.eq_ignore_ascii_case(c))
    });
    let eol = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut out = String::with_capacity(source.len() + id.len() + 8);
    match block.id_line_end {
        Some(end) => {
            out.push_str(&source[..end]);
            out.push_str(" ^");
            out.push_str(&id);
            out.push_str(&source[end..]);
        }
        None => {
            let end = block.range.end;
            out.push_str(&source[..end]);
            out.push_str(eol);
            // An embed's ID goes right under it; another block's after a blank line.
            if block.kind != BlockKind::Paragraph {
                out.push_str(eol);
            }
            out.push('^');
            out.push_str(&id);
            // A line right after the block gets a blank line before it.
            let rest = &source[end..];
            let after = rest
                .strip_prefix("\r\n")
                .or_else(|| rest.strip_prefix('\n'))
                .unwrap_or(rest);
            if rest.len() != after.len() && !after.is_empty() {
                let next = after.split('\n').next().unwrap_or("");
                if !next.trim().is_empty() {
                    out.push_str(eol);
                }
            }
            out.push_str(rest);
        }
    }
    Some((out, id))
}

/// Whether `line` is a `^id` line of its own.
pub fn is_marker_line(line: &str) -> bool {
    standalone_marker(line.trim_end_matches(['\r', '\n'])).is_some()
}

/// `chunk` as the preview shows it: the markers [`parse_block_ids`] finds dropped, a
/// ` ^id` at the end of a line and a `^id` line left empty (the line stays, so what
/// follows keeps its place). Anything else with a `^` (code, `e = mc ^2`) is left alone.
pub fn hide_block_markers(chunk: &str) -> String {
    if !chunk.contains('^') {
        return chunk.to_owned();
    }
    // A chunk is part of a note's body: a `---` at its top is a rule, not front matter.
    let ids = ids_in(chunk, 0);
    if ids.is_empty() {
        return chunk.to_owned();
    }
    let mut out = String::with_capacity(chunk.len());
    let mut at = 0;
    for b in &ids {
        if b.marker.start < at {
            continue;
        }
        out.push_str(&chunk[at..b.marker.start]);
        at = b.marker.end;
    }
    out.push_str(&chunk[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(src: &str) -> Vec<(String, BlockKind, String)> {
        parse_block_ids(src)
            .into_iter()
            .map(|b| (b.id, b.kind, src[b.block].to_owned()))
            .collect()
    }

    fn one(src: &str) -> (String, BlockKind, String) {
        let mut all = ids(src);
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    #[test]
    fn paragraphs_and_list_items_end_with_their_id() {
        let src = "Intro line\nPrices rose 20%. ^q3-price\n\nNext\n";
        assert_eq!(
            one(src),
            (
                "q3-price".into(),
                BlockKind::Paragraph,
                "Intro line\nPrices rose 20%. ^q3-price".into()
            )
        );
        let src = "- a\n- b ^bee\n  - b.1\n  - b.2\n- c\n";
        assert_eq!(
            one(src),
            (
                "bee".into(),
                BlockKind::ListItem,
                "- b ^bee\n  - b.1\n  - b.2".into()
            )
        );
        let src = "1. one\n   1. inner ^in\n2. two\n";
        assert_eq!(
            one(src),
            ("in".into(), BlockKind::ListItem, "   1. inner ^in".into())
        );
    }

    #[test]
    fn other_blocks_take_their_id_on_the_next_line() {
        let src = "| a | b |\n|---|---|\n| 1 | 2 |\n\n^tbl\n";
        assert_eq!(
            one(src),
            (
                "tbl".into(),
                BlockKind::Table,
                "| a | b |\n|---|---|\n| 1 | 2 |".into()
            )
        );
        let src = "> quoted\n> more\n^q\n";
        assert_eq!(
            one(src),
            ("q".into(), BlockKind::Quote, "> quoted\n> more".into())
        );
        let src = "> [!tip] Hi\n> body\n\n^tip1\n";
        assert_eq!(one(src).1, BlockKind::Callout);
        let src = "```rust\nfn x() {}\n```\n^code\n";
        assert_eq!(
            one(src),
            (
                "code".into(),
                BlockKind::Code,
                "```rust\nfn x() {}\n```".into()
            )
        );
        let src = "- a\n- b\n\n^list\n";
        assert_eq!(
            one(src),
            ("list".into(), BlockKind::List, "- a\n- b".into())
        );
        // Two blank lines: too far.
        assert!(ids("> q\n\n\n^far\n").is_empty());
    }

    #[test]
    fn footnotes_code_and_headings_are_not_ids() {
        assert!(ids("A note[^1] here\n\n[^1]: The source\n").is_empty());
        assert!(ids("Use `x ^nope` here\n").is_empty());
        assert!(ids("```\ntext ^inside\n```\n").is_empty());
        assert!(ids("---\ntitle: a ^b\n---\nBody\n").is_empty());
        assert!(ids("## Heading ^h\n").is_empty());
        assert!(ids("Bad id ^not_valid\n").is_empty());
        assert!(ids("2^10 is a power\n").is_empty());
    }

    #[test]
    fn ids_match_exactly_then_in_any_case() {
        let src = "One ^Abc\n\nTwo ^abc\n";
        assert_eq!(block_range(src, "abc").unwrap().block, 10..18);
        assert_eq!(block_range(src, "Abc").unwrap().block, 0..8);
        assert_eq!(block_range(src, "^ABC").unwrap().block, 0..8);
        assert!(block_range(src, "zzz").is_none());
    }

    #[test]
    fn crlf_notes_keep_their_line_breaks() {
        let src = "Para one\r\nstill one ^p1\r\n\r\n- item\r\n";
        let b = block_range(src, "p1").unwrap();
        assert_eq!(&src[b.block], "Para one\r\nstill one ^p1");
        let (text, id) = add_block_id(src, src.find("item").unwrap()).unwrap();
        assert_eq!(
            text,
            format!("Para one\r\nstill one ^p1\r\n\r\n- item ^{id}\r\n")
        );
        let src = "| a |\r\n| 1 |\r\nNext\r\n";
        let (text, id) = add_block_id(src, 2).unwrap();
        assert_eq!(text, format!("| a |\r\n| 1 |\r\n\r\n^{id}\r\n\r\nNext\r\n"));
        assert_eq!(block_range(&text, &id).unwrap().kind, BlockKind::Table);
    }

    #[test]
    fn adding_an_id_reuses_one_and_writes_where_the_kind_takes_it() {
        let src = "# Title\n\nFirst para\nline two\n\n- a\n  - nested\n";
        assert_eq!(add_block_id(src, 2), None, "a heading has no block ID");
        let (text, id) = add_block_id(src, src.find("First").unwrap()).unwrap();
        assert_eq!(id.len(), 6);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
        assert_eq!(
            text,
            format!("# Title\n\nFirst para\nline two ^{id}\n\n- a\n  - nested\n")
        );
        // Asked again, the same ID and no change.
        let again = add_block_id(&text, text.find("First").unwrap()).unwrap();
        assert_eq!(again, (text.clone(), id.clone()));
        // The innermost list item.
        let (text2, id2) = add_block_id(&text, text.find("nested").unwrap()).unwrap();
        assert!(text2.ends_with(&format!("  - nested ^{id2}\n")), "{text2}");
        assert_ne!(id, id2);
        // A code block at the end, without a final newline.
        let src = "```\nx\n```";
        let (text, id) = add_block_id(src, 5).unwrap();
        assert_eq!(text, format!("```\nx\n```\n\n^{id}"));
        assert_eq!(block_range(&text, &id).unwrap().kind, BlockKind::Code);
    }

    #[test]
    fn generated_ids_are_stable_and_avoid_taken_ones() {
        let a = generate_block_id("text", |_| false);
        assert_eq!(a, generate_block_id("text", |_| false));
        let b = generate_block_id("text", |c| c == a);
        assert_ne!(a, b);
        assert!(is_valid_block_id(&b));
    }

    #[test]
    fn the_preview_hides_markers_but_keeps_lines() {
        let src = "Para ^p1\n- item ^i1\n> quote ^q\n\n^tbl\n```\ncode ^keep\n```\n| a | ^x |\n";
        assert_eq!(
            hide_block_markers(src),
            "Para\n- item\n> quote\n\n\n```\ncode ^keep\n```\n| a | ^x |\n"
        );
        assert_eq!(hide_block_markers("a[^1] b\r\n"), "a[^1] b\r\n");
        assert_eq!(hide_block_markers("x ^id\r\n"), "x\r\n");
    }

    #[test]
    fn long_notes_and_deep_lists_take_one_pass() {
        let t = std::time::Instant::now();
        let src = "#\n".repeat(40_000);
        assert!(parse_block_ids(&src).is_empty());
        // Each item one deeper than the last: every item holds the rest of the list.
        // About 2 MB of indentation: one pass takes well under a second, while
        // rescanning the rest of the list for each item takes minutes, so the
        // generous limit holds on slow CI machines and still catches that.
        let src: String = (0..1_500)
            .map(|i| format!("{}- x\n", " ".repeat(i * 2)))
            .collect();
        let lines = lines_of(&src, 0);
        assert_eq!(blocks_of(&lines).len(), 1_501);
        assert!(
            t.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            t.elapsed()
        );
    }

    #[test]
    fn list_items_hold_what_is_nested_under_them() {
        let src = "- a\n  - b\n    more\n  - c\nlazy\n\n- d\n";
        let lines = lines_of(src, 0);
        let items: Vec<(usize, usize)> = blocks_of(&lines)
            .into_iter()
            .filter(|b| b.kind == BlockKind::ListItem)
            .map(|b| (b.first, b.last))
            .collect();
        assert_eq!(items, [(0, 4), (1, 2), (3, 4), (6, 6)]);
    }

    #[test]
    fn only_real_markers_are_ids_or_hidden() {
        for src in [
            "Para ^a\nmore\n",
            "e = mc ^2\n",
            "Para\n\n    indented code ^abc\n",
            "Title ^t\n=====\n",
            "Text\n\n^orphan\n",
        ] {
            let found = parse_block_ids(src);
            // An orphan `^id` names the paragraph before it, so only it may give one.
            if src.contains("orphan") {
                assert_eq!(found.len(), 1, "{src:?}");
                continue;
            }
            assert!(found.is_empty(), "{src:?}: {found:?}");
            assert_eq!(hide_block_markers(src), src, "{src:?}");
        }
        assert_eq!(hide_block_markers("Para\nmore ^a\n"), "Para\nmore\n");
        assert_eq!(
            hide_block_markers("---\nRule above ^r\n"),
            "---\nRule above\n"
        );
        // In a list, a line indented four spaces goes on with its item.
        let lines = lines_of("- item\n\n    more\n", 0);
        assert_eq!(lines[2].kind, LineKind::Text);
    }

    #[test]
    fn an_embed_line_takes_its_id_on_the_next_line() {
        // Among other lines it is a paragraph's, at the end of its last line.
        let (out, id) = add_block_id("![[Other]]\nAfter\n", 2).unwrap();
        assert_eq!(out, format!("![[Other]]\nAfter ^{id}\n"));
        let (out, id) = add_block_id("![[Other]]\n\nAfter\n", 2).unwrap();
        assert_eq!(out, format!("![[Other]]\n^{id}\n\nAfter\n"));
        assert_eq!(block_range(&out, &id).unwrap().block, 0..10);
    }
}
