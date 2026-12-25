//! Block formatting for the formatting toolbar: headings, lists, quotes, code blocks, and
//! blocks inserted on their own lines (tables, dividers). Pure text transforms on a note's
//! source: each takes the text and selection and returns the new text and selection.
//!
//! The tools know the structures they must not break: lines inside fenced code blocks and
//! front matter are left alone, blocks are inserted after a table, code block or front matter
//! rather than inside it, and a line whose marker is removed is escaped if what's left would
//! start a different block (`- #1` becomes `\#1`, not a heading). CRLF text gets CRLF.

use std::collections::BTreeMap;

use crate::editor_ops::{EditResult, Selection, snap_char_boundary};

/// What a line is, for the toolbar's block tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineStyle {
    Paragraph,
    /// ATX heading, levels 1–6.
    Heading(u8),
    Bullet,
    Numbered,
    Task,
}

/// One line, split into its quote markers, indentation, block marker and content.
#[derive(Debug, Clone, Copy)]
struct ParsedLine {
    /// Bytes of `>` quote markers (and the space after each).
    quote: usize,
    /// Bytes of indentation after the quote markers.
    indent: usize,
    style: LineStyle,
    /// Where the content starts, from the line's start.
    content: usize,
}

fn quote_len(line: &str) -> usize {
    let b = line.as_bytes();
    let mut i = 0;
    loop {
        let mut j = i;
        while j < b.len() && j - i < 3 && b[j] == b' ' {
            j += 1;
        }
        if j < b.len() && b[j] == b'>' {
            i = j + 1;
            if i < b.len() && b[i] == b' ' {
                i += 1;
            }
        } else {
            return i;
        }
    }
}

fn parse_line(line: &str) -> ParsedLine {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let quote = quote_len(line);
    let rest = &line[quote..];
    let indent = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let body = &rest[indent..];
    let b = body.as_bytes();
    let at = |n: usize| quote + indent + n;
    // A space after the marker, or the end of the line.
    let ends_marker = |n: usize| n == b.len() || b[n] == b' ' || b[n] == b'\t';
    let skip_space = |n: usize| if n < b.len() { n + 1 } else { n };

    let hashes = b.iter().take_while(|&&c| c == b'#').count();
    if indent < 4 && (1..=6).contains(&hashes) && ends_marker(hashes) {
        return ParsedLine {
            quote,
            indent,
            style: LineStyle::Heading(hashes as u8),
            content: at(skip_space(hashes)),
        };
    }
    if b.len() > 1 && matches!(b[0], b'-' | b'*' | b'+') && b[1] == b' ' {
        let task_box =
            b.len() >= 5 && b[2] == b'[' && matches!(b[3], b' ' | b'x' | b'X') && b[4] == b']';
        if task_box && ends_marker(5) {
            return ParsedLine {
                quote,
                indent,
                style: LineStyle::Task,
                content: at(skip_space(5)),
            };
        }
        return ParsedLine {
            quote,
            indent,
            style: LineStyle::Bullet,
            content: at(2),
        };
    }
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && digits < b.len()
        && matches!(b[digits], b'.' | b')')
        && ends_marker(digits + 1)
    {
        return ParsedLine {
            quote,
            indent,
            style: LineStyle::Numbered,
            content: at(skip_space(digits + 1)),
        };
    }
    ParsedLine {
        quote,
        indent,
        style: LineStyle::Paragraph,
        content: quote + indent,
    }
}

/// The text's line ending: CRLF if it uses any, else LF.
fn eol(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// The line containing `pos`, without its newline.
fn line_at(text: &str, pos: usize) -> (usize, usize) {
    let pos = snap_char_boundary(text, pos.min(text.len()));
    let start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
    let end = text[pos..].find('\n').map_or(text.len(), |i| pos + i);
    (start, end)
}

/// The whole lines a selection touches, as a byte range without the last newline. A
/// selection ending at the start of a line doesn't include that line.
fn block_range(text: &str, sel: Selection) -> (usize, usize) {
    let (first, _) = line_at(text, sel.start);
    let mut end = sel.end;
    if end > sel.start && end > first && text.as_bytes()[end - 1] == b'\n' {
        end -= 1;
    }
    let (_, last) = line_at(text, end);
    (first, last.max(first))
}

fn line_index(text: &str, pos: usize) -> usize {
    text.as_bytes()[..pos.min(text.len())]
        .iter()
        .filter(|&&c| c == b'\n')
        .count()
}

// ---- Structures the tools must not break ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegionKind {
    Code,
    FrontMatter,
}

