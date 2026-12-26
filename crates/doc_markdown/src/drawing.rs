//! Drawings: a few lines, shapes and colours, kept as an SVG file in the vault and shown in a
//! note as a picture (`![](Drawings/Drawing-….svg)`). The SVG is ordinary, so any app shows
//! it; the shapes are also kept in it as data (`<metadata>`), so the editor can open it again.
//! Pure rules: the model, the SVG it writes and reads, hit testing, and the note edits.

use serde::{Deserialize, Serialize};

use crate::editor_ops::{EditResult, Selection};
use crate::fence::{FenceLine, FenceTracker};

/// Where new drawings are saved, from the vault's top.
pub const DRAWINGS_FOLDER: &str = "Drawings";

/// A new drawing's size, in drawing units (the SVG's pixels).
pub const DEFAULT_SIZE: (f32, f32) = (960.0, 600.0);

/// The most shapes a drawing keeps, and points a stroke keeps: a file the editor writes
/// stays small, and one it reads can't make it draw forever.
pub const MAX_ITEMS: usize = 5_000;
pub const MAX_POINTS: usize = 20_000;

/// The colours offered, as `#rrggbb`.
pub const PALETTE: &[(&str, &str)] = &[
    ("Black", "#1f2328"),
    ("Grey", "#8b949e"),
    ("Red", "#e5484d"),
    ("Orange", "#f76b15"),
    ("Yellow", "#f5d90a"),
    ("Green", "#30a46c"),
    ("Blue", "#0090ff"),
    ("Purple", "#8e4ec6"),
];

/// Line widths offered, in drawing units.
pub const WIDTHS: &[(&str, f32)] = &[("Thin", 2.0), ("Medium", 4.0), ("Thick", 8.0)];

/// What a shape is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    /// Freehand: every point the pointer passed.
    Pen,
    /// A straight line from the first point to the last.
    Line,
    /// A line with a head at its last point.
    Arrow,
    /// A box between two corners.
    Rect,
    /// An ellipse in the box between two corners.
    Ellipse,
}

impl Tool {
    /// The tools in toolbar order, with their names.
    pub const ALL: [(Tool, &'static str); 5] = [
        (Tool::Pen, "Pen"),
        (Tool::Line, "Line"),
        (Tool::Arrow, "Arrow"),
        (Tool::Rect, "Rectangle"),
        (Tool::Ellipse, "Ellipse"),
    ];

    /// Whether the shape is made of its first and last points only.
    pub fn two_point(self) -> bool {
        !matches!(self, Tool::Pen)
    }

    /// Whether the shape can be filled.
    pub fn fillable(self) -> bool {
        matches!(self, Tool::Rect | Tool::Ellipse)
    }
}

/// One shape of a drawing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub tool: Tool,
    /// Drawing units. A pen keeps every point, the others two (a start and an end).
    pub points: Vec<[f32; 2]>,
    /// `#rrggbb`.
    pub color: String,
    pub width: f32,
    /// A box or ellipse filled with its colour (a pale wash of it, so lines on top show).
    #[serde(default)]
    pub fill: bool,
}

impl Item {
    pub fn new(tool: Tool, at: [f32; 2], color: &str, width: f32, fill: bool) -> Self {
        Self {
            tool,
            points: vec![at],
            color: color.to_owned(),
            width,
            fill: fill && tool.fillable(),
        }
    }

    /// The pointer moved to `at` while drawing this shape.
    pub fn extend(&mut self, at: [f32; 2]) {
        if self.tool.two_point() {
            self.points.truncate(1);
            self.points.push(at);
            return;
        }
        // A point too near the last one adds nothing but size.
        if let Some(last) = self.points.last()
            && dist(*last, at) < 1.0
        {
            return;
        }
        if self.points.len() < MAX_POINTS {
            self.points.push(at);
        }
    }

    /// Whether the shape is worth keeping (a click with a line tool draws nothing).
    pub fn is_visible(&self) -> bool {
        match self.tool {
            Tool::Pen => !self.points.is_empty(),
            _ => self.points.len() >= 2 && dist(self.points[0], self.points[1]) >= 2.0,
        }
    }

