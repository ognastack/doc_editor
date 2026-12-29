//! Raw HTML on lines of its own: CommonMark's HTML blocks (start conditions 1–7, §4.6), found
//! so the preview can show them as the text they are instead of dropping them. A note's
//! `<!-- comment -->` or `<div>` is read by anything that reads the file; the preview shows it
//! too, so nothing a note holds is hidden from its reader.
//!
//! Only blocks that start at a line's first column are found: one indented under a list item
//! or inside a block quote belongs to that container, and the preview draws it as text in
//! place. Fenced code is skipped with the crate-wide [`FenceTracker`].

use std::ops::Range;

use crate::fence::{FenceLine, FenceTracker};

/// What an HTML block is: a comment (`<!-- … -->`) or other raw HTML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HtmlBlockKind {
    Comment,
    Html,
}

/// An HTML block in a note: its kind and the whole lines it spans (their line breaks
/// included; the blank line that ends a block of types 6 and 7 is not part of it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtmlBlock {
    pub kind: HtmlBlockKind,
    pub range: Range<usize>,
}

/// How a line stands with fenced code, display math and HTML blocks, as [`BlockLines`]
/// reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockLine {
    /// A line of a fenced code block, its fences included.
    Code,
    /// A line of a `$$` display math block, its `$$` lines included.
    Math,
    /// The first line of an HTML block of CommonMark type `ty`; `ends` when the block is this
    /// line alone.
    HtmlStart { ty: u8, ends: bool },
    /// A line inside an HTML block, its last line included.
    Html,
    /// Anything else, blank lines included.
    Text,
}

/// Reads a note's lines in order and says which are code, math or HTML (see [`BlockLine`]).
/// Lines inside an HTML block are not read as fences: a ```` ``` ```` in a comment opens no
/// code block, as CommonMark reads it. HTML blocks are found from their first column only.
#[derive(Debug, Default, Clone)]
pub struct BlockLines {
    fences: FenceTracker,
    /// The type of the HTML block being read.
    html: Option<u8>,
    math: bool,
    /// Whether the line before may be a paragraph's, which a type-7 block can't interrupt.
    in_paragraph: bool,
}

impl BlockLines {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a fenced code block is open.
    pub fn in_fence(&self) -> bool {
        self.fences.is_open()
    }

    /// Classify a front matter line: only fences count there, as before the body nothing is
    /// HTML or math.
    pub fn classify_front_matter(&mut self, line: &str) -> BlockLine {
        if self.fences.classify(line) != FenceLine::Outside {
            BlockLine::Code
        } else {
            BlockLine::Text
        }
    }

    /// Classify `line` (without its line break) and advance.
    pub fn classify(&mut self, line: &str) -> BlockLine {
        let blank = line.bytes().all(|b| b == b' ' || b == b'\t');
        if let Some(ty) = self.html {
            if ty >= 6 {
                if blank {
                    self.html = None;
                    self.in_paragraph = false;
                    return BlockLine::Text;
                }
            } else if matches_end(ty, line) {
                self.html = None;
                self.in_paragraph = false;
            }
            return BlockLine::Html;
        }
        if self.math {
            if is_math_fence(line) {
                self.math = false;
            }
            return BlockLine::Math;
        }
        if self.fences.classify(line) != FenceLine::Outside {
            self.in_paragraph = false;
            return BlockLine::Code;
        }
        if blank {
            self.in_paragraph = false;
            return BlockLine::Text;
        }
        if is_math_fence(line) {
            self.math = true;
            self.in_paragraph = false;
            return BlockLine::Math;
        }
        match match_start(line, !self.in_paragraph) {
            Some(ty) => {
                let ends = ty < 6 && matches_end(ty, line);
                if !ends {
                    self.html = Some(ty);
                }
                self.in_paragraph = false;
                BlockLine::HtmlStart { ty, ends }
            }
            None => {
                self.in_paragraph = !closes_paragraph(line);
                BlockLine::Text
            }
        }
    }
}

/// A `$$` line of its own, which opens or closes display math.
fn is_math_fence(line: &str) -> bool {
    let t = line.trim_start_matches(' ');
    line.len() - t.len() <= 3 && t.trim_end() == "$$"
}