/// A fenced code block or the front matter, as line indices (both fence lines included). An
/// unclosed code block runs to the end of the text.
#[derive(Debug, Clone, Copy)]
struct Region {
    kind: RegionKind,
    first: usize,
    last: usize,
    closed: bool,
}

/// An opening code fence: its character and length.
fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let lead = line.len() - line.trim_start_matches(' ').len();
    if lead > 3 {
        return None;
    }
    let rest = &line[lead..];
    let ch = *rest.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = rest.bytes().take_while(|&c| c == ch).count();
    if len < 3 || (ch == b'`' && rest[len..].contains('`')) {
        return None;
    }
    Some((ch, len))
}

fn closes_fence(line: &str, (ch, len): (u8, usize)) -> bool {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let lead = line.len() - line.trim_start_matches(' ').len();
    if lead > 3 {
        return false;
    }
    let rest = &line[lead..];
    let run = rest.bytes().take_while(|&c| c == ch).count();
    run >= len && rest[run..].trim().is_empty()
}

fn regions(lines: &[&str]) -> Vec<Region> {
    let mut out = Vec::new();
    let mut i = 0;
    let is_dashes = |l: &str| l.strip_suffix('\r').unwrap_or(l).trim_end() == "---";
    if lines.first().is_some_and(|l| is_dashes(l))
        && let Some(end) = lines.iter().skip(1).position(|l| is_dashes(l))
    {
        out.push(Region {
            kind: RegionKind::FrontMatter,
            first: 0,
            last: end + 1,
            closed: true,
        });
        i = end + 2;
    }
    while i < lines.len() {
        if let Some(fence) = opening_fence(lines[i]) {
            let close = (i + 1..lines.len()).find(|&j| closes_fence(lines[j], fence));
            out.push(Region {
                kind: RegionKind::Code,
                first: i,
                last: close.unwrap_or(lines.len() - 1),
                closed: close.is_some(),
            });
            i = close.map_or(lines.len(), |c| c + 1);
        } else {
            i += 1;
        }
    }
    out
}

fn region_of(regions: &[Region], line: usize) -> Option<Region> {
    regions
        .iter()
        .copied()
        .find(|r| r.first <= line && line <= r.last)
}

/// Whether `pos` is on a line inside a fenced code block or the front matter, where Markdown
/// isn't read (fences included).
pub fn in_code_or_front_matter(text: &str, pos: usize) -> bool {
    let pos = crate::editor_ops::snap_char_boundary(text, pos);
    let line = text[..pos].bytes().filter(|&b| b == b'\n').count();
    protected_lines(text).get(line).copied().unwrap_or(false)
}

/// Lines that must not be restyled: inside code blocks and front matter.
pub(crate) fn protected_lines(text: &str) -> Vec<bool> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = vec![false; lines.len()];
    for r in regions(&lines) {
        for p in &mut out[r.first..=r.last] {
            *p = true;
        }
    }
    out
}