    /// The first and last points (the corners of a box, the ends of a line).
    pub fn ends(&self) -> ([f32; 2], [f32; 2]) {
        let a = self.points.first().copied().unwrap_or_default();
        let b = self.points.last().copied().unwrap_or(a);
        (a, b)
    }

    /// The arrow's head: two short lines back from the end.
    pub fn arrow_head(&self) -> Option<([f32; 2], [f32; 2])> {
        let (a, b) = self.ends();
        let len = dist(a, b);
        if len < 1.0 {
            return None;
        }
        let size = (self.width * 3.0 + 6.0).min(len * 0.6);
        let (ux, uy) = ((b[0] - a[0]) / len, (b[1] - a[1]) / len);
        let back = [b[0] - ux * size, b[1] - uy * size];
        let (px, py) = (-uy * size * 0.55, ux * size * 0.55);
        Some(([back[0] + px, back[1] + py], [back[0] - px, back[1] - py]))
    }

    /// Whether `p` is on the shape's line, within `slop` drawing units.
    pub fn hit(&self, p: [f32; 2], slop: f32) -> bool {
        let reach = slop + self.width / 2.0;
        let (a, b) = self.ends();
        match self.tool {
            Tool::Pen => {
                if self.points.len() == 1 {
                    return dist(a, p) <= reach;
                }
                self.points
                    .windows(2)
                    .any(|w| seg_dist(p, w[0], w[1]) <= reach)
            }
            Tool::Line | Tool::Arrow => seg_dist(p, a, b) <= reach,
            Tool::Rect => {
                let (x0, y0, x1, y1) = corners(a, b);
                let inside = p[0] >= x0 && p[0] <= x1 && p[1] >= y0 && p[1] <= y1;
                if self.fill && inside {
                    return true;
                }
                let edges = [
                    ([x0, y0], [x1, y0]),
                    ([x1, y0], [x1, y1]),
                    ([x1, y1], [x0, y1]),
                    ([x0, y1], [x0, y0]),
                ];
                edges.iter().any(|(s, e)| seg_dist(p, *s, *e) <= reach)
            }
            Tool::Ellipse => {
                let (x0, y0, x1, y1) = corners(a, b);
                let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                let (rx, ry) = (((x1 - x0) / 2.0).max(0.5), ((y1 - y0) / 2.0).max(0.5));
                let (dx, dy) = ((p[0] - cx) / rx, (p[1] - cy) / ry);
                let r = (dx * dx + dy * dy).sqrt();
                if self.fill && r <= 1.0 {
                    return true;
                }
                // Distance from the outline, roughly, in units.
                (r - 1.0).abs() * rx.min(ry) <= reach
            }
        }
    }

    /// Points along a pen stroke, smoothed: a curve through the middles of its segments.
    /// Each entry is `(control, end)` of a quadratic piece after moving to the first point.
    pub fn smooth(&self) -> Vec<([f32; 2], [f32; 2])> {
        let p = &self.points;
        if p.len() < 3 {
            return p.iter().skip(1).map(|q| (*q, *q)).collect();
        }
        let mid = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let mut out = Vec::with_capacity(p.len());
        out.push((p[0], mid(p[0], p[1])));
        for i in 1..p.len() - 1 {
            out.push((p[i], mid(p[i], p[i + 1])));
        }
        let last = p[p.len() - 1];
        out.push((last, last));
        out
    }
}

/// A drawing: its size and its shapes, bottom first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drawing {
    pub width: f32,
    pub height: f32,
    pub items: Vec<Item>,
}

impl Default for Drawing {
    fn default() -> Self {
        Self {
            width: DEFAULT_SIZE.0,
            height: DEFAULT_SIZE.1,
            items: Vec::new(),
        }
    }
}

impl Drawing {
    /// The topmost shape under `p`, if any.
    pub fn item_at(&self, p: [f32; 2], slop: f32) -> Option<usize> {
        self.items.iter().rposition(|it| it.hit(p, slop))
    }

