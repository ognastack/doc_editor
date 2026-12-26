//! Small, exact edits to a note's text, for callers that aren't a person at the keyboard (the
//! editor API): append (optionally inside a section), replace one exact passage, and write or
//! retarget `[[wikilinks]]`. Pure text in, text out.

use std::fmt;

use crate::bridge::{ParsedWikilink, parse_wikilinks};
use crate::fence::{FenceLine, FenceTracker};
use crate::metadata::frontmatter_end_offset;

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
    // A closing run of `#` after a space is not part of the text (`## C#` keeps its `#`).
    let text = rest.trim();
    let open = text.trim_end_matches('#');
    let text = if open.is_empty() {
        ""
    } else if open.ends_with([' ', '\t']) {
        open.trim_end()
    } else {
        text
    };
    Some((level, text))
}

/// The level a setext underline (`===` or `---`) gives the line above it.
fn setext_level(line: &str) -> Option<usize> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let t = trimmed.trim_end();
    if !t.is_empty() && t.bytes().all(|b| b == b'=') {
        Some(1)
    } else if !t.is_empty() && t.bytes().all(|b| b == b'-') {
        Some(2)
    } else {
        None
    }
}

/// Whether `line` could be the text of a setext heading (a plain paragraph line).
fn setext_text(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty()
        && line.len() - line.trim_start_matches(' ').len() <= 3
        && !t.starts_with(['#', '>', '-', '*', '+', '|', '<', '`', '~'])
        && !t.split_once(['.', ')']).is_some_and(|(n, rest)| {
            !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && rest.starts_with(' ')
        })
}

