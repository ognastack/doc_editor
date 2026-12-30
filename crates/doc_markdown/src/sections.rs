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
    // An embed on a line of its own is a card, and `---` under it a rule.
    let embed = t.starts_with("![[") && t.ends_with("]]") && !t[3..].contains("[[");
    !t.is_empty()
        && !embed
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
    // The sections still open, by index into `out`: their levels rise from bottom to top.
    let mut open: Vec<usize> = Vec::new();
    // The first line of the paragraph line `i` is in, if it is in one: a setext heading's
    // text is the whole paragraph over its underline.
    let mut para: Option<usize> = None;
    let mut i = 0;
    while i < lines.len() {
        let (_, raw) = lines[i];
        let line = line_of(raw);
        if lines[i].0 < body || fences.classify(&line) != FenceLine::Outside {
            para = None;
            i += 1;
            continue;
        }
        let setext = lines
            .get(i + 1)
            .filter(|_| setext_text(&line))
            .and_then(|(_, next)| setext_level(&line_of(next)));
        let (first, level, text, last) = match (heading_of(&line), setext) {
            (Some((level, text)), _) => (i, level, text.to_owned(), i),
            (None, Some(level)) => {
                let first = para.unwrap_or(i);
                let text = lines[first..=i]
                    .iter()
                    .map(|(_, raw)| line_of(raw).trim().to_owned())
                    .collect::<Vec<_>>()
                    .join(" ");
                (first, level, text, i + 1)
            }
            (None, None) => {
                para = match para {
                    _ if !setext_text(&line) => None,
                    Some(p) => Some(p),
                    None => Some(i),
                };
                i += 1;
                continue;
            }
        };
        para = None;
        let start = lines[first].0;
        // This heading ends every open section at its level or deeper.
        while let Some(&top) = open.last() {
            if out[top].level < level {
                break;
            }
            out[top].range.end = start;
            open.pop();
        }
        if last > i {
            // The underline is not a fence line, but keep the tracker in step.
            fences.classify(&line_of(lines[last].1));
        }
        let (last_start, last_raw) = lines[last];
        out.push(HeadingSpan {
            level,
            text,
            line: first + 1,
            range: start..usize::MAX,
            body_start: last_start + last_raw.len(),
        });
        open.push(out.len() - 1);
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
    matching_headings(spans, query).into_iter().next()
}

/// Every one of `spans` whose heading is `query`, by the first of [`find_heading`]'s rules
/// that matches any.
fn matching_headings<'a>(spans: &'a [HeadingSpan], query: &str) -> Vec<&'a HeadingSpan> {
    let query = query.trim().trim_start_matches('#').trim();
    if query.is_empty() {
        return Vec::new();
    }
    let exact: Vec<_> = spans
        .iter()
        .filter(|h| h.text.eq_ignore_ascii_case(query))
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let norm = normalize_heading(query);
    let normalised: Vec<_> = spans
        .iter()
        .filter(|h| !norm.is_empty() && normalize_heading(&h.text) == norm)
        .collect();
    if !normalised.is_empty() {
        return normalised;
    }
    let slug = slugify_heading(query);
    spans
        .iter()
        .filter(|h| !slug.is_empty() && slugify_heading(&h.text) == slug)
        .collect()
}

/// The bytes of the section a heading path names: `["Q3"]` is the section under heading
/// "Q3", `["Pricing", "Q3"]` the "Q3" inside "Pricing"'s section (any "Pricing" that has
/// one, when two share the name). A path is first tried as one heading with `#` in it
/// (`C# tips`). The first heading that matches wins ([`find_heading`]). The range starts at
/// the heading's line.
pub fn section_range(source: &str, path: &[String]) -> Result<Range<usize>, SubpathError> {
    let spans = heading_spans(source);
    if path.len() > 1
        && let Some(h) = find_heading(&spans, &path.join("#"))
    {
        return Ok(h.range.clone());
    }
    if path.is_empty() {
        return Err(SubpathError::HeadingNotFound(String::new()));
    }
    if let Some(h) = find_path(&spans, None, path) {
        return Ok(h.range.clone());
    }
    // Say which heading is missing: the first part no heading inside the ones before has.
    let mut within: Option<Range<usize>> = None;
    for part in path {
        let inside = inside_of(&spans, within.as_ref());
        match find_heading(&inside, part) {
            Some(h) => within = Some(h.range.clone()),
            None => return Err(SubpathError::HeadingNotFound(part.trim().to_owned())),
        }
    }
    Err(SubpathError::HeadingNotFound(
        path.last().map(|p| p.trim().to_owned()).unwrap_or_default(),
    ))
}