    /// The drawing kept to what the editor can draw: a sane size, known colours' format,
    /// finite points, and limits on how much there is.
    fn sanitized(mut self) -> Option<Self> {
        if !(self.width.is_finite() && self.height.is_finite()) {
            return None;
        }
        self.width = self.width.clamp(16.0, 8_000.0);
        self.height = self.height.clamp(16.0, 8_000.0);
        self.items.truncate(MAX_ITEMS);
        self.items.retain_mut(|it| {
            it.points.truncate(MAX_POINTS);
            it.points.retain(|p| {
                p[0].is_finite() && p[1].is_finite() && p[0].abs() < 1e6 && p[1].abs() < 1e6
            });
            if !it.width.is_finite() {
                it.width = 4.0;
            }
            it.width = it.width.clamp(0.5, 64.0);
            if parse_hex(&it.color).is_none() {
                it.color = PALETTE[0].1.to_owned();
            }
            it.fill &= it.tool.fillable();
            !it.points.is_empty()
        });
        Some(self)
    }
}

/// `#rrggbb` as its three bytes.
pub fn parse_hex(color: &str) -> Option<[u8; 3]> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Distance from `p` to the segment `a`–`b`.
fn seg_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    if len2 <= f32::EPSILON {
        return dist(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    dist(p, [a[0] + t * dx, a[1] + t * dy])
}

/// The box between two corners as `(left, top, right, bottom)`.
pub fn corners(a: [f32; 2], b: [f32; 2]) -> (f32, f32, f32, f32) {
    (
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    )
}

/// A number for SVG: short, never `NaN`.
fn num(v: f32) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = format!("{:.1}", v);
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

/// Text safe inside XML.
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The marker around the shapes' data in the SVG.
const DATA_OPEN: &str = "<doc-drawing version=\"1\">";
const DATA_CLOSE: &str = "</doc-drawing>";

/// The drawing as an SVG file: a white page, its shapes, and their data so it can be
/// edited again.
pub fn to_svg(d: &Drawing) -> String {
    let (w, h) = (num(d.width), num(d.height));
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n"
    );
    out.push_str(&format!(
        "<rect width=\"{w}\" height=\"{h}\" fill=\"#ffffff\"/>\n"
    ));
    for it in &d.items {
        let color = if parse_hex(&it.color).is_some() {
            it.color.as_str()
        } else {
            PALETTE[0].1
        };
        let stroke = format!(
            "stroke=\"{color}\" stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"",
            num(it.width)
        );
        let fill = if it.fill {
            format!("fill=\"{color}\" fill-opacity=\"0.25\"")
        } else {
            "fill=\"none\"".to_owned()
        };
        let (a, b) = it.ends();
        match it.tool {
            Tool::Pen => {
                if it.points.len() == 1 {
                    // A dot.
                    out.push_str(&format!(
                        "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{color}\"/>\n",
                        num(a[0]),
                        num(a[1]),
                        num(it.width / 2.0)
                    ));
                    continue;
                }
                let mut path = format!("M{} {}", num(a[0]), num(a[1]));
                for (c, e) in it.smooth() {
                    path.push_str(&format!(
                        " Q{} {} {} {}",
                        num(c[0]),
                        num(c[1]),
                        num(e[0]),
                        num(e[1])
                    ));
                }
                out.push_str(&format!("<path d=\"{path}\" fill=\"none\" {stroke}/>\n"));
            }
            Tool::Line => out.push_str(&format!(
                "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" {stroke}/>\n",
                num(a[0]),
                num(a[1]),
                num(b[0]),
                num(b[1])
            )),
            Tool::Arrow => {
                let mut path = format!("M{} {} L{} {}", num(a[0]), num(a[1]), num(b[0]), num(b[1]));
                if let Some((l, r)) = it.arrow_head() {
                    path.push_str(&format!(
                        " M{} {} L{} {} L{} {}",
                        num(l[0]),
                        num(l[1]),
                        num(b[0]),
                        num(b[1]),
                        num(r[0]),
                        num(r[1])
                    ));
                }
                out.push_str(&format!("<path d=\"{path}\" fill=\"none\" {stroke}/>\n"));
            }
            Tool::Rect => {
                let (x0, y0, x1, y1) = corners(a, b);
                out.push_str(&format!(
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"2\" {fill} {stroke}/>\n",
                    num(x0),
                    num(y0),
                    num(x1 - x0),
                    num(y1 - y0)
                ));
            }
            Tool::Ellipse => {
                let (x0, y0, x1, y1) = corners(a, b);
                out.push_str(&format!(
                    "<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\" {fill} {stroke}/>\n",
                    num((x0 + x1) / 2.0),
                    num((y0 + y1) / 2.0),
                    num((x1 - x0) / 2.0),
                    num((y1 - y0) / 2.0)
                ));
            }
        }
    }
    let data = serde_json::to_string(d).unwrap_or_default();
    out.push_str(&format!(
        "<metadata>{DATA_OPEN}{}{DATA_CLOSE}</metadata>\n</svg>\n",
        xml_escape(&data)
    ));
    out
}

