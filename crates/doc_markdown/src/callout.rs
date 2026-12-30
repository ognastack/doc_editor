//! Callouts and footnotes: what the preview draws for `> [!note] Title` quotes and for
//! `[^1]` references with their `[^1]: …` definitions, and the edits that insert them. The
//! syntax is Obsidian's and GitHub's, so notes read the same in other apps. Pure text work.

use std::collections::HashMap;
use std::ops::Range;

use crate::editor_ops::{EditResult, Selection};
use crate::fence::{FenceLine, FenceTracker};

/// How a callout looks: its colour and icon. Many names map to each (Obsidian's and GitHub's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CalloutKind {
    Note,
    Info,
    Tip,
    Important,
    Success,
    Question,
    Warning,
    Danger,
    Example,
    Quote,
}

impl CalloutKind {
    /// The kind a callout's type word names (any case), or `None` for a word it doesn't know.
    pub fn from_word(word: &str) -> Option<Self> {
        Some(match word.to_ascii_lowercase().as_str() {
            "note" => Self::Note,
            "info" | "todo" | "abstract" | "summary" | "tldr" => Self::Info,
            "tip" | "hint" => Self::Tip,
            "important" => Self::Important,
            "success" | "check" | "done" => Self::Success,
            "question" | "help" | "faq" => Self::Question,
            "warning" | "caution" | "attention" => Self::Warning,
            "danger" | "error" | "bug" | "failure" | "fail" | "missing" => Self::Danger,
            "example" => Self::Example,
            "quote" | "cite" => Self::Quote,
            _ => return None,
        })
    }
}

/// One `> [!type] Title` block at the top level of some Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callout {
    pub kind: CalloutKind,
    /// The title written after the type, or the type word in title case when none is.
    pub title: String,
    /// `Some(false)` for `[!type]-` (shown folded), `Some(true)` for `[!type]+`.
    pub fold: Option<bool>,
    /// The quote's text without its `>` marks: Markdown of its own.
    pub body: String,
    /// The bytes it takes up, whole lines (the last line's newline included).
    pub range: Range<usize>,
}

/// The quote marker of `line` (up to three spaces, `>`, one optional space) and what follows.
fn quote_rest(line: &str) -> Option<&str> {
    let lead = line.len() - line.trim_start_matches(' ').len();
    if lead > 3 {
        return None;
    }
    let rest = line[lead..].strip_prefix('>')?;
    Some(
        rest.strip_prefix(' ')
            .or_else(|| rest.strip_prefix('\t'))
            .unwrap_or(rest),
    )
}

/// `[!type]` (with `+` or `-`) and the title, from a quote's first line.
fn callout_header(rest: &str) -> Option<(CalloutKind, Option<bool>, String)> {
    let inner = rest.trim_start().strip_prefix("[!")?;
    let close = inner.find(']')?;
    let word = &inner[..close];
    if word.is_empty()
        || !word
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let mut after = &inner[close + 1..];
    // `[!note](url)` and `[!note][ref]` are links, `[!note]: url` a link definition.
    if after.starts_with(['(', '[', ':']) {
        return None;
    }
    let fold = match after.chars().next() {
        Some('-') => Some(false),
        Some('+') => Some(true),
        _ => None,
    };
    if fold.is_some() {
        after = &after[1..];
    }
    let title = after.trim();
    let kind = CalloutKind::from_word(word).unwrap_or(CalloutKind::Note);
    let title = if title.is_empty() {
        let mut chars = word.chars();
        let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
        first.unwrap_or_default() + &chars.as_str().to_lowercase()
    } else {
        title.to_owned()
    };
    Some((kind, fold, title))
}