/// What to put before `content` so it stays plain text once a marker before it is removed:
/// a backslash where it would start a heading, list item, quote, rule or setext underline.
/// Returns the bytes of `content` replaced and the replacement.
fn escape_block_start(content: &str) -> Option<(usize, String)> {
    let c = content.strip_suffix('\r').unwrap_or(content);
    let b = c.as_bytes();
    let first = *b.first()?;
    let only = |ch: u8| c.trim_end().bytes().all(|x| x == ch || x == b' ');
    let rule_like = (matches!(first, b'-' | b'*' | b'_' | b'=') && only(first))
        && c.trim().len() >= if first == b'=' { 1 } else { 3 };
    let marker_like = (matches!(first, b'-' | b'*' | b'+') && b.get(1).is_none_or(|&x| x == b' '))
        || first == b'#'
        || first == b'>';
    if rule_like || marker_like {
        return Some((0, "\\".to_owned()));
    }
    let digits = b.iter().take_while(|x| x.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && matches!(b.get(digits), Some(b'.' | b')'))
        && b.get(digits + 1).is_none_or(|&x| x == b' ' || x == b'\t')
    {
        return Some((
            digits + 1,
            format!("{}\\{}", &c[..digits], b[digits] as char),
        ));
    }
    None
}

/// The style of the line at `pos`, and whether it's in a quote: what the toolbar shows as on.
pub fn line_style_at(text: &str, pos: usize) -> (LineStyle, bool) {
    let (start, end) = line_at(text, pos);
    let parsed = parse_line(&text[start..end]);
    (parsed.style, parsed.quote > 0)
}

/// Rewrite the lines a selection touches: `f` gives, for a line and its index in the text,
/// how many bytes of its start to replace and with what (`None` leaves it as it is).
/// Positions keep their place in each line's content.
fn rewrite_lines(
    text: &str,
    sel: Selection,
    mut f: impl FnMut(usize, &str) -> Option<(usize, String)>,
) -> EditResult {
    let sel = sel.normalized(text);
    let (first, last) = block_range(text, sel);
    let first_index = line_index(text, first);
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str(&text[..first]);
    // (old line start, old prefix length, new line start, new prefix length, line length)
    let mut map: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    let mut old_start = first;
    for (i, line) in text[first..last].split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let new_start = out.len();
        match f(first_index + i, line) {
            Some((old_prefix, new_prefix)) => {
                out.push_str(&new_prefix);
                out.push_str(&line[old_prefix..]);
                map.push((
                    old_start,
                    old_prefix,
                    new_start,
                    new_prefix.len(),
                    line.len(),
                ));
            }
            None => {
                out.push_str(line);
                map.push((old_start, 0, new_start, 0, line.len()));
            }
        }
        old_start += line.len() + 1;
    }
    out.push_str(&text[last..]);

    let place = |pos: usize| -> usize {
        let Some(&(os, op, ns, np, len)) = map.iter().rev().find(|m| m.0 <= pos) else {
            return pos;
        };
        if pos > os + len {
            // After the rewritten lines.
            return pos + out.len() - text.len();
        }
        let in_content = (pos - os).saturating_sub(op);
        snap_char_boundary(&out, ns + np + in_content.min(len - op))
    };
    EditResult {
        selection: Selection {
            start: place(sel.start),
            end: place(sel.end),
        },
        text: out,
    }
}

fn is_blank_content(line: &str) -> bool {
    let p = parse_line(line);
    p.style == LineStyle::Paragraph && line[p.content.min(line.len())..].trim().is_empty()
}

fn unchanged(text: &str, sel: Selection) -> EditResult {
    EditResult {
        text: text.to_owned(),
        selection: sel.normalized(text),
    }
}

/// Make the lines a selection touches headings, list items or plain text. If they all
/// already have `style`, they become plain text instead, so each tool toggles. Blank lines in
/// a selection of several lines are left alone, and so are lines in code blocks and front
/// matter. Quote markers are kept.
pub fn set_line_style(text: &str, sel: Selection, style: LineStyle) -> EditResult {
    let norm = sel.normalized(text);
    let (first, last) = block_range(text, norm);
    let first_index = line_index(text, first);
    let protected = protected_lines(text);
    let lines: Vec<&str> = text[first..last].split('\n').collect();
    let several = lines.len() > 1;
    let target = |i: usize, l: &str| !protected[i] && (!several || !is_blank_content(l));
    let targets: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| target(first_index + i, l))
        .map(|(_, l)| *l)
        .collect();
    if targets.is_empty() {
        return unchanged(text, sel);
    }
    let style = if targets.iter().all(|l| parse_line(l).style == style) {
        LineStyle::Paragraph
    } else {
        style
    };

    // Numbering per indentation, restarting deeper levels when a shallower one follows.
    let mut numbers: BTreeMap<usize, usize> = BTreeMap::new();
    rewrite_lines(text, norm, |i, line| {
        if !target(i, line) {
            return None;
        }
        let p = parse_line(line);
        let indent = &line[p.quote..p.quote + p.indent];
        let quote = &line[..p.quote];
        let marker = match style {
            LineStyle::Paragraph => {
                // What's left must not start a different block.
                if p.style != LineStyle::Paragraph
                    && let Some((n, escaped)) = escape_block_start(&line[p.content..])
                {
                    return Some((p.content + n, format!("{quote}{escaped}")));
                }
                String::new()
            }
            LineStyle::Heading(n) => format!("{} ", "#".repeat(n.clamp(1, 6) as usize)),
            LineStyle::Bullet => format!("{indent}- "),
            LineStyle::Task => format!("{indent}- [ ] "),
            LineStyle::Numbered => {
                numbers.retain(|&k, _| k <= p.indent);
                let n = numbers.entry(p.indent).or_insert(0);
                *n += 1;
                format!("{indent}{n}. ")
            }
        };
        Some((p.content, format!("{quote}{marker}")))
    })
}

