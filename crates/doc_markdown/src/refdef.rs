//! Link reference definitions (`[label]: destination "title"`, CommonMark §4.7): Markdown
//! draws none of their text, so a note's `[//]: # (a comment)` would be read by anything that
//! reads the file and seen by no one. The preview finds them, shows them as written, and
//! gives every piece of the note the definitions its references use.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::html_block::{BlockLine, BlockLines, closes_paragraph};

/// A run of link definitions on lines of their own: the whole lines (with their line breaks)
/// and the labels they define, normalised as [`normalize_label`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkDefinitions {
    pub range: Range<usize>,
    /// Each definition's label and its own lines, in order.
    pub defs: Vec<(String, Range<usize>)>,
}

/// A label as CommonMark matches it: case folded, runs of white space made one space.
pub fn normalize_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The runs of link definitions in `source` from byte `from` on (the end of the front
/// matter), at a line's first column, outside code, math and HTML. One indented in a list
/// item or inside a quote is not found (it stays in its piece of the note).
pub fn find_link_definitions(source: &str, from: usize) -> Vec<LinkDefinitions> {
    let Some(body) = source.get(from..) else {
        return Vec::new();
    };
    // Each line: its range, its text, and whether it is Markdown text.
    let mut lines = Vec::new();
    let mut block = BlockLines::new();
    let mut at = from;
    for raw in body.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let kind = block.classify(line);
        lines.push((at..at + raw.len(), line, kind));
        at += raw.len();
    }

    let text = |i: usize| -> Option<&str> {
        lines
            .get(i)
            .filter(|(_, l, k)| *k == BlockLine::Text && !l.trim().is_empty())
            .map(|(_, l, _)| *l)
    };
    let mut out: Vec<LinkDefinitions> = Vec::new();
    // Whether a definition may start here: not in the middle of a paragraph.
    let mut can_start = true;
    let mut i = 0usize;
    while i < lines.len() {
        let (range, line, kind) = (&lines[i].0, lines[i].1, lines[i].2);
        let parsed = (can_start && kind == BlockLine::Text)
            .then(|| parse_definition(line, text(i + 1), text(i + 2)))
            .flatten();
        if let Some((label, used)) = parsed {
            let end = lines[i + used - 1].0.end;
            let def = (normalize_label(label), range.start..end);
            match out.last_mut() {
                Some(run) if run.range.end == range.start => {
                    run.range.end = end;
                    run.defs.push(def);
                }
                _ => out.push(LinkDefinitions {
                    range: range.start..end,
                    defs: vec![def],
                }),
            }
            i += used;
            can_start = true;
            continue;
        }
        can_start = match kind {
            BlockLine::Text => line.trim().is_empty() || closes_paragraph(line),
            _ => true,
        };
        i += 1;
    }
    out
}

/// The definition `line` starts (its label, and how many lines it takes: its destination
/// or title may be on the next line), if it is one.
fn parse_definition<'a>(
    line: &'a str,
    next: Option<&str>,
    after_next: Option<&str>,
) -> Option<(&'a str, usize)> {
    let rest = line.strip_prefix('[')?;
    if rest.starts_with('^') {
        // A footnote's definition.
        return None;
    }
    let close = label_end(rest)?;
    let label = &rest[..close];
    if label.trim().is_empty() || label.len() > 999 {
        return None;
    }
    let after = rest[close + 1..].strip_prefix(':')?;
    let after = after.trim_start_matches([' ', '\t']);
    let mut used = 1usize;
    let (dest_line, title_next) = if after.is_empty() {
        // The destination on the next line.
        used += 1;
        (next?.trim_start_matches([' ', '\t']), after_next)
    } else {
        (after, next)
    };
    let tail = destination_end(dest_line)?;
    let tail_trimmed = tail.trim_start_matches([' ', '\t']);
    if tail_trimmed.is_empty() {
        // A title may follow on a line of its own.
        if title_next.is_some_and(|t| is_title(t.trim())) {
            used += 1;
        }
        return Some((label, used));
    }
    // A title on the same line needs white space before it, and nothing after it.
    (tail_trimmed.len() < tail.len() && is_title(tail_trimmed.trim_end())).then_some((label, used))
}

