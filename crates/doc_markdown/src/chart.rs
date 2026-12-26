//! Charts from data: the language of a ```` ```chart ```` block, how its rows turn into points,
//! and the Mermaid chart the preview draws for it. Picking notes or reading a CSV file is in
//! `doc_kernel::chart`; this module never touches files.
//!
//! ````text
//! ```chart
//! type: bar
//! title: Pricing
//! from: Competitors
//! where: status != closed
//! x: name
//! y: pricing
//! ```
//! ````
//!
//! `from:`, `where:` and `sort:` read as in a property table ([`crate::query`]); `data:` reads a
//! CSV file in the vault instead of notes. Rows with the same `x` become one point: their
//! numbers add up, and `count` counts them.

use std::cmp::Ordering;

use crate::query::{QueryError, TableQuery, compare_text, parse_table_query};

/// Info string of a fenced block drawn as a chart.
pub const CHART_BLOCK_LANG: &str = "chart";

/// Points drawn when a chart gives no `limit:`.
pub const DEFAULT_POINT_LIMIT: usize = 50;

/// The most points a chart draws, whatever its `limit:`: more can't be read.
pub const MAX_POINTS: usize = 200;

/// The most labels and values one chart may hold: the Mermaid renderer draws no more.
pub const MAX_CHART_ITEMS: usize = 400;

/// What Insert Chart puts in a note.
pub const CHART_BLOCK_SNIPPET: &str = "```chart\ntype: bar\nfrom: \nx: name\ny: count\n```\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChartKind {
    #[default]
    Bar,
    Line,
    Pie,
}

/// One number a chart shows per point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Measure {
    /// How many rows have the point's label.
    Count,
    /// A property (or CSV column), added up over the point's rows.
    Field(String),
}

impl Measure {
    pub fn name(&self) -> &str {
        match self {
            Measure::Count => "count",
            Measure::Field(f) => f,
        }
    }
}

/// A parsed ```` ```chart ```` block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChartSpec {
    pub kind: ChartKind,
    pub title: Option<String>,
    /// A CSV file in the vault (`/`-separated) to read instead of notes.
    pub data: Option<String>,
    /// The notes (`from:`, `where:`); its `sort:` and `limit:` are the chart's own, below.
    pub query: TableQuery,
    /// What labels a point; `None`: a note's name, or a CSV file's first column.
    pub x: Option<String>,
    /// What each point shows; empty: `count` for notes, every number column for a CSV file.
    pub y: Vec<Measure>,
    /// Order of the points: by a measure or `x`, after rows are combined.
    pub sort: Option<(String, bool)>,
    pub limit: Option<usize>,
}

const SETTINGS: &str = "type, title, from, data, where, x, y, sort, limit";

