use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub start: usize,
    pub end: usize,
}

impl Selection {
    pub fn cursor(pos: usize) -> Self {
        Self {
            start: pos,
            end: pos,
        }
    }

    pub fn normalized(self, text: &str) -> Self {
        let (a, b) = if self.start <= self.end {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        };
        Self {
            start: snap_char_boundary(text, a),
            end: snap_char_boundary(text, b),
        }
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditResult {
    pub text: String,
    pub selection: Selection,
}

/// Toggle inline formatting markers like `**`, `*`, `` ` ``, or `~~`.
pub fn toggle_inline_wrap(text: &str, sel: Selection, marker: &str) -> EditResult {
    let sel = sel.normalized(text);
    let mlen = marker.len();
    let bytes = text.as_bytes();
    let mb = marker.as_bytes();
    // Markers made of one character (`*`, `**`, `~~`, `` ` ``) count as this marker only when
    // the run of that character is exactly its length, or 3 for `*` (bold and italic): so
    // italic inside bold wraps again instead of turning bold into italic.
    let ch = mb.first().copied().unwrap_or(0);
    let one_char = mb.iter().all(|&c| c == ch);
    let run_ok = |n: usize| !one_char || n == mlen || (ch == b'*' && n == 3);
    let run_back = |end: usize| bytes[..end].iter().rev().take_while(|&&c| c == ch).count();
    let run_fwd = |start: usize| bytes[start..].iter().take_while(|&&c| c == ch).count();

    // Byte comparisons: the marker is ASCII, so where it matches, the slices below fall on
    // character boundaries (a position next to `é` would otherwise panic).
    if sel.start >= mlen
        && sel.end + mlen <= text.len()
        && &bytes[sel.start - mlen..sel.start] == mb
        && &bytes[sel.end..sel.end + mlen] == mb
        && run_ok(run_back(sel.start))
        && run_ok(run_fwd(sel.end))
    {
        let mut out = String::with_capacity(text.len() - 2 * mlen);
        out.push_str(&text[..sel.start - mlen]);
        out.push_str(&text[sel.start..sel.end]);
        out.push_str(&text[sel.end + mlen..]);
        return EditResult {
            text: out,
            selection: Selection {
                start: sel.start - mlen,
                end: sel.end - mlen,
            },
        };
    }

    let selected = &text[sel.start..sel.end];
    if selected.len() >= 2 * mlen
        && selected.starts_with(marker)
        && selected.ends_with(marker)
        && run_ok(run_fwd(sel.start).min(selected.len()))
        && run_ok(run_back(sel.end).min(selected.len()))
    {
        let inner = &selected[mlen..selected.len() - mlen];
        let mut out = String::with_capacity(text.len() - 2 * mlen);
        out.push_str(&text[..sel.start]);
        out.push_str(inner);
        out.push_str(&text[sel.end..]);
        return EditResult {
            text: out,
            selection: Selection {
                start: sel.start,
                end: sel.start + inner.len(),
            },
        };
    }

    let mut out = String::with_capacity(text.len() + 2 * mlen);
    out.push_str(&text[..sel.start]);
    out.push_str(marker);
    out.push_str(selected);
    out.push_str(marker);
    out.push_str(&text[sel.end..]);

    EditResult {
        text: out,
        selection: Selection {
            start: sel.start + mlen,
            end: sel.end + mlen,
        },
    }
}

/// Insert a Markdown link (`Cmd/Ctrl+K`) intelligently around the current selection.
pub fn insert_markdown_link(text: &str, sel: Selection) -> EditResult {
    let sel = sel.normalized(text);
    let selected = &text[sel.start..sel.end];
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str(&text[..sel.start]);

    let new_sel = if selected.is_empty() {
        out.push_str("[text](url)");
        Selection {
            start: sel.start + 1,
            end: sel.start + 5,
        }
    } else if selected.starts_with("http://") || selected.starts_with("https://") {
        out.push_str("[title](");
        out.push_str(selected);
        out.push(')');
        Selection {
            start: sel.start + 1,
            end: sel.start + 6,
        }
    } else {
        out.push('[');
        out.push_str(selected);
        out.push_str("](url)");
        let url_start = sel.start + 1 + selected.len() + 2;
        Selection {
            start: url_start,
            end: url_start + 3,
        }
    };

    out.push_str(&text[sel.end..]);
    EditResult {
        text: out,
        selection: new_sel,
    }
}

/// Smart list continuation when pressing Enter on a Markdown list line.
pub fn smart_enter_list(text: &str, cursor: usize) -> Option<EditResult> {
    let cursor = snap_char_boundary(text, cursor);
    let line_start = text[..cursor].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = text[cursor..]
        .find('\n')
        .map(|i| cursor + i)
        .unwrap_or(text.len());
    // A CRLF line ends before its `\r` (the cursor at the end of the line is before it).
    let line_end = if line_end > cursor && text.as_bytes()[line_end - 1] == b'\r' {
        line_end - 1
    } else {
        line_end
    };
    let line = &text[line_start..line_end];

    let indent_len = line
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];

    let prefix_info: Option<(usize, String)> = if rest.len() >= 6
        && matches!(rest.as_bytes()[0], b'-' | b'*' | b'+')
        && rest.as_bytes()[1] == b' '
        && rest.as_bytes()[2] == b'['
        && matches!(rest.as_bytes()[3], b' ' | b'x' | b'X')
        && rest.as_bytes()[4] == b']'
        && rest.as_bytes()[5] == b' '
    {
        let marker = rest.as_bytes()[0] as char;
        Some((indent_len + 6, format!("{indent}{marker} [ ] ")))
    } else if rest.len() >= 2
        && matches!(rest.as_bytes()[0], b'-' | b'*' | b'+')
        && rest.as_bytes()[1] == b' '
    {
        let marker = rest.as_bytes()[0] as char;
        Some((indent_len + 2, format!("{indent}{marker} ")))
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        // An ordered list marker has at most nine digits (CommonMark), so `num + 1` fits.
        if digits > 0
            && digits <= 9
            && rest.len() >= digits + 2
            && matches!(rest.as_bytes()[digits], b'.' | b')')
            && rest.as_bytes()[digits + 1] == b' '
        {
            let num: usize = rest[..digits].parse().ok()?;
            let delim = rest.as_bytes()[digits] as char;
            Some((
                indent_len + digits + 2,
                format!("{indent}{}{delim} ", num + 1),
            ))
        } else {
            None
        }
    };

    let (prefix_len, next_prefix) = prefix_info?;

    if cursor < line_start + prefix_len {
        return None;
    }

    let item_body = &line[prefix_len..];
    if item_body.trim().is_empty() && cursor == line_end {
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..line_start]);
        out.push_str(&text[line_end..]);
        return Some(EditResult {
            text: out,
            selection: Selection::cursor(line_start),
        });
    }

    let mut out = String::with_capacity(text.len() + next_prefix.len() + 1);
    out.push_str(&text[..cursor]);
    out.push('\n');
    out.push_str(&next_prefix);
    out.push_str(&text[cursor..]);
    let new_cursor = cursor + 1 + next_prefix.len();
    Some(EditResult {
        text: out,
        selection: Selection::cursor(new_cursor),
    })
}