/// Where a label's `]` is in `s` (after its `[`): no unescaped bracket inside.
fn label_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'[' => return None,
            b']' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// What follows a link destination at the start of `s` (`<…>`, possibly empty, or a run of
/// characters with balanced parentheses), if `s` starts with one.
fn destination_end(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if b.first() == Some(&b'<') {
        let mut i = 1usize;
        while i < b.len() {
            match b[i] {
                b'\\' => i += 1,
                b'<' => return None,
                b'>' => return Some(&s[i + 1..]),
                _ => {}
            }
            i += 1;
        }
        return None;
    }
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' => break,
            c if c < 0x20 => return None,
            b'\\' => i += 1,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let i = i.min(b.len());
    (i > 0 && depth == 0).then(|| &s[i..])
}

/// Whether `t` is a whole link title: `"…"`, `'…'` or `(…)`, its closing mark unescaped.
fn is_title(t: &str) -> bool {
    let b = t.as_bytes();
    let (open, close) = match b.first() {
        Some(b'"') => (b'"', b'"'),
        Some(b'\'') => (b'\'', b'\''),
        Some(b'(') => (b'(', b')'),
        _ => return false,
    };
    if b.len() < 2 || b[b.len() - 1] != close {
        return false;
    }
    let mut i = 1usize;
    while i < b.len() - 1 {
        match b[i] {
            b'\\' => i += 1,
            c if c == close || (open == b'(' && c == b'(') => return false,
            _ => {}
        }
        i += 1;
    }
    // The closing mark itself not escaped.
    i == b.len() - 1
}

/// The labels `md` may refer to: the text in each pair of brackets on a line, normalised.
pub(crate) fn bracket_labels(md: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for line in md.lines() {
        let b = line.as_bytes();
        let mut i = 0usize;
        while i < b.len() {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == b'['
                && let Some(end) = label_end(&line[i + 1..])
            {
                out.insert(normalize_label(&line[i + 1..i + 1 + end]));
            }
            i += 1;
        }
    }
    out
}

/// The definitions (`label` → its lines' text) a note's pieces can use: the first of each
/// label, as CommonMark takes it.
pub(crate) fn definition_texts(source: &str, runs: &[LinkDefinitions]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for run in runs {
        for (label, range) in &run.defs {
            out.entry(label.clone())
                .or_insert_with(|| source[range.clone()].trim_end().to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(src: &str) -> Vec<&str> {
        find_link_definitions(src, 0)
            .into_iter()
            .map(|r| &src[r.range])
            .collect()
    }

    #[test]
    fn definitions_are_found_in_runs() {
        assert_eq!(found("[//]: # (SECRET)\n"), ["[//]: # (SECRET)\n"]);
        assert_eq!(
            found("Text\n\n[a]: https://a.example\n[B c]: <> \"title\"\n\nmore\n"),
            ["[a]: https://a.example\n[B c]: <> \"title\"\n"]
        );
        // Destination and title on lines of their own.
        assert_eq!(
            found("[x]:\n/url\n'the title'\n"),
            ["[x]:\n/url\n'the title'\n"]
        );
        let runs = find_link_definitions("[A  B]: /u\n", 0);
        assert_eq!(runs[0].defs[0].0, "a b");
    }

    #[test]
    fn what_is_not_a_definition() {
        for src in [
            // In a paragraph, after its first line.
            "Text\n[a]: /url\n",
            // Footnotes, code, HTML, indented, quoted.
            "[^1]: a note\n",
            "```\n[a]: /url\n```\n",
            "<!--\n[a]: /url\n-->\n",
            "  [a]: /url\n",
            "> [a]: /url\n",
            // Not a whole definition.
            "[a]: /url \"open title\n",
            "[a]: /url junk\n",
            "[a]:\n",
            "[]: /url\n",
            "[a] : /url\n",
        ] {
            assert!(found(src).is_empty(), "{src:?}: {:?}", found(src));
        }
    }

    #[test]
    fn bracket_labels_are_what_references_name() {
        let labels = bracket_labels("See [docs][One] and [Two], `not` \\[three].");
        assert!(labels.contains("one") && labels.contains("two") && labels.contains("docs"));
        assert!(!labels.contains("three"));
    }
}