/// Quote the lines a selection touches, or unquote them (one level) if they're all quoted.
/// Lines in code blocks and front matter are left alone.
pub fn toggle_quote(text: &str, sel: Selection) -> EditResult {
    let norm = sel.normalized(text);
    let (first, last) = block_range(text, norm);
    let first_index = line_index(text, first);
    let protected = protected_lines(text);
    let lines: Vec<&str> = text[first..last].split('\n').collect();
    let open: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !protected[first_index + i])
        .map(|(_, l)| *l)
        .collect();
    if open.is_empty() {
        return unchanged(text, sel);
    }
    let all_quoted = open.iter().any(|l| !l.trim().is_empty())
        && open
            .iter()
            .filter(|l| !l.trim().is_empty())
            .all(|l| quote_len(l) > 0);
    rewrite_lines(text, norm, |i, line| {
        if protected[i] {
            return None;
        }
        if all_quoted {
            let lead = line.len() - line.trim_start_matches(' ').len();
            let rest = &line[lead..];
            if !rest.starts_with('>') {
                return None;
            }
            let strip = lead + if rest.starts_with("> ") { 2 } else { 1 };
            let left = &line[strip..];
            // A rule or underline left on its own would change the line above it.
            if !left.starts_with('>')
                && let Some((n, escaped)) = escape_block_start(left)
                && n == 0
                && left.trim_start().starts_with(['-', '=', '*', '_'])
            {
                return Some((strip, escaped));
            }
            Some((strip, String::new()))
        } else if line.trim().is_empty() && lines.len() > 1 {
            Some((0, ">".to_owned()))
        } else {
            Some((0, "> ".to_owned()))
        }
    })
}

/// Wrap the lines a selection touches in a fenced code block, or, if they touch a code block,
/// remove that block's fences (each block's, if they touch several). On an empty line it
/// leaves the cursor inside a new empty block. The new fence is longer than any backtick run
/// that starts a line inside it.
pub fn toggle_code_block(text: &str, sel: Selection) -> EditResult {
    let sel = sel.normalized(text);
    let (first, last) = block_range(text, sel);
    let lines: Vec<&str> = text.split('\n').collect();
    let first_li = line_index(text, first);
    let last_li = line_index(text, last);
    let touched: Vec<Region> = regions(&lines)
        .into_iter()
        .filter(|r| r.kind == RegionKind::Code && r.first <= last_li && first_li <= r.last)
        .collect();

    if !touched.is_empty() {
        let mut drop = vec![false; lines.len()];
        for r in &touched {
            drop[r.first] = true;
            if r.closed {
                drop[r.last] = true;
            }
        }
        // Old line starts, and where each line lands (or the next kept line's start).
        let mut out = String::with_capacity(text.len());
        let mut old_starts = Vec::with_capacity(lines.len());
        let mut new_starts = Vec::with_capacity(lines.len());
        let mut pos = 0;
        let mut kept_any = false;
        for (i, line) in lines.iter().enumerate() {
            old_starts.push(pos);
            pos += line.len() + 1;
            if drop[i] {
                new_starts.push(None);
                continue;
            }
            if kept_any {
                out.push('\n');
            }
            kept_any = true;
            new_starts.push(Some(out.len()));
            out.push_str(line);
        }
        let place = |p: usize| -> usize {
            let li = line_index(text, p);
            match new_starts[li] {
                Some(ns) => {
                    let col = p - old_starts[li];
                    snap_char_boundary(&out, (ns + col).min(ns + lines[li].len()))
                }
                // A removed fence line: the start of the next kept line.
                None => new_starts[li..]
                    .iter()
                    .flatten()
                    .next()
                    .copied()
                    .unwrap_or(out.len()),
            }
        };
        let (a, b) = (place(sel.start), place(sel.end));
        return EditResult {
            selection: Selection {
                start: a.min(b),
                end: b.max(a),
            },
            text: out,
        };
    }

    // A CRLF line's `\r` stays with the text after the block.
    let last = if text[first..last].ends_with('\r') {
        last - 1
    } else {
        last
    };
    let block = &text[first..last];
    let longest = block
        .split('\n')
        .map(|l| l.trim_start().bytes().take_while(|&c| c == b'`').count())
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let nl = eol(text);
    let mut out = String::with_capacity(text.len() + 2 * fence.len() + 4);
    out.push_str(&text[..first]);
    out.push_str(&fence);
    out.push_str(nl);
    out.push_str(block);
    out.push_str(nl);
    out.push_str(&fence);
    out.push_str(&text[last..]);
    let shift = fence.len() + nl.len();
    EditResult {
        text: out,
        selection: Selection {
            start: sel.start + shift,
            end: sel.end + shift,
        },
    }
}

