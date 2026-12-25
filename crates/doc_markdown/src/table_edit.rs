//! Editing Markdown (GFM) tables in the source: finding the table at the cursor, moving
//! between its cells, adding and removing rows and columns, aligning and sorting. Every
//! operation rewrites the table with its columns lined up, keeps everything else as it was, and
//! puts the cursor in the cell it is about. Pure text work.
//!
//! A table is a header line, a delimiter line (`| --- | :-: |`) and body lines, each with at
//! least one unescaped `|`, outside code blocks and front matter. Cells keep their text as
//! written, escaped pipes (`\|`) included.

use std::cmp::Ordering;

use crate::block_format::protected_lines;
use crate::editor_ops::{EditResult, Selection};

/// A column's alignment, from its delimiter cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// `---`
    #[default]
    None,
    /// `:--`
    Left,
    /// `:-:`
    Center,
    /// `--:`
    Right,
}

/// A table found in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// Byte range of the table's lines, from the header's start to the end of the last line
    /// (without its line ending).
    pub start: usize,
    pub end: usize,
    /// What the header line starts with (spaces, a list's indent).
    indent: String,
    /// What the other lines start with.
    cont_indent: String,
    /// The header (row 0) and body rows; every row has `cols` cells.
    rows: Vec<Vec<String>>,
    pub align: Vec<Align>,
    crlf: bool,
}

/// A cell: `row` 0 is the header, body rows count from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub row: usize,
    pub col: usize,
}

impl Table {
    pub fn cols(&self) -> usize {
        self.align.len()
    }

    /// Body rows (the header not counted).
    pub fn body_rows(&self) -> usize {
        self.rows.len() - 1
    }

    pub fn cell_text(&self, cell: Cell) -> &str {
        &self.rows[cell.row][cell.col]
    }
}

/// Cells of a table line, split on unescaped pipes, trimmed; a leading and a trailing pipe
/// don't make empty cells.
fn split_cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars().peekable();
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if escaped {
            cell.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' => {
                cell.push(c);
                escaped = true;
            }
            '|' => {
                cells.push(std::mem::take(&mut cell));
            }
            _ => cell.push(c),
        }
    }
    cells.push(cell);
    if line.starts_with('|') && cells.len() > 1 {
        cells.remove(0);
    }
    if ends_with_unescaped_pipe(line) && cells.len() > 1 {
        cells.pop();
    }
    cells.into_iter().map(|c| c.trim().to_owned()).collect()
}

fn ends_with_unescaped_pipe(line: &str) -> bool {
    let Some(before) = line.strip_suffix('|') else {
        return false;
    };
    // An odd number of backslashes before it escapes it.
    before.chars().rev().take_while(|&c| c == '\\').count() % 2 == 0
}

fn has_unescaped_pipe(line: &str) -> bool {
    let mut escaped = false;
    for c in line.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '|' => return true,
            _ => {}
        }
    }
    false
}

/// The alignment a delimiter cell gives, or `None` if it isn't one.
fn delimiter_align(cell: &str) -> Option<Align> {
    let left = cell.starts_with(':');
    let right = cell.ends_with(':') && cell.len() > 1;
    let dashes = cell.trim_start_matches(':').trim_end_matches(':');
    if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
        return None;
    }
    Some(match (left, right) {
        (true, true) => Align::Center,
        (true, false) => Align::Left,
        (false, true) => Align::Right,
        (false, false) => Align::None,
    })
}

/// The lines of `text` with their byte starts (each without its `\n`; a `\r` stays).
fn lines_with_starts(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut pos = 0;
    for line in text.split('\n') {
        out.push((pos, line));
        pos += line.len() + 1;
    }
    out
}

fn line_of(lines: &[(usize, &str)], pos: usize) -> usize {
    lines
        .iter()
        .rposition(|&(start, _)| start <= pos)
        .unwrap_or(0)
}