/// Parse the body of a ```` ```chart ```` block.
pub fn parse_chart_spec(body: &str) -> Result<ChartSpec, QueryError> {
    let mut spec = ChartSpec::default();
    // The query's own settings go to the table parser with their line numbers kept.
    let mut query_lines: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (idx, raw) in body.lines().enumerate() {
        let line_no = idx + 1;
        let err = |message: String| QueryError {
            line: line_no,
            message,
        };
        let line = raw.trim();
        let Some((key, value)) = line.split_once(':').filter(|_| !line.is_empty()) else {
            if !line.is_empty() {
                return Err(err(format!(
                    "expected `setting: value`, found `{line}` (settings: {SETTINGS})"
                )));
            }
            query_lines.push(String::new());
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if seen.contains(&key) {
            return Err(err(format!("`{key}` is given twice")));
        }
        seen.push(key.clone());
        let mut keep = false;
        match key.as_str() {
            "type" => {
                spec.kind = match value.to_ascii_lowercase().as_str() {
                    "bar" | "" => ChartKind::Bar,
                    "line" => ChartKind::Line,
                    "pie" => ChartKind::Pie,
                    other => {
                        return Err(err(format!(
                            "unknown chart type `{other}` (types: bar, line, pie)"
                        )));
                    }
                }
            }
            "title" => spec.title = Some(unquote(value).to_owned()).filter(|t| !t.is_empty()),
            "data" => {
                let path = unquote(value).replace('\\', "/");
                let path = path.trim_start_matches("./").trim_matches('/').to_owned();
                if path.is_empty() {
                    return Err(err("`data` needs a CSV file in the vault".into()));
                }
                spec.data = Some(path);
            }
            "x" => {
                let x = unquote(value).to_owned();
                if x.is_empty() || x.contains(',') {
                    return Err(err("`x` takes one property or column".into()));
                }
                spec.x = Some(x);
            }
            "y" => {
                spec.y = value
                    .split(',')
                    .map(|s| unquote(s.trim()).to_owned())
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        if s.eq_ignore_ascii_case("count") {
                            Measure::Count
                        } else {
                            Measure::Field(s)
                        }
                    })
                    .collect();
                if spec.y.is_empty() {
                    return Err(err("`y` needs a property, a column or `count`".into()));
                }
            }
            "sort" => {
                let words: Vec<&str> = value.split_whitespace().collect();
                if words.is_empty() || words.len() > 2 {
                    return Err(err("`sort` takes one name, then `asc` or `desc`".into()));
                }
                let field = Some(unquote(words[0]).to_owned());
                let dir = words.get(1).map(|w| w.to_ascii_lowercase());
                let descending = match dir.as_deref() {
                    None | Some("asc") => false,
                    Some("desc") => true,
                    Some(other) => {
                        return Err(err(format!("sort is `asc` or `desc`, found `{other}`")));
                    }
                };
                if let Some(f) = field {
                    spec.sort = Some((f, descending));
                }
            }
            "limit" => match value.parse::<usize>() {
                Ok(n) if n > 0 => spec.limit = Some(n),
                _ => {
                    return Err(err(format!(
                        "`limit` must be a whole number above 0, found `{value}`"
                    )));
                }
            },
            "columns" => {
                return Err(err(
                    "a chart has no `columns`: give the labels in `x` and the numbers in `y`"
                        .into(),
                ));
            }
            "from" | "where" => keep = true,
            _ => {
                return Err(err(format!(
                    "unknown setting `{key}` (settings: {SETTINGS})"
                )));
            }
        }
        query_lines.push(if keep { raw.to_owned() } else { String::new() });
    }
    spec.query = parse_table_query(&query_lines.join("\n"))?;
    if spec.data.is_some()
        && let Some(line) = seen_line(body, "from")
    {
        return Err(QueryError {
            line,
            message: "a chart reads notes (`from:`) or a CSV file (`data:`), not both".into(),
        });
    }
    if spec.kind == ChartKind::Pie && spec.y.len() > 1 {
        return Err(QueryError {
            line: seen_line(body, "y").unwrap_or(1),
            message: "a pie chart shows one number: give one `y`".into(),
        });
    }
    Ok(spec)
}

fn seen_line(body: &str, key: &str) -> Option<usize> {
    body.lines()
        .position(|l| {
            l.trim()
                .split_once(':')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        })
        .map(|i| i + 1)
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
}