/// A block the toolbar inserts on its own lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertBlock {
    /// A two-column Markdown table, with its first header selected.
    Table,
    /// A horizontal rule, with the cursor after it.
    Divider,
}

/// Insert a block after the line the selection ends on (or on that line, if it's blank), with
/// a blank line on each side so it doesn't join the text around it. A table, code block or
/// front matter isn't split: the block goes after it. Nothing is replaced.
pub fn insert_block(text: &str, sel: Selection, block: InsertBlock) -> EditResult {
    let nl = eol(text);
    let body = match block {
        InsertBlock::Table => format!("| Column 1 | Column 2 |{nl}| --- | --- |{nl}|  |  |"),
        InsertBlock::Divider => "---".to_owned(),
    };
    let (out, at) = insert_lines(text, sel, &body);
    let selection = match block {
        InsertBlock::Table => Selection {
            start: at + 2,
            end: at + 2 + "Column 1".len(),
        },
        InsertBlock::Divider => {
            // The start of the line after the divider (its blank line).
            Selection::cursor((at + body.len() + nl.len()).min(out.len()))
        }
    };
    EditResult {
        text: out,
        selection,
    }
}

/// Insert `body` (lines joined with `\n`; CRLF text gets CRLF) as a block of its own, placed
/// as [`insert_block`] places its blocks, with the cursor at its start.
pub fn insert_text_block(text: &str, sel: Selection, body: &str) -> EditResult {
    let body = if eol(text) == "\r\n" {
        body.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        body.to_owned()
    };
    let (out, at) = insert_lines(text, sel, &body);
    EditResult {
        text: out,
        selection: Selection::cursor(at),
    }
}

/// `body` inserted on its own lines after the selection's line (or structure), and where it
/// starts.
fn insert_lines(text: &str, sel: Selection, body: &str) -> (String, usize) {
    let sel = sel.normalized(text);
    let nl = eol(text);
    let lines: Vec<&str> = text.split('\n').collect();
    let li = line_index(text, sel.end);
    let is_table_line = |l: &str| l.trim_start().starts_with('|');
    // The last line of the structure the cursor is in, if any.
    let mut end_li = match region_of(&regions(&lines), li) {
        Some(r) => Some(r.last),
        None if is_table_line(lines[li]) => {
            let mut j = li;
            while j + 1 < lines.len() && is_table_line(lines[j + 1]) {
                j += 1;
            }
            Some(j)
        }
        None => None,
    };
    let (line_start, line_end) = line_at(text, sel.end);
    if end_li.is_none() && !text[line_start..line_end].trim().is_empty() {
        end_li = Some(li);
    }
    let pos = match end_li {
        Some(j) => {
            // The end of line j, before its newline (and its `\r`).
            let start: usize = lines[..j].iter().map(|l| l.len() + 1).sum();
            start + lines[j].strip_suffix('\r').map_or(lines[j].len(), str::len)
        }
        None => line_start,
    };
    let before = &text[..pos];
    let after = &text[pos..];
    let two = format!("{nl}{nl}");
    let prefix = if before.is_empty() || before.ends_with(&two) {
        String::new()
    } else if before.ends_with('\n') {
        nl.to_owned()
    } else {
        two.clone()
    };
    let suffix = if after.starts_with(&two) {
        String::new()
    } else if after.starts_with(nl) || after.is_empty() {
        nl.to_owned()
    } else {
        two.clone()
    };
    let mut out = String::with_capacity(text.len() + body.len() + 8);
    out.push_str(before);
    out.push_str(&prefix);
    out.push_str(body);
    out.push_str(&suffix);
    out.push_str(after);
    (out, pos + prefix.len())
}