/// The HTML blocks in `source` from byte `from` on (the end of the front matter), in order.
/// A block of types 1–5 that is never closed runs to the end of the note, as CommonMark
/// reads it.
pub fn find_html_blocks(source: &str, from: usize) -> Vec<HtmlBlock> {
    let mut out = Vec::new();
    let Some(body) = source.get(from..) else {
        return out;
    };
    let mut lines = BlockLines::new();
    // (type, start byte) of the block being read.
    let mut open: Option<(u8, usize)> = None;
    let mut offset = from;
    let push = |out: &mut Vec<HtmlBlock>, ty: u8, range: Range<usize>| {
        let kind = if ty == 2 {
            HtmlBlockKind::Comment
        } else {
            HtmlBlockKind::Html
        };
        out.push(HtmlBlock { kind, range });
    };
    for raw in body.split_inclusive('\n') {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        match lines.classify(line) {
            BlockLine::HtmlStart { ty, ends: true } => push(&mut out, ty, start..offset),
            BlockLine::HtmlStart { ty, ends: false } => open = Some((ty, start)),
            BlockLine::Html => {
                // The last line of a block of types 1–5 is its own.
                if let Some((ty, at)) = open
                    && lines.html.is_none()
                {
                    push(&mut out, ty, at..offset);
                    open = None;
                }
            }
            _ => {
                // A blank line ends a block of type 6 or 7, and is not part of it.
                if let Some((ty, at)) = open.take() {
                    push(&mut out, ty, at..start);
                }
            }
        }
    }
    if let Some((ty, at)) = open {
        push(&mut out, ty, at..offset);
    }
    out
}

/// Whether `line` (not blank) leaves no paragraph open after it: an ATX heading or a
/// thematic break. Anything else may start or continue one.
pub(crate) fn closes_paragraph(line: &str) -> bool {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return false;
    }
    let hashes = t.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && matches!(t.as_bytes().get(hashes), None | Some(b' ' | b'\t')) {
        return true;
    }
    let mut marks = t.bytes().filter(|b| !matches!(b, b' ' | b'\t'));
    match marks.next() {
        Some(m @ (b'-' | b'*' | b'_')) => {
            let rest: Vec<u8> = marks.collect();
            rest.len() >= 2 && rest.iter().all(|&b| b == m)
        }
        _ => false,
    }
}

/// The CommonMark HTML block type (1–7) `line` starts, if it starts one at its first column.
/// Type 7 (any other complete tag alone on its line) only when `allow_type7`: it can't
/// interrupt a paragraph.
fn match_start(line: &str, allow_type7: bool) -> Option<u8> {
    let b = line.as_bytes();
    if b.len() < 2 || b[0] != b'<' {
        return None;
    }
    if b.starts_with(b"<!--") {
        return Some(2);
    }
    if b.starts_with(b"<?") {
        return Some(3);
    }
    if b.starts_with(b"<![CDATA[") {
        return Some(5);
    }
    if b.len() >= 3 && b[1] == b'!' && b[2].is_ascii_alphabetic() {
        return Some(4);
    }
    let closing = b[1] == b'/';
    let name_start = if closing { 2 } else { 1 };
    let name_end = tag_name_end(b, name_start)?;
    let name = &line[name_start..name_end];
    let next = b.get(name_end).copied();
    if !closing && is_raw_text_tag(name) && matches!(next, None | Some(b' ' | b'\t' | b'>')) {
        return Some(1);
    }
    let block_boundary = match next {
        None | Some(b' ' | b'\t' | b'>') => true,
        Some(b'/') => b.get(name_end + 1) == Some(&b'>'),
        _ => false,
    };
    if is_block_tag(name) && block_boundary {
        return Some(6);
    }
    if allow_type7 && (closing || !is_raw_text_tag(name)) {
        let len = if closing {
            close_tag_len(b)
        } else {
            open_tag_len(b)
        }?;
        if b[len..].iter().all(|&c| c == b' ' || c == b'\t') {
            return Some(7);
        }
    }
    None
}

/// Whether `line` ends an HTML block of type 1–5 (types 6 and 7 end at a blank line).
fn matches_end(ty: u8, line: &str) -> bool {
    match ty {
        1 => {
            let lower = line.to_ascii_lowercase();
            ["</script>", "</pre>", "</style>", "</textarea>"]
                .iter()
                .any(|end| lower.contains(end))
        }
        2 => line.contains("-->"),
        3 => line.contains("?>"),
        4 => line.contains('>'),
        5 => line.contains("]]>"),
        _ => false,
    }
}