/// Every callout at the top level of `md` (not in a code block or a list), in order.
pub fn find_callouts(md: &str) -> Vec<Callout> {
    let mut out = Vec::new();
    let mut fences = FenceTracker::new();
    let mut lines = md.split_inclusive('\n').peekable();
    let mut at = 0usize;
    // A quote that isn't a callout continues until its own end: its later lines are its own.
    let mut in_plain_quote = false;
    while let Some(raw) = lines.next() {
        let start = at;
        at += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        if fences.classify(line) != FenceLine::Outside {
            in_plain_quote = false;
            continue;
        }
        let Some(rest) = quote_rest(line) else {
            in_plain_quote = false;
            continue;
        };
        if in_plain_quote {
            continue;
        }
        // Only at a line's very start: a quote indented under a list item belongs to it.
        let header = if line.starts_with('>') {
            callout_header(rest)
        } else {
            None
        };
        let Some((kind, fold, title)) = header else {
            in_plain_quote = true;
            continue;
        };
        let mut body = String::new();
        let mut last_was_text = !title.is_empty();
        let mut body_fences = FenceTracker::new();
        while let Some(next) = lines.peek() {
            let next_line = next.trim_end_matches(['\r', '\n']);
            let rest = match quote_rest(next_line) {
                Some(rest) => rest,
                // A paragraph's lazy continuation: text right under a text line, without its
                // `>`, still belongs to the quote (as CommonMark, Obsidian and GitHub read it).
                None if last_was_text
                    && !next_line.trim().is_empty()
                    && !starts_block(next_line) =>
                {
                    next_line
                }
                None => break,
            };
            let in_code = body_fences.classify(rest) != FenceLine::Outside;
            last_was_text = !in_code && !rest.trim().is_empty() && !starts_block(rest);
            body.push_str(rest);
            body.push('\n');
            at += next.len();
            lines.next();
        }
        out.push(Callout {
            kind,
            title,
            fold,
            body,
            range: start..at,
        });
    }
    out
}

/// Whether `line` starts a block of its own (so it can't continue a paragraph lazily).
fn starts_block(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('#')
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("+ ")
        || t.starts_with("```")
        || t.starts_with("~~~")
        || t.starts_with('>')
        || t.starts_with('|')
        || t.starts_with("---")
        || t.split_once(['.', ')']).is_some_and(|(n, rest)| {
            !n.is_empty()
                && n.len() <= 9
                && n.bytes().all(|b| b.is_ascii_digit())
                && rest.starts_with(' ')
        })
}

/// Inline-code spans and fenced code in `text`, which a footnote mark inside means literally.
fn code_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut fences = FenceTracker::new();
    let mut at = 0usize;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        if fences.classify(line) != FenceLine::Outside {
            out.push(at..at + raw.len());
            at += raw.len();
            continue;
        }
        out.extend(
            crate::fence::code_spans(line)
                .into_iter()
                .map(|r| at + r.start..at + r.end),
        );
        at += raw.len();
    }
    out
}

/// A footnote label: `1`, `note`, `smith-2020` (no spaces, brackets or `^`).
fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 64
        && label
            .chars()
            .all(|c| !c.is_whitespace() && !matches!(c, '[' | ']' | '^'))
}

/// A footnote definition: `[^label]: text` at a line's start, with the lines indented under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FootnoteDef {
    pub label: String,
    pub text: String,
    /// Whole lines, the last line's newline included.
    pub range: Range<usize>,
}

/// The footnote definitions in `text`, outside code blocks.
pub fn footnote_defs(text: &str) -> Vec<FootnoteDef> {
    let mut out = Vec::new();
    let mut fences = FenceTracker::new();
    let mut lines = text.split_inclusive('\n').peekable();
    let mut at = 0usize;
    while let Some(raw) = lines.next() {
        let start = at;
        at += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        if fences.classify(line) != FenceLine::Outside {
            continue;
        }
        let lead = line.len() - line.trim_start_matches(' ').len();
        if lead > 3 {
            continue;
        }
        let Some(inner) = line[lead..].strip_prefix("[^") else {
            continue;
        };
        let Some(close) = inner.find("]:") else {
            continue;
        };
        let label = &inner[..close];
        if !valid_label(label) {
            continue;
        }
        let mut body = inner[close + 2..].trim().to_owned();
        // Lines indented under it (four spaces or a tab) continue it, and so do blank lines
        // between such lines (a footnote of several paragraphs).
        loop {
            // Look ahead on a copy: blank lines belong only if an indented line follows
            // them, and nothing is taken off `lines` until that is known.
            let mut ahead = lines.clone();
            let mut blanks = 0usize;
            let mut blank_bytes = 0usize;
            let indented = loop {
                let Some(next) = ahead.next() else { break None };
                let next_line = next.trim_end_matches(['\r', '\n']);
                if next_line.trim().is_empty() {
                    blanks += 1;
                    blank_bytes += next.len();
                    continue;
                }
                break next_line
                    .strip_prefix("    ")
                    .or_else(|| next_line.strip_prefix('\t'))
                    .map(|m| (m.to_owned(), next.len()));
            };
            let Some((more, len)) = indented else {
                break;
            };
            for _ in 0..blanks {
                body.push('\n');
            }
            body.push('\n');
            body.push_str(&more);
            at += blank_bytes + len;
            for _ in 0..=blanks {
                lines.next();
            }
        }
        out.push(FootnoteDef {
            label: label.to_owned(),
            text: body,
            range: start..at,
        });
    }
    out
}

