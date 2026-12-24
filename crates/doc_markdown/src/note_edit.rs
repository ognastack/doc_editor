//! Small, exact edits to a note's text, for callers that aren't a person at the keyboard (the
//! editor API): append (optionally inside a section), replace one exact passage, and write or
//! retarget `[[wikilinks]]`. Pure text in, text out.

use std::fmt;

use crate::bridge::{ParsedWikilink, parse_wikilinks};
use crate::fence::{FenceLine, FenceTracker};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// No heading with this text (outside code blocks).
    HeadingNotFound(String),
    /// The text to replace isn't in the note.
    TextNotFound,
    /// The text to replace is in the note this many times; give more of it.
    TextNotUnique(usize),
    /// The text to replace is empty.
    EmptyText,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::HeadingNotFound(h) => write!(f, "no heading \"{h}\" in the note"),
            EditError::TextNotFound => write!(f, "the text to replace is not in the note"),
            EditError::TextNotUnique(n) => write!(
                f,
                "the text to replace is in the note {n} times; include more of it"
            ),
            EditError::EmptyText => write!(f, "the text to replace is empty"),
        }
    }
}

impl std::error::Error for EditError {}

/// A Markdown heading's level and text, if `line` is one (`## Sources` → `(2, "Sources")`).
fn heading_of(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    // A closing run of `#` is not part of the text.
    let text = rest.trim().trim_end_matches('#').trim_end();
    Some((level, text))
}

/// Append `text` as lines to the note: at the end, or at the end of the section under the
/// heading `under` (matched without its `#`s, ignoring case), before the next heading of the
/// same or a higher level.
pub fn append_to_note(content: &str, text: &str, under: Option<&str>) -> Result<String, EditError> {
    let mut block = text.trim_end_matches(['\n', '\r']).to_owned();
    block.push('\n');

    let Some(under) = under else {
        let mut out = content.to_owned();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&block);
        return Ok(out);
    };
    let wanted = under.trim().trim_start_matches('#').trim();

    // Lines with their byte offsets, so the insertion point is exact.
    let mut lines = Vec::new();
    let mut offset = 0;
    for raw in content.split_inclusive('\n') {
        lines.push((offset, raw));
        offset += raw.len();
    }

    let mut fences = FenceTracker::new();
    let mut section: Option<(usize, usize)> = None; // (heading level, index of heading line)
    let mut end = lines.len();
    for (i, (_, raw)) in lines.iter().enumerate() {
        let line = raw.trim_end_matches(['\r', '\n']);
        if fences.classify(line) != FenceLine::Outside {
            continue;
        }
        let Some((level, text)) = heading_of(line) else {
            continue;
        };
        match section {
            None if text.eq_ignore_ascii_case(wanted) => section = Some((level, i)),
            Some((open, _)) if level <= open => {
                end = i;
                break;
            }
            _ => {}
        }
    }
    let Some((_, heading)) = section else {
        return Err(EditError::HeadingNotFound(wanted.to_owned()));
    };

    // After the section's last line with text (blank lines before the next heading stay).
    let mut last = heading;
    for (i, (_, raw)) in lines.iter().enumerate().take(end).skip(heading + 1) {
        if !raw.trim().is_empty() {
            last = i;
        }
    }
    let (start, raw) = lines[last];
    let at = start + raw.len();
    let mut out = String::with_capacity(content.len() + block.len() + 1);
    out.push_str(&content[..at]);
    if !raw.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&block);
    out.push_str(&content[at..]);
    Ok(out)
}

/// Replace the one place `old` appears in `content` with `new`.
pub fn replace_exactly_once(content: &str, old: &str, new: &str) -> Result<String, EditError> {
    if old.is_empty() {
        return Err(EditError::EmptyText);
    }
    match content.matches(old).count() {
        0 => Err(EditError::TextNotFound),
        1 => Ok(content.replacen(old, new, 1)),
        n => Err(EditError::TextNotUnique(n)),
    }
}

/// Characters a wikilink's target can't hold.
const NOT_IN_TARGET: [char; 5] = ['[', ']', '|', '#', '^'];

/// `[[target#heading|alias]]`, or `None` when `target` has a character a wikilink can't hold.
/// The heading and alias lose the characters that would end the link early.
pub fn wikilink_text(target: &str, heading: Option<&str>, alias: Option<&str>) -> Option<String> {
    let target = target.trim();
    if target.is_empty() || target.contains(NOT_IN_TARGET) || target.contains(['\n', '\r']) {
        return None;
    }
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| !matches!(c, '[' | ']' | '|' | '\n' | '\r'))
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let mut out = format!("[[{target}");
    if let Some(h) = heading
        .map(|h| clean(h).replace('#', ""))
        .filter(|h| !h.is_empty())
    {
        out.push('#');
        out.push_str(&h);
    }
    if let Some(a) = alias.map(clean).filter(|a| !a.is_empty()) {
        out.push('|');
        out.push_str(&a);
    }
    out.push_str("]]");
    Some(out)
}

