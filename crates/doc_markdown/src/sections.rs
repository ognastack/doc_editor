//! A note's headings and the sections under them, by Markdown's rules: ATX (`## Title`) and
//! setext (`Title` over `===` or `---`) headings outside front matter and fenced code, each
//! section running to the next heading of the same or a higher level. The editor API's
//! "append under a heading" and embeds of a heading's section (`![[Note#Heading]]`) both
//! read sections from here, so they always agree.

use std::fmt;
use std::ops::Range;

use crate::bridge::slugify_heading;
use crate::fence::{FenceLine, FenceTracker};
use crate::metadata::frontmatter_end_offset;

/// A Markdown heading's level and text, if `line` is one (`## Sources` → `(2, "Sources")`).
pub(crate) fn heading_of(line: &str) -> Option<(usize, &str)> {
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
pub(crate) fn setext_level(line: &str) -> Option<usize> {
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
pub(crate) fn setext_text(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty()
        && line.len() - line.trim_start_matches(' ').len() <= 3
        && !t.starts_with(['#', '>', '-', '*', '+', '|', '<', '`', '~'])
        && !t.split_once(['.', ')']).is_some_and(|(n, rest)| {
            !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && rest.starts_with(' ')
        })
}

/// One heading of a note and the section it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingSpan {
    /// 1 to 6.
    pub level: usize,
    /// Its text, without the `#`s or the underline.
    pub text: String,
    /// The heading's first line, from 1.
    pub line: usize,
    /// The section's bytes: from the heading's first line to the next heading of the same
    /// or a higher level (or the end of the note).
    pub range: Range<usize>,
    /// Where the text under the heading starts (after its underline for a setext heading).
    pub body_start: usize,
}

/// Every heading of `source` with its section, in order.
pub fn heading_spans(source: &str) -> Vec<HeadingSpan> {
    // Lines with their byte offsets, so the sections are exact.
    let mut lines = Vec::new();
    let mut offset = 0;
    for raw in source.split_inclusive('\n') {
        lines.push((offset, raw));
        offset += raw.len();
    }
    // Front matter is not part of the text: `# comment` lines there aren't headings.
    let body = frontmatter_end_offset(source);
    let line_of = |raw: &str| raw.trim_end_matches(['\r', '\n']).to_owned();
    let mut fences = FenceTracker::new();
    let mut out: Vec<HeadingSpan> = Vec::new();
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
        // This heading ends every open section at its level or deeper.
        for open in out.iter_mut().rev() {
            if open.range.end == usize::MAX && open.level >= level {
                open.range.end = start;
            }
        }
        if last > i {
            // The underline is not a fence line, but keep the tracker in step.
            fences.classify(&line_of(lines[last].1));
        }
        let (last_start, last_raw) = lines[last];
        out.push(HeadingSpan {
            level,
            text,
            line: i + 1,
            range: start..usize::MAX,
            body_start: last_start + last_raw.len(),
        });
        i = last + 1;
    }
    for span in &mut out {
        if span.range.end == usize::MAX {
            span.range.end = source.len();
        }
    }
    out
}

/// Why a heading path names no section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubpathError {
    /// No heading with this text (inside the sections named before it, for `A#B`).
    HeadingNotFound(String),
}

impl fmt::Display for SubpathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SubpathError::HeadingNotFound(h) => write!(f, "no heading \"{h}\" in the note"),
        }
    }
}

impl std::error::Error for SubpathError {}

/// A heading's text as links write it: the characters a link can't hold (`# | ^ : % [ ] \`)
/// as spaces, runs of white space as one, lowercase.
pub fn normalize_heading(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|c| match c {
            '#' | '|' | '^' | ':' | '%' | '[' | ']' | '\\' => ' ',
            c => c,
        })
        .collect();
    spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The first of `spans` whose heading is `query`: the same text in any case, else the same
/// once both are normalised ([`normalize_heading`]), else the same slug.
pub fn find_heading<'a>(spans: &'a [HeadingSpan], query: &str) -> Option<&'a HeadingSpan> {
    let query = query.trim().trim_start_matches('#').trim();
    if query.is_empty() {
        return None;
    }
    if let Some(h) = spans.iter().find(|h| h.text.eq_ignore_ascii_case(query)) {
        return Some(h);
    }
    let norm = normalize_heading(query);
    if let Some(h) = spans
        .iter()
        .find(|h| !norm.is_empty() && normalize_heading(&h.text) == norm)
    {
        return Some(h);
    }
    let slug = slugify_heading(query);
    spans
        .iter()
        .find(|h| !slug.is_empty() && slugify_heading(&h.text) == slug)
}