/// `[^label]` references in `text`, in order: not in code, not a definition's own label (at
/// a line's start, followed by `:`), and not inside other brackets (a link's text, an image's
/// alt text or a `[[wikilink]]`, where a link can't go). One pass over the text.
fn footnote_refs(text: &str) -> Vec<(Range<usize>, &str)> {
    let code = code_ranges(text);
    let mut code_at = 0usize;
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut line_start = 0usize;
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        // Skip code, walking the sorted code ranges along with the text.
        while code_at < code.len() && code[code_at].end <= i {
            code_at += 1;
        }
        if code_at < code.len() && code[code_at].start <= i {
            i = code[code_at].end;
            continue;
        }
        match b[i] {
            b'\n' => {
                line_start = i + 1;
                depth = 0;
            }
            b'\\' => {
                i += 2;
                continue;
            }
            b'[' if b.get(i + 1) == Some(&b'^') => {
                // The label's `]` is near: labels are short and on one line.
                let mut stop = (i + 2 + 65).min(text.len());
                while !text.is_char_boundary(stop) {
                    stop -= 1;
                }
                let window = &text[i + 2..stop];
                let close = window
                    .find([']', '\n'])
                    .filter(|&c| window.as_bytes()[c] == b']');
                if let Some(close) = close {
                    let label = &window[..close];
                    let end = i + 2 + close + 1;
                    let lead = text[line_start..i].bytes().all(|c| c == b' ');
                    let is_def = lead && i - line_start <= 3 && b.get(end) == Some(&b':');
                    if valid_label(label) && !is_def && depth == 0 {
                        out.push((i..end, label));
                    }
                    if valid_label(label) {
                        i = end;
                        continue;
                    }
                }
                depth += 1;
            }
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    out
}

/// Whether byte `p` is inside one of `defs` (sorted, as [`footnote_defs`] gives them).
fn in_defs(defs: &[FootnoteDef], p: usize) -> bool {
    let i = defs.partition_point(|d| d.range.end <= p);
    defs.get(i).is_some_and(|d| d.range.contains(&p))
}

/// The labels `text` refers to as footnotes (`[^label]` outside code and definitions), in
/// one pass.
pub fn footnote_ref_labels(text: &str) -> std::collections::HashSet<String> {
    let defs = footnote_defs(text);
    footnote_refs(text)
        .into_iter()
        .filter(|(r, _)| !in_defs(&defs, r.start))
        .map(|(_, label)| label.to_owned())
        .collect()
}

/// One footnote as the preview lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Footnote {
    /// 1, 2, 3… in the order the note first refers to them.
    pub number: usize,
    pub label: String,
    /// Its definition's Markdown.
    pub text: String,
}

