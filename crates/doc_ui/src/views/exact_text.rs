//! Agent text drawn exactly as it is: characters that would hide or disguise something
//! (direction overrides, zero-width marks, tag characters…) are shown as markers like
//! `⟨U+200B⟩` in the warning colour, never dropped, and a long line is cut around where it
//! differs, saying so, with a way to see all of it.

use doc_agent::transcript::{Revealed, is_text_joiner, reveal_hidden};
use rune::{El, Span, text};

use crate::theme::EditorTheme;

/// Most characters of a diff line drawn unless the user asks for the whole line.
pub const MAX_LINE_CHARS: usize = 400;
/// How many characters before the first difference a cut line still shows.
const LEAD_CHARS: usize = 120;

/// `value` as a text element, hidden characters shown as markers in the warning colour. With
/// `keep_emoji`, joiners inside emoji sequences are drawn as they are (see
/// [`reveal_hidden`]).
pub fn exact_text(theme: &EditorTheme, value: &str, keep_emoji: bool) -> El {
    revealed_text(theme, reveal_hidden(value, keep_emoji))
}

/// A [`Revealed`] text as an element, its markers in the warning colour.
pub fn revealed_text(theme: &EditorTheme, r: Revealed) -> El {
    let warn = theme.kit.c.warning.fg;
    let spans: Vec<Span> = r
        .marks
        .iter()
        .map(|m| Span::new(m.start, m.end).color(warn).weight(600.0))
        .collect();
    let el = text(r.text);
    if spans.is_empty() {
        el
    } else {
        el.spans(spans)
    }
}

/// Text already revealed (by [`reveal_hidden`], as a permission card's title is) with its
/// markers found, so they can be drawn in the warning colour.
pub fn markers_in(revealed: &str) -> Revealed {
    let mut marks = Vec::new();
    let mut from = 0;
    while let Some(i) = revealed[from..].find("⟨U+") {
        let start = from + i;
        let Some(len) = revealed[start..].find('⟩') else {
            break;
        };
        let end = start + len + '⟩'.len_utf8();
        marks.push(start..end);
        from = end;
    }
    Revealed {
        text: revealed.to_owned(),
        marks,
    }
}

/// What part of a long line is drawn: char positions `start..end` of `total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCut {
    pub start: usize,
    pub end: usize,
    pub total: usize,
}

impl LineCut {
    /// Whether anything of the line is left out.
    pub fn is_cut(&self) -> bool {
        self.start > 0 || self.end < self.total
    }
}

/// The part of `line` to draw at most `max` characters of: from a little before where it
/// first differs from its counterpart (`differs_at`, a byte offset), so the change itself
/// is always in view.
pub fn line_cut(line: &str, differs_at: Option<usize>, max: usize) -> LineCut {
    let total = line.chars().count();
    if total <= max {
        return LineCut {
            start: 0,
            end: total,
            total,
        };
    }
    let at = differs_at
        .filter(|d| *d <= line.len() && line.is_char_boundary(*d))
        .map_or(0, |d| line[..d].chars().count());
    let start = at.saturating_sub(LEAD_CHARS).min(total - max);
    LineCut {
        start,
        end: start + max,
        total,
    }
}

/// A diff line's text as drawn: the part `cut` says, with "…" where text is left out, and
/// its hidden characters as markers. Joiners are kept inside emoji unless the line differs
/// from its counterpart right at one (then the invisible difference is the change).
pub fn diff_line_text(line: &str, differs_at: Option<usize>, cut: LineCut) -> Revealed {
    let at_joiner = differs_at
        .and_then(|d| line.get(d..))
        .and_then(|rest| rest.chars().next())
        .is_some_and(is_text_joiner);
    let part: String = line
        .chars()
        .skip(cut.start)
        .take(cut.end - cut.start)
        .collect();
    let mut r = reveal_hidden(&part, !at_joiner);
    if cut.start > 0 {
        let shift = '…'.len_utf8();
        r.text.insert(0, '…');
        for m in &mut r.marks {
            *m = m.start + shift..m.end + shift;
        }
    }
    if cut.end < cut.total {
        r.text.push('…');
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_is_cut_around_its_difference() {
        let old = format!("{}A{}", "x".repeat(1000), "y".repeat(1000));
        let new = format!("{}B{}", "x".repeat(1000), "y".repeat(1000));
        let at = doc_markdown::diff::first_difference(&old, &new);
        let cut = line_cut(&new, at, MAX_LINE_CHARS);
        assert!(cut.is_cut());
        assert!(cut.start <= 1000 && 1000 < cut.end, "{cut:?}");
        let shown = diff_line_text(&new, at, cut).text;
        assert!(shown.starts_with('…') && shown.ends_with('…'));
        assert!(shown.contains("xB"));
        // A short line is whole.
        let short = line_cut("abc", None, MAX_LINE_CHARS);
        assert!(!short.is_cut());
        // Near the end, the window ends at the line's end.
        let tail = format!("{}Z", "q".repeat(2000));
        let cut = line_cut(&tail, Some(2000), MAX_LINE_CHARS);
        assert_eq!(cut.end, cut.total);
    }

    #[test]
    fn markers_already_in_text_are_found() {
        let r = markers_in("Edit ⟨U+202E⟩x⟨U+200B⟩ ⟨U+ broken");
        assert_eq!(r.marks.len(), 2);
        assert_eq!(&r.text[r.marks[1].clone()], "⟨U+200B⟩");
    }

    #[test]
    fn an_invisible_difference_is_shown_even_inside_emoji() {
        let old = "👨👩";
        let new = "👨\u{200d}👩";
        let at = doc_markdown::diff::first_difference(old, new);
        let cut = line_cut(new, at, MAX_LINE_CHARS);
        let r = diff_line_text(new, at, cut);
        assert_eq!(r.text, "👨⟨U+200D⟩👩");
        assert_eq!(r.marks.len(), 1);
        // Where the line differs elsewhere, the emoji is drawn whole.
        let line = "👨\u{200d}👩 hi";
        let r = diff_line_text(line, Some(12), line_cut(line, Some(12), 400));
        assert_eq!(r.text, "👨\u{200d}👩 hi");
        // Markers keep their place after a leading "…".
        let long = format!("{}\u{202e}{}", "a".repeat(500), "b".repeat(500));
        let cut = line_cut(&long, Some(500), MAX_LINE_CHARS);
        let r = diff_line_text(&long, Some(500), cut);
        assert_eq!(&r.text[r.marks[0].clone()], "⟨U+202E⟩");
    }
}