/// A drawing the editor wrote, read back from its SVG. `None` for any other SVG (the editor
/// doesn't open pictures it can't redraw exactly).
pub fn from_svg(svg: &str) -> Option<Drawing> {
    let start = svg.find(DATA_OPEN)? + DATA_OPEN.len();
    let end = start + svg[start..].find(DATA_CLOSE)?;
    let data = xml_unescape(&svg[start..end]);
    serde_json::from_str::<Drawing>(&data).ok()?.sanitized()
}

/// A vault file name for a new drawing: `Drawing-<stamp>.svg`, or `Drawing-<stamp>-<n>.svg`
/// when that is taken.
pub fn drawing_file_name(stamp: &str, n: usize) -> String {
    if n <= 1 {
        format!("Drawing-{stamp}.svg")
    } else {
        format!("Drawing-{stamp}-{n}.svg")
    }
}

/// The picture link a note gets for a drawing at vault path `rel`.
pub fn drawing_markdown(rel: &str) -> String {
    let rel = rel.replace('\\', "/");
    if rel.contains([' ', '(', ')', '<', '>']) {
        format!("![Drawing](<{rel}>)")
    } else {
        format!("![Drawing]({rel})")
    }
}

/// The SVG picture linked on the line at byte `at` of `text` (outside code), if any: the
/// path as written, the drawing the cursor is on.
pub fn drawing_link_at(text: &str, at: usize) -> Option<String> {
    let at = at.min(text.len());
    let mut fences = FenceTracker::new();
    let mut pos = 0usize;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let kind = fences.classify(line);
        let end = pos + line.len();
        if at >= pos && at <= end {
            if kind != FenceLine::Outside {
                return None;
            }
            return svg_links(line)
                .into_iter()
                .min_by_key(|(range, _)| {
                    let rel = at - pos;
                    if rel < range.start {
                        range.start - rel
                    } else {
                        rel.saturating_sub(range.end)
                    }
                })
                .map(|(_, p)| p);
        }
        pos += raw.len();
    }
    None
}

/// `![…](….svg)` pictures on one line: where each is, and its path.
fn svg_links(line: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = line[from..].find("![") {
        let start = from + rel;
        let Some(close) = line[start..].find("](") else {
            break;
        };
        let target_start = start + close + 2;
        let rest = &line[target_start..];
        let (target, len) = if let Some(inner) = rest.strip_prefix('<') {
            match inner.find('>') {
                Some(e) if inner[e + 1..].starts_with(')') => (&inner[..e], e + 3),
                _ => {
                    from = target_start;
                    continue;
                }
            }
        } else {
            match rest.find(')') {
                Some(e) => (rest[..e].split_whitespace().next().unwrap_or(""), e + 1),
                None => break,
            }
        };
        let end = target_start + len;
        if target.to_ascii_lowercase().ends_with(".svg")
            && !target.contains("://")
            && !target.is_empty()
        {
            out.push((start..end, target.to_owned()));
        }
        from = end.max(start + 2);
    }
    out
}