/// How a link names heading `i` of `spans` (after `Note#`): its text, the characters a link
/// can't hold as spaces; with the headings it is under (`Pricing#Q3`) when another heading
/// has the same text, so the link finds this one.
pub fn heading_link(spans: &[HeadingSpan], i: usize) -> String {
    let safe = |t: &str| {
        t.replace(['[', ']', '|', '#', '^'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let Some(h) = spans.get(i) else {
        return String::new();
    };
    let norm = normalize_heading(&h.text);
    let repeated = spans
        .iter()
        .enumerate()
        .any(|(j, o)| j != i && normalize_heading(&o.text) == norm);
    if !repeated {
        return safe(&h.text);
    }
    // The headings it is under, nearest last.
    let mut path = vec![safe(&h.text)];
    let mut level = h.level;
    for o in spans[..i].iter().rev() {
        if o.level < level && o.range.end >= h.range.end {
            path.push(safe(&o.text));
            level = o.level;
        }
    }
    path.reverse();
    path.join("#")
}

/// The headings of `spans` inside the section `within` (all of them for `None`).
fn inside_of(spans: &[HeadingSpan], within: Option<&Range<usize>>) -> Vec<HeadingSpan> {
    spans
        .iter()
        .filter(|h| within.is_none_or(|w| h.range.start > w.start && h.range.start < w.end))
        .cloned()
        .collect()
}

/// The heading `path` names inside `within`, trying every heading the first part matches.
fn find_path<'a>(
    spans: &'a [HeadingSpan],
    within: Option<&Range<usize>>,
    path: &[String],
) -> Option<&'a HeadingSpan> {
    let (first, rest) = path.split_first()?;
    let inside = inside_of(spans, within);
    for m in matching_headings(&inside, first) {
        let found = spans.iter().find(|h| h.range.start == m.range.start)?;
        if rest.is_empty() {
            return Some(found);
        }
        if let Some(h) = find_path(spans, Some(&found.range), rest) {
            return Some(h);
        }
    }
    None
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

    /// A setext heading's text is the whole paragraph over its underline, and its section
    /// starts at the paragraph's first line.
    #[test]
    fn a_setext_heading_starts_at_its_paragraphs_first_line() {
        let src = "intro\n\na\nb\n---\nbody\n";
        let spans = heading_spans(src);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "a b");
        assert_eq!(spans[0].line, 3);
        assert_eq!(&src[spans[0].range.clone()], "a\nb\n---\nbody\n");
        assert_eq!(&src[spans[0].body_start..spans[0].range.end], "body\n");
        // A list item isn't part of the paragraph.
        let src = "- item\nTitle\n=====\n";
        let spans = heading_spans(src);
        assert_eq!(&src[spans[0].range.clone()], "Title\n=====\n");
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

    #[test]
    fn many_headings_take_one_pass() {
        let src = "#\n".repeat(40_000);
        let t = std::time::Instant::now();
        assert_eq!(heading_spans(&src).len(), 40_000);
        let src = "# A\n## B\n### C\n".repeat(10_000);
        assert_eq!(heading_spans(&src).len(), 30_000);
        // A quadratic scan of 70k headings takes minutes; one pass, milliseconds.
        assert!(
            t.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            t.elapsed()
        );
    }

    #[test]
    fn a_heading_with_a_hash_and_paths_through_repeated_headings() {
        let src = "# Top\n\n## C# tips\nbody\n";
        let range = section_range(src, &path(&["C", " tips"])).unwrap();
        assert_eq!(&src[range], "## C# tips\nbody\n");
        // The second "A" has the "Y".
        let src = "# A\n## X\n1\n# A\n## Y\n2\n";
        let range = section_range(src, &path(&["A", "Y"])).unwrap();
        assert_eq!(&src[range], "## Y\n2\n");
        assert_eq!(
            section_range(src, &path(&["A", "Z"])),
            Err(SubpathError::HeadingNotFound("Z".into()))
        );
    }

    #[test]
    fn an_embed_over_a_rule_is_no_heading() {
        assert!(heading_spans("![[X]]\n---\nafter\n").is_empty());
        assert_eq!(heading_spans("Plain\n---\n").len(), 1);
    }

    #[test]
    fn links_to_a_repeated_heading_name_the_headings_above_it() {
        let src = "# 2025\n## Q3\nold\n# 2026\n## Q3\nnew\n## Q4 [draft]\n";
        let spans = heading_spans(src);
        let links: Vec<String> = (0..spans.len()).map(|i| heading_link(&spans, i)).collect();
        assert_eq!(links, ["2025", "2025#Q3", "2026", "2026#Q3", "Q4 draft"]);
        let path: Vec<String> = links[3].split('#').map(str::to_owned).collect();
        assert_eq!(&src[section_range(src, &path).unwrap()], "## Q3\nnew\n");
    }
}