/// A cell or property as a number: `1,200`, `$49`, `40%`, `-3.5` and `1 200` read as numbers;
/// anything else (`TBD`, a date) doesn't.
pub fn parse_number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let t = t
        .trim_start_matches(['$', '€', '£', '¥'])
        .trim_end_matches(['%', '$', '€', '£'])
        .trim();
    let neg = t.starts_with('-');
    let digits = t.strip_prefix(['-', '+']).unwrap_or(t);
    // Thousands separators: `1,200,000` or `1 200`, but not `1,5` (a decimal comma is ambiguous).
    let grouped = |sep: char| {
        let mut parts = digits.split('.').next().unwrap_or("").split(sep);
        let first = parts.next().unwrap_or("");
        digits.contains(sep)
            && (1..=3).contains(&first.len())
            && parts.all(|p| p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()))
    };
    let cleaned: String = if grouped(',') {
        digits.replace(',', "")
    } else if grouped(' ') {
        digits.replace(' ', "")
    } else {
        digits.to_owned()
    };
    if !cleaned.bytes().all(|b| b.is_ascii_digit() || b == b'.') || cleaned.is_empty() {
        return None;
    }
    let n: f64 = cleaned.parse().ok()?;
    let n = if neg { -n } else { n };
    // Mermaid reads values as 32-bit floats.
    (n.is_finite() && n.abs() < 1e30).then_some(n)
}

/// One row going into a chart: its label and, per measure, its text (`None`: no value).
#[derive(Debug, Clone, PartialEq)]
pub struct ChartRow {
    pub label: String,
    pub values: Vec<Option<String>>,
}

/// The points a chart draws, and what was left out of them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChartData {
    pub labels: Vec<String>,
    /// One series per measure, one value per label.
    pub series: Vec<(String, Vec<f64>)>,
    /// Rows the chart was drawn from.
    pub rows: usize,
    /// Per measure: rows with no number for it (they add nothing).
    pub missing: Vec<(String, usize)>,
    /// Points past the limit.
    pub hidden: usize,
}

/// Combine rows into points: rows with the same label (ignoring case) make one point, in the
/// order labels first appear; each measure adds up its numbers, `count` counts the rows. Then
/// the spec's `sort:` (by `x` or a measure) and `limit:`.
///
/// `x` names what labels the points (the spec's `x:` or its default), so `sort:` can name it.
pub fn chart_data(spec: &ChartSpec, x: &str, measures: &[Measure], rows: &[ChartRow]) -> ChartData {
    let mut labels: Vec<String> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let mut sums: Vec<Vec<f64>> = vec![Vec::new(); measures.len()];
    let mut missing = vec![0usize; measures.len()];
    for row in rows {
        let label = if row.label.trim().is_empty() {
            "(none)".to_owned()
        } else {
            row.label.trim().to_owned()
        };
        let key = label.to_lowercase();
        let at = match keys.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                keys.push(key);
                labels.push(label);
                for s in &mut sums {
                    s.push(0.0);
                }
                labels.len() - 1
            }
        };
        for (m, measure) in measures.iter().enumerate() {
            match measure {
                Measure::Count => sums[m][at] += 1.0,
                Measure::Field(_) => {
                    match row
                        .values
                        .get(m)
                        .cloned()
                        .flatten()
                        .as_deref()
                        .and_then(parse_number)
                    {
                        Some(n) => sums[m][at] += n,
                        None => missing[m] += 1,
                    }
                }
            }
        }
    }

    let mut order: Vec<usize> = (0..labels.len()).collect();
    if let Some((field, desc)) = &spec.sort {
        let by = measures
            .iter()
            .position(|m| m.name().eq_ignore_ascii_case(field));
        let is_x = x.eq_ignore_ascii_case(field) || field.eq_ignore_ascii_case("x");
        if by.is_some() || is_x {
            order.sort_by(|&a, &b| {
                let ord = match by {
                    Some(m) => sums[m][a].total_cmp(&sums[m][b]),
                    None => compare_text(&labels[a], &labels[b]),
                };
                let ord = if *desc { ord.reverse() } else { ord };
                ord.then(Ordering::Equal)
            });
        }
    }
    // Every point costs a label and a value per series.
    let fit = MAX_CHART_ITEMS / (measures.len() + 1).max(2);
    let limit = spec
        .limit
        .unwrap_or(DEFAULT_POINT_LIMIT)
        .min(MAX_POINTS)
        .min(fit);
    let hidden = order.len().saturating_sub(limit);
    order.truncate(limit);
    ChartData {
        labels: order.iter().map(|&i| labels[i].clone()).collect(),
        series: measures
            .iter()
            .enumerate()
            .map(|(m, measure)| {
                (
                    measure.name().to_owned(),
                    order.iter().map(|&i| sums[m][i]).collect(),
                )
            })
            .collect(),
        rows: rows.len(),
        missing: measures
            .iter()
            .zip(missing)
            .filter(|(_, n)| *n > 0)
            .map(|(m, n)| (m.name().to_owned(), n))
            .collect(),
        hidden,
    }
}