/// Indent or outdent all lines overlapping `sel` by 2 spaces.
pub fn indent_lines(text: &str, sel: Selection, outdent: bool) -> EditResult {
    let sel = sel.normalized(text);
    let block_start = text[..sel.start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let block_end = text[sel.end..]
        .find('\n')
        .map(|i| sel.end + i)
        .unwrap_or(text.len());

    let slice = &text[block_start..block_end];
    let mut transformed = String::with_capacity(slice.len() + 16);
    // Each line's start in `text` and the bytes it gains (indent) or loses (outdent).
    let mut lines: Vec<(usize, isize)> = Vec::new();
    let mut line_start = block_start;

    for (idx, line) in slice.split('\n').enumerate() {
        if idx > 0 {
            transformed.push('\n');
        }
        if outdent {
            let remove = if line.starts_with("  ") {
                2
            } else if line.starts_with('\t') || line.starts_with(' ') {
                1
            } else {
                0
            };
            transformed.push_str(&line[remove..]);
            lines.push((line_start, -(remove as isize)));
        } else {
            transformed.push_str("  ");
            transformed.push_str(line);
            lines.push((line_start, 2));
        }
        line_start += line.len() + 1;
    }

    let mut out = String::with_capacity(text.len() + transformed.len());
    out.push_str(&text[..block_start]);
    out.push_str(&transformed);
    out.push_str(&text[block_end..]);

    // Where offset `p` of `text` is in `out`: moved by the lines before its own, and on its
    // own line by the indent added, or by the removed indent up to `p` (never past the
    // line's start, which would land on the line before or inside a character).
    let map = |p: usize| -> usize {
        let mut shift: isize = 0;
        for &(start, delta) in &lines {
            if start > p {
                break;
            }
            let own = if delta < 0 {
                -((-delta).min((p - start) as isize))
            } else {
                delta
            };
            // A line before `p`'s own counts in full; `p`'s own line counts up to `p`.
            shift += own;
        }
        (p as isize + shift) as usize
    };
    let new_start = map(sel.start);
    let new_end = map(sel.end).max(new_start);

    EditResult {
        text: out,
        selection: Selection {
            start: new_start,
            end: new_end,
        },
    }
}

/// Find all UTF-8 byte ranges matching `query` inside `text`.
pub fn find_all_matches(
    text: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }

    let mut raw_ranges = Vec::new();
    if case_sensitive {
        let mut start = 0usize;
        while let Some(pos) = text[start..].find(query) {
            let abs = start + pos;
            raw_ranges.push(abs..(abs + query.len()));
            start = abs + query.len().max(1);
        }
    } else {
        raw_ranges = find_case_insensitive(text, query);
    }

    if !whole_word {
        return raw_ranges;
    }

    raw_ranges
        .into_iter()
        .filter(|r| is_whole_word_boundary(text, r.start, r.end))
        .collect()
}

