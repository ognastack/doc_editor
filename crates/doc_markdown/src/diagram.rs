//! Mermaid diagram blocks in a note, for the diagram window: finding them, reading and
//! replacing a block's source, inserting a new one, and the templates it starts from. Pure
//! text work; blocks are found with the crate's shared fence scanner, so they agree with the
//! preview about what is code.

use std::ops::Range;

use crate::block_format::insert_text_block;
use crate::editor_ops::{EditResult, Selection};
use crate::fence::{FenceLine, FenceTracker};

/// A ` ```mermaid ` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidBlock {
    /// The whole block, from its opening fence to the end of its closing fence (or of the
    /// text, if it isn't closed).
    pub block: Range<usize>,
    /// The diagram source between the fences, without the newline before the closing fence.
    pub body: Range<usize>,
    pub closed: bool,
}

impl MermaidBlock {
    /// The diagram's source, with `\r` line endings removed.
    pub fn source(&self, text: &str) -> String {
        text[self.body.clone()].replace("\r\n", "\n")
    }
}

fn is_mermaid_info(info: &str) -> bool {
    info.split_whitespace()
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("mermaid"))
}

/// Every Mermaid block in `text`, in order. Blocks inside quotes are left out: their lines
/// carry `>` markers that aren't part of the diagram.
pub fn mermaid_blocks(text: &str) -> Vec<MermaidBlock> {
    let mut out = Vec::new();
    let mut tracker = FenceTracker::new();
    // (block start, body start) of the Mermaid block being read.
    let mut open: Option<(usize, usize)> = None;
    let mut pos = 0;
    for line in text.split('\n') {
        let line_start = pos;
        let line_end = pos + line.len();
        pos = line_end + 1;
        match tracker.classify(line.strip_suffix('\r').unwrap_or(line)) {
            FenceLine::Open { info, .. }
                if is_mermaid_info(info) && !line.trim_start().starts_with('>') =>
            {
                open = Some((line_start, (line_end + 1).min(text.len())));
            }
            FenceLine::Close => {
                if let Some((start, body_start)) = open.take() {
                    // The body ends before the newline that ends the last body line.
                    let body_end = line_start.saturating_sub(1).max(body_start);
                    let body_end = if text[body_start..body_end].ends_with('\r') {
                        body_end - 1
                    } else {
                        body_end
                    };
                    out.push(MermaidBlock {
                        block: start..line_end,
                        body: body_start..body_end,
                        closed: true,
                    });
                }
            }
            _ => {}
        }
    }
    if let Some((start, body_start)) = open {
        out.push(MermaidBlock {
            block: start..text.len(),
            body: body_start..text.len(),
            closed: false,
        });
    }
    out
}

/// The index of the Mermaid block containing `pos` (its fences included), if any.
pub fn mermaid_block_at(text: &str, pos: usize) -> Option<usize> {
    mermaid_blocks(text)
        .iter()
        .position(|b| b.block.start <= pos && pos <= b.block.end)
}

/// The shortest fence of `ch` (at least `min` long) that no line of `source` could close.
fn fence_len(source: &str, ch: char, min: usize) -> usize {
    source
        .lines()
        .map(|l| {
            let mut rest = l.trim_start();
            while let Some(after) = rest.strip_prefix('>') {
                rest = after.trim_start();
            }
            rest.chars().take_while(|&c| c == ch).count()
        })
        .filter(|&run| run >= 3)
        .map(|run| run + 1)
        .fold(min.max(3), usize::max)
}