/// Whether `sort:` names something the chart has: `x` (or what `x` names) or one of the
/// numbers. A name it doesn't have is a mistake, said with the line it is on.
pub fn check_sort(
    spec: &ChartSpec,
    body: &str,
    x: &str,
    measures: &[Measure],
) -> Result<(), QueryError> {
    let Some((field, _)) = &spec.sort else {
        return Ok(());
    };
    let known = field.eq_ignore_ascii_case("x")
        || field.eq_ignore_ascii_case(x)
        || measures
            .iter()
            .any(|m| m.name().eq_ignore_ascii_case(field));
    if known {
        return Ok(());
    }
    let names: Vec<&str> = std::iter::once(x)
        .chain(measures.iter().map(Measure::name))
        .collect();
    Err(QueryError {
        line: seen_line(body, "sort").unwrap_or(1),
        message: format!(
            "a chart sorts by its labels or its numbers, not `{field}` (sort by: {})",
            names.join(", ")
        ),
    })
}

/// Text Mermaid reads as one quoted label: no quotes, brackets or line breaks inside.
fn mermaid_label(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '"' => '\'',
            '\n' | '\r' | '\t' => ' ',
            '[' => '(',
            ']' => ')',
            '`' => '\'',
            // Mermaid reads `\n` and `<br>` in a label as line breaks.
            '\\' => '/',
            '<' => '‹',
            '>' => '›',
            c => c,
        })
        .collect();
    let clean = clean.trim();
    let mut out: String = clean.chars().take(40).collect();
    if clean.chars().count() > 40 {
        out.push('…');
    }
    format!("\"{out}\"")
}

/// Each label quoted for Mermaid, and told apart when cutting them made two the same.
fn mermaid_labels(labels: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    labels
        .iter()
        .map(|l| {
            let mut out = mermaid_label(l);
            let base = out.trim_matches('"').to_owned();
            let mut n = 2;
            while seen.contains(&out.to_lowercase()) {
                out = format!("\"{base} ({n})\"");
                n += 1;
            }
            seen.push(out.to_lowercase());
            out
        })
        .collect()
}

/// A number as Mermaid reads it: no exponent, about 6 significant digits.
fn mermaid_number(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return "0".into();
    }
    let magnitude = n.abs().log10().floor() as i32;
    let decimals = (5 - magnitude).clamp(0, 12) as usize;
    let s = format!("{n:.decimals$}");
    // Trailing zeros go only after a decimal point: `100000` keeps its own.
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s.as_str()
    };
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.to_owned()
    }
}

