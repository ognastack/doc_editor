//! Small rewrites of a preview chunk so Markdown draws all of its text: a table row's cells
//! past the header's columns, and a link with no text.

use crate::fence::{FenceLine, FenceTracker, code_spans};

/// `md` with every table's header and delimiter rows widened to its widest row, with empty
/// header cells: Markdown drops the cells of a row past the header's count. Tables in code
/// are left alone.
pub fn widen_tables(md: &str) -> String {
    let lines: Vec<&str> = md.split_inclusive('\n').collect();
    let mut fences = FenceTracker::new();
    let code: Vec<bool> = lines
        .iter()
        .map(|l| fences.classify(l.trim_end_matches(['\r', '\n'])) != FenceLine::Outside)
        .collect();
    let mut out = String::with_capacity(md.len());
    let mut i = 0usize;
    while i < lines.len() {
        let head = body(lines[i]);
        let is_table = !code[i]
            && i + 1 < lines.len()
            && !code[i + 1]
            && head.contains('|')
            && is_delimiter_row(body(lines[i + 1]))
            && cell_count(head) == cell_count(body(lines[i + 1]));
        if !is_table {
            out.push_str(lines[i]);
            i += 1;
            continue;
        }
        let cols = cell_count(head);
        let mut end = i + 2;
        while end < lines.len() && !code[end] && is_table_row(body(lines[end])) {
            end += 1;
        }
        let widest = (i + 2..end)
            .map(|r| cell_count(body(lines[r])))
            .max()
            .unwrap_or(0);
        if widest > cols {
            out.push_str(&widened(lines[i], widest - cols, "  |"));
            out.push_str(&widened(lines[i + 1], widest - cols, " --- |"));
        } else {
            out.push_str(lines[i]);
            out.push_str(lines[i + 1]);
        }
        for line in &lines[i + 2..end] {
            out.push_str(line);
        }
        i = end;
    }
    out
}

/// A line without its line break.
fn body(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

/// `line` with `extra` more cells, each written as `cell`.
fn widened(line: &str, extra: usize, cell: &str) -> String {
    let text = body(line).trim_end();
    let ending = &line[body(line).len()..];
    let mut out = text.to_owned();
    if !ends_with_pipe(text) {
        out.push_str(" |");
    }
    for _ in 0..extra {
        out.push_str(cell);
    }
    out.push_str(ending);
    out
}

/// Whether `s` ends with a `|` that is not escaped.
fn ends_with_pipe(s: &str) -> bool {
    s.ends_with('|')
        && s[..s.len() - 1]
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count()
            % 2
            == 0
}

/// A row that goes on a table: not blank, not another block's start.
fn is_table_row(line: &str) -> bool {
    let t = line.trim_start();
    !t.is_empty() && !t.starts_with('>') && !t.starts_with('#') && line.len() - t.len() <= 3
}

/// A delimiter row: cells of `-`, each maybe with `:` at either end.
fn is_delimiter_row(line: &str) -> bool {
    let cells = cells(line);
    !cells.is_empty()
        && line.contains('-')
        && cells.iter().all(|c| {
            let c = c.trim();
            let c = c.strip_prefix(':').unwrap_or(c);
            let c = c.strip_suffix(':').unwrap_or(c);
            !c.is_empty() && c.bytes().all(|b| b == b'-')
        })
}

fn cell_count(line: &str) -> usize {
    cells(line).len()
}

/// A row's cells, split at `|`s that are not escaped, its outer pipes dropped.
fn cells(line: &str) -> Vec<&str> {
    let mut t = line.trim();
    if let Some(rest) = t.strip_prefix('|') {
        t = rest;
    }
    if ends_with_pipe(t) {
        t = &t[..t.len() - 1];
    }
    let b = t.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'|' => {
                out.push(&t[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&t[start..]);
    out
}

/// `md` with each link that has no text (`[](https://…)`) given its destination as text, so
/// it can be seen and clicked. Pictures (`![](…)`), code and links with text are left alone.
pub fn label_empty_links(md: &str) -> String {
    if !md.contains("[](") {
        return md.to_owned();
    }
    let mut out = String::with_capacity(md.len() + 32);
    let mut fences = FenceTracker::new();
    for line in md.split_inclusive('\n') {
        if fences.classify(body(line)) != FenceLine::Outside || !line.contains("[](") {
            out.push_str(line);
            continue;
        }
        let spans = code_spans(line);
        let b = line.as_bytes();
        let mut last = 0usize;
        let mut i = 0usize;
        while let Some(rel) = line[i..].find("[](") {
            let at = i + rel;
            i = at + 3;
            let escaped = line[..at].bytes().rev().take_while(|&c| c == b'\\').count() % 2 == 1;
            let picture = at > 0 && b[at - 1] == b'!';
            if escaped || picture || spans.iter().any(|r| r.contains(&at)) {
                continue;
            }
            // The destination: up to the `)` that balances the `(`, or a space before a title.
            let mut depth = 1i32;
            let mut end = None;
            for (j, c) in line[at + 3..].char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(at + 3 + j);
                            break;
                        }
                    }
                    '\n' | '\r' => break,
                    _ => {}
                }
            }
            let Some(end) = end else { continue };
            let inner = &line[at + 3..end];
            let dest = match inner.strip_prefix('<') {
                Some(rest) => rest.split('>').next().unwrap_or(""),
                None => inner.split([' ', '\t']).next().unwrap_or(""),
            };
            if dest.is_empty() {
                continue;
            }
            out.push_str(&line[last..at + 1]);
            out.push_str(&escape_text(dest));
            last = at + 1;
            i = end + 1;
        }
        out.push_str(&line[last..]);
    }
    out
}

/// `s` as literal link text.
fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>' | '~' | '$' | '#'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_wider_than_the_header_widen_it() {
        assert_eq!(
            widen_tables("| a | b |\n|---|---|\n| 1 | 2 | SECRETCELL |\n\nafter | x\n"),
            "| a | b |  |\n|---|---| --- |\n| 1 | 2 | SECRETCELL |\n\nafter | x\n"
        );
        // Without outer pipes, and CRLF.
        assert_eq!(
            widen_tables("a | b\r\n-- | --\r\n1 | 2 | 3 | 4\r\n"),
            "a | b |  |  |\r\n-- | -- | --- | --- |\r\n1 | 2 | 3 | 4\r\n"
        );
        // Escaped pipes are text; code is left alone; rows that fit change nothing.
        for md in [
            "| a |\n|---|\n| x \\| y |\n",
            "```\n| a |\n|---|\n| 1 | 2 |\n```\n",
            "| a | b |\n|---|---|\n| 1 |\n",
        ] {
            assert_eq!(widen_tables(md), md);
        }
    }

    #[test]
    fn links_with_no_text_show_their_destination() {
        assert_eq!(
            label_empty_links("See [](https://x.example/a_b) and ![](pic.png).\n"),
            "See [https://x.example/a\\_b](https://x.example/a_b) and ![](pic.png).\n"
        );
        assert_eq!(
            label_empty_links("[](<a b> \"t\") `[](c)` \\[](d)\n```\n[](e)\n```\n"),
            "[a b](<a b> \"t\") `[](c)` \\[](d)\n```\n[](e)\n```\n"
        );
    }
}