/// The table the position `pos` is in, if any.
pub fn table_at(text: &str, pos: usize) -> Option<Table> {
    // Cheap first: most lines aren't table rows, and toolbars ask on every redraw.
    let pos = crate::editor_ops::snap_char_boundary(text, pos.min(text.len()));
    let line_start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[pos..].find('\n').map_or(text.len(), |i| pos + i);
    if !has_unescaped_pipe(&text[line_start..line_end]) {
        return None;
    }
    let lines = lines_with_starts(text);
    let protected = protected_lines(text);
    let li = line_of(&lines, pos.min(text.len()));
    let body = |i: usize| lines[i].1.strip_suffix('\r').unwrap_or(lines[i].1);
    let is_row = |i: usize| {
        let l = body(i);
        !protected[i]
            && !l.trim().is_empty()
            && has_unescaped_pipe(l)
            && !l.trim_start().starts_with('>')
    };
    if !is_row(li) {
        return None;
    }
    let mut first = li;
    while first > 0 && is_row(first - 1) {
        first -= 1;
    }
    let mut last = li;
    while last + 1 < lines.len() && is_row(last + 1) {
        last += 1;
    }
    // Look for the header: a line followed by a delimiter row, at or above the cursor.
    // The first one from the top, as GFM reads it: a later row of dashes (`| - | - |`) is a
    // body row, not the start of another table. The table runs to the last contiguous row.
    let header = (first..=li).find(|&h| {
        h < last && {
            let cells = split_cells(body(h + 1));
            !cells.is_empty() && cells.iter().all(|c| delimiter_align(c).is_some())
        }
    })?;
    let end_line = last;

    // The header line may start a list item (`- | a |`): its marker stays in front, and the
    // other rows keep their own (continuation) indent.
    let header_line = body(header);
    let prefix_len = list_prefix_len(header_line);
    let indent = header_line[..prefix_len].to_owned();
    let cont = body(header + 1);
    let cont_indent = cont[..cont.len() - cont.trim_start().len()].to_owned();
    let header_cells = split_cells(&header_line[prefix_len..]);
    let mut align: Vec<Align> = split_cells(body(header + 1))
        .iter()
        .map(|c| delimiter_align(c).unwrap_or_default())
        .collect();
    let mut rows: Vec<Vec<String>> = std::iter::once(header_cells)
        .chain((header + 2..=end_line).map(|i| split_cells(body(i))))
        .collect();
    // As many columns as the widest row: no cell is dropped.
    let cols = rows
        .iter()
        .map(Vec::len)
        .chain(std::iter::once(align.len()))
        .max()
        .unwrap_or(1);
    align.resize(cols, Align::None);
    for row in &mut rows {
        row.resize(cols, String::new());
    }
    let end_raw = lines[end_line].1;
    let end = lines[end_line].0 + end_raw.strip_suffix('\r').map_or(end_raw.len(), str::len);
    Some(Table {
        start: lines[header].0,
        end,
        indent,
        cont_indent,
        rows,
        align,
        crlf: lines[header].1.ends_with('\r'),
    })
}

/// The length of a line's leading spaces and list marker (`- `, `* `, `+ `, `1. `, `1) `), or
/// of its spaces alone if it starts no list item.
fn list_prefix_len(line: &str) -> usize {
    let ws = line.len() - line.trim_start().len();
    let rest = line[ws..].as_bytes();
    let marker = match rest.first() {
        Some(b'-' | b'*' | b'+') => 1,
        Some(b'0'..=b'9') => {
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            match rest.get(digits) {
                Some(b'.' | b')') if digits <= 9 => digits + 1,
                _ => return ws,
            }
        }
        _ => return ws,
    };
    match rest.get(marker) {
        Some(b' ' | b'\t') => {
            let spaces = rest[marker..]
                .iter()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            ws + marker + spaces
        }
        _ => ws,
    }
}

