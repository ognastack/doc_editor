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
    DiagramTemplate {
        name: "Bar Chart",
        source: "xychart-beta\n    title \"Revenue by quarter\"\n    x-axis [Q1, Q2, Q3, Q4]\n    y-axis \"USD (k)\" 0 --> 120\n    bar [45, 62, 80, 110]",
    },
    DiagramTemplate {
        name: "Line Chart",
        source: "xychart-beta\n    title \"Active users\"\n    x-axis [Jan, Feb, Mar, Apr, May, Jun]\n    y-axis \"Users\" 0 --> 1000\n    line [120, 240, 410, 520, 700, 910]",
    },
    DiagramTemplate {
        name: "Quadrant",
        source: "quadrantChart\n    title Competitors\n    x-axis Low price --> High price\n    y-axis Low quality --> High quality\n    quadrant-1 Premium\n    quadrant-2 Best value\n    quadrant-3 Budget\n    quadrant-4 Overpriced\n    Us: [0.35, 0.8]\n    Acme: [0.75, 0.7]\n    Globex: [0.2, 0.3]",
    },
    DiagramTemplate {
        name: "Sankey",
        source: "sankey-beta\n    Visitors,Sign-ups,400\n    Visitors,Left,600\n    Sign-ups,Paid,120\n    Sign-ups,Free,280",
    },
];

/// The kinds of diagram the window offers items for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramKind {
    Flowchart,
    Sequence,
    Class,
    State,
    Er,
    Gantt,
    Pie,
    Mindmap,
    Timeline,
    Journey,
    XyChart,
    Quadrant,
    Sankey,
}

/// The kind of diagram `source` is, from its header line (after front matter, comments and
/// `%%{init}` directives), if it is one the window offers items for.
pub fn diagram_kind(source: &str) -> Option<DiagramKind> {
    let mut lines = source.lines().map(str::trim);
    let mut in_front_matter = false;
    let mut first = true;
    let header = loop {
        let line = lines.next()?;
        if first && line == "---" {
            in_front_matter = true;
            first = false;
            continue;
        }
        first = false;
        if in_front_matter {
            if line == "---" {
                in_front_matter = false;
            }
            continue;
        }
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        break line;
    };
    let word = header
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()?
        .to_ascii_lowercase();
    Some(match word.as_str() {
        "flowchart" | "graph" => DiagramKind::Flowchart,
        "sequencediagram" => DiagramKind::Sequence,
        "classdiagram" | "classdiagram-v2" => DiagramKind::Class,
        "statediagram" | "statediagram-v2" => DiagramKind::State,
        "erdiagram" => DiagramKind::Er,
        "gantt" => DiagramKind::Gantt,
        "pie" => DiagramKind::Pie,
        "mindmap" => DiagramKind::Mindmap,
        "timeline" => DiagramKind::Timeline,
        "journey" => DiagramKind::Journey,
        "xychart-beta" | "xychart" => DiagramKind::XyChart,
        "quadrantchart" => DiagramKind::Quadrant,
        "sankey-beta" | "sankey" => DiagramKind::Sankey,
        _ => return None,
    })
}

/// Something to add to a diagram with a click: Mermaid lines with placeholders.
///
/// In `lines`, `{id}` is a new node id, `{from}` the node the cursor's line ends at (or the
/// last one above it), `{a}` and `{b}` a sequence diagram's first two participants, and
/// `«text»` the text selected after inserting (the first one), with the guillemets removed.
/// `child` items go one level deeper than the cursor's line (mind maps).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagramItem {
    pub name: &'static str,
    pub help: &'static str,
    pub lines: &'static str,
    pub child: bool,
}

const fn item(name: &'static str, help: &'static str, lines: &'static str) -> DiagramItem {
    DiagramItem {
        name,
        help,
        lines,
        child: false,
    }
}

const FLOWCHART_ITEMS: &[DiagramItem] = &[
    item("Box", "A step", "{id}[«Step»]"),
    item("Rounded", "A rounded step", "{id}(«Step»)"),
    item("Decision", "A question with branches", "{id}{«Question?»}"),
    item("Circle", "A start or end point", "{id}((«Point»))"),
    item("Database", "A data store", "{id}[(«Data»)]"),
    item(
        "Next Step",
        "An arrow from the cursor's step to a new one",
        "{from} --> {id}[«Next step»]",
    ),
    item(
        "Labeled Arrow",
        "An arrow with a label to a new step",
        "{from} -->|«label»| {id}[Next step]",
    ),
    item(
        "Dotted Arrow",
        "A dotted arrow to a new step",
        "{from} -.-> {id}[«Next step»]",
    ),
    item(
        "Group",
        "A subgraph around steps",
        "subgraph «Group»\n    {id}[Step]\nend",
    ),
];