/// Insert a Markdown image. Selected text becomes the description (or, if it looks like a
/// link or path, the address), and the part to fill in next is selected.
pub fn insert_image(text: &str, sel: Selection) -> EditResult {
    let sel = sel.normalized(text);
    let selected = &text[sel.start..sel.end];
    let looks_like_address = selected.starts_with("http://")
        || selected.starts_with("https://")
        || (!selected.contains(char::is_whitespace)
            && [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg"]
                .iter()
                .any(|ext| selected.to_ascii_lowercase().ends_with(ext)));
    let (snippet, select) = if selected.is_empty() {
        ("![image](url)".to_owned(), 9..12)
    } else if looks_like_address {
        (format!("![image](<{selected}>)"), 2..7)
    } else {
        let alt = selected
            .replace('\\', "\\\\")
            .replace('[', "\\[")
            .replace(']', "\\]");
        let s = format!("![{alt}](url)");
        let u = alt.len() + 4;
        (s, u..u + 3)
    };
    let mut out = String::with_capacity(text.len() + snippet.len());
    out.push_str(&text[..sel.start]);
    out.push_str(&snippet);
    out.push_str(&text[sel.end..]);
    EditResult {
        text: out,
        selection: Selection {
            start: sel.start + select.start,
            end: sel.start + select.end,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cur(p: usize) -> Selection {
        Selection::cursor(p)
    }
    fn sel(a: usize, b: usize) -> Selection {
        Selection { start: a, end: b }
    }
    /// The text with `|` where the cursor is, or `[`…`]` around a selection.
    fn show(r: &EditResult) -> String {
        let mut t = r.text.clone();
        assert!(r.selection.end <= t.len(), "selection past the end: {r:?}");
        if r.selection.is_empty() {
            t.insert(r.selection.start, '|');
        } else {
            t.insert(r.selection.end, ']');
            t.insert(r.selection.start, '[');
        }
        t
    }
    fn at(text: &str, needle: &str) -> usize {
        text.find(needle).unwrap()
    }

    #[test]
    fn lines_are_recognized() {
        let style = |l: &str| line_style_at(l, 0);
        assert_eq!(style("## Title"), (LineStyle::Heading(2), false));
        assert_eq!(style("#hashtag"), (LineStyle::Paragraph, false));
        assert_eq!(style("- item"), (LineStyle::Bullet, false));
        assert_eq!(style("  * item"), (LineStyle::Bullet, false));
        assert_eq!(style("- [ ] todo"), (LineStyle::Task, false));
        assert_eq!(style("- [x] done"), (LineStyle::Task, false));
        assert_eq!(style("12. step"), (LineStyle::Numbered, false));
        assert_eq!(style("> - quoted"), (LineStyle::Bullet, true));
        assert_eq!(style("2026 was"), (LineStyle::Paragraph, false));
        assert_eq!(style("---"), (LineStyle::Paragraph, false));
        assert_eq!(style("#\r"), (LineStyle::Heading(1), false));
        // A position inside a character, or past the end, is safe.
        assert_eq!(line_style_at("# é", 3), (LineStyle::Heading(1), false));
        assert_eq!(line_style_at("- a", 99), (LineStyle::Bullet, false));
    }

    #[test]
    fn headings_toggle_and_replace_each_other() {
        let r = set_line_style("Title\nbody", cur(2), LineStyle::Heading(2));
        assert_eq!(show(&r), "## Ti|tle\nbody");
        let r = set_line_style(&r.text, r.selection, LineStyle::Heading(1));
        assert_eq!(show(&r), "# Ti|tle\nbody");
        let r = set_line_style(&r.text, r.selection, LineStyle::Heading(1));
        assert_eq!(show(&r), "Ti|tle\nbody", "pressing it again turns it off");
        // A list item becomes a heading without its marker.
        let r = set_line_style("- item", cur(6), LineStyle::Heading(3));
        assert_eq!(show(&r), "### item|");
    }

    #[test]
    fn lists_convert_number_and_skip_blank_lines() {
        let text = "one\n\ntwo\nthree";
        let r = set_line_style(text, sel(0, text.len()), LineStyle::Numbered);
        assert_eq!(r.text, "1. one\n\n2. two\n3. three");
        let r = set_line_style(&r.text, r.selection, LineStyle::Bullet);
        assert_eq!(r.text, "- one\n\n- two\n- three");
        let r = set_line_style(&r.text, r.selection, LineStyle::Task);
        assert_eq!(r.text, "- [ ] one\n\n- [ ] two\n- [ ] three");
        let r = set_line_style(&r.text, r.selection, LineStyle::Task);
        assert_eq!(r.text, "one\n\ntwo\nthree", "all tasks: back to text");
        // Mixed lines take the style; nested items keep their indentation and numbering.
        let r = set_line_style("- a\n  - b\n  - c\n- d", sel(0, 19), LineStyle::Numbered);
        assert_eq!(r.text, "1. a\n  1. b\n  2. c\n2. d");
    }

    #[test]
    fn an_empty_line_gets_a_marker_to_type_after() {
        let r = set_line_style("a\n\nb", cur(2), LineStyle::Bullet);
        assert_eq!(show(&r), "a\n- |\nb");
        let r = set_line_style("", cur(0), LineStyle::Task);
        assert_eq!(show(&r), "- [ ] |");
    }

    #[test]
    fn a_selection_ending_at_a_line_start_leaves_that_line() {
        let r = set_line_style("a\nb\nc", sel(0, 4), LineStyle::Bullet);
        assert_eq!(r.text, "- a\n- b\nc");
    }

    #[test]
    fn styles_inside_quotes_keep_the_quote() {
        let r = set_line_style("> point", cur(7), LineStyle::Bullet);
        assert_eq!(show(&r), "> - point|");
        let r = set_line_style(&r.text, r.selection, LineStyle::Bullet);
        assert_eq!(show(&r), "> point|");
    }

    #[test]
    fn removing_a_marker_keeps_the_line_plain_text() {
        let off = |t: &str, s| set_line_style(t, cur(0), s).text;
        assert_eq!(off("- #1 priority", LineStyle::Bullet), "\\#1 priority");
        assert_eq!(off("# 1. Intro", LineStyle::Heading(1)), "1\\. Intro");
        assert_eq!(off("- - nested", LineStyle::Bullet), "\\- nested");
        assert_eq!(off("- > not a quote", LineStyle::Bullet), "\\> not a quote");
        // Under a paragraph, `---` left alone would make it a heading.
        let r = set_line_style("Total\n- ---", cur(7), LineStyle::Bullet);
        assert_eq!(r.text, "Total\n\\---");
        let r = toggle_quote("a\n> ---", cur(3));
        assert_eq!(r.text, "a\n\\---");
        // Ordinary text isn't escaped.
        assert_eq!(off("- 2026 was good", LineStyle::Bullet), "2026 was good");
    }

    #[test]
    fn code_blocks_and_front_matter_are_left_alone() {
        let text = "```sh\n# install\nmake\n```\nafter";
        let r = set_line_style(text, cur(at(text, "# install")), LineStyle::Heading(1));
        assert_eq!(r.text, text, "a comment in code is not a heading");
        let r = set_line_style(text, sel(0, text.len()), LineStyle::Bullet);
        assert_eq!(r.text, "```sh\n# install\nmake\n```\n- after");
        let r = toggle_quote(text, sel(0, 10));
        assert_eq!(r.text, text);
        let fm = "---\ntitle: x\n---\nbody";
        let r = set_line_style(fm, sel(0, fm.len()), LineStyle::Numbered);
        assert_eq!(r.text, "---\ntitle: x\n---\n1. body");
    }

    #[test]
    fn quotes_toggle() {
        let r = toggle_quote("one\n\ntwo", sel(0, 8));
        assert_eq!(r.text, "> one\n>\n> two");
        let r = toggle_quote(&r.text, r.selection);
        assert_eq!(r.text, "one\n\ntwo");
        let r = toggle_quote("idea", cur(4));
        assert_eq!(show(&r), "> idea|");
    }

    #[test]
    fn code_blocks_wrap_and_unwrap() {
        let r = toggle_code_block("a\nlet x = 1;\nb", sel(2, 12));
        assert_eq!(r.text, "a\n```\nlet x = 1;\n```\nb");
        // Inside the block (cursor on its content): the fences go.
        let r = toggle_code_block(&r.text, cur(8));
        assert_eq!(show(&r), "a\nle|t x = 1;\nb");
        // The fences themselves selected.
        let t = "```rust\nfn f() {}\n```";
        let r = toggle_code_block(t, sel(0, t.len()));
        assert_eq!(show(&r), "[fn f() {}]");
        // An empty line: an empty block with the cursor inside.
        let r = toggle_code_block("a\n\nb", cur(2));
        assert_eq!(show(&r), "a\n```\n|\n```\nb");
        // A selection ending after the content's newline stays in range.
        let r = toggle_code_block("```\nx\n```", sel(4, 6));
        assert_eq!(show(&r), "[x]");
        // Any line of the block, not only the one next to a fence.
        let r = toggle_code_block("```\na\nb\n```", cur(4));
        assert_eq!(show(&r), "|a\nb");
    }

    #[test]
    fn code_block_fences_pair_up_properly() {
        // Text between two blocks is wrapped, not the blocks joined.
        let t = "```a\nx\n```\nmiddle\n```b\ny\n```";
        let r = toggle_code_block(t, cur(at(t, "middle")));
        assert_eq!(r.text, "```a\nx\n```\n```\nmiddle\n```\n```b\ny\n```");
        // Lines that merely start with backticks aren't fences.
        let t = "```a``` is code\n```b``` too";
        let r = toggle_code_block(t, sel(0, t.len()));
        assert_eq!(
            r.text,
            format!("````\n{t}\n````"),
            "with a fence longer than theirs"
        );
        // A ~~~ line doesn't close a ``` block.
        let t = "```\nx\n~~~\ny";
        let r = toggle_code_block(t, cur(4));
        assert_eq!(
            r.text, "x\n~~~\ny",
            "an unclosed block loses only its opening fence"
        );
        // A selection reaching into a block unwraps it (an unclosed ``` runs to the end).
        let t = "say\n```\nhi";
        let r = toggle_code_block(t, sel(0, t.len()));
        assert_eq!(r.text, "say\nhi");
    }

    #[test]
    fn blocks_go_on_their_own_lines() {
        let r = insert_block("para\nnext", cur(2), InsertBlock::Divider);
        assert_eq!(show(&r), "para\n\n---\n|\nnext");
        let r = insert_block("a\n\nb", cur(2), InsertBlock::Divider);
        assert_eq!(r.text, "a\n\n---\n\nb");
        let r = insert_block("", cur(0), InsertBlock::Table);
        assert_eq!(
            show(&r),
            "| [Column 1] | Column 2 |\n| --- | --- |\n|  |  |\n"
        );
        let r = insert_block("Intro text", sel(0, 5), InsertBlock::Table);
        assert!(
            r.text.starts_with("Intro text\n\n| Column 1"),
            "nothing replaced"
        );
    }

    #[test]
    fn blocks_go_after_tables_code_and_front_matter() {
        let t = "| a | b |\n| - | - |\n| 1 | 2 |\nnext";
        let r = insert_block(t, cur(1), InsertBlock::Divider);
        assert_eq!(r.text, "| a | b |\n| - | - |\n| 1 | 2 |\n\n---\n\nnext");
        let t = "```\ncode\n```\nnext";
        let r = insert_block(t, cur(5), InsertBlock::Divider);
        assert_eq!(r.text, "```\ncode\n```\n\n---\n\nnext");
        let t = "---\nt: 1\n---\nbody";
        let r = insert_block(t, cur(0), InsertBlock::Divider);
        assert_eq!(r.text, "---\nt: 1\n---\n\n---\n\nbody");
    }

    #[test]
    fn crlf_text_gets_crlf() {
        let r = insert_block("a\r\nb", cur(0), InsertBlock::Divider);
        assert_eq!(r.text, "a\r\n\r\n---\r\n\r\nb");
        let r = toggle_code_block("a\r\nb", cur(0));
        assert_eq!(r.text, "```\r\na\r\n```\r\nb");
        let r = set_line_style("a\r\nb", sel(0, 4), LineStyle::Bullet);
        assert_eq!(r.text, "- a\r\n- b");
    }

    #[test]
    fn images_use_the_selection() {
        assert_eq!(show(&insert_image("", cur(0))), "![image]([url])");
        assert_eq!(
            show(&insert_image("a chart", sel(0, 7))),
            "![a chart]([url])"
        );
        assert_eq!(
            show(&insert_image("img/plot.png", sel(0, 12))),
            "![[image]](<img/plot.png>)"
        );
        assert_eq!(
            show(&insert_image("a]b", sel(0, 3))),
            "![a\\]b]([url])",
            "brackets are escaped"
        );
    }
}