/// Rewrite the target of each `[[link]]` (and `![[embed]]`) for which `new_target` returns
/// one, keeping its heading, alias and `!`. Returns the text and how many links changed.
pub fn retarget_wikilinks(
    content: &str,
    mut new_target: impl FnMut(&ParsedWikilink) -> Option<String>,
) -> (String, usize) {
    let mut out = String::with_capacity(content.len());
    let mut last = 0;
    let mut changed = 0;
    for link in parse_wikilinks(content) {
        let Some(target) = new_target(&link) else {
            continue;
        };
        let Some(text) = wikilink_text(&target, link.heading.as_deref(), link.alias.as_deref())
        else {
            continue;
        };
        out.push_str(&content[last..link.byte_range.start]);
        if link.is_embed {
            out.push('!');
        }
        out.push_str(&text);
        last = link.byte_range.end;
        changed += 1;
    }
    out.push_str(&content[last..]);
    (out, changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_at_the_end() {
        assert_eq!(append_to_note("", "- a", None).unwrap(), "- a\n");
        assert_eq!(append_to_note("x", "- a\n", None).unwrap(), "x\n- a\n");
        assert_eq!(append_to_note("x\n", "- a", None).unwrap(), "x\n- a\n");
    }

    #[test]
    fn appends_at_the_end_of_a_section() {
        let note = "# Title\n\n## Sources\n- one\n\n## Notes\ntext\n";
        assert_eq!(
            append_to_note(note, "- two", Some("## sources")).unwrap(),
            "# Title\n\n## Sources\n- one\n- two\n\n## Notes\ntext\n"
        );
        // A deeper heading belongs to the section; the next one at the same level ends it.
        let note = "## A\nx\n### A.1\ny\n## B\n";
        assert_eq!(
            append_to_note(note, "z", Some("A")).unwrap(),
            "## A\nx\n### A.1\ny\nz\n## B\n"
        );
        // An empty last section, with no newline at the end.
        assert_eq!(
            append_to_note("## Log", "- 1", Some("Log")).unwrap(),
            "## Log\n- 1\n"
        );
        // Headings in code blocks don't count.
        let note = "```\n## Fake\n```\n## Real\n";
        assert_eq!(
            append_to_note(note, "x", Some("Fake")),
            Err(EditError::HeadingNotFound("Fake".into()))
        );
        assert_eq!(
            append_to_note(note, "x", Some("Real")).unwrap(),
            "```\n## Fake\n```\n## Real\nx\n"
        );
    }

    #[test]
    fn replaces_exactly_one_passage() {
        assert_eq!(replace_exactly_once("a b c", "b", "B").unwrap(), "a B c");
        assert_eq!(
            replace_exactly_once("a a", "a", "b"),
            Err(EditError::TextNotUnique(2))
        );
        assert_eq!(
            replace_exactly_once("a", "z", "b"),
            Err(EditError::TextNotFound)
        );
        assert_eq!(
            replace_exactly_once("a", "", "b"),
            Err(EditError::EmptyText)
        );
    }

    #[test]
    fn writes_links_that_parse_back() {
        assert_eq!(
            wikilink_text(
                "Design/Renderer",
                Some("GPU | path"),
                Some("the [renderer]")
            ),
            Some("[[Design/Renderer#GPU  path|the renderer]]".into())
        );
        assert_eq!(wikilink_text("A|B", None, None), None);
        let text = wikilink_text("Notes", Some("#Top"), Some(" ")).unwrap();
        assert_eq!(text, "[[Notes#Top]]");
        let parsed = &parse_wikilinks(&text)[0];
        assert_eq!(parsed.target, "Notes");
        assert_eq!(parsed.heading.as_deref(), Some("Top"));
    }

    #[test]
    fn retargets_links_keeping_heading_alias_and_embeds() {
        let note =
            "See [[Old]], [[old#Part|that part]] and ![[Old]]; `[[Old]]` is code; [[Other]].";
        let (out, n) = retarget_wikilinks(note, |l| {
            l.target
                .eq_ignore_ascii_case("old")
                .then(|| "Archive/New".to_owned())
        });
        assert_eq!(n, 3);
        assert_eq!(
            out,
            "See [[Archive/New]], [[Archive/New#Part|that part]] and ![[Archive/New]]; `[[Old]]` is code; [[Other]]."
        );
    }
}