const SEQUENCE_ITEMS: &[DiagramItem] = &[
    item(
        "Participant",
        "Someone or something taking part",
        "participant «Service»",
    ),
    item("Actor", "A person taking part", "actor «User»"),
    item(
        "Message",
        "A message between the first two participants",
        "{a}->>{b}: «Message»",
    ),
    item("Reply", "A reply, as a dashed arrow", "{b}-->>{a}: «Reply»"),
    item("Note", "A note over a participant", "Note over {a}: «Note»"),
    item(
        "Loop",
        "Messages repeated in a loop",
        "loop «Every minute»\n    {a}->>{b}: Check\nend",
    ),
    item(
        "Alternative",
        "Messages that depend on a condition",
        "alt «Success»\n    {b}-->>{a}: OK\nelse Failure\n    {b}-->>{a}: Error\nend",
    ),
];

const CLASS_ITEMS: &[DiagramItem] = &[
    item(
        "Class",
        "A class with a field and a method",
        "class {id} {\n    +«field»\n    +method()\n}",
    ),
    item(
        "Inheritance",
        "A new class inheriting from the cursor's",
        "{from} <|-- {id}",
    ),
    item(
        "Association",
        "A link to a new class",
        "{from} --> {id} : «uses»",
    ),
    item(
        "Composition",
        "A part of the cursor's class",
        "{from} *-- {id} : «has»",
    ),
];

const STATE_ITEMS: &[DiagramItem] = &[
    item("Start", "Where it starts", "[*] --> «First»"),
    item(
        "Transition",
        "From the cursor's state to a new one",
        "{from} --> «Next» : event",
    ),
    item(
        "End",
        "From the cursor's state to the end",
        "{from} --> [*]",
    ),
    item("Choice", "A branch point", "state «check» <<choice>>"),
    item(
        "Note",
        "A note on the cursor's state",
        "note right of {from} : «Note»",
    ),
];

const ER_ITEMS: &[DiagramItem] = &[
    item(
        "Entity",
        "An entity with an attribute",
        "{id} {\n    string «name»\n}",
    ),
    item(
        "One to Many",
        "The cursor's entity has many of a new one",
        "{from} ||--o{ {id} : «has»",
    ),
    item(
        "One to One",
        "The cursor's entity has one of a new one",
        "{from} ||--|| {id} : «has»",
    ),
];

const GANTT_ITEMS: &[DiagramItem] = &[
    item("Section", "A group of tasks", "section «Phase»"),
    item("Task", "A task after the previous one", "«Task» :5d"),
    item("Milestone", "A milestone", "«Milestone» :milestone, 0d"),
];

const PIE_ITEMS: &[DiagramItem] = &[item("Slice", "A slice and its value", "\"«Slice»\" : 10")];

const MINDMAP_ITEMS: &[DiagramItem] = &[
    DiagramItem {
        name: "Child",
        help: "An idea under the cursor's",
        lines: "«Idea»",
        child: true,
    },
    item("Sibling", "An idea beside the cursor's", "«Idea»"),
];

const TIMELINE_ITEMS: &[DiagramItem] = &[
    item("Event", "A period and what happened", "«Period» : Event"),
    item("Section", "A group of periods", "section «Era»"),
];

const JOURNEY_ITEMS: &[DiagramItem] = &[
    item("Section", "A stage of the journey", "section «Stage»"),
    item("Task", "A task, its score (1–5) and who", "«Task»: 3: Me"),
];

const XYCHART_ITEMS: &[DiagramItem] = &[
    item(
        "Bar Series",
        "A series of bars, one value per x-axis label",
        "bar [«10, 20, 30, 40»]",
    ),
    item(
        "Line Series",
        "A line, one value per x-axis label",
        "line [«10, 20, 30, 40»]",
    ),
    item("Title", "The chart's title", "title \"«Title»\""),
];

const QUADRANT_ITEMS: &[DiagramItem] = &[
    item(
        "Point",
        "A point at x, y (each from 0 to 1)",
        "«Item»: [0.5, 0.5]",
    ),
    item(
        "Quadrant Names",
        "Names for the four quadrants",
        "quadrant-1 «Top right»\nquadrant-2 Top left\nquadrant-3 Bottom left\nquadrant-4 Bottom right",
    ),
];

const SANKEY_ITEMS: &[DiagramItem] = &[item(
    "Flow",
    "A flow from one node to another, and its size",
    "«Source»,Target,10",
)];