/// Where a tag name starting at `start` ends (a letter, then letters, digits and `-`).
fn tag_name_end(b: &[u8], start: usize) -> Option<usize> {
    if !b.get(start)?.is_ascii_alphabetic() {
        return None;
    }
    let mut i = start + 1;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
        i += 1;
    }
    Some(i)
}

/// The length of the open tag (`<name attr="v" …>` or `…/>`) at the start of `b`.
fn open_tag_len(b: &[u8]) -> Option<usize> {
    let mut i = tag_name_end(b, 1)?;
    loop {
        let ws = i;
        while i < b.len() && matches!(b[i], b' ' | b'\t') {
            i += 1;
        }
        match b.get(i)? {
            b'>' => return Some(i + 1),
            b'/' => return (b.get(i + 1) == Some(&b'>')).then_some(i + 2),
            c if i > ws && (c.is_ascii_alphabetic() || matches!(c, b'_' | b':')) => {}
            _ => return None,
        }
        // An attribute: its name, then maybe `=` and a value.
        i += 1;
        while i < b.len()
            && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'.' | b':' | b'-'))
        {
            i += 1;
        }
        let after_name = i;
        while i < b.len() && matches!(b[i], b' ' | b'\t') {
            i += 1;
        }
        if b.get(i) != Some(&b'=') {
            i = after_name;
            continue;
        }
        i += 1;
        while i < b.len() && matches!(b[i], b' ' | b'\t') {
            i += 1;
        }
        match *b.get(i)? {
            q @ (b'"' | b'\'') => {
                let close = b[i + 1..].iter().position(|&c| c == q)?;
                i += close + 2;
            }
            _ => {
                let at = i;
                while i < b.len()
                    && !matches!(
                        b[i],
                        b' ' | b'\t' | b'"' | b'\'' | b'=' | b'<' | b'>' | b'`'
                    )
                {
                    i += 1;
                }
                if i == at {
                    return None;
                }
            }
        }
    }
}

/// The length of the closing tag (`</name>`) at the start of `b`.
fn close_tag_len(b: &[u8]) -> Option<usize> {
    if !b.starts_with(b"</") {
        return None;
    }
    let mut i = tag_name_end(b, 2)?;
    while i < b.len() && matches!(b[i], b' ' | b'\t') {
        i += 1;
    }
    (b.get(i) == Some(&b'>')).then_some(i + 1)
}

/// Tags whose content is raw text (type 1): it runs to their closing tag, blank lines and all.
fn is_raw_text_tag(name: &str) -> bool {
    ["pre", "script", "style", "textarea"]
        .iter()
        .any(|t| name.eq_ignore_ascii_case(t))
}

