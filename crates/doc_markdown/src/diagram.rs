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

/// `text` with block `index`'s source replaced by `source`, or `None` if there's no such
/// block. CRLF text gets CRLF.
pub fn replace_mermaid_body(text: &str, index: usize, source: &str) -> Option<String> {
    let block = mermaid_blocks(text).into_iter().nth(index)?;
    let crlf = text.contains("\r\n");
    let source = source.replace("\r\n", "\n");
    let source = source.strip_suffix('\n').unwrap_or(&source);
    let source = if crlf {
        source.replace('\n', "\r\n")
    } else {
        source.to_owned()
    };
    let nl = if crlf { "\r\n" } else { "\n" };
    let prefix = &text[..block.body.start];
    let rest = &text[block.body.end..];
    let mut out = String::with_capacity(text.len() + source.len() + 2);
    out.push_str(prefix);
    if block.closed {
        // The source, its line ending, then the closing fence's line.
        if !source.is_empty() {
            out.push_str(&source);
            out.push_str(nl);
        }
        out.push_str(rest.strip_prefix(nl).unwrap_or(rest));
    } else {
        // Runs to the end of the text: the opening fence may be its last line.
        if !source.is_empty() && !prefix.ends_with('\n') {
            out.push_str(nl);
        }
        out.push_str(&source);
    }
    Some(out)
}

/// Insert a Mermaid block with `source` on its own lines after the selection's line (as the
/// toolbar inserts blocks). Returns the edit, with the cursor at the block's start, and the
/// new block's index.
pub fn insert_mermaid_block(text: &str, sel: Selection, source: &str) -> (EditResult, usize) {
    let source = source.trim_end_matches('\n');
    let res = insert_text_block(text, sel, &format!("```mermaid\n{source}\n```"));
    let index = mermaid_block_at(&res.text, res.selection.start).unwrap_or(0);
    (res, index)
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
        let out = replace_mermaid_body(NOTE, 0, "graph LR\nX-->Y\nY-->Z\n").unwrap();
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
            "a\n```mermaid\npie"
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
        let (res, index) = insert_mermaid_block(text, Selection::cursor(at), "pie\n\"a\" : 1\n");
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