/// The items for a kind of diagram.
pub fn diagram_items(kind: DiagramKind) -> &'static [DiagramItem] {
    match kind {
        DiagramKind::Flowchart => FLOWCHART_ITEMS,
        DiagramKind::Sequence => SEQUENCE_ITEMS,
        DiagramKind::Class => CLASS_ITEMS,
        DiagramKind::State => STATE_ITEMS,
        DiagramKind::Er => ER_ITEMS,
        DiagramKind::Gantt => GANTT_ITEMS,
        DiagramKind::Pie => PIE_ITEMS,
        DiagramKind::Mindmap => MINDMAP_ITEMS,
        DiagramKind::Timeline => TIMELINE_ITEMS,
        DiagramKind::Journey => JOURNEY_ITEMS,
        DiagramKind::XyChart => XYCHART_ITEMS,
        DiagramKind::Quadrant => QUADRANT_ITEMS,
        DiagramKind::Sankey => SANKEY_ITEMS,
    }
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The identifier `s` starts with.
fn leading_ident(s: &str) -> &str {
    let end = s.find(|c: char| !is_ident_char(c)).unwrap_or(s.len());
    &s[..end]
}

/// Whether `word` appears in `source` as a whole word.
fn has_word(source: &str, word: &str) -> bool {
    source.split(|c: char| !is_ident_char(c)).any(|w| w == word)
}

/// The first of `prefix1`, `prefix2`… not already a word in `source`.
fn fresh_id(source: &str, prefix: &str) -> String {
    (1..)
        .map(|n| format!("{prefix}{n}"))
        .find(|id| !has_word(source, id))
        .expect("an unused id")
}

/// The node a line ends at: the identifier after its last arrow (or its only one).
fn line_target(line: &str, kind: DiagramKind) -> Option<String> {
    let line = line.trim();
    let arrows: &[&str] = match kind {
        DiagramKind::Flowchart => &["-->", "-.->", "==>", "---", "-.-", "--o", "--x"],
        DiagramKind::State => &["-->"],
        DiagramKind::Class => &["<|--", "*--", "o--", "-->", "..>", "..|>", "--", ".."],
        DiagramKind::Er => &["||--o{", "||--|{", "||--||", "}o--o{", "|o--o{", "--"],
        _ => return None,
    };
    let mut rest = line;
    while let Some((at, len)) = arrows
        .iter()
        .filter_map(|a| rest.rfind(a).map(|i| (i, a.len())))
        .max_by_key(|&(i, len)| (i + len, len))
    {
        let after = rest[at + len..].trim_start();
        // A flowchart label: `-->|yes| B`.
        let after = match after.strip_prefix('|') {
            Some(label) => label.split_once('|').map_or("", |(_, r)| r).trim_start(),
            None => after,
        };
        // A class or ER relation's cardinality: `"1" --> "*" B`.
        let after = after
            .trim_start_matches(|c: char| c == '"' || c == '*' || c.is_ascii_digit() || c == ' ');
        let id = leading_ident(after);
        if !id.is_empty() {
            return Some(id.to_owned());
        }
        rest = &rest[..at];
    }
    let first = match kind {
        DiagramKind::Class => line.strip_prefix("class ").unwrap_or(line).trim_start(),
        DiagramKind::State => line.strip_prefix("state ").unwrap_or(line).trim_start(),
        _ => line,
    };
    let id = leading_ident(first);
    let keyword = matches!(
        id.to_ascii_lowercase().as_str(),
        "" | "flowchart"
            | "graph"
            | "subgraph"
            | "end"
            | "classdiagram"
            | "statediagram"
            | "erdiagram"
            | "direction"
            | "style"
            | "classdef"
            | "linkstyle"
            | "note"
            | "click"
    ) || id.starts_with("stateDiagram");
    (!keyword).then(|| id.to_owned())
}

/// A sequence diagram's participants, in order of appearance.
fn participants(source: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        let name = name.trim();
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    };
    for line in source.lines().map(str::trim) {
        if let Some(rest) = line
            .strip_prefix("participant ")
            .or_else(|| line.strip_prefix("actor "))
        {
            add(rest.split(" as ").next().unwrap_or(rest));
        } else if let Some((from, rest)) = line.split_once("->") {
            add(from.trim_end_matches(['-', '<', '+']));
            let to = rest.trim_start_matches(['>', '-', 'x', ')', '+']);
            add(to.split(':').next().unwrap_or(to));
        }
    }
    out
}