/// Case-insensitive literal search returning byte ranges **in `text`**.
///
/// Lowercasing can change a character's UTF-8 length (`İ` → `i̇`, `ẞ` → `ß`, Kelvin sign → `k`),
/// so offsets found in `text.to_lowercase()` cannot be applied to `text` directly. This folds
/// `text` one character at a time while recording, for each folded byte position that begins
/// (or ends) an original character, the corresponding original byte offset. Matches that would
/// start or end in the middle of a folded character are discarded.
pub fn find_case_insensitive(text: &str, query: &str) -> Vec<Range<usize>> {
    let query_lower = query.to_lowercase();
    if query_lower.is_empty() {
        return Vec::new();
    }
    let mut folded = String::with_capacity(text.len());
    // `to_orig[i]` = original byte offset if folded byte `i` is an original char boundary.
    let mut to_orig: Vec<Option<usize>> = Vec::with_capacity(text.len() + 1);
    for (orig_idx, ch) in text.char_indices() {
        to_orig.push(Some(orig_idx));
        folded.extend(ch.to_lowercase());
        to_orig.resize(folded.len(), None);
    }
    to_orig.push(Some(text.len()));

    let mut out = Vec::new();
    let mut start = 0usize;
    while let Some(pos) = folded[start..].find(&query_lower) {
        let abs = start + pos;
        let end = abs + query_lower.len();
        if let (Some(Some(o_start)), Some(Some(o_end))) = (to_orig.get(abs), to_orig.get(end)) {
            out.push(*o_start..*o_end);
            start = end;
        } else {
            // Advance by one folded char to look for an aligned match.
            start = abs + folded[abs..].chars().next().map_or(1, char::len_utf8);
        }
        if start >= folded.len() {
            break;
        }
    }
    out
}

pub fn replace_match(text: &str, range: Range<usize>, replacement: &str) -> EditResult {
    let start = snap_char_boundary(text, range.start);
    let end = snap_char_boundary(text, range.end.max(start));
    let mut out = String::with_capacity(text.len() - (end - start) + replacement.len());
    out.push_str(&text[..start]);
    out.push_str(replacement);
    out.push_str(&text[end..]);
    EditResult {
        text: out,
        selection: Selection {
            start,
            end: start + replacement.len(),
        },
    }
}