/// `text` with block `index`'s source replaced by `source`, or `None` if there's no such
/// block. The block keeps its indent, fence character and info string; its fences grow when
/// `source` has a line that would otherwise close them, and an unclosed block gets its closing
/// fence. Its lines end as its opening fence's line does.
/// `replace_mermaid_body(t, i, &mermaid_blocks(t)[i].source(t))` is `t` for a closed block.
pub fn replace_mermaid_body(text: &str, index: usize, source: &str) -> Option<String> {
    let block = mermaid_blocks(text).into_iter().nth(index)?;
    let head = &text[block.block.start..block.body.start];
    let nl = if head.ends_with("\r\n") {
        "\r\n"
    } else if head.ends_with('\n') {
        "\n"
    } else if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let open_line = head.trim_end_matches(['\r', '\n']);
    let indent_len = open_line.len() - open_line.trim_start().len();
    let (indent, fence_and_info) = open_line.split_at(indent_len);
    let ch = fence_and_info.chars().next()?;
    let run = fence_and_info.chars().take_while(|&c| c == ch).count();
    let info = &fence_and_info[run..];
    let source = source.replace("\r\n", "\n");
    let len = fence_len(&source, ch, run);
    let fence: String = std::iter::repeat_n(ch, len).collect();

    let mut out = String::with_capacity(text.len() + source.len() + 8);
    out.push_str(&text[..block.block.start]);
    out.push_str(indent);
    out.push_str(&fence);
    out.push_str(info);
    out.push_str(nl);
    if !source.is_empty() {
        out.push_str(&source.replace('\n', nl));
        out.push_str(nl);
    }
    if block.closed {
        // The closing line keeps its indent.
        let close = &text[block.body.end..block.block.end];
        let close = close.trim_start_matches(['\r', '\n']);
        let close_body = close.trim_start();
        let close_indent = &close[..close.len() - close_body.len()];
        // What follows the fence on its line (spaces, a `\r`) stays.
        let close_rest = close_body.trim_start_matches(ch);
        let close_run = close_body.len() - close_rest.len();
        out.push_str(close_indent);
        if close_run > len {
            out.push_str(&close_body[..close_run]);
        } else {
            out.push_str(&fence);
        }
        out.push_str(close_rest);
        out.push_str(&text[block.block.end..]);
    } else {
        out.push_str(indent);
        out.push_str(&fence);
    }
    Some(out)
}

/// Insert a Mermaid block with `source` on its own lines after the selection's line (as the
/// toolbar inserts blocks). Returns the edit, with the cursor at the block's start, and the
/// new block's index; `None` where a diagram can't go (inside an unclosed code block).
pub fn insert_mermaid_block(
    text: &str,
    sel: Selection,
    source: &str,
) -> Option<(EditResult, usize)> {
    let source = source.replace("\r\n", "\n");
    let source = source.trim_end_matches('\n');
    let fence = "`".repeat(fence_len(source, '`', 3));
    let res = insert_text_block(text, sel, &format!("{fence}mermaid\n{source}\n{fence}"));
    let index = mermaid_blocks(&res.text)
        .iter()
        .position(|b| b.block.start == res.selection.start && b.closed)?;
    (mermaid_blocks(&res.text)[index].source(&res.text) == source).then_some((res, index))
}

/// `text`, with a closing fence added if it ends inside a fenced code block.
pub fn close_open_fence(text: &str) -> String {
    let mut tracker = FenceTracker::new();
    for line in text.split('\n') {
        tracker.classify(line.strip_suffix('\r').unwrap_or(line));
    }
    let Some((ch, len)) = tracker.open_fence() else {
        return text.to_owned();
    };
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = text.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(nl);
    }
    out.extend(std::iter::repeat_n(ch, len));
    out
}

/// A starting point for a new diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagramTemplate {
    pub name: &'static str,
    pub source: &'static str,
}