/// Add `item` to `source` on a new line after the cursor's line, indented like the diagram's
/// lines, with fresh ids. Returns the new source and the selection (the item's first «text»).
pub fn insert_diagram_item(
    source: &str,
    cursor: usize,
    kind: DiagramKind,
    item: &DiagramItem,
) -> (String, Selection) {
    let cursor = crate::editor_ops::snap_char_boundary(source, cursor.min(source.len()));
    let line_start = source[..cursor].rfind('\n').map_or(0, |i| i + 1);
    let line_end = source[cursor..]
        .find('\n')
        .map_or(source.len(), |i| cursor + i);
    let line = &source[line_start..line_end];
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    let is_header = diagram_kind(line).is_some() && source[..line_start].trim().is_empty();
    // Body lines' indent: the cursor's line's, or (on the header) the next line's, or four.
    let body_indent = if is_header || line.trim().is_empty() {
        source[line_end..]
            .lines()
            .find(|l| !l.trim().is_empty())
            .map(indent_of)
            .filter(|&n| n > 0)
            .unwrap_or(4)
    } else {
        indent_of(line)
    };
    let indent = " ".repeat(if item.child && !is_header {
        body_indent + 2
    } else {
        body_indent
    });

    let prefix = match kind {
        DiagramKind::Class => "Class",
        DiagramKind::Er => "ENTITY",
        _ => "N",
    };
    let id = fresh_id(source, prefix);
    let from = || {
        let lines_up_to_cursor = source[..line_end].lines().rev();
        lines_up_to_cursor
            .filter_map(|l| line_target(l, kind))
            .next()
            .unwrap_or_else(|| fresh_id(&format!("{source} {id}"), prefix))
    };
    let people = participants(source);
    let a = people.first().cloned().unwrap_or_else(|| "A".to_owned());
    let b = people.get(1).cloned().unwrap_or_else(|| "B".to_owned());
    let mut text = item.lines.replace("{id}", &id);
    if text.contains("{from}") {
        text = text.replace("{from}", &from());
    }
    let text = text.replace("{a}", &a).replace("{b}", &b);

    // Indent every line, and find the first «placeholder».
    let mut body = String::new();
    let mut selection: Option<(usize, usize)> = None;
    for (n, l) in text.split('\n').enumerate() {
        if n > 0 {
            body.push('\n');
        }
        body.push_str(&indent);
        let mut rest = l;
        while let Some(open) = rest.find('«') {
            body.push_str(&rest[..open]);
            let after = &rest[open + '«'.len_utf8()..];
            let close = after.find('»').unwrap_or(after.len());
            let start = body.len();
            body.push_str(&after[..close]);
            if selection.is_none() {
                selection = Some((start, body.len()));
            }
            rest = after.get(close + '»'.len_utf8()..).unwrap_or("");
        }
        body.push_str(rest);
    }

    let mut out = String::with_capacity(source.len() + body.len() + 1);
    out.push_str(&source[..line_end]);
    // On an empty line, the item takes it; else it goes on the next line.
    let at = if line.trim().is_empty() && line_end > 0 || source.is_empty() {
        out.truncate(line_start);
        line_start
    } else {
        out.push('\n');
        line_end + 1
    };
    out.push_str(&body);
    out.push_str(&source[line_end..]);
    let (s, e) = selection.unwrap_or((body.len(), body.len()));
    (
        out,
        Selection {
            start: at + s,
            end: at + e,
        },
    )
}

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

    fn add(source: &str, cursor: usize, name: &str) -> (String, String) {
        let kind = diagram_kind(source).unwrap();
        let item = diagram_items(kind).iter().find(|i| i.name == name).unwrap();
        let (out, sel) = insert_diagram_item(source, cursor, kind, item);
        let selected = out[sel.start..sel.end].to_owned();
        (out, selected)
    }

    #[test]
    fn the_kind_comes_from_the_header() {
        assert_eq!(diagram_kind("graph LR\nA"), Some(DiagramKind::Flowchart));
        assert_eq!(
            diagram_kind("---\ntitle: x\n---\n%% c\n\nsequenceDiagram"),
            Some(DiagramKind::Sequence)
        );
        assert_eq!(diagram_kind("pie title Pets"), Some(DiagramKind::Pie));
        assert_eq!(diagram_kind("stateDiagram-v2"), Some(DiagramKind::State));
        assert_eq!(diagram_kind("kanban"), None);
        assert_eq!(diagram_kind(""), None);
    }

    #[test]
    fn flowchart_items_chain_from_the_cursors_step() {
        let src = "flowchart TD\n    A[Start] --> B{Ok?}";
        let (out, sel) = add(src, src.len(), "Next Step");
        assert_eq!(
            out,
            "flowchart TD\n    A[Start] --> B{Ok?}\n    B --> N1[Next step]"
        );
        assert_eq!(sel, "Next step");
        // Clicking again goes on from the new step, with a new id.
        let (out, _) = add(&out, out.len(), "Next Step");
        assert!(out.ends_with("\n    N1 --> N2[Next step]"), "{out}");
        let (out, sel) = add(&out, out.len(), "Labeled Arrow");
        assert!(out.ends_with("\n    N2 -->|label| N3[Next step]"), "{out}");
        assert_eq!(sel, "label");
        // From the header: the first body line, indented like the others.
        let (out, sel) = add(src, 3, "Decision");
        assert_eq!(
            out,
            "flowchart TD\n    N1{Question?}\n    A[Start] --> B{Ok?}"
        );
        assert_eq!(sel, "Question?");
        let (out, _) = add("graph LR\n", 9, "Group");
        assert_eq!(
            out,
            "graph LR\n    subgraph Group\n        N1[Step]\n    end"
        );
    }

    #[test]
    fn sequence_items_use_its_participants() {
        let src = "sequenceDiagram\n    participant U as User\n    actor Bob\n";
        let (out, sel) = add(src, src.len(), "Message");
        assert_eq!(sel, "Message");
        assert!(
            out.ends_with("    actor Bob\n    U->>Bob: Message"),
            "{out}"
        );
        let (out, _) = add("sequenceDiagram", 3, "Reply");
        assert_eq!(out, "sequenceDiagram\n    B-->>A: Reply");
        assert_eq!(
            participants("sequenceDiagram\nA->>+B: hi\nB-->>-A: ok"),
            ["A", "B"]
        );
    }

    #[test]
    fn other_kinds_get_their_items() {
        let (out, _) = add("classDiagram\n  class Animal", 20, "Inheritance");
        assert_eq!(out, "classDiagram\n  class Animal\n  Animal <|-- Class1");
        let (out, _) = add("stateDiagram-v2\n    [*] --> Draft", 30, "End");
        assert!(out.ends_with("    Draft --> [*]"), "{out}");
        let (out, _) = add(
            "erDiagram\n    CUSTOMER ||--o{ ORDER : places",
            40,
            "One to Many",
        );
        assert!(out.ends_with("    ORDER ||--o{ ENTITY1 : has"), "{out}");
        let src = "mindmap\n  root((Topic))\n    Idea";
        let (out, sel) = add(src, src.len(), "Child");
        assert_eq!(out, format!("{src}\n      Idea"));
        assert_eq!(sel, "Idea");
        let (out, _) = add("pie\n", 4, "Slice");
        assert_eq!(out, "pie\n    \"Slice\" : 10");
        for kind in [
            DiagramKind::Flowchart,
            DiagramKind::Sequence,
            DiagramKind::Class,
            DiagramKind::State,
            DiagramKind::Er,
            DiagramKind::Gantt,
            DiagramKind::Pie,
            DiagramKind::Mindmap,
            DiagramKind::Timeline,
            DiagramKind::Journey,
            DiagramKind::XyChart,
            DiagramKind::Quadrant,
            DiagramKind::Sankey,
        ] {
            for item in diagram_items(kind) {
                let (out, sel) = insert_diagram_item("x\n", 1, kind, item);
                assert!(
                    !out.contains(['«', '»'])
                        && ["{id}", "{from}", "{a}", "{b}"]
                            .iter()
                            .all(|p| !out.contains(p)),
                    "a placeholder is left: {out}"
                );
                assert!(sel.start <= sel.end && sel.end <= out.len());
            }
        }
    }

    #[test]
    fn chart_items_go_in_like_the_charts_lines() {
        assert_eq!(
            diagram_kind("xychart-beta\n  bar [1]"),
            Some(DiagramKind::XyChart)
        );
        assert_eq!(diagram_kind("quadrantChart"), Some(DiagramKind::Quadrant));
        assert_eq!(diagram_kind("sankey-beta"), Some(DiagramKind::Sankey));
        let src = "xychart-beta\n    x-axis [a, b]\n    bar [1, 2]";
        let (out, sel) = add(src, src.len(), "Line Series");
        assert_eq!(out, format!("{src}\n    line [10, 20, 30, 40]"));
        assert_eq!(sel, "10, 20, 30, 40");
        let src = "sankey-beta\n    A,B,10";
        let (out, sel) = add(src, src.len(), "Flow");
        assert_eq!(out, format!("{src}\n    Source,Target,10"));
        assert_eq!(sel, "Source");
        let (out, _) = add("quadrantChart\n", 14, "Point");
        assert_eq!(out, "quadrantChart\n    Item: [0.5, 0.5]");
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