/// The Mermaid source for a chart of `data`.
pub fn chart_mermaid(spec: &ChartSpec, data: &ChartData) -> String {
    let mut out = String::new();
    match spec.kind {
        ChartKind::Pie => {
            out.push_str("pie");
            if let Some(t) = &spec.title {
                out.push_str(" title ");
                out.push_str(mermaid_label(t).trim_matches('"'));
            }
            out.push('\n');
            let values = data.series.first().map(|s| s.1.as_slice()).unwrap_or(&[]);
            for (label, v) in mermaid_labels(&data.labels).iter().zip(values) {
                // A slice can't be negative or empty.
                if *v > 0.0 {
                    out.push_str(&format!("    {label} : {}\n", mermaid_number(*v)));
                }
            }
        }
        ChartKind::Bar | ChartKind::Line => {
            out.push_str("xychart-beta\n");
            if let Some(t) = &spec.title {
                out.push_str(&format!("    title {}\n", mermaid_label(t)));
            }
            let labels = mermaid_labels(&data.labels);
            out.push_str(&format!("    x-axis [{}]\n", labels.join(", ")));
            if data.series.len() == 1 {
                out.push_str(&format!(
                    "    y-axis {}\n",
                    mermaid_label(&data.series[0].0)
                ));
            }
            let kind = if spec.kind == ChartKind::Line {
                "line"
            } else {
                "bar"
            };
            for (name, values) in &data.series {
                let values: Vec<String> = values.iter().map(|v| mermaid_number(*v)).collect();
                // Named series get a legend when there are several.
                let name = if data.series.len() > 1 {
                    format!("{} ", mermaid_label(name))
                } else {
                    String::new()
                };
                out.push_str(&format!("    {kind} {name}[{}]\n", values.join(", ")));
            }
        }
    }
    out
}

/// What the preview shows for a chart: the Mermaid chart and a line saying what it was drawn
/// from, or why there is nothing to draw. `source` names the rows ("notes", "rows").
pub fn chart_markdown(spec: &ChartSpec, data: &ChartData, source: &str) -> String {
    if data.labels.is_empty() {
        return format!("*No {source} to chart.*\n");
    }
    // A pie has slices only for values above 0.
    let all_zero = if spec.kind == ChartKind::Pie {
        data.series.iter().all(|(_, v)| v.iter().all(|n| *n <= 0.0))
    } else {
        data.series.iter().all(|(_, v)| v.iter().all(|n| *n == 0.0))
    };
    let mut out = String::new();
    if all_zero {
        out.push_str(if spec.kind == ChartKind::Pie {
            "*No value is above 0: a pie has nothing to draw.*\n"
        } else {
            "*Every value is 0: nothing to draw.*\n"
        });
    } else {
        out.push_str("```mermaid\n");
        out.push_str(&chart_mermaid(spec, data));
        out.push_str("```\n");
    }
    let noun = |n: usize| {
        if n == 1 {
            source.trim_end_matches('s').to_owned()
        } else {
            source.to_owned()
        }
    };
    let mut caption = format!("{} {}", data.rows, noun(data.rows));
    for (field, n) in &data.missing {
        caption.push_str(&format!(" · {n} without a number for `{field}`"));
    }
    if data.hidden > 0 {
        caption.push_str(&format!(
            " · {} more {} past `limit:`",
            data.hidden,
            if data.hidden == 1 { "point" } else { "points" }
        ));
    }
    out.push_str(&format!("\n*{caption}*\n"));
    out
}

/// What the preview shows in place of a chart it cannot draw.
pub fn chart_error_markdown(error: &QueryError) -> String {
    format!(
        "> **Chart, line {}:** {}\n",
        error.line,
        error.message.replace('\n', " ")
    )
}

/// Whether `source` has a ```` ```chart ```` block; with `data`, one that reads a CSV file.
pub fn has_chart_block(source: &str, data: bool) -> bool {
    (source.contains("```") || source.contains("~~~"))
        && crate::pipeline::parse_fenced_blocks(source)
            .iter()
            .filter(|b| b.lang == CHART_BLOCK_LANG)
            .any(|b| {
                !data
                    || parse_chart_spec(&b.body)
                        .map(|s| s.data.is_some())
                        .unwrap_or(false)
            })
}