/// The diagram window's templates, the first being the default for a new diagram.
pub const DIAGRAM_TEMPLATES: &[DiagramTemplate] = &[
    DiagramTemplate {
        name: "Flowchart",
        source: "flowchart TD\n    A[Start] --> B{Decision}\n    B -->|Yes| C[Do it]\n    B -->|No| D[Skip]\n    C --> E[Done]\n    D --> E",
    },
    DiagramTemplate {
        name: "Sequence",
        source: "sequenceDiagram\n    participant U as User\n    participant A as App\n    U->>A: Request\n    A-->>U: Response",
    },
    DiagramTemplate {
        name: "Mind map",
        source: "mindmap\n  root((Topic))\n    Idea A\n      Detail\n    Idea B\n    Idea C",
    },
    DiagramTemplate {
        name: "Timeline",
        source: "timeline\n    title Project\n    Q1 : Research\n    Q2 : Build : Test\n    Q3 : Launch",
    },
    DiagramTemplate {
        name: "State",
        source: "stateDiagram-v2\n    [*] --> Draft\n    Draft --> Review\n    Review --> Published\n    Review --> Draft\n    Published --> [*]",
    },
    DiagramTemplate {
        name: "Class",
        source: "classDiagram\n    class Customer {\n      +name\n      +order()\n    }\n    class Order\n    Customer --> Order",
    },
    DiagramTemplate {
        name: "ER",
        source: "erDiagram\n    CUSTOMER ||--o{ ORDER : places\n    ORDER ||--|{ LINE_ITEM : contains",
    },
    DiagramTemplate {
        name: "Gantt",
        source: "gantt\n    dateFormat YYYY-MM-DD\n    section Plan\n    Research :a1, 2026-01-05, 7d\n    Design   :after a1, 5d",
    },
    DiagramTemplate {
        name: "Pie",
        source: "pie title Market share\n    \"Us\" : 40\n    \"Them\" : 35\n    \"Others\" : 25",
    },
    DiagramTemplate {
        name: "Journey",
        source: "journey\n    title Signing up\n    section Discover\n      Find the site: 4: User\n    section Sign up\n      Fill in the form: 2: User",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "# Plan\n\n```mermaid\ngraph TD\nA-->B\n```\n\ntext\n\n```rust\nfn f() {}\n```\n\n~~~ Mermaid\npie\n\"a\" : 1\n~~~\n";

    #[test]
    fn blocks_are_found_with_their_source() {
        let blocks = mermaid_blocks(NOTE);
        assert_eq!(blocks.len(), 2, "the rust block isn't one");
        assert_eq!(blocks[0].source(NOTE), "graph TD\nA-->B");
        assert_eq!(
            &NOTE[blocks[0].block.clone()],
            "```mermaid\ngraph TD\nA-->B\n```"
        );
        assert_eq!(blocks[1].source(NOTE), "pie\n\"a\" : 1");
        assert!(blocks.iter().all(|b| b.closed));
    }

    #[test]
    fn the_block_at_a_position_includes_its_fences() {
        let at = |needle: &str| mermaid_block_at(NOTE, NOTE.find(needle).unwrap());
        assert_eq!(at("```mermaid"), Some(0));
        assert_eq!(at("A-->B"), Some(0));
        assert_eq!(at("text"), None);
        assert_eq!(at("fn f"), None);
        assert_eq!(at("\"a\""), Some(1));
    }

    #[test]
    fn replacing_a_body_keeps_everything_else() {
        let out = replace_mermaid_body(NOTE, 0, "graph LR\nX-->Y\nY-->Z").unwrap();
        assert_eq!(
            out,
            NOTE.replace("graph TD\nA-->B", "graph LR\nX-->Y\nY-->Z")
        );
        let out = replace_mermaid_body(NOTE, 1, "pie\n\"b\" : 2").unwrap();
        assert!(out.contains("~~~ Mermaid\npie\n\"b\" : 2\n~~~\n"));
        assert_eq!(replace_mermaid_body(NOTE, 2, "x"), None);
        // Emptying a block, then filling it again.
        let empty = replace_mermaid_body(NOTE, 0, "").unwrap();
        assert!(empty.contains("```mermaid\n```"), "{empty}");
        let again = replace_mermaid_body(&empty, 0, "graph TD\nA-->B").unwrap();
        assert_eq!(again, NOTE);
    }

    #[test]
    fn unclosed_and_quoted_blocks() {
        let t = "a\n```mermaid\ngraph TD\nA-->B";
        let b = &mermaid_blocks(t)[0];
        assert!(!b.closed);
        assert_eq!(b.source(t), "graph TD\nA-->B");
        assert_eq!(
            replace_mermaid_body(t, 0, "pie").unwrap(),
            "a\n```mermaid\npie\n```",
            "an unclosed block gets its closing fence"
        );
        assert!(mermaid_blocks("> ```mermaid\n> graph TD\n> ```").is_empty());
    }

    #[test]
    fn crlf_notes_keep_crlf() {
        let t = "x\r\n```mermaid\r\ngraph TD\r\nA-->B\r\n```\r\ny";
        let b = &mermaid_blocks(t)[0];
        assert_eq!(b.source(t), "graph TD\nA-->B");
        let out = replace_mermaid_body(t, 0, "pie\n\"a\" : 1").unwrap();
        assert_eq!(out, "x\r\n```mermaid\r\npie\r\n\"a\" : 1\r\n```\r\ny");
    }

    #[test]
    fn inserting_gives_a_block_on_its_own_lines_and_its_index() {
        let text = "```mermaid\ngraph TD\n```\npara one\nnext";
        let at = text.find("para").unwrap() + 2;
        let (res, index) =
            insert_mermaid_block(text, Selection::cursor(at), "pie\n\"a\" : 1\n").unwrap();
        assert_eq!(
            res.text,
            "```mermaid\ngraph TD\n```\npara one\n\n```mermaid\npie\n\"a\" : 1\n```\n\nnext"
        );
        assert_eq!(index, 1);
        assert_eq!(
            mermaid_blocks(&res.text)[1].source(&res.text),
            "pie\n\"a\" : 1"
        );
    }

    #[test]
    fn a_fence_line_in_the_source_lengthens_the_fences() {
        let t = "```mermaid\nA\n```\n\nafter\n\n```mermaid\nB\n```\n";
        let out = replace_mermaid_body(t, 0, "graph\n```\nX").unwrap();
        assert_eq!(
            out,
            "````mermaid\ngraph\n```\nX\n````\n\nafter\n\n```mermaid\nB\n```\n"
        );
        let blocks = mermaid_blocks(&out);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].source(&out), "graph\n```\nX");
        // Writing it again changes nothing.
        assert_eq!(replace_mermaid_body(&out, 0, "graph\n```\nX").unwrap(), out);
        let (res, _) = insert_mermaid_block("", Selection::cursor(0), "a\n```\nb").unwrap();
        assert_eq!(mermaid_blocks(&res.text)[0].source(&res.text), "a\n```\nb");
    }

    #[test]
    fn no_diagram_goes_inside_an_unclosed_code_block() {
        for t in [
            "```mermaid\nA\n```\n\n```rust\nfn",
            "```mermaid\nA\n```\n~~~\ncode",
            "```mermaid\nA\n```\n    ```\nindented",
        ] {
            assert!(
                insert_mermaid_block(t, Selection::cursor(t.len()), "pie").is_none(),
                "{t:?}"
            );
        }
    }

    #[test]
    fn writing_a_block_its_own_source_changes_nothing() {
        for t in [
            "```mermaid\nA\n\n```",
            "a\r\n\n```mermaid\nA\n```\nb",
            "```mermaid\nA\n```\r\nb",
            "- item\n  ```mermaid\n  A\n  ```\n",
            "~~~ mermaid {x}\nA\n~~~~\n",
        ] {
            let src = mermaid_blocks(t)[0].source(t);
            assert_eq!(replace_mermaid_body(t, 0, &src).unwrap(), t, "{t:?}");
        }
        // An LF block in a note with CRLF elsewhere stays LF.
        let t = "a\r\n\n```mermaid\nA\n```\nb";
        assert_eq!(
            replace_mermaid_body(t, 0, "Z").unwrap(),
            "a\r\n\n```mermaid\nZ\n```\nb"
        );
    }

    #[test]
    fn an_open_fence_is_closed() {
        assert_eq!(close_open_fence("a\n```rust\nfn"), "a\n```rust\nfn\n```");
        assert_eq!(close_open_fence("~~~~\nx\n"), "~~~~\nx\n~~~~");
        assert_eq!(close_open_fence("a\n```\nb\n```"), "a\n```\nb\n```");
        let t = close_open_fence("```mermaid\nA\n```\n```rust\nfn");
        assert!(insert_mermaid_block(&t, Selection::cursor(t.len()), "pie").is_some());
    }

    #[test]
    fn templates_have_unique_names_and_a_header() {
        let mut names: Vec<_> = DIAGRAM_TEMPLATES.iter().map(|t| t.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), DIAGRAM_TEMPLATES.len());
        assert!(
            DIAGRAM_TEMPLATES
                .iter()
                .all(|t| !t.source.trim().is_empty())
        );
    }
}
