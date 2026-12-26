//! Single fenced-code-block scanner shared by every line-oriented parser in this crate
//! (wikilinks, checkboxes, headings, tags, image rewriting, plugin block extraction).
//!
//! Keeping one implementation guarantees that all derived metadata agrees on which lines are
//! code, and follows the CommonMark rules that matter in practice:
//! - an opening fence is a run of at least three `` ` `` or `~` characters;
//! - a backtick fence's info string may not contain backticks (so `` ```inline``` code `` at the
//!   start of a line is an inline code span, not a fence that swallows the rest of the note);
//! - a closing fence must use the same character, be at least as long as the opening run, and
//!   carry nothing but whitespace after it (so a ```` ```` ```` block can contain ```` ``` ````);
//! - fences inside block quotes (`> ```lang`) are recognised.
//!
//! Indentation is deliberately not limited to three spaces: fences nested inside list items are
//! commonly indented further, and this scanner does not track list context.

/// How a single source line relates to fenced code blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceLine<'a> {
    /// Opening fence line with its fence character, run length and (trimmed) info string.
    Open { ch: char, len: usize, info: &'a str },
    /// Closing fence line of the currently open block.
    Close,
    /// Body line of an open fenced block.
    Inside,
    /// Ordinary Markdown line.
    Outside,
}

/// Incremental fence state machine; feed it lines in document order.
#[derive(Debug, Default, Clone, Copy)]
pub struct FenceTracker {
    open: Option<(char, usize)>,
    /// How many block-quote markers (`>`) the open fence's lines start with.
    quote_depth: usize,
}

impl FenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` while inside an (unclosed) fenced block.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Fence character and run length of the currently open block, if any.
    pub fn open_fence(&self) -> Option<(char, usize)> {
        self.open
    }

    /// Classify `line` (without its trailing newline) and advance the state machine.
    pub fn classify<'a>(&mut self, line: &'a str) -> FenceLine<'a> {
        if let Some((ch, len)) = self.open {
            // A fence in a block quote ends with the quote: a line with fewer `>` markers
            // than the opening fence's (then read as an ordinary line). Markers beyond the
            // fence's are its content (`> ```` in a top-level block is code, not a close).
            match strip_quote_markers(line, self.quote_depth) {
                Some(body) => {
                    let run = body.bytes().take_while(|&b| b as char == ch).count();
                    if run >= len && body[run..].trim().is_empty() {
                        self.open = None;
                        return FenceLine::Close;
                    }
                    return FenceLine::Inside;
                }
                None => self.open = None,
            }
        }

        let (body, depth) = strip_container_prefix(line);
        let ch = match body.as_bytes().first() {
            Some(b'`') => '`',
            Some(b'~') => '~',
            _ => return FenceLine::Outside,
        };
        let len = body.bytes().take_while(|&b| b as char == ch).count();
        if len < 3 {
            return FenceLine::Outside;
        }
        let info = body[len..].trim();
        if ch == '`' && info.contains('`') {
            return FenceLine::Outside;
        }
        self.open = Some((ch, len));
        self.quote_depth = depth;
        FenceLine::Open { ch, len, info }
    }
}

/// Strip leading whitespace and block-quote markers (`>`), e.g. `  > > ```rust` → ```` ```rust ````,
/// and count the markers.
fn strip_container_prefix(line: &str) -> (&str, usize) {
    let mut rest = line.trim_start();
    let mut depth = 0;
    while let Some(after) = rest.strip_prefix('>') {
        rest = after.trim_start();
        depth += 1;
    }
    (rest, depth)
}

/// `line` after exactly `depth` block-quote markers and the white space around them, or
/// `None` when it has fewer (the quote has ended).
fn strip_quote_markers(line: &str, depth: usize) -> Option<&str> {
    let mut rest = line.trim_start();
    for _ in 0..depth {
        rest = rest.strip_prefix('>')?.trim_start();
    }
    Some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<&'static str> {
        let mut t = FenceTracker::new();
        src.lines()
            .map(|l| match t.classify(l) {
                FenceLine::Open { .. } => "open",
                FenceLine::Close => "close",
                FenceLine::Inside => "in",
                FenceLine::Outside => "out",
            })
            .collect()
    }

    #[test]
    fn inline_triple_backticks_are_not_a_fence() {
        assert_eq!(kinds("```inline``` code\n[[Link]]"), ["out", "out"]);
    }

    #[test]
    fn longer_fence_can_contain_shorter_fence() {
        let src = "````md\n```rust\nx\n```\n[[Hidden]]\n````\n[[Visible]]";
        assert_eq!(kinds(src), ["open", "in", "in", "in", "in", "close", "out"]);
    }

    #[test]
    fn closing_fence_must_match_char_and_have_no_trailing_text() {
        let src = "~~~\n```\n~~~ not a close\n~~~~\nafter";
        assert_eq!(kinds(src), ["open", "in", "in", "close", "out"]);
    }

    #[test]
    fn quote_markers_belong_to_the_fence_they_open() {
        // `> ```` inside a top-level block is code, not its close.
        assert_eq!(
            kinds("```md\n> ```\n[[Hidden]]\n```\n[[Seen]]"),
            ["open", "in", "in", "close", "out"]
        );
        // A quoted fence ends with the quote.
        assert_eq!(
            kinds("> ```\n> code\n\n[[Seen]]\n```\nx\n```"),
            ["open", "in", "out", "out", "open", "in", "close"]
        );
        assert_eq!(
            kinds("> > ```\n> > a\n> > > b\n> > ```\n> c"),
            ["open", "in", "in", "close", "out"]
        );
        assert_eq!(
            kinds("> ```\n> a\n> ```\nz"),
            ["open", "in", "close", "out"]
        );
    }

    #[test]
    fn block_quoted_fences_are_recognised() {
        assert_eq!(
            kinds("> ```\n> [[x]]\n> ```\ny"),
            ["open", "in", "close", "out"]
        );
    }
}