/// Put a starter ```` ```chart ```` block in place of `text[start..end]`, on lines of its own.
/// Returns the new text and the cursor, after `from: `.
pub fn insert_chart_block(text: &str, start: usize, end: usize) -> (String, usize) {
    let snap = |i: usize| crate::editor_ops::snap_char_boundary(text, i);
    // The selection may run either way (anchor after focus).
    let (start, end) = (snap(start.min(end)), snap(start.max(end)));
    let before = &text[..start];
    let after = &text[end..];
    let lead = if before.is_empty() || before.ends_with("\n\n") {
        ""
    } else if before.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let trail = if after.is_empty() || after.starts_with('\n') {
        ""
    } else {
        "\n"
    };
    let out = format!("{before}{lead}{CHART_BLOCK_SNIPPET}{trail}{after}");
    let cursor = start + lead.len() + "```chart\ntype: bar\nfrom: ".len();
    (out, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mermaid_numbers_keep_integer_trailing_zeros() {
        assert_eq!(mermaid_number(100_000.0), "100000");
        assert_eq!(mermaid_number(500_000.0), "500000");
        assert_eq!(mermaid_number(1_200_000.0), "1200000");
        assert_eq!(mermaid_number(-100_000.0), "-100000");
        assert_eq!(mermaid_number(120_000.0), "120000");
        assert_eq!(mermaid_number(50_000.0), "50000");
        assert_eq!(mermaid_number(2.5), "2.5");
        assert_eq!(mermaid_number(10.0), "10");
        assert_eq!(mermaid_number(0.0001), "0.0001");
    }
    use crate::query::Source;

    fn row(label: &str, values: &[Option<&str>]) -> ChartRow {
        ChartRow {
            label: label.into(),
            values: values.iter().map(|v| v.map(str::to_owned)).collect(),
        }
    }

    #[test]
    fn a_spec_reads_its_settings_and_the_querys() {
        let s = parse_chart_spec(
            "type: line\ntitle: \"Users\"\nfrom: Competitors, #saas\nwhere: status != closed\nx: segment\ny: pricing, count\nsort: pricing desc\nlimit: 10",
        )
        .unwrap();
        assert_eq!(s.kind, ChartKind::Line);
        assert_eq!(s.title.as_deref(), Some("Users"));
        assert_eq!(
            s.query.sources,
            [
                Source::Folder("Competitors".into()),
                Source::Tag("saas".into())
            ]
        );
        assert_eq!(s.query.conditions.len(), 1);
        assert_eq!(s.query.sort, None, "the chart sorts its points itself");
        assert_eq!(s.x.as_deref(), Some("segment"));
        assert_eq!(s.y, [Measure::Field("pricing".into()), Measure::Count]);
        assert_eq!(s.sort, Some(("pricing".into(), true)));
        assert_eq!(s.limit, Some(10));
        let s = parse_chart_spec("data: ./Research/editors.csv\ny: stars").unwrap();
        assert_eq!(s.data.as_deref(), Some("Research/editors.csv"));
        assert_eq!(parse_chart_spec("").unwrap(), ChartSpec::default());
    }

    #[test]
    fn mistakes_name_their_line() {
        let e = |b: &str| parse_chart_spec(b).unwrap_err();
        assert_eq!(e("type: donut").line, 1);
        assert!(e("type: donut").message.contains("bar, line, pie"));
        assert_eq!(
            e("x: a\nwhere: price >").line,
            2,
            "the query's own errors keep their line"
        );
        assert!(e("columns: a").message.contains("`x`"));
        assert!(e("from: A\ndata: b.csv").message.contains("not both"));
        assert!(e("type: pie\ny: a, b").message.contains("one number"));
        assert!(e("x: a\nx: b").message.contains("twice"));
        assert!(e("hello").message.contains("setting: value"));
        assert!(e("limit: 0").message.contains("above 0"));
        assert!(e("sort: a b c").message.contains("one name"));
    }

    #[test]
    fn numbers_read_as_people_write_them() {
        for (t, n) in [
            ("49", 49.0),
            ("1,200", 1200.0),
            ("1,200,000.5", 1_200_000.5),
            ("1 200", 1200.0),
            ("$49", 49.0),
            ("€ 12", 12.0),
            ("40%", 40.0),
            ("-3.5", -3.5),
            ("+2", 2.0),
        ] {
            assert_eq!(parse_number(t), Some(n), "{t}");
        }
        for t in [
            "",
            "TBD",
            "2026-01-05",
            "1,5",
            "12k",
            "1e5",
            "NaN",
            "inf",
            "--1",
        ] {
            assert_eq!(parse_number(t), None, "{t}");
        }
    }

    #[test]
    fn rows_with_the_same_label_make_one_point() {
        let spec = ChartSpec::default();
        let m = [Measure::Field("arr".into()), Measure::Count];
        let rows = [
            row("SMB", &[Some("10"), None]),
            row("Enterprise", &[Some("100"), None]),
            row("smb", &[Some("5"), None]),
            row("", &[Some("TBD"), None]),
        ];
        let d = chart_data(&spec, "name", &m, &rows);
        assert_eq!(d.labels, ["SMB", "Enterprise", "(none)"]);
        assert_eq!(d.series[0], ("arr".into(), vec![15.0, 100.0, 0.0]));
        assert_eq!(d.series[1], ("count".into(), vec![2.0, 1.0, 1.0]));
        assert_eq!(d.missing, [("arr".to_owned(), 1)]);
        assert_eq!(d.rows, 4);
    }

    #[test]
    fn points_sort_and_stop_at_the_limit() {
        let rows: Vec<ChartRow> = (1..=5)
            .map(|i| row(&format!("n{i}"), &[Some(&i.to_string())]))
            .collect();
        let m = [Measure::Field("v".into())];
        let spec = ChartSpec {
            sort: Some(("v".into(), true)),
            limit: Some(2),
            ..ChartSpec::default()
        };
        let d = chart_data(&spec, "name", &m, &rows);
        assert_eq!(d.labels, ["n5", "n4"]);
        assert_eq!(d.hidden, 3);
        let spec = ChartSpec {
            x: Some("name".into()),
            sort: Some(("name".into(), true)),
            ..ChartSpec::default()
        };
        assert_eq!(chart_data(&spec, "name", &m, &rows).labels[0], "n5");
        let spec = ChartSpec {
            limit: Some(10_000),
            ..ChartSpec::default()
        };
        let many: Vec<ChartRow> = (0..500)
            .map(|i| row(&i.to_string(), &[Some("1")]))
            .collect();
        assert_eq!(
            chart_data(&spec, "name", &m, &many).labels.len(),
            MAX_POINTS
        );
    }

    #[test]
    fn the_mermaid_source_is_safe_and_complete() {
        let spec = ChartSpec {
            title: Some("Price \"list\"".into()),
            ..ChartSpec::default()
        };
        let data = ChartData {
            labels: vec!["Acme [EU]".into(), "Line\nbreak".into()],
            series: vec![("pricing".into(), vec![49.0, 0.333333333])],
            rows: 2,
            ..ChartData::default()
        };
        assert_eq!(
            chart_mermaid(&spec, &data),
            "xychart-beta\n    title \"Price 'list'\"\n    x-axis [\"Acme (EU)\", \"Line break\"]\n    y-axis \"pricing\"\n    bar [49, 0.333333]\n"
        );
        let two = ChartData {
            series: vec![("a".into(), vec![1.0, 2.0]), ("b".into(), vec![3.0, 4.0])],
            ..data.clone()
        };
        let line = ChartSpec {
            kind: ChartKind::Line,
            ..ChartSpec::default()
        };
        assert!(
            chart_mermaid(&line, &two).contains("    line \"a\" [1, 2]\n    line \"b\" [3, 4]\n")
        );
        let pie = ChartSpec {
            kind: ChartKind::Pie,
            title: Some("Share".into()),
            ..ChartSpec::default()
        };
        let d = ChartData {
            labels: vec!["A".into(), "B".into(), "C".into()],
            series: vec![("count".into(), vec![2.0, 0.0, -1.0])],
            ..ChartData::default()
        };
        assert_eq!(chart_mermaid(&pie, &d), "pie title Share\n    \"A\" : 2\n");
    }

    #[test]
    fn the_markdown_says_what_it_was_drawn_from() {
        let spec = ChartSpec::default();
        let d = ChartData {
            labels: vec!["A".into()],
            series: vec![("pricing".into(), vec![3.0])],
            rows: 1,
            missing: vec![("pricing".into(), 2)],
            hidden: 4,
        };
        let md = chart_markdown(&spec, &d, "notes");
        assert!(md.starts_with("```mermaid\nxychart-beta\n"), "{md}");
        assert!(
            md.ends_with(
                "\n*1 note · 2 without a number for `pricing` · 4 more points past `limit:`*\n"
            ),
            "{md}"
        );
        assert_eq!(
            chart_markdown(&spec, &ChartData::default(), "notes"),
            "*No notes to chart.*\n"
        );
    }

    #[test]
    fn chart_blocks_are_found_and_inserted() {
        assert!(has_chart_block("a\n```chart\nfrom: A\n```\n", false));
        assert!(!has_chart_block("a\n```chart\nfrom: A\n```\n", true));
        assert!(has_chart_block("```chart\ndata: a.csv\n```", true));
        assert!(!has_chart_block("```mermaid\npie\n```", false));
        let (t, c) = insert_chart_block("intro", 5, 5);
        assert_eq!(
            t,
            "intro\n\n```chart\ntype: bar\nfrom: \nx: name\ny: count\n```\n"
        );
        assert_eq!(&t[c - 6..c], "from: ");
    }

    #[test]
    fn review_fixes_keep_charts_drawable() {
        // Points stop where the renderer's item limit would: labels plus every series.
        let rows: Vec<ChartRow> = (0..500)
            .map(|i| row(&i.to_string(), &[Some("1"), Some("2")]))
            .collect();
        let two = [Measure::Field("a".into()), Measure::Field("b".into())];
        let spec = ChartSpec {
            limit: Some(200),
            ..ChartSpec::default()
        };
        let d = chart_data(&spec, "name", &two, &rows);
        assert!(d.labels.len() * 3 <= MAX_CHART_ITEMS, "{}", d.labels.len());
        assert_eq!(d.hidden, 500 - d.labels.len());

        // Tiny values keep their digits; huge ones aren't numbers (Mermaid reads 32-bit floats).
        assert_eq!(mermaid_number(0.00001), "0.00001");
        assert_eq!(mermaid_number(1234567.0), "1234567");
        assert_eq!(mermaid_number(-2.5), "-2.5");
        assert_eq!(parse_number(&format!("1{}", "0".repeat(40))), None);

        // A pie with nothing above 0 says so instead of drawing nothing.
        let pie = ChartSpec {
            kind: ChartKind::Pie,
            ..ChartSpec::default()
        };
        let d = ChartData {
            labels: vec!["A".into()],
            series: vec![("v".into(), vec![-3.0])],
            rows: 1,
            ..ChartData::default()
        };
        assert!(chart_markdown(&pie, &d, "rows").starts_with("*No value is above 0"));

        // Labels cut to the same text stay apart; `\\n` and `<br>` don't become line breaks.
        let long = "x".repeat(50);
        let labels = mermaid_labels(&[
            format!("{long}a"),
            format!("{long}b"),
            "C:\\new <br> R&D #1; `q`".into(),
        ]);
        assert_ne!(labels[0], labels[1]);
        assert_eq!(labels[2], "\"C:/new ‹br› R&D #1; 'q'\"");

        // `sort:` names the labels or a number.
        let m = [Measure::Count];
        let ok = |body: &str| check_sort(&parse_chart_spec(body).unwrap(), body, "name", &m);
        assert!(
            ok("sort: name desc").is_ok() && ok("sort: x").is_ok() && ok("sort: COUNT").is_ok()
        );
        let e = ok("type: bar\nsort: price").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.message.contains("sort by: name, count"), "{}", e.message);
    }
}