/// The bytes of the section a heading path names: `["Q3"]` is the section under heading
/// "Q3", `["Pricing", "Q3"]` the "Q3" inside "Pricing"'s section. The first heading that
/// matches wins ([`find_heading`]). The range starts at the heading's line.
pub fn section_range(source: &str, path: &[String]) -> Result<Range<usize>, SubpathError> {
    let spans = heading_spans(source);
    let mut within: Option<&HeadingSpan> = None;
    for part in path {
        let candidates: Vec<HeadingSpan> = spans
            .iter()
            .filter(|h| match within {
                None => true,
                Some(w) => h.range.start > w.range.start && h.range.start < w.range.end,
            })
            .cloned()
            .collect();
        let found = find_heading(&candidates, part)
            .and_then(|f| spans.iter().find(|h| h.range.start == f.range.start))
            .ok_or_else(|| SubpathError::HeadingNotFound(part.trim().to_owned()))?;
        within = Some(found);
    }
    within
        .map(|h| h.range.clone())
        .ok_or_else(|| SubpathError::HeadingNotFound(String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn sections_run_to_the_next_heading_at_their_level() {
        let src = "# T\nintro\n## A\nx\n### A.1\ny\n## B\nz\n";
        let spans = heading_spans(src);
        let texts: Vec<_> = spans.iter().map(|h| (h.level, h.text.as_str())).collect();
        assert_eq!(texts, [(1, "T"), (2, "A"), (3, "A.1"), (2, "B")]);
        assert_eq!(&src[spans[1].range.clone()], "## A\nx\n### A.1\ny\n");
        assert_eq!(&src[spans[2].range.clone()], "### A.1\ny\n");
        assert_eq!(&src[spans[3].range.clone()], "## B\nz\n");
        assert_eq!(&src[spans[0].range.clone()], src);
        assert_eq!(spans[1].line, 3);
        assert_eq!(
            &src[spans[1].body_start..spans[1].range.end],
            "x\n### A.1\ny\n"
        );
    }

    #[test]
    fn setext_front_matter_and_code_follow_markdown() {
        let src = "---\n# not\n---\nTitle\n=====\n```\n## fake\n```\nSub\n---\nbody\n";
        let spans = heading_spans(src);
        let texts: Vec<_> = spans.iter().map(|h| (h.level, h.text.as_str())).collect();
        assert_eq!(texts, [(1, "Title"), (2, "Sub")]);
        assert_eq!(&src[spans[1].range.clone()], "Sub\n---\nbody\n");
        assert_eq!(&src[spans[1].body_start..spans[1].range.end], "body\n");
    }

    #[test]
    fn heading_paths_find_sections() {
        let src = "# Pricing\n## Q3\nold\n# Plans\n## Q3\nnew\n### Notes: draft\nn\n";
        let r = section_range(src, &path(&["Q3"])).unwrap();
        assert_eq!(&src[r], "## Q3\nold\n", "the first one wins");
        let r = section_range(src, &path(&["Plans", "q3"])).unwrap();
        assert_eq!(&src[r], "## Q3\nnew\n### Notes: draft\nn\n");
        // Links can't hold `:`, so they write it as a space; the slug works too.
        let r = section_range(src, &path(&["Notes  draft"])).unwrap();
        assert_eq!(&src[r], "### Notes: draft\nn\n");
        let r = section_range(src, &path(&["notes-draft"])).unwrap();
        assert_eq!(&src[r], "### Notes: draft\nn\n");
        assert_eq!(
            section_range(src, &path(&["Pricing", "Notes draft"])),
            Err(SubpathError::HeadingNotFound("Notes draft".into()))
        );
        assert_eq!(
            section_range(src, &path(&["Nope"])),
            Err(SubpathError::HeadingNotFound("Nope".into()))
        );
    }

    #[test]
    fn crlf_sections_keep_their_line_ends() {
        let src = "## A\r\nx\r\n## B\r\ny";
        let r = section_range(src, &path(&["A"])).unwrap();
        assert_eq!(&src[r], "## A\r\nx\r\n");
        let r = section_range(src, &path(&["B"])).unwrap();
        assert_eq!(&src[r], "## B\r\ny");
    }
}