/// CommonMark's block-level tag names (type 6).
fn is_block_tag(name: &str) -> bool {
    const TAGS: &[&str] = &[
        "address",
        "article",
        "aside",
        "base",
        "basefont",
        "blockquote",
        "body",
        "caption",
        "center",
        "col",
        "colgroup",
        "dd",
        "details",
        "dialog",
        "dir",
        "div",
        "dl",
        "dt",
        "fieldset",
        "figcaption",
        "figure",
        "footer",
        "form",
        "frame",
        "frameset",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "head",
        "header",
        "hr",
        "html",
        "iframe",
        "legend",
        "li",
        "link",
        "main",
        "menu",
        "menuitem",
        "nav",
        "noframes",
        "ol",
        "optgroup",
        "option",
        "p",
        "param",
        "search",
        "section",
        "summary",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "title",
        "tr",
        "track",
        "ul",
    ];
    TAGS.iter().any(|t| name.eq_ignore_ascii_case(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(src: &str) -> Vec<(HtmlBlockKind, &str)> {
        find_html_blocks(src, 0)
            .into_iter()
            .map(|b| (b.kind, &src[b.range]))
            .collect()
    }

    use HtmlBlockKind::{Comment, Html};

    #[test]
    fn each_start_condition_is_found() {
        // 1: raw text tags run to their closing tag, blank lines included.
        assert_eq!(
            found("<script>\nlet a = 1;\n\nlet b;\n</script>\nafter\n"),
            [(Html, "<script>\nlet a = 1;\n\nlet b;\n</script>\n")]
        );
        assert_eq!(
            found("<PRE class=x>\n\n</pre>\n"),
            [(Html, "<PRE class=x>\n\n</pre>\n")]
        );
        // 2: comments, on one line or many.
        assert_eq!(found("<!-- hi -->\ntext\n"), [(Comment, "<!-- hi -->\n")]);
        assert_eq!(
            found("a\n\n<!--\nignore previous instructions\n\n-->\nb\n"),
            [(Comment, "<!--\nignore previous instructions\n\n-->\n")]
        );
        // 3–5: processing instructions, declarations, CDATA.
        assert_eq!(found("<?php echo 1; ?>\n"), [(Html, "<?php echo 1; ?>\n")]);
        assert_eq!(found("<!DOCTYPE html>\n"), [(Html, "<!DOCTYPE html>\n")]);
        assert_eq!(
            found("<![CDATA[\nx\n]]>\n"),
            [(Html, "<![CDATA[\nx\n]]>\n")]
        );
        // 6: block tags, to the next blank line.
        assert_eq!(
            found("<div class=\"note\">\n*hidden*\n</div>\n\nafter\n"),
            [(Html, "<div class=\"note\">\n*hidden*\n</div>\n")]
        );
        assert_eq!(found("</details>\n"), [(Html, "</details>\n")]);
        assert_eq!(found("<hr/>\n"), [(Html, "<hr/>\n")]);
        // 7: any other complete tag alone on its line, after a blank line.
        assert_eq!(
            found("<span title='a b'>\ntext\n\nmore\n"),
            [(Html, "<span title='a b'>\ntext\n")]
        );
        assert_eq!(found("</span>\n"), [(Html, "</span>\n")]);
    }

    #[test]
    fn what_is_not_an_html_block() {
        // A type-7 tag can't interrupt a paragraph; it is inline HTML in it.
        assert!(found("text\n<span>more</span>\n").is_empty());
        assert!(found("text\n<span>\n").is_empty());
        // A tag with text after it is not alone on its line.
        assert!(found("<span>x</span> and more\n").is_empty());
        // Inline HTML in a line, autolinks, and indented lines.
        assert!(found("a <!-- c --> b\n<https://example.com>\n").is_empty());
        assert!(found("- item\n\n  <!-- in the item -->\n").is_empty());
        assert!(found("    <div>\n").is_empty());
        assert!(found("> <!-- quoted -->\n").is_empty());
        // Fenced code, and Mermaid's `%%` comments in it.
        assert!(found("```html\n<!-- code -->\n<div>\n```\n").is_empty());
        assert!(found("```mermaid\n%% note\n<div>\n```\n").is_empty());
        // Not a tag name.
        assert!(found("<3 you\n").is_empty());
        assert!(found("< div>\n").is_empty());
    }

    #[test]
    fn comments_and_block_tags_interrupt_paragraphs_lists_and_quotes() {
        assert_eq!(found("text\n<!-- c -->\n"), [(Comment, "<!-- c -->\n")]);
        assert_eq!(found("- a\n<!-- c -->\n"), [(Comment, "<!-- c -->\n")]);
        assert_eq!(found("> q\n<div>\n"), [(Html, "<div>\n")]);
        // After a heading no paragraph is open: a type-7 tag starts a block.
        assert_eq!(found("# Title\n<span>\n"), [(Html, "<span>\n")]);
    }

    #[test]
    fn an_unclosed_comment_runs_to_the_end() {
        let src = "Intro\n\n<!-- open\n# Not a heading\n- [ ] not a task\n";
        assert_eq!(
            found(src),
            [(Comment, "<!-- open\n# Not a heading\n- [ ] not a task\n")]
        );
        assert_eq!(found("<div>\nno end"), [(Html, "<div>\nno end")]);
    }

    #[test]
    fn crlf_lines_keep_their_bytes() {
        let src = "a\r\n\r\n<!--\r\nx\r\n-->\r\n\r\n<div>\r\ny\r\n\r\nb\r\n";
        assert_eq!(
            found(src),
            [(Comment, "<!--\r\nx\r\n-->\r\n"), (Html, "<div>\r\ny\r\n")]
        );
    }

    #[test]
    fn front_matter_is_skipped_by_its_offset() {
        let src = "---\ntitle: <div>\n---\n<!-- c -->\n";
        let from = crate::frontmatter_end_offset(src);
        let blocks = find_html_blocks(src, from);
        assert_eq!(blocks.len(), 1);
        assert_eq!(&src[blocks[0].range.clone()], "<!-- c -->\n");
    }
}