/// How many columns `s` takes on screen: wide characters (CJK, emoji) count two, combining
/// marks none. An estimate, good enough to line columns up.
fn width(s: &str) -> usize {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if (0x300..=0x36F).contains(&u) || (0x200B..=0x200F).contains(&u) || u == 0xFE0F {
                0
            } else if (0x1100..=0x115F).contains(&u)
                || (0x2E80..=0xA4CF).contains(&u)
                || (0xAC00..=0xD7A3).contains(&u)
                || (0xF900..=0xFAFF).contains(&u)
                || (0xFE30..=0xFE4F).contains(&u)
                || (0xFF00..=0xFF60).contains(&u)
                || (0xFFE0..=0xFFE6).contains(&u)
                || (0x1F300..=0x1FAFF).contains(&u)
                || (0x20000..=0x3FFFD).contains(&u)
            {
                2
            } else {
                1
            }
        })
        .sum()
}

fn pad(cell: &str, w: usize, align: Align) -> String {
    let gap = w.saturating_sub(width(cell));
    match align {
        Align::Right => format!("{}{cell}", " ".repeat(gap)),
        Align::Center => {
            let left = gap / 2;
            format!("{}{cell}{}", " ".repeat(left), " ".repeat(gap - left))
        }
        Align::None | Align::Left => format!("{cell}{}", " ".repeat(gap)),
    }
}

/// The table's lines, columns lined up, and where each cell's text starts and ends in them
/// (as offsets from the table's start).
fn render(t: &Table) -> (String, Vec<Vec<(usize, usize)>>) {
    let nl = if t.crlf { "\r\n" } else { "\n" };
    let widths: Vec<usize> = (0..t.cols())
        .map(|c| {
            t.rows
                .iter()
                .map(|r| width(&r[c]))
                .max()
                .unwrap_or(0)
                .max(3)
        })
        .collect();
    let mut out = String::new();
    let mut spans = Vec::new();
    let line = |out: &mut String, indent: &str, cells: &[String], aligns: &[Align]| {
        let mut row_spans = Vec::new();
        out.push_str(indent);
        out.push('|');
        for (c, cell) in cells.iter().enumerate() {
            out.push(' ');
            let padded = pad(cell, widths[c], aligns[c]);
            let lead = padded.len() - padded.trim_start_matches(' ').len();
            let start = out.len() + if cell.is_empty() { 0 } else { lead };
            row_spans.push((start, start + cell.len()));
            out.push_str(&padded);
            out.push_str(" |");
        }
        row_spans
    };
    spans.push(line(&mut out, &t.indent, &t.rows[0], &t.align));
    out.push_str(nl);
    out.push_str(&t.cont_indent);
    out.push('|');
    for (c, a) in t.align.iter().enumerate() {
        let w = widths[c];
        let dashes = match a {
            Align::None => "-".repeat(w),
            Align::Left => format!(":{}", "-".repeat(w - 1)),
            Align::Right => format!("{}:", "-".repeat(w - 1)),
            Align::Center => format!(":{}:", "-".repeat(w - 2)),
        };
        out.push(' ');
        out.push_str(&dashes);
        out.push_str(" |");
    }
    for row in &t.rows[1..] {
        out.push_str(nl);
        spans.push(line(&mut out, &t.cont_indent, row, &t.align));
    }
    (out, spans)
}

/// `text` with `t` rewritten, and the cursor at the end of `cell`'s text (or the selection
/// of its whole text, with `select`).
fn write(text: &str, t: &Table, cell: Cell, select: bool) -> EditResult {
    let (body, spans) = render(t);
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str(&text[..t.start]);
    out.push_str(&body);
    out.push_str(&text[t.end..]);
    let row = cell.row.min(spans.len() - 1);
    let (s, e) = spans[row][cell.col.min(t.cols() - 1)];
    EditResult {
        text: out,
        selection: Selection {
            start: t.start + if select { s } else { e },
            end: t.start + e,
        },
    }
}

