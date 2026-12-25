//! Block formatting for the formatting toolbar: headings, lists, quotes, code blocks, and
//! blocks inserted on their own lines (tables, dividers). Pure text transforms on a note's
//! source: each takes the text and selection and returns the new text and selection.

use std::collections::BTreeMap;

use crate::editor_ops::{EditResult, Selection};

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
    if !b.is_empty() && matches!(b[0], b'-' | b'*' | b'+') && b.len() > 1 && b[1] == b' ' {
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

/// The line containing `pos`, without its newline.
fn line_at(text: &str, pos: usize) -> (usize, usize) {
    let pos = pos.min(text.len());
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

/// The style of the line at `pos`, and whether it's in a quote: what the toolbar shows as on.
pub fn line_style_at(text: &str, pos: usize) -> (LineStyle, bool) {
    let pos = crate::editor_ops::snap_char_boundary(text, pos.min(text.len()));
    let (start, end) = line_at(text, pos);
    let parsed = parse_line(&text[start..end]);
    (parsed.style, parsed.quote > 0)
}

/// Rewrite the lines a selection touches: `f` gives, for a line, how many bytes of its start
/// to replace and with what (`None` leaves it as it is). Positions keep their place in each
/// line's content.
fn rewrite_lines(
    text: &str,
    sel: Selection,
    mut f: impl FnMut(&str) -> Option<(usize, String)>,
) -> EditResult {
    let sel = sel.normalized(text);
    let (first, last) = block_range(text, sel);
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
        match f(line) {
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
        ns + np + in_content.min(len - op)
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
    line[p.content..].trim().is_empty() && p.style == LineStyle::Paragraph
}

/// Make the lines a selection touches headings, list items or plain text. If they all
/// already have `style`, they become plain text instead, so each tool toggles. Blank lines in
/// a selection of several lines are left alone. Quote markers are kept.
pub fn set_line_style(text: &str, sel: Selection, style: LineStyle) -> EditResult {
    let norm = sel.normalized(text);
    let (first, last) = block_range(text, norm);
    let lines: Vec<&str> = text[first..last].split('\n').collect();
    let several = lines.len() > 1;
    let target = |l: &str| !several || !is_blank_content(l);
    let all_have = lines
        .iter()
        .filter(|l| target(l))
        .all(|l| parse_line(l).style == style);
    let style = if all_have {
        LineStyle::Paragraph
    } else {
        style
    };

    // Numbering per indentation, restarting deeper levels when a shallower one follows.
    let mut numbers: BTreeMap<usize, usize> = BTreeMap::new();
    rewrite_lines(text, norm, |line| {
        if !target(line) {
            return None;
        }
        let p = parse_line(line);
        let indent = &line[p.quote..p.quote + p.indent];
        let quote = &line[..p.quote];
        let marker = match style {
            LineStyle::Paragraph => String::new(),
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
pub fn toggle_quote(text: &str, sel: Selection) -> EditResult {
    let norm = sel.normalized(text);
    let (first, last) = block_range(text, norm);
    let lines: Vec<&str> = text[first..last].split('\n').collect();
    let all_quoted = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .all(|l| quote_len(l) > 0)
        && lines.iter().any(|l| !l.trim().is_empty());
    rewrite_lines(text, norm, |line| {
        if all_quoted {
            let lead = line.len() - line.trim_start_matches(' ').len();
            let rest = &line[lead..];
            if !rest.starts_with('>') {
                return None;
            }
            let strip = lead + if rest.starts_with("> ") { 2 } else { 1 };
            Some((strip, String::new()))
        } else if line.trim().is_empty() && lines.len() > 1 {
            Some((0, ">".to_owned()))
        } else {
            Some((0, "> ".to_owned()))
        }
    })
}

fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// Wrap the lines a selection touches in a fenced code block, or remove the fences if they're
/// already in one (the fences just outside them, or at their first and last lines). On an
/// empty line it leaves the cursor inside a new empty block.
pub fn toggle_code_block(text: &str, sel: Selection) -> EditResult {
    let sel = sel.normalized(text);
    let (first, last) = block_range(text, sel);

    // The fences right around the lines.
    if first > 0 && last < text.len() {
        let (prev_start, _) = line_at(text, first - 1);
        let (_, next_end) = line_at(text, last + 1);
        if is_fence(&text[prev_start..first - 1]) && is_fence(&text[last + 1..next_end]) {
            let removed = first - prev_start;
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..prev_start]);
            out.push_str(&text[first..last]);
            out.push_str(&text[next_end..]);
            return EditResult {
                text: out,
                selection: Selection {
                    start: sel.start - removed,
                    end: sel.end - removed,
                },
            };
        }
    }
    // The fences are the first and last lines selected.
    let block = &text[first..last];
    let lines: Vec<&str> = block.split('\n').collect();
    if lines.len() >= 2 && is_fence(lines[0]) && is_fence(lines[lines.len() - 1]) {
        let inner_start = first + lines[0].len() + 1;
        let inner_end = last - lines[lines.len() - 1].len() - 1;
        let inner = &text[inner_start..inner_end.max(inner_start)];
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..first]);
        out.push_str(inner);
        out.push_str(&text[last..]);
        return EditResult {
            text: out,
            selection: Selection {
                start: first,
                end: first + inner.len(),
            },
        };
    }

    let mut out = String::with_capacity(text.len() + 8);
    out.push_str(&text[..first]);
    out.push_str("```\n");
    out.push_str(block);
    out.push_str("\n```");
    out.push_str(&text[last..]);
    EditResult {
        text: out,
        selection: Selection {
            start: sel.start + 4,
            end: sel.end + 4,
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

const TABLE: &str = "| Column 1 | Column 2 |\n| --- | --- |\n|  |  |";

/// Insert a block after the line the selection ends on (or on that line, if it's blank), with
/// a blank line on each side so it doesn't join the text around it. Nothing is replaced.
pub fn insert_block(text: &str, sel: Selection, block: InsertBlock) -> EditResult {
    let sel = sel.normalized(text);
    let (line_start, line_end) = line_at(text, sel.end);
    let pos = if text[line_start..line_end].trim().is_empty() {
        line_start
    } else {
        line_end
    };
    let before = &text[..pos];
    let after = &text[pos..];
    let prefix = if before.is_empty() || before.ends_with("\n\n") {
        ""
    } else if before.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let suffix = if after.starts_with("\n\n") {
        ""
    } else if after.starts_with('\n') || after.is_empty() {
        "\n"
    } else {
        "\n\n"
    };
    let body = match block {
        InsertBlock::Table => TABLE,
        InsertBlock::Divider => "---",
    };
    let mut out = String::with_capacity(text.len() + body.len() + 4);
    out.push_str(before);
    out.push_str(prefix);
    out.push_str(body);
    out.push_str(suffix);
    out.push_str(after);
    let at = pos + prefix.len();
    let selection = match block {
        InsertBlock::Table => Selection {
            start: at + 2,
            end: at + 2 + "Column 1".len(),
        },
        InsertBlock::Divider => {
            // The start of the line after the divider (its blank line).
            let p = (at + body.len() + 1).min(out.len());
            Selection::cursor(p)
        }
    };
    EditResult {
        text: out,
        selection,
    }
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
        (format!("![image]({selected})"), 2..7)
    } else {
        let s = format!("![{selected}](url)");
        let u = selected.len() + 4;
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
        if r.selection.is_empty() {
            t.insert(r.selection.start, '|');
        } else {
            t.insert(r.selection.end, ']');
            t.insert(r.selection.start, '[');
        }
        t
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
    fn images_use_the_selection() {
        assert_eq!(show(&insert_image("", cur(0))), "![image]([url])");
        assert_eq!(
            show(&insert_image("a chart", sel(0, 7))),
            "![a chart]([url])"
        );
        assert_eq!(
            show(&insert_image("img/plot.png", sel(0, 12))),
            "![[image]](img/plot.png)"
        );
    }
}