/// The note's footnotes, numbered in the order it first refers to them. Definitions nothing
/// refers to aren't listed, and references with no definition stay as they are written.
pub fn number_footnotes(text: &str) -> Vec<Footnote> {
    let defs = footnote_defs(text);
    let mut by_label: HashMap<&str, &FootnoteDef> = HashMap::new();
    for d in &defs {
        // The first definition of a label wins, as in other Markdown apps.
        by_label.entry(d.label.as_str()).or_insert(d);
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut out = Vec::new();
    for (r, label) in footnote_refs(text) {
        // A footnote referring to another (or itself) doesn't make it the note's.
        if in_defs(&defs, r.start) {
            continue;
        }
        if seen.contains_key(label) {
            continue;
        }
        if let Some(def) = by_label.get(label) {
            let number = out.len() + 1;
            seen.insert(label, number);
            out.push(Footnote {
                number,
                label: label.to_owned(),
                text: def.text.clone(),
            });
        }
    }
    out
}

/// A number in superscript digits: `12` → `¹²`.
pub fn superscript(n: usize) -> String {
    const DIGITS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    n.to_string()
        .bytes()
        .map(|b| DIGITS[(b - b'0') as usize])
        .collect()
}

/// The link a footnote reference becomes in the preview.
pub const FOOTNOTE_URL_PREFIX: &str = "doc-footnote:";

/// The footnote number a preview link points to.
pub fn parse_footnote_url(url: &str) -> Option<usize> {
    url.strip_prefix(FOOTNOTE_URL_PREFIX)?.parse().ok()
}

/// `text` for the preview: definitions taken out (they're listed at the end) and each
/// reference with a definition made a superscript number linking to it.
pub fn render_footnote_refs(text: &str, notes: &[Footnote]) -> String {
    render_footnote_refs_as(text, notes, true)
}

/// As [`render_footnote_refs`], with each reference a link to its footnote (`linked`) or
/// only its number (in an embedded note, whose footnotes are listed in its card).
pub fn render_footnote_refs_as(text: &str, notes: &[Footnote], linked: bool) -> String {
    if notes.is_empty() && !text.contains("[^") {
        return text.to_owned();
    }
    let numbers: HashMap<&str, usize> =
        notes.iter().map(|n| (n.label.as_str(), n.number)).collect();
    let defs = footnote_defs(text);
    let refs = footnote_refs(text);
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for d in &defs {
        edits.push((d.range.clone(), String::new()));
    }
    for (r, label) in refs {
        if in_defs(&defs, r.start) {
            continue;
        }
        if let Some(n) = numbers.get(label) {
            let with = if linked {
                format!("[{}]({FOOTNOTE_URL_PREFIX}{n})", superscript(*n))
            } else {
                superscript(*n)
            };
            edits.push((r, with));
        }
    }
    edits.sort_by_key(|(r, _)| r.start);
    for (r, with) in edits {
        if r.start < at {
            continue;
        }
        out.push_str(&text[at..r.start]);
        out.push_str(&with);
        at = r.end;
    }
    out.push_str(&text[at..]);
    out
}

/// Markdown as plain words, for a tooltip: link targets, emphasis marks and backticks
/// dropped (`See [Acme](https://…) **now**` → `See Acme now`).
pub fn plain_text(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let b = md.as_bytes();
    let mut i = 0usize;
    while i < md.len() {
        let c = b[i];
        if c == b']' && b.get(i + 1) == Some(&b'(') {
            // Skip the link's `(target)`, brackets in it included.
            let mut depth = 0usize;
            let mut end = None;
            for (j, ch) in md[i + 1..].char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(i + 1 + j + 1);
                            break;
                        }
                    }
                    '\n' => break,
                    _ => {}
                }
            }
            if let Some(end) = end {
                i = end;
                continue;
            }
        }
        if matches!(c, b'[' | b']' | b'*' | b'`') || (c == b'!' && b.get(i + 1) == Some(&b'[')) {
            i += 1;
            continue;
        }
        let ch = md[i..].chars().next().unwrap_or(' ');
        out.push(if ch == '\n' { ' ' } else { ch });
        i += ch.len_utf8();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The callout the slash menu and the command insert.
pub const CALLOUT_SNIPPET: &str = "> [!note] Note\n> ";