/// The cell the position `pos` is in (the delimiter line counts as the header).
pub fn cell_at(text: &str, t: &Table, pos: usize) -> Cell {
    let lines = lines_with_starts(&text[t.start..t.end]);
    let pos = crate::editor_ops::snap_char_boundary(text, pos.clamp(t.start, t.end));
    let rel = pos - t.start;
    let li = line_of(&lines, rel);
    let row = match li {
        0 | 1 => 0,
        n => n - 1,
    };
    let (line_start, line) = lines[li];
    // A list item's marker on the header line comes before the first cell.
    let skip = if li == 0 { list_prefix_len(line) } else { 0 };
    let line = &line[skip.min(line.len())..];
    let before = &line[..(rel - line_start).saturating_sub(skip).min(line.len())];
    let trimmed = before.trim_start();
    let mut pipes = 0usize;
    let mut escaped = false;
    for c in trimmed.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '|' => pipes += 1,
            _ => {}
        }
    }
    let leading = usize::from(line.trim_start().starts_with('|'));
    let col = pipes.saturating_sub(leading).min(t.cols() - 1);
    Cell {
        row: row.min(t.rows.len() - 1),
        col,
    }
}

/// The table at `sel` and the cell its focus is in.
fn here(text: &str, sel: Selection) -> Option<(Table, Cell)> {
    let t = table_at(text, sel.end)?;
    let cell = cell_at(text, &t, sel.end);
    Some((t, cell))
}

/// Line the table's columns up, the cursor staying in its cell.
pub fn format_table(text: &str, sel: Selection) -> Option<EditResult> {
    let (t, cell) = here(text, sel)?;
    Some(write(text, &t, cell, false))
}

/// Tab and Shift+Tab: line the table up and go to the next (or previous) cell. Tab in the
/// last cell adds a row. Returns `None` outside a table.
pub fn next_cell(text: &str, sel: Selection, back: bool) -> Option<EditResult> {
    let (mut t, cell) = here(text, sel)?;
    let cols = t.cols();
    let target = if back {
        match (cell.row, cell.col) {
            (0, 0) => cell,
            (r, 0) => Cell {
                row: r - 1,
                col: cols - 1,
            },
            (r, c) => Cell { row: r, col: c - 1 },
        }
    } else if cell.col + 1 < cols {
        Cell {
            row: cell.row,
            col: cell.col + 1,
        }
    } else {
        if cell.row + 1 >= t.rows.len() {
            t.rows.push(vec![String::new(); cols]);
        }
        Cell {
            row: cell.row + 1,
            col: 0,
        }
    };
    Some(write(text, &t, target, true))
}

/// Add an empty row below (or above) the cursor's row; above the header goes below it.
pub fn insert_row(text: &str, sel: Selection, below: bool) -> Option<EditResult> {
    let (mut t, cell) = here(text, sel)?;
    let at = if below || cell.row == 0 {
        cell.row + 1
    } else {
        cell.row
    };
    t.rows.insert(at, vec![String::new(); t.cols()]);
    Some(write(
        text,
        &t,
        Cell {
            row: at,
            col: cell.col,
        },
        false,
    ))
}

/// Delete the cursor's row. The header isn't deleted.
pub fn delete_row(text: &str, sel: Selection) -> Option<EditResult> {
    let (mut t, cell) = here(text, sel)?;
    if cell.row == 0 {
        return None;
    }
    t.rows.remove(cell.row);
    let row = cell.row.min(t.rows.len() - 1);
    Some(write(text, &t, Cell { row, col: cell.col }, false))
}

/// Add an empty column right (or left) of the cursor's.
pub fn insert_column(text: &str, sel: Selection, right: bool) -> Option<EditResult> {
    let (mut t, cell) = here(text, sel)?;
    let at = if right { cell.col + 1 } else { cell.col };
    for row in &mut t.rows {
        row.insert(at, String::new());
    }
    t.align.insert(at, Align::None);
    Some(write(
        text,
        &t,
        Cell {
            row: cell.row,
            col: at,
        },
        false,
    ))
}

/// Delete the cursor's column. A table's only column isn't deleted.
pub fn delete_column(text: &str, sel: Selection) -> Option<EditResult> {
    let (mut t, cell) = here(text, sel)?;
    if t.cols() <= 1 {
        return None;
    }
    for row in &mut t.rows {
        row.remove(cell.col);
    }
    t.align.remove(cell.col);
    let col = cell.col.min(t.cols() - 1);
    Some(write(text, &t, Cell { row: cell.row, col }, false))
}