/// Append `text` as lines to the note: at the end, or at the end of the section under the
/// heading `under` (matched without its `#`s, ignoring case), before the next heading of the
/// same or a higher level.
pub fn append_to_note(content: &str, text: &str, under: Option<&str>) -> Result<String, EditError> {
    // Lines end as the note's do.
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut block = text
        .trim_end_matches(['\n', '\r'])
        .replace("\r\n", "\n")
        .replace('\n', eol);
    block.push_str(eol);

    let Some(under) = under else {
        let mut out = content.to_owned();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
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

    // Front matter is not part of the text: `# comment` lines there aren't headings.
    let body = frontmatter_end_offset(content);
    let line_of = |raw: &str| raw.trim_end_matches(['\r', '\n']).to_owned();
    let mut fences = FenceTracker::new();
    // (heading level, index of the heading's last line: its underline for setext headings)
    let mut section: Option<(usize, usize)> = None;
    let mut end = lines.len();
    let mut i = 0;
    while i < lines.len() {
        let (start, raw) = lines[i];
        let line = line_of(raw);
        if start < body || fences.classify(&line) != FenceLine::Outside {
            i += 1;
            continue;
        }
        let setext = lines
            .get(i + 1)
            .filter(|_| setext_text(&line))
            .and_then(|(_, next)| setext_level(&line_of(next)));
        let (level, text, last) = match (heading_of(&line), setext) {
            (Some((level, text)), _) => (level, text.to_owned(), i),
            (None, Some(level)) => (level, line.trim().to_owned(), i + 1),
            (None, None) => {
                i += 1;
                continue;
            }
        };
        match section {
            None if text.eq_ignore_ascii_case(wanted) => section = Some((level, last)),
            Some((open, _)) if level <= open => {
                end = i;
                break;
            }
            _ => {}
        }
        if last > i {
            // The underline is not a fence line, but keep the tracker in step.
            fences.classify(&line_of(lines[last].1));
        }
        i = last + 1;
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
        out.push_str(eol);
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
    // Count every place it starts, overlaps included (`aa` is twice in `aaa`).
    let starts = content
        .char_indices()
        .filter(|&(i, _)| content[i..].starts_with(old))
        .count();
    match starts {
        0 => Err(EditError::TextNotFound),
        1 => Ok(content.replacen(old, new, 1)),
        n => Err(EditError::TextNotUnique(n)),
    }
}

/// Characters a wikilink's target can't hold.
const NOT_IN_TARGET: [char; 5] = ['[', ']', '|', '#', '^'];

/// `[[target#heading|alias]]`, or `None` when `target` has a character a wikilink can't hold.
/// The heading and alias lose the characters that would end the link early (and the heading
/// its leading `#`s).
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
        .map(|h| clean(h).trim_start_matches('#').trim().to_owned())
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
/// one. Only the target's text changes: the heading, alias (an escaped `\|` in a table too)
/// and `!` stay exactly as written. Returns the text and how many links changed.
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
        let target = target.trim();
        if target.is_empty() || target.contains(NOT_IN_TARGET) || target.contains(['\n', '\r']) {
            continue;
        }
        let Some(span) = content.get(link.byte_range.clone()) else {
            continue;
        };
        let Some(open) = span.find("[[").map(|i| i + 2) else {
            continue;
        };
        let inner = &span[open..];
        // The target ends at a heading, alias, size or the close; a backslash ends it only
        // as a table's escaped pipe (`\|`).
        let cut = inner
            .char_indices()
            .find(|&(i, c)| {
                matches!(c, '#' | '|' | ']' | '^') || (c == '\\' && inner[i + 1..].starts_with('|'))
            })
            .map_or(inner.len(), |(i, _)| i);
        out.push_str(&content[last..link.byte_range.start]);
        out.push_str(&span[..open]);
        out.push_str(target);
        out.push_str(&inner[cut..]);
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
    fn sections_follow_markdown_rules() {
        // A closing `#` run needs a space before it.
        assert_eq!(
            append_to_note("## C#\nx\n## D ##\n", "y", Some("C#")).unwrap(),
            "## C#\nx\ny\n## D ##\n"
        );
        assert!(append_to_note("## D ##\n", "y", Some("D")).is_ok());
        // `# comment` in front matter is not a heading.
        assert_eq!(
            append_to_note("---\n# Log\ntags: a\n---\n# Log\nreal\n", "y", Some("Log")).unwrap(),
            "---\n# Log\ntags: a\n---\n# Log\nreal\ny\n"
        );
        // Setext headings open and close sections.
        assert_eq!(
            append_to_note(
                "Sources\n-------\n- a\n\nNext\n====\nb\n",
                "- c",
                Some("Sources")
            )
            .unwrap(),
            "Sources\n-------\n- a\n- c\n\nNext\n====\nb\n"
        );
        assert_eq!(
            append_to_note("Empty\n===\n", "x", Some("Empty")).unwrap(),
            "Empty\n===\nx\n"
        );
        // A list item followed by `---` is not a heading.
        assert!(append_to_note("- item\n---\n", "x", Some("- item")).is_err());
        // CRLF notes stay CRLF.
        assert_eq!(
            append_to_note("## A\r\nx", "y\nz", Some("A")).unwrap(),
            "## A\r\nx\r\ny\r\nz\r\n"
        );
        assert_eq!(
            append_to_note("a\r\nb", "c", None).unwrap(),
            "a\r\nb\r\nc\r\n"
        );
    }

    #[test]
    fn replaces_exactly_one_passage() {
        assert_eq!(
            replace_exactly_once("aaa", "aa", "X"),
            Err(EditError::TextNotUnique(2))
        );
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
        // Nested headings, a table's escaped pipe and sizes are kept as written.
        let note = "[[Old#A#B]] | [[Old\\|alias]] | ![[Old|300]] | [[Old.md#H|al]]";
        let (out, n) = retarget_wikilinks(note, |_| Some("New".to_owned()));
        assert_eq!(n, 4);
        assert_eq!(
            out,
            "[[New#A#B]] | [[New\\|alias]] | ![[New|300]] | [[New#H|al]]"
        );
        assert_eq!(wikilink_text("N", Some("A#B"), None).unwrap(), "[[N#A#B]]");
    }

    #[test]
    fn table_escaped_pipes_and_backslashes_in_wikilink_targets() {
        let links = parse_wikilinks("| [[Old\\|Alias]] | x |");
        assert_eq!(links[0].target, "Old");
        assert_eq!(links[0].alias.as_deref(), Some("Alias"));
        let (out, n) = retarget_wikilinks("| [[Old\\|Alias]] |", |l| {
            (l.target == "Old").then(|| "New".to_owned())
        });
        assert_eq!((out.as_str(), n), ("| [[New\\|Alias]] |", 1));
        // A backslash inside the target is part of it.
        let (out, n) = retarget_wikilinks("[[Dir\\Old]]", |l| {
            (l.target == "Dir\\Old").then(|| "New".to_owned())
        });
        assert_eq!((out.as_str(), n), ("[[New]]", 1));
    }
}