pub fn replace_all_matches(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    whole_word: bool,
) -> (String, usize) {
    let matches = find_all_matches(text, query, case_sensitive, whole_word);
    if matches.is_empty() {
        return (text.to_string(), 0);
    }
    let count = matches.len();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for r in matches {
        out.push_str(&text[cursor..r.start]);
        out.push_str(replacement);
        cursor = r.end;
    }
    out.push_str(&text[cursor..]);
    (out, count)
}

/// Convert a UTF-8 byte offset to 1-based `(line, column)`.
pub fn byte_offset_to_line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let pos = snap_char_boundary(text, byte_offset);
    let prefix = &text[..pos];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col_start = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let col = prefix[col_start..].chars().count() + 1;
    (line, col)
}

/// Convert a 1-based line number into its starting byte offset.
pub fn line_to_byte_offset(text: &str, line_1_based: usize) -> usize {
    if line_1_based <= 1 {
        return 0;
    }
    let mut current_line = 1usize;
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            current_line += 1;
            if current_line == line_1_based {
                return idx + 1;
            }
        }
    }
    text.len()
}

fn is_whole_word_boundary(text: &str, start: usize, end: usize) -> bool {
    let before_ok = text[..start]
        .chars()
        .next_back()
        .map(|c| !c.is_alphanumeric() && c != '_')
        .unwrap_or(true);
    let after_ok = text[end..]
        .chars()
        .next()
        .map(|c| !c.is_alphanumeric() && c != '_')
        .unwrap_or(true);
    before_ok && after_ok
}