/// Align the cursor's column.
pub fn set_column_align(text: &str, sel: Selection, align: Align) -> Option<EditResult> {
    let (mut t, cell) = here(text, sel)?;
    t.align[cell.col] = align;
    Some(write(text, &t, cell, false))
}

/// A cell's value as a number, for sorting: `1,200`, `$5`, `40%` and `-3.5` read as numbers.
fn number(cell: &str) -> Option<f64> {
    let s: String = cell
        .trim()
        .chars()
        .filter(|c| !matches!(c, ',' | '$' | '€' | '£' | '%' | ' '))
        .collect();
    if s.is_empty() {
        return None;
    }
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Sort the body rows by the cursor's column: numbers by value, other text alphabetically
/// (ignoring case); empty cells last either way. The cursor stays on the header if it was
/// there, or in the same column of the first row.
pub fn sort_by_column(text: &str, sel: Selection, descending: bool) -> Option<EditResult> {
    let (mut t, cell) = here(text, sel)?;
    let col = cell.col;
    let mut body = t.rows.split_off(1);
    let numeric = body
        .iter()
        .filter(|r| !r[col].trim().is_empty())
        .all(|r| number(&r[col]).is_some());
    body.sort_by(|a, b| {
        let (x, y) = (a[col].trim(), b[col].trim());
        match (x.is_empty(), y.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        let ord = if numeric {
            number(x).partial_cmp(&number(y)).unwrap_or(Ordering::Equal)
        } else {
            x.to_lowercase().cmp(&y.to_lowercase())
        };
        if descending { ord.reverse() } else { ord }
    });
    t.rows.extend(body);
    let row = if cell.row == 0 { 0 } else { 1 };
    Some(write(text, &t, Cell { row, col }, false))
}

/// Where the cursor is, for a toolbar: the table and the cell.
pub fn table_cursor(text: &str, pos: usize) -> Option<(Table, Cell)> {
    let t = table_at(text, pos)?;
    let cell = cell_at(text, &t, pos);
    Some((t, cell))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "Intro\n\n| Name | Price |\n|---|--:|\n| Acme | 10 |\n| Beta | 2 |\n\nAfter";

    fn at(text: &str, needle: &str) -> Selection {
        Selection::cursor(text.find(needle).unwrap())
    }

    fn sel_text(r: &EditResult) -> &str {
        &r.text[r.selection.start..r.selection.end]
    }

    #[test]
    fn a_table_is_found_with_its_cells() {
        let t = table_at(T, T.find("Acme").unwrap()).unwrap();
        assert_eq!(
            &T[t.start..t.end],
            "| Name | Price |\n|---|--:|\n| Acme | 10 |\n| Beta | 2 |"
        );
        assert_eq!(t.cols(), 2);
        assert_eq!(t.body_rows(), 2);
        assert_eq!(t.align, [Align::None, Align::Right]);
        assert_eq!(
            cell_at(T, &t, T.find("10").unwrap()),
            Cell { row: 1, col: 1 }
        );
        assert_eq!(
            cell_at(T, &t, T.find("--:").unwrap()),
            Cell { row: 0, col: 1 }
        );
        assert!(table_at(T, 0).is_none());
        assert!(table_at(T, T.len()).is_none());
        // Pipes in text without a delimiter row aren't a table, nor are code blocks.
        assert!(table_at("a | b\nc | d", 1).is_none());
        assert!(table_at("```\n| a |\n|---|\n```", 6).is_none());
    }

    #[test]
    fn formatting_lines_the_columns_up() {
        let r = format_table(T, at(T, "Beta")).unwrap();
        assert_eq!(
            r.text,
            "Intro\n\n| Name | Price |\n| ---- | ----: |\n| Acme |    10 |\n| Beta |     2 |\n\nAfter"
        );
        // The cursor ends up at the end of its cell's text.
        assert_eq!(
            &r.text[..r.selection.start].lines().last().unwrap(),
            &"| Beta"
        );
        // Formatting again changes nothing.
        assert_eq!(format_table(&r.text, r.selection).unwrap().text, r.text);
    }

    #[test]
    fn tab_moves_through_the_cells_and_adds_a_row_at_the_end() {
        let r = next_cell(T, at(T, "Name"), false).unwrap();
        assert_eq!(sel_text(&r), "Price");
        let r = next_cell(&r.text, r.selection, false).unwrap();
        assert_eq!(sel_text(&r), "Acme", "the delimiter row is skipped");
        let r = next_cell(&r.text, r.selection, true).unwrap();
        assert_eq!(sel_text(&r), "Price", "Shift+Tab goes back");
        let end = Selection::cursor(T.find("| 2 |").unwrap() + 3);
        let r = next_cell(T, end, false).unwrap();
        assert!(
            r.text
                .contains("| Beta |     2 |\n|      |       |\n\nAfter"),
            "{}",
            r.text
        );
        assert_eq!(
            r.selection.start, r.selection.end,
            "an empty cell: a cursor"
        );
        assert_eq!(
            table_cursor(&r.text, r.selection.end).unwrap().1,
            Cell { row: 3, col: 0 }
        );
    }

    #[test]
    fn rows_and_columns_come_and_go() {
        let r = insert_row(T, at(T, "Acme"), true).unwrap();
        let t = table_at(&r.text, r.selection.end).unwrap();
        assert_eq!(t.body_rows(), 3);
        assert_eq!(
            cell_at(&r.text, &t, r.selection.end),
            Cell { row: 2, col: 0 }
        );
        let r = insert_row(T, at(T, "Name"), false).unwrap();
        assert_eq!(
            table_cursor(&r.text, r.selection.end).unwrap().1.row,
            1,
            "above the header goes below it"
        );
        let r = delete_row(T, at(T, "Acme")).unwrap();
        assert!(!r.text.contains("Acme") && r.text.contains("Beta"));
        assert!(delete_row(T, at(T, "Name")).is_none(), "the header stays");

        let r = insert_column(T, at(T, "Name"), true).unwrap();
        assert!(r.text.contains("| Name |     | Price |"), "{}", r.text);
        assert_eq!(
            table_cursor(&r.text, r.selection.end).unwrap().1,
            Cell { row: 0, col: 1 }
        );
        let r = delete_column(T, at(T, "Price")).unwrap();
        assert!(
            r.text.contains("| Name |\n| ---- |\n| Acme |\n| Beta |"),
            "{}",
            r.text
        );
        assert!(delete_column(&r.text, Selection::cursor(r.text.find("Acme").unwrap())).is_none());
    }

    #[test]
    fn aligning_and_sorting() {
        let r = set_column_align(T, at(T, "Name"), Align::Center).unwrap();
        assert!(r.text.contains("| :--: | ----: |"), "{}", r.text);
        let r = sort_by_column(T, at(T, "Price"), false).unwrap();
        let body: Vec<&str> = r
            .text
            .lines()
            .filter(|l| l.contains("Acme") || l.contains("Beta"))
            .collect();
        assert!(body[0].contains("Beta"), "2 before 10: numbers by value");
        let r = sort_by_column(T, at(T, "Name"), true).unwrap();
        let first = r.text.lines().nth(4).unwrap();
        assert!(first.contains("Beta"), "{}", r.text);
        // Text, ignoring case, with empty cells last.
        let t = "| a |\n|---|\n| b |\n|  |\n| A |\n| c |";
        let r = sort_by_column(t, Selection::cursor(2), false).unwrap();
        assert_eq!(
            r.text,
            "| a   |\n| --- |\n| A   |\n| b   |\n| c   |\n|     |"
        );
    }

    #[test]
    fn cells_keep_escaped_pipes_and_odd_rows_lose_nothing() {
        let t = "| a | b |\n|---|---|\n| x \\| y | z |\n| 1 | 2 | 3 |";
        let tab = table_at(t, 0).unwrap();
        assert_eq!(tab.cols(), 3, "the widest row decides");
        assert_eq!(tab.cell_text(Cell { row: 1, col: 0 }), "x \\| y");
        let r = format_table(t, Selection::cursor(0)).unwrap();
        assert!(r.text.contains("| x \\| y | z   |     |"), "{}", r.text);
        assert!(r.text.contains("| 1      | 2   | 3   |"), "{}", r.text);
    }

    #[test]
    fn tables_without_outer_pipes_indents_crlf_and_neighbours() {
        let t = "a | b\n--|--\n1 | 2";
        let r = format_table(t, Selection::cursor(0)).unwrap();
        assert_eq!(r.text, "| a   | b   |\n| --- | --- |\n| 1   | 2   |");
        let t = "- item\n\n  | a |\n  |---|\n  | 1 |\n";
        let r = format_table(t, Selection::cursor(t.find("1 |").unwrap())).unwrap();
        assert_eq!(r.text, "- item\n\n  | a   |\n  | --- |\n  | 1   |\n");
        let t = "| a |\r\n|---|\r\n| 1 |\r\nend";
        let r = format_table(t, Selection::cursor(0)).unwrap();
        assert_eq!(r.text, "| a   |\r\n| --- |\r\n| 1   |\r\nend");
        // A later delimiter-like row is a body row, as GFM reads it: one table.
        let t = "| a |\n|---|\n| 1 |\n| b |\n|---|\n| 2 |";
        let whole = table_at(t, t.find('2').unwrap()).unwrap();
        assert_eq!((whole.start, whole.end), (0, t.len()));
    }

    #[test]
    fn a_row_of_dashes_is_a_body_row() {
        let t = "| a | b |\n|---|---|\n| 1 | 2 |\n| - | - |\n| 3 | 4 |";
        for at in [0, t.find('1').unwrap(), t.find('3').unwrap()] {
            let tab = table_at(t, at).unwrap();
            assert_eq!(tab.body_rows(), 3, "at {at}");
        }
        let r = format_table(t, Selection::cursor(t.find('1').unwrap())).unwrap();
        assert_eq!(
            r.text,
            "| a   | b   |\n| --- | --- |\n| 1   | 2   |\n| -   | -   |\n| 3   | 4   |"
        );
        let r = sort_by_column(t, Selection::cursor(0), true).unwrap();
        assert!(
            r.text
                .contains("| 3   | 4   |\n| 1   | 2   |\n| -   | -   |"),
            "{}",
            r.text
        );
        assert!(delete_row(t, Selection::cursor(t.find('1').unwrap())).is_some());
    }

    #[test]
    fn a_table_in_a_list_item_keeps_its_marker() {
        let t = "- | a | b |\n  |---|---|\n  | 1 | 2 |";
        let r = format_table(t, Selection::cursor(t.find('1').unwrap())).unwrap();
        assert_eq!(r.text, "- | a   | b   |\n  | --- | --- |\n  | 1   | 2   |");
        let tab = table_at(t, 0).unwrap();
        assert_eq!(
            cell_at(t, &tab, t.find('b').unwrap()),
            Cell { row: 0, col: 1 }
        );
        let t = "1. | x |\n   |---|";
        let r = format_table(t, Selection::cursor(4)).unwrap();
        assert_eq!(r.text, "1. | x   |\n   | --- |");
    }

    #[test]
    fn offsets_inside_a_character_do_not_panic() {
        let t = "| é |\n|---|";
        for pos in 0..=t.len() {
            let _ = table_cursor(t, pos);
            let _ = next_cell(t, Selection::cursor(pos), false);
            let _ = format_table(
                t,
                Selection {
                    start: pos,
                    end: pos,
                },
            );
        }
    }

    #[test]
    fn wide_characters_line_up() {
        let t = "| 名前 | x |\n|---|---|\n| ab | y |";
        let r = format_table(t, Selection::cursor(0)).unwrap();
        assert_eq!(r.text, "| 名前 | x   |\n| ---- | --- |\n| ab   | y   |");
    }
}