/// Insert a callout on a line of its own at the cursor, or turn the selected lines into one.
/// The cursor goes where its text is typed.
pub fn insert_callout(text: &str, sel: Selection) -> EditResult {
    let sel = sel.normalized(text);
    let line_start = text[..sel.start].rfind('\n').map_or(0, |p| p + 1);
    if sel.start != sel.end {
        // A selection ending at a line's start (a triple-click) doesn't take that line in.
        let last = if sel.end > sel.start && text[..sel.end].ends_with('\n') {
            sel.end - 1
        } else {
            sel.end
        };
        let end = text[last..].find('\n').map_or(text.len(), |p| last + p);
        let quoted: String = text[line_start..end]
            .lines()
            .map(|l| {
                if l.is_empty() {
                    ">".to_owned()
                } else {
                    format!("> {l}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let block = format!("> [!note] Note\n{quoted}");
        let mut out = String::with_capacity(text.len() + 20);
        out.push_str(&text[..line_start]);
        out.push_str(&block);
        // A blank line after it, or the next line would continue the callout.
        let after = &text[end..];
        let next_line = after.strip_prefix('\n').unwrap_or(after);
        let next_line = next_line.split('\n').next().unwrap_or("");
        if !next_line.trim().is_empty() {
            out.push('\n');
        }
        out.push_str(after);
        let at = line_start + block.len();
        return EditResult {
            text: out,
            selection: Selection { start: at, end: at },
        };
    }
    let line = &text[line_start..];
    let line = &line[..line.find('\n').unwrap_or(line.len())];
    let mut out = String::with_capacity(text.len() + CALLOUT_SNIPPET.len() + 2);
    let (lead, insert_at) = if line.trim().is_empty() {
        ("", line_start)
    } else {
        // After the cursor's line, with a blank line between.
        let end = line_start + line.len();
        ("\n\n", end)
    };
    out.push_str(&text[..insert_at]);
    out.push_str(lead);
    out.push_str(CALLOUT_SNIPPET);
    let at = insert_at + lead.len() + CALLOUT_SNIPPET.len();
    let rest = if lead.is_empty() {
        &text[(line_start + line.len())..]
    } else {
        &text[insert_at..]
    };
    // A blank line after it when text follows, or that text would continue the callout.
    let next_line = rest.strip_prefix('\n').unwrap_or(rest);
    if !next_line.split('\n').next().unwrap_or("").trim().is_empty() {
        out.push('\n');
    }
    out.push_str(rest);
    EditResult {
        text: out,
        selection: Selection { start: at, end: at },
    }
}

/// The next unused numeric footnote label in `text`.
pub fn next_footnote_label(text: &str) -> String {
    let used: std::collections::HashSet<usize> = footnote_defs(text)
        .into_iter()
        .map(|d| d.label)
        .chain(footnote_refs(text).into_iter().map(|(_, l)| l.to_owned()))
        .filter_map(|l| l.parse::<usize>().ok())
        .collect();
    let max = used.iter().copied().max().unwrap_or(0);
    // Past the largest number used, or, when that is `usize::MAX`, the smallest one unused.
    let next = max
        .checked_add(1)
        .unwrap_or_else(|| (1..).find(|n| !used.contains(n)).unwrap_or(1));
    next.to_string()
}

/// Add a footnote: `[^n]` after the selection and `[^n]: definition` at the note's end. With
/// no `definition`, the cursor goes to the end of the new definition to type it; with one (a
/// cited source), it stays after the reference.
pub fn insert_footnote(text: &str, sel: Selection, definition: Option<&str>) -> EditResult {
    let sel = sel.normalized(text);
    // A footnote inside a footnote isn't one: leave the text as it is.
    if in_defs(
        &footnote_defs(text),
        sel.end.min(text.len().saturating_sub(1)),
    ) && !text.is_empty()
    {
        return EditResult {
            text: text.to_owned(),
            selection: sel,
        };
    }
    // The note's own line ending.
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let label = next_footnote_label(text);
    let mark = format!("[^{label}]");
    let at = sel.end;
    let mut out = String::with_capacity(text.len() + 32);
    out.push_str(&text[..at]);
    out.push_str(&mark);
    out.push_str(&text[at..]);
    // A code block left open at the end would hold the definition: close it first.
    let mut fences = FenceTracker::new();
    for line in out.lines() {
        fences.classify(line);
    }
    if let Some((ch, len)) = fences.open_fence() {
        if !out.ends_with('\n') {
            out.push_str(nl);
        }
        out.extend(std::iter::repeat_n(ch, len));
    }
    let trimmed = out.trim_end_matches(['\n', '\r']).len();
    out.truncate(trimmed);
    // The definitions go together: right under the note's last paragraph when that is
    // all definitions already, else after a blank line.
    let para_break = format!("{nl}{nl}");
    let last_para = &out[out.rfind(&para_break).map_or(0, |p| p + para_break.len())..];
    let covered: usize = footnote_defs(last_para).iter().map(|d| d.range.len()).sum();
    let after_defs = !last_para.is_empty() && covered >= last_para.len();
    if after_defs {
        out.push_str(nl);
    } else if !out.is_empty() {
        out.push_str(&para_break);
    }
    let body = definition.unwrap_or("");
    out.push_str(&format!("[^{label}]: {body}"));
    let cursor = if definition.is_some() {
        at + mark.len()
    } else {
        out.len()
    };
    out.push_str(nl);
    EditResult {
        text: out,
        selection: Selection {
            start: cursor,
            end: cursor,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_with_bang_text_is_not_a_callout() {
        assert!(find_callouts("> [!note](https://x.y) more\n").is_empty());
        assert!(find_callouts("> [!note][ref]\n").is_empty());
        assert_eq!(find_callouts("> [!note] Title\n> body\n").len(), 1);
        assert_eq!(find_callouts("> [!tip]- (folded)\n> body\n").len(), 1);
    }

    #[test]
    fn next_footnote_label_does_not_overflow() {
        assert_eq!(next_footnote_label("a[^18446744073709551615]"), "1");
        assert_eq!(
            next_footnote_label("a[^1] b[^18446744073709551615]\n\n[^2]: x\n"),
            "3"
        );
        assert_eq!(next_footnote_label("a[^1] b[^4]"), "5");
        assert_eq!(next_footnote_label("plain"), "1");
    }

    #[test]
    fn footnote_defs_keep_offsets_past_blank_and_whitespace_lines() {
        for text in [
            "A[^1] B[^2]\n\n[^1]: a\n\n \n[^2]: café",
            "A[^1] B[^2]\n\n[^1]: a\n\n    \n[^2]: café",
            "A[^1] B[^2]\n\n[^1]: a\n\n    \n\n[^2]: café\n",
            "A[^1] B[^2]\n\n[^1]: a\n\n\t\n    more\n[^2]: café\n",
        ] {
            let defs = footnote_defs(text);
            assert_eq!(defs.len(), 2, "{text:?}");
            for d in &defs {
                let slice = &text[d.range.clone()];
                assert!(
                    slice.starts_with(&format!("[^{}]:", d.label)),
                    "{text:?}: {slice:?}"
                );
            }
            let notes = number_footnotes(text);
            let _ = render_footnote_refs(text, &notes);
        }
        let text = "x[^1]\n\n[^1]: a\n\n    \n    more\n\ntail\n";
        let defs = footnote_defs(text);
        assert_eq!(defs[0].text, "a\n\n\nmore");
        assert_eq!(&text[defs[0].range.clone()], "[^1]: a\n\n    \n    more\n");
    }

    #[test]
    fn footnote_scanning_is_linear() {
        let text = "`c` x[^1] ".repeat(20_000) + "\n\n[^1]: hi\n";
        let t = std::time::Instant::now();
        let notes = number_footnotes(&text);
        let _ = render_footnote_refs(&text, &notes);
        let many = "[^".repeat(100_000) + "]";
        let _ = number_footnotes(&many);
        assert!(t.elapsed().as_secs_f64() < 3.0, "{:?}", t.elapsed());
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn footnotes_follow_markdowns_rules() {
        // Several paragraphs, indented under the definition.
        let n = number_footnotes("A[^1]\n\n[^1]: First.\n\n    Second.\n\nAfter.\n");
        assert_eq!(n[0].text, "First.\n\nSecond.");
        let out = render_footnote_refs("A[^1]\n\n[^1]: First.\n\n    Second.\n\nAfter.\n", &n);
        assert!(!out.contains("Second"), "{out:?}");
        assert!(out.contains("After."));
        // `[^1]:` in running text is a reference.
        assert_eq!(number_footnotes("Claim[^1]: more.\n\n[^1]: src\n").len(), 1);
        // Not in a link's text, an image's alt text or a wikilink.
        let t = "![alt[^1]](a.png) [t[^1]](http://x) [[L|a[^1]]]\n\n[^1]: x\n";
        assert!(number_footnotes(t).is_empty());
        // References inside definitions don't keep a footnote in the list.
        let n = number_footnotes("Body[^a].\n\n[^a]: see [^b]\n[^b]: hi\n[^c]: me [^c]\n");
        let labels: Vec<&str> = n.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["a"]);
        // A multibyte character at the label window's edge.
        let _ = number_footnotes(&format!("[^{}é", "a".repeat(63)));
    }

    #[test]
    fn callouts_continue_lazily_and_stay_in_lists() {
        let c = find_callouts("> [!note] T\n> first\nlazy\n\nafter\n");
        assert_eq!(c[0].body, "first\nlazy\n");
        assert!(find_callouts("- item\n  > [!note] x\n  > body\n- next\n").is_empty());
        // A heading or list right under it isn't a continuation.
        let c = find_callouts("> [!tip] T\n> a\n# Next\n");
        assert_eq!(c[0].body, "a\n");
    }

    #[test]
    fn inserting_keeps_the_notes_shape() {
        let sel = |a, b| Selection { start: a, end: b };
        // A triple-clicked line, and a blank line after the callout.
        let r = insert_callout("a\nb\nc\n", sel(0, 2));
        assert_eq!(r.text, "> [!note] Note\n> a\n\nb\nc\n");
        let r = insert_callout("\nnext\n", sel(0, 0));
        assert_eq!(r.text, "> [!note] Note\n> \n\nnext\n");
        // CRLF notes keep CRLF.
        let r = insert_footnote("A\r\n\r\nB\r\n", sel(1, 1), Some("x"));
        assert_eq!(r.text, "A[^1]\r\n\r\nB\r\n\r\n[^1]: x\r\n");
        // An open code block at the end is closed before the definition.
        let r = insert_footnote("A\n```\ncode\n", sel(1, 1), Some("x"));
        assert_eq!(r.text, "A[^1]\n```\ncode\n```\n\n[^1]: x\n");
        // In a definition, nothing happens.
        let t = "A[^1]\n\n[^1]: see\n";
        let r = insert_footnote(t, sel(t.len() - 1, t.len() - 1), None);
        assert_eq!(r.text, t);
    }

    #[test]
    fn callouts_are_found_with_their_kind_title_and_body() {
        let md = "Intro\n\n> [!warning] Mind the gap\n> Line one\n>\n> - [ ] task\nafter\n";
        let c = find_callouts(md);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].kind, CalloutKind::Warning);
        assert_eq!(c[0].title, "Mind the gap");
        assert_eq!(c[0].body, "Line one\n\n- [ ] task\n");
        assert_eq!(
            &md[c[0].range.clone()],
            "> [!warning] Mind the gap\n> Line one\n>\n> - [ ] task\n"
        );

        // GitHub's alerts, folding marks, unknown kinds and a missing title.
        let c =
            find_callouts("> [!TIP]\n> Use it\n\n> [!faq]- Why?\n> Because\n\n> [!custom-thing]\n");
        assert_eq!(
            (c[0].kind, c[0].title.as_str(), c[0].fold),
            (CalloutKind::Tip, "Tip", None)
        );
        assert_eq!(
            (c[1].kind, c[1].title.as_str(), c[1].fold),
            (CalloutKind::Question, "Why?", Some(false))
        );
        assert_eq!(
            (c[2].kind, c[2].title.as_str()),
            (CalloutKind::Note, "Custom-thing")
        );
    }

    #[test]
    fn plain_quotes_code_and_indented_quotes_are_not_callouts() {
        assert!(find_callouts("> just a quote\n> [!note] second line\n").is_empty());
        assert!(find_callouts("```\n> [!note] in code\n```\n").is_empty());
        assert!(find_callouts("    > [!note] indented code\n").is_empty());
        assert!(find_callouts("> [!] empty\n> [!a b] spaced\n").is_empty());
        // Two callouts back to back, a blank line between.
        assert_eq!(find_callouts("> [!note] A\n\n> [!tip] B\n").len(), 2);
    }

    #[test]
    fn footnotes_are_numbered_by_first_reference() {
        let md = "Second[^b] then first[^a] and again[^b].\n\n[^a]: Alpha.\n[^b]: Beta\n    more beta\n[^unused]: x\n";
        let n = number_footnotes(md);
        assert_eq!(
            n,
            vec![
                Footnote {
                    number: 1,
                    label: "b".into(),
                    text: "Beta\nmore beta".into()
                },
                Footnote {
                    number: 2,
                    label: "a".into(),
                    text: "Alpha.".into()
                },
            ]
        );
        let r = render_footnote_refs(md, &n);
        assert_eq!(
            r,
            "Second[¹](doc-footnote:1) then first[²](doc-footnote:2) and again[¹](doc-footnote:1).\n\n"
        );
    }

    #[test]
    fn footnote_marks_in_code_or_without_a_definition_stay() {
        let md =
            "Code `[^1]` and [^2] and \\[^1] and real[^1].\n\n```\n[^1]: in code\n```\n[^1]: Yes\n";
        let n = number_footnotes(md);
        assert_eq!(n.len(), 1);
        let r = render_footnote_refs(md, &n);
        assert!(
            r.starts_with("Code `[^1]` and [^2] and \\[^1] and real[¹](doc-footnote:1).\n"),
            "{r}"
        );
        assert!(r.contains("```\n[^1]: in code\n```\n"), "{r}");
        assert!(!r.contains("[^1]: Yes"), "{r}");
        assert_eq!(superscript(120), "¹²⁰");
    }

    #[test]
    fn tooltips_read_as_plain_words() {
        assert_eq!(
            plain_text("See [Acme](https://a.example/x_(y)) **now**,\n`code`"),
            "See Acme now, code"
        );
        assert_eq!(plain_text("snake_case ![pic](a.png)"), "snake_case pic");
    }

    #[test]
    fn inserting_a_callout() {
        let r = insert_callout("Intro\n", Selection { start: 0, end: 0 });
        assert_eq!(r.text, "Intro\n\n> [!note] Note\n> \n");
        assert_eq!(&r.text[..r.selection.start], "Intro\n\n> [!note] Note\n> ");
        let r = insert_callout("", Selection { start: 0, end: 0 });
        assert_eq!(r.text, "> [!note] Note\n> ");
        let r = insert_callout("a\nkeep this\nand this\nz", Selection { start: 4, end: 14 });
        // A blank line after, so `z` doesn't continue the callout.
        assert_eq!(r.text, "a\n> [!note] Note\n> keep this\n> and this\n\nz");
    }

    #[test]
    fn inserting_footnotes() {
        let r = insert_footnote("A claim.", Selection { start: 7, end: 7 }, None);
        assert_eq!(r.text, "A claim[^1].\n\n[^1]: \n");
        assert_eq!(r.selection.start, "A claim[^1].\n\n[^1]: ".len());
        // The next one goes with the first, under a new number.
        let r = insert_footnote(
            &r.text,
            Selection { start: 12, end: 12 },
            Some("[[Sources/Acme]]"),
        );
        assert_eq!(
            r.text,
            "A claim[^1].[^2]\n\n[^1]: \n[^2]: [[Sources/Acme]]\n"
        );
        assert_eq!(&r.text[..r.selection.start], "A claim[^1].[^2]");
        // After a selection, not in place of it.
        let r = insert_footnote("x word y", Selection { start: 2, end: 6 }, None);
        assert!(r.text.starts_with("x word[^1] y"));
    }
}