/// Put `link` on a line of its own at the cursor (after the cursor's line when it has text),
/// with blank lines around it as a paragraph needs. `None` inside a code block.
pub fn insert_drawing_link(text: &str, sel: Selection, link: &str) -> Option<EditResult> {
    let sel = sel.normalized(text);
    let at = sel.end;
    let mut fences = FenceTracker::new();
    let mut pos = 0usize;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let kind = fences.classify(line);
        if at >= pos && at <= pos + line.len() && kind != FenceLine::Outside {
            return None;
        }
        pos += raw.len();
    }
    let line_start = text[..at].rfind('\n').map_or(0, |p| p + 1);
    let line_end = text[at..].find('\n').map_or(text.len(), |p| at + p);
    let line = &text[line_start..line_end];
    let (insert_at, mut before) = if line.trim().is_empty() {
        (line_start, String::new())
    } else {
        (line_end, "\n".to_owned())
    };
    // A blank line between it and text above.
    let above = &text[..insert_at];
    let above_trim = above.trim_end_matches(['\n', '\r']);
    if !above_trim.is_empty() {
        let newlines = above.len() - above_trim.len() + before.len();
        for _ in newlines..2 {
            before.push('\n');
        }
    }
    let after_text = if line.trim().is_empty() {
        &text[line_end..]
    } else {
        &text[insert_at..]
    };
    let mut after = String::new();
    let rest = after_text.trim_start_matches(['\n', '\r']);
    if !rest.is_empty() {
        let newlines = after_text.len() - rest.len();
        for _ in newlines..2 {
            after.push('\n');
        }
    } else if after_text.is_empty() {
        after.push('\n');
    }
    let mut out = String::with_capacity(text.len() + link.len() + 4);
    out.push_str(&text[..insert_at]);
    out.push_str(&before);
    out.push_str(link);
    let cursor = out.len();
    out.push_str(&after);
    out.push_str(after_text);
    Some(EditResult {
        text: out,
        selection: Selection {
            start: cursor,
            end: cursor,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Drawing {
        let mut pen = Item::new(Tool::Pen, [10.0, 10.0], "#e5484d", 4.0, false);
        for p in [[20.0, 15.0], [30.0, 30.0], [45.0, 32.0]] {
            pen.extend(p);
        }
        let mut rect = Item::new(Tool::Rect, [100.0, 100.0], "#0090ff", 2.0, true);
        rect.extend([50.0, 200.0]);
        let mut arrow = Item::new(Tool::Arrow, [300.0, 300.0], "#1f2328", 4.0, false);
        arrow.extend([400.0, 350.0]);
        let mut ellipse = Item::new(Tool::Ellipse, [500.0, 100.0], "#30a46c", 8.0, false);
        ellipse.extend([600.0, 160.0]);
        let mut line = Item::new(Tool::Line, [0.0, 590.0], "#8e4ec6", 2.0, true);
        line.extend([900.0, 590.0]);
        Drawing {
            items: vec![pen, rect, arrow, ellipse, line],
            ..Drawing::default()
        }
    }

    #[test]
    fn a_drawing_round_trips_through_its_svg() {
        let d = sample();
        let svg = to_svg(&d);
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"960\""));
        assert!(svg.contains("<path d=\"M10 10 Q"), "{svg}");
        assert!(
            svg.contains("<rect x=\"50\" y=\"100\" width=\"50\" height=\"100\""),
            "{svg}"
        );
        assert!(svg.contains("fill-opacity=\"0.25\""));
        assert!(svg.contains("<ellipse cx=\"550\" cy=\"130\" rx=\"50\" ry=\"30\""));
        assert!(!svg.contains("NaN"));
        assert_eq!(from_svg(&svg), Some(d.clone()));
        // A line can't be filled.
        assert!(!d.items[4].fill);
        // Any other SVG isn't a drawing.
        assert_eq!(from_svg("<svg><rect/></svg>"), None);
        assert_eq!(from_svg(&svg.replace("\"items\"", "\"x\"")), None);
    }

    #[test]
    fn read_drawings_are_kept_sane() {
        let svg = format!(
            "<svg>{DATA_OPEN}{}{DATA_CLOSE}</svg>",
            xml_escape(
                r##"{"width":1e9,"height":-5,"items":[
                {"tool":"pen","points":[[1,2],[1e30,3]],"color":"red\"/><script>","width":1e9},
                {"tool":"line","points":[],"color":"#000000","width":2}]}"##
            )
        );
        let d = from_svg(&svg).unwrap();
        assert_eq!((d.width, d.height), (8_000.0, 16.0));
        assert_eq!(d.items.len(), 1, "the empty line is dropped");
        assert_eq!(d.items[0].points, vec![[1.0, 2.0]]);
        assert_eq!(
            d.items[0].color, PALETTE[0].1,
            "a colour that isn't #rrggbb"
        );
        assert_eq!(d.items[0].width, 64.0);
        assert!(!to_svg(&d).contains("script"));
    }

    #[test]
    fn shapes_are_hit_on_their_lines() {
        let d = sample();
        assert_eq!(d.item_at([20.0, 15.0], 3.0), Some(0), "on the pen stroke");
        assert_eq!(
            d.item_at([75.0, 150.0], 3.0),
            Some(1),
            "inside a filled box"
        );
        assert_eq!(d.item_at([350.0, 325.0], 3.0), Some(2), "on the arrow");
        assert_eq!(
            d.item_at([550.0, 130.0], 3.0),
            None,
            "inside an empty ellipse"
        );
        assert_eq!(d.item_at([600.0, 130.0], 3.0), Some(3), "on its outline");
        assert_eq!(d.item_at([800.0, 50.0], 3.0), None);
    }

    #[test]
    fn strokes_record_what_the_pointer_did() {
        let mut pen = Item::new(Tool::Pen, [0.0, 0.0], "#000000", 2.0, false);
        pen.extend([0.2, 0.2]);
        assert_eq!(pen.points.len(), 1, "too near to add");
        pen.extend([5.0, 5.0]);
        assert_eq!(pen.points.len(), 2);
        let mut line = Item::new(Tool::Line, [0.0, 0.0], "#000000", 2.0, false);
        assert!(!line.is_visible(), "a click");
        line.extend([10.0, 0.0]);
        line.extend([20.0, 0.0]);
        assert_eq!(line.points, vec![[0.0, 0.0], [20.0, 0.0]]);
        assert!(line.is_visible());
        let (l, r) = {
            let mut a = line.clone();
            a.tool = Tool::Arrow;
            a.arrow_head().unwrap()
        };
        assert!(l[0] < 20.0 && r[0] < 20.0 && l[1] > 0.0 && r[1] < 0.0);
    }

    #[test]
    fn the_cursor_finds_the_drawing_on_its_line() {
        let t = "Intro\n\n![Drawing](Drawings/Drawing-1.svg)\n\n![x](a.png) ![y](<My Drawings/b.svg>)\n```\n![z](c.svg)\n```\n";
        assert_eq!(
            drawing_link_at(t, 9).as_deref(),
            Some("Drawings/Drawing-1.svg")
        );
        let line = t.find("![x]").unwrap();
        assert_eq!(
            drawing_link_at(t, line).as_deref(),
            Some("My Drawings/b.svg"),
            "the png isn't a drawing"
        );
        assert_eq!(drawing_link_at(t, 2), None);
        assert_eq!(drawing_link_at(t, t.find("![z]").unwrap()), None, "in code");
        assert_eq!(drawing_link_at("![](https://x.example/a.svg)", 3), None);
    }

    #[test]
    fn a_drawing_link_goes_on_a_line_of_its_own() {
        let sel = |a: usize| Selection { start: a, end: a };
        let link = drawing_markdown("Drawings/Drawing-1.svg");
        assert_eq!(link, "![Drawing](Drawings/Drawing-1.svg)");
        assert_eq!(
            drawing_markdown("My Drawings/a b.svg"),
            "![Drawing](<My Drawings/a b.svg>)"
        );
        let r = insert_drawing_link("", sel(0), &link).unwrap();
        assert_eq!(r.text, format!("{link}\n"));
        let r = insert_drawing_link("Intro text", sel(3), &link).unwrap();
        assert_eq!(r.text, format!("Intro text\n\n{link}\n"));
        assert_eq!(
            &r.text[..r.selection.start],
            format!("Intro text\n\n{link}")
        );
        let r = insert_drawing_link("A\n\n\n\nB\n", sel(2), &link).unwrap();
        assert_eq!(r.text, format!("A\n\n{link}\n\n\nB\n"));
        let r = insert_drawing_link("A\nB\n", sel(0), &link).unwrap();
        assert_eq!(r.text, format!("A\n\n{link}\n\nB\n"));
        assert!(insert_drawing_link("```\n\n```\n", sel(4), &link).is_none());
        assert_eq!(
            drawing_file_name("20261226-010203", 1),
            "Drawing-20261226-010203.svg"
        );
        assert_eq!(drawing_file_name("x", 3), "Drawing-x-3.svg");
    }
}