pub fn snap_char_boundary(text: &str, idx: usize) -> usize {
    let mut i = idx.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outdent_keeps_the_selection_on_char_boundaries() {
        let r = indent_lines("é\n b", Selection { start: 0, end: 3 }, true);
        assert_eq!(r.text, "é\nb");
        assert!(r.text.is_char_boundary(r.selection.end));
        assert_eq!((r.selection.start, r.selection.end), (0, 3));
        // The end at the start of an indented line whose indent goes: stays at that start.
        let r = indent_lines("  é\n  b", Selection { start: 0, end: 5 }, true);
        assert_eq!(r.text, "é\nb");
        assert_eq!((r.selection.start, r.selection.end), (0, 3));
        // Unchanged: the end after the indent moves back by it.
        let r = indent_lines("  a\n  bc", Selection { start: 3, end: 8 }, true);
        assert_eq!(r.text, "a\nbc");
        assert_eq!((r.selection.start, r.selection.end), (1, 4));
        let r = indent_lines("a\nb", Selection { start: 0, end: 3 }, false);
        assert_eq!(r.text, "  a\n  b");
        assert_eq!((r.selection.start, r.selection.end), (2, 7));
    }

    #[test]
    fn smart_enter_on_a_huge_number_is_not_a_list() {
        let text = "18446744073709551615. item";
        assert!(smart_enter_list(text, text.len()).is_none());
        let text = "123456789. item";
        assert_eq!(
            smart_enter_list(text, text.len()).unwrap().text,
            "123456789. item\n123456790. "
        );
    }

    #[test]
    fn smart_enter_ends_an_empty_crlf_list_item() {
        let text = "- a\r\n- \r\nnext";
        let r = smart_enter_list(text, 7).unwrap();
        assert_eq!(r.text, "- a\r\n\r\nnext");
        assert_eq!(r.selection, Selection::cursor(5));
        let text = "- a\r\nb";
        let r = smart_enter_list(text, 3).unwrap();
        assert_eq!(r.text, "- a\n- \r\nb");
    }

    #[test]
    fn toggle_wrap_and_unwrap() {
        let res = toggle_inline_wrap("hello world", Selection { start: 6, end: 11 }, "**");
        assert_eq!(res.text, "hello **world**");
        assert_eq!(res.selection, Selection { start: 8, end: 13 });

        let unwrap = toggle_inline_wrap(&res.text, res.selection, "**");
        assert_eq!(unwrap.text, "hello world");
        assert_eq!(unwrap.selection, Selection { start: 6, end: 11 });
    }

    #[test]
    fn toggle_wrap_is_safe_next_to_multibyte_characters() {
        for (text, sel) in [("café x", 5..5), ("你好 世界", 6..6), ("😀x😀", 4..5)] {
            for marker in ["*", "**", "~~", "`"] {
                let s = Selection {
                    start: sel.start,
                    end: sel.end,
                };
                let res = toggle_inline_wrap(text, s, marker);
                assert!(res.text.is_char_boundary(res.selection.start));
                assert!(res.text.is_char_boundary(res.selection.end));
            }
        }
        let res = toggle_inline_wrap("café x", Selection { start: 0, end: 5 }, "**");
        assert_eq!(res.text, "**café** x");
    }

    #[test]
    fn italic_inside_bold_wraps_again() {
        let res = toggle_inline_wrap("**a**", Selection { start: 2, end: 3 }, "*");
        assert_eq!(res.text, "***a***");
        let res = toggle_inline_wrap(&res.text, res.selection, "*");
        assert_eq!(res.text, "**a**", "and unwraps back");
        let res = toggle_inline_wrap("***a***", Selection { start: 3, end: 4 }, "**");
        assert_eq!(res.text, "*a*");
        // The selection including the markers.
        let res = toggle_inline_wrap("**a**", Selection { start: 0, end: 5 }, "*");
        assert_eq!(res.text, "***a***");
    }

    #[test]
    fn insert_link_handles_text_and_url() {
        let a = insert_markdown_link("visit docs", Selection { start: 6, end: 10 });
        assert_eq!(a.text, "visit [docs](url)");
        assert_eq!(&a.text[a.selection.start..a.selection.end], "url");

        let b = insert_markdown_link("https://example.com", Selection { start: 0, end: 19 });
        assert_eq!(b.text, "[title](https://example.com)");
        assert_eq!(&b.text[b.selection.start..b.selection.end], "title");
    }

    #[test]
    fn smart_list_continuation_and_exit() {
        let res = smart_enter_list("- [x] First task", 16).unwrap();
        assert_eq!(res.text, "- [x] First task\n- [ ] ");

        let ordered = smart_enter_list("  2. Second", 11).unwrap();
        assert_eq!(ordered.text, "  2. Second\n  3. ");

        let exit = smart_enter_list("- ", 2).unwrap();
        assert_eq!(exit.text, "");
        assert_eq!(exit.selection, Selection::cursor(0));
    }

    #[test]
    fn case_insensitive_find_keeps_offsets_aligned_with_unicode_folding() {
        // `İ` (2 bytes) lowercases to `i̇` (3 bytes); naive offsets would drift by one byte.
        let (out, n) = replace_all_matches("İstanbul foo bar", "foo", "XYZ", false, false);
        assert_eq!((out.as_str(), n), ("İstanbul XYZ bar", 1));
        // Kelvin sign (3 bytes) folds to ASCII `k` (1 byte)
        let text = "\u{212A}\u{212A} FOO foo";
        let ranges = find_all_matches(text, "foo", false, false);
        assert_eq!(ranges.len(), 2);
        for r in &ranges {
            assert_eq!(text[r.clone()].to_lowercase(), "foo");
        }
        // Matching the folded char itself maps back to the whole original char
        let r = find_all_matches("aİb", "i\u{307}", false, false);
        assert_eq!(r, vec![1..3]);
    }

    #[test]
    fn indent_and_find_replace() {
        let indented = indent_lines("a\nb\nc", Selection { start: 0, end: 3 }, false);
        assert_eq!(indented.text, "  a\n  b\nc");
        let outdented = indent_lines(&indented.text, indented.selection, true);
        assert_eq!(outdented.text, "a\nb\nc");

        let matches = find_all_matches("cat caterpillar Cat", "cat", false, true);
        assert_eq!(matches.len(), 2);
        let (replaced, count) =
            replace_all_matches("cat caterpillar Cat", "cat", "dog", false, true);
        assert_eq!(count, 2);
        assert_eq!(replaced, "dog caterpillar dog");
    }
}
