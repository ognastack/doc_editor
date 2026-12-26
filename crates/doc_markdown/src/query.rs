//! Property tables: the language of a ```` ```table ```` block, how property values compare,
//! and the Markdown table a query's rows turn into. Running a query over a vault is in
//! `doc_kernel::query`; this module never touches files.
//!
//! ````text
//! ```table
//! from: Competitors, #competitor
//! columns: name, website, segment, pricing
//! where: status != closed and pricing exists
//! sort: pricing desc
//! limit: 50
//! ```
//! ````

use std::cmp::Ordering;
use std::fmt;

use serde_json::Value;

/// Info string of a fenced block drawn as a property table.
pub const TABLE_BLOCK_LANG: &str = "table";

/// Rows shown when a query gives no `limit:`.
pub const DEFAULT_ROW_LIMIT: usize = 500;

/// Columns every note has besides its own properties. A property with one of these names is
/// hidden behind the built-in column.
pub const BUILTIN_COLUMNS: &[&str] = &["name", "folder", "tags", "modified"];

/// A parsed ```` ```table ```` block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableQuery {
    /// Notes in any of these; empty means the whole vault.
    pub sources: Vec<Source>,
    /// Columns in order; `None` means `name` and then every property the rows have.
    pub columns: Option<Vec<String>>,
    /// All must hold.
    pub conditions: Vec<Condition>,
    pub sort: Option<SortKey>,
    pub limit: Option<usize>,
}

/// Where a query looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A vault folder and everything under it, as `/`-separated relative path.
    Folder(String),
    /// Notes with this tag (lowercase, without `#`), or one of its nested tags.
    Tag(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortKey {
    pub field: String,
    pub descending: bool,
}

/// One `field op value` test from `where:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub field: String,
    pub op: Op,
    /// Unquoted; empty for `exists` and `empty`.
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
    Exists,
    Empty,
}

/// A mistake in a query, at a 1-based line of the block's body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for QueryError {}

impl TableQuery {
    /// Whether the query shows, filters or sorts on `field` (ignoring case).
    pub fn uses_field(&self, field: &str) -> bool {
        let is = |f: &str| f.eq_ignore_ascii_case(field);
        self.columns.iter().flatten().any(|c| is(c))
            || self.conditions.iter().any(|c| is(&c.field))
            || self.sort.as_ref().is_some_and(|s| is(&s.field))
    }
}

/// Whether a ```` ```table ```` block in `source` uses `field` (see [`TableQuery::uses_field`]).
pub fn table_blocks_use(source: &str, field: &str) -> bool {
    has_table_block(source)
        && crate::pipeline::parse_fenced_blocks(source)
            .iter()
            .filter(|b| b.lang == TABLE_BLOCK_LANG)
            .filter_map(|b| parse_table_query(&b.body).ok())
            .any(|q| q.uses_field(field))
}

/// Parse the body of a ```` ```table ```` block.
pub fn parse_table_query(body: &str) -> Result<TableQuery, QueryError> {
    let mut query = TableQuery::default();
    let mut seen: Vec<String> = Vec::new();
    for (idx, raw) in body.lines().enumerate() {
        let line_no = idx + 1;
        let err = |message: String| QueryError {
            line: line_no,
            message,
        };
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(err(format!(
                "expected `setting: value`, found `{line}` (settings: from, columns, where, sort, limit)"
            )));
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.matches('"').count() % 2 == 1 {
            return Err(err("a quote (\") is not closed".into()));
        }
        if seen.contains(&key) {
            return Err(err(format!("`{key}` is given twice")));
        }
        match key.as_str() {
            "from" => query.sources = parse_sources(value).map_err(err)?,
            "columns" => {
                let columns = split_list(value);
                if columns.is_empty() {
                    return Err(err("`columns` needs at least one column".into()));
                }
                query.columns = Some(columns);
            }
            "where" => query.conditions = parse_conditions(value).map_err(err)?,
            "sort" => query.sort = Some(parse_sort(value).map_err(err)?),
            "limit" => match value.parse::<usize>() {
                Ok(n) if n > 0 => query.limit = Some(n),
                _ => {
                    return Err(err(format!(
                        "`limit` must be a whole number above 0, found `{value}`"
                    )));
                }
            },
            _ => {
                return Err(err(format!(
                    "unknown setting `{key}` (settings: from, columns, where, sort, limit)"
                )));
            }
        }
        seen.push(key);
    }
    Ok(query)
}

fn parse_sources(value: &str) -> Result<Vec<Source>, String> {
    // An empty `from:` (as Insert Property Table leaves it) means the whole vault.
    let items = split_list(value);
    items
        .into_iter()
        .map(|item| {
            if let Some(tag) = item.strip_prefix('#') {
                let tag = tag.trim().to_lowercase();
                if tag.is_empty() {
                    return Err("`#` needs a tag name after it".into());
                }
                if tag.contains(char::is_whitespace) {
                    return Err(format!(
                        "a tag has no spaces: `#{tag}` (separate tags with commas)"
                    ));
                }
                Ok(Source::Tag(tag))
            } else {
                let folder = item.replace('\\', "/");
                let folder = folder.trim_start_matches("./").trim_matches('/');
                Ok(Source::Folder(
                    if folder == "." { "" } else { folder }.to_owned(),
                ))
            }
        })
        .collect()
}

/// Comma-separated items, each trimmed and unquoted; empty items are dropped.
fn split_list(value: &str) -> Vec<String> {
    split_outside_quotes(value, ',')
        .into_iter()
        .map(|s| unquote(s.trim()).to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn split_outside_quotes(value: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quote = false;
    let mut start = 0;
    for (i, ch) in value.char_indices() {
        if ch == '"' {
            in_quote = !in_quote;
        } else if ch == sep && !in_quote {
            parts.push(&value[start..i]);
            start = i + ch.len_utf8();
        }
    }
    parts.push(&value[start..]);
    parts
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
}

/// Whitespace-separated words outside quotes, as byte ranges of `text`.
fn word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut in_quote = false;
    let mut start: Option<usize> = None;
    for (i, ch) in text.char_indices() {
        if ch == '"' {
            in_quote = !in_quote;
        }
        if ch.is_whitespace() && !in_quote {
            if let Some(s) = start.take() {
                spans.push((s, i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        spans.push((s, text.len()));
    }
    spans
}

fn parse_conditions(value: &str) -> Result<Vec<Condition>, String> {
    let spans = word_spans(value);
    let mut conditions = Vec::new();
    let mut group: Option<(usize, usize)> = None;
    for (s, e) in spans {
        if value[s..e].eq_ignore_ascii_case("and") {
            let Some((gs, ge)) = group.take() else {
                return Err("`and` needs a condition on both sides".into());
            };
            conditions.push(parse_condition(&value[gs..ge])?);
        } else {
            group = Some(match group {
                Some((gs, _)) => (gs, e),
                None => (s, e),
            });
        }
    }
    match group {
        Some((gs, ge)) => conditions.push(parse_condition(&value[gs..ge])?),
        None if conditions.is_empty() => {
            return Err("`where` needs a condition, like `status = open`".into());
        }
        None => return Err("`and` needs a condition on both sides".into()),
    }
    Ok(conditions)
}

/// Read a field name (quoted, or up to whitespace or an operator); returns it and the rest.
fn take_field(text: &str) -> Result<(String, &str), String> {
    let text = text.trim_start();
    if let Some(rest) = text.strip_prefix('"') {
        let Some(end) = rest.find('"') else {
            return Err(format!("a quote is not closed in `{text}`"));
        };
        return Ok((rest[..end].to_owned(), &rest[end + 1..]));
    }
    let end = text
        .find(|c: char| c.is_whitespace() || matches!(c, '=' | '!' | '<' | '>'))
        .unwrap_or(text.len());
    Ok((text[..end].to_owned(), &text[end..]))
}

fn parse_condition(text: &str) -> Result<Condition, String> {
    let (field, rest) = take_field(text)?;
    if field.is_empty() {
        return Err(format!("`{}` needs a property name first", text.trim()));
    }
    let rest = rest.trim();
    const SYMBOLS: &[(&str, Op)] = &[
        ("!=", Op::Ne),
        ("<=", Op::Le),
        (">=", Op::Ge),
        ("=", Op::Eq),
        ("<", Op::Lt),
        (">", Op::Gt),
    ];
    let (op, value) = if let Some((sym, op)) = SYMBOLS.iter().find(|(s, _)| rest.starts_with(s)) {
        let value = rest[sym.len()..].trim_start();
        // `==`, `=>`, `<>`: not operators, rather than a value starting with `=`.
        if value.starts_with(['=', '<', '>', '!']) {
            let end = rest
                .find(|c: char| !matches!(c, '=' | '<' | '>' | '!'))
                .unwrap_or(rest.len());
            return Err(format!(
                "unknown operator `{}` (use =, !=, <, <=, >, >=, contains, exists or empty)",
                &rest[..end]
            ));
        }
        (*op, value.trim())
    } else {
        let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word = &rest[..word_end];
        let op = match word.to_ascii_lowercase().as_str() {
            "contains" => Op::Contains,
            "exists" => Op::Exists,
            "empty" => Op::Empty,
            "" => {
                return Err(format!(
                    "`{field}` needs an operator: =, !=, <, <=, >, >=, contains, exists or empty"
                ));
            }
            _ => {
                return Err(format!(
                    "unknown operator `{word}` (use =, !=, <, <=, >, >=, contains, exists or empty)"
                ));
            }
        };
        (op, rest[word_end..].trim())
    };
    match op {
        Op::Exists | Op::Empty => {
            if !value.is_empty() {
                return Err(format!(
                    "`{field} {}` takes no value, found `{value}`",
                    op_word(op)
                ));
            }
        }
        _ if value.is_empty() => {
            return Err(format!("`{field} {}` needs a value", op_word(op)));
        }
        _ => {}
    }
    Ok(Condition {
        field,
        op,
        value: unquote(value).to_owned(),
    })
}

fn op_word(op: Op) -> &'static str {
    match op {
        Op::Eq => "=",
        Op::Ne => "!=",
        Op::Lt => "<",
        Op::Le => "<=",
        Op::Gt => ">",
        Op::Ge => ">=",
        Op::Contains => "contains",
        Op::Exists => "exists",
        Op::Empty => "empty",
    }
}

fn parse_sort(value: &str) -> Result<SortKey, String> {
    let spans = word_spans(value);
    let Some(&(first_start, _)) = spans.first() else {
        return Err("`sort` needs a property name, like `sort: name`".into());
    };
    let (field_end, descending) = match spans.last() {
        Some(&(s, e)) if spans.len() > 1 => match value[s..e].to_ascii_lowercase().as_str() {
            "desc" => (s, true),
            "asc" => (s, false),
            word => {
                return Err(format!(
                    "`sort` takes one property, then `asc` or `desc`; found `{word}`"
                ));
            }
        },
        _ => (value.len(), false),
    };
    let raw_field = value[first_start..field_end].trim();
    // A name with spaces must be quoted, so `sort: a b` is a mistake rather than field "a b".
    let one_quoted = raw_field.len() >= 2
        && raw_field.starts_with('"')
        && raw_field.ends_with('"')
        && !raw_field[1..raw_field.len() - 1].contains('"');
    if raw_field.is_empty() || (word_spans(raw_field).len() > 1 && !one_quoted) {
        return Err("`sort` takes one property, then `asc` or `desc`".into());
    }
    let field = unquote(raw_field).to_owned();
    Ok(SortKey { field, descending })
}

// ---- Values ----

/// A property value as text: lists joined with ", ", `null` as "".
pub fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items
            .iter()
            .map(value_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(_) => value.to_string(),
    }
}

fn as_number(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Order two values' text: as numbers when both are numbers, otherwise case-insensitively
/// (so ISO dates like 2026-03-01 order by date).
///
/// A total order, as sorting needs: every number comes before every text.
pub fn compare_text(a: &str, b: &str) -> Ordering {
    match (as_number(a), as_number(b)) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.trim().to_lowercase().cmp(&b.trim().to_lowercase()),
    }
}

/// `value` cut to its date when `want` is a bare `YYYY-MM-DD` and `value` a date-time, so
/// `modified <= 2026-12-20` holds for `2026-12-20 14:32`.
fn align_date<'a>(value: &'a str, want: &str) -> &'a str {
    let is_date = |s: &str| {
        let b = s.as_bytes();
        b.len() == 10
            && b[4] == b'-'
            && b[7] == b'-'
            && b.iter()
                .enumerate()
                .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    };
    let value = value.trim();
    if is_date(want.trim())
        && value.len() > 10
        && value.is_char_boundary(10)
        && is_date(&value[..10])
        && matches!(value.as_bytes()[10], b' ' | b'T')
    {
        &value[..10]
    } else {
        value
    }
}

/// Like [`compare_text`], but a number and a text don't compare at all (`price > 5` is false
/// for `price: TBD`).
fn compare_same_kind(a: &str, b: &str) -> Option<Ordering> {
    let a = align_date(a, b);
    (as_number(a).is_some() == as_number(b).is_some()).then(|| compare_text(a, b))
}

fn scalar_eq(value: &Value, want: &str) -> bool {
    let text = value_text(value);
    compare_text(align_date(&text, want), want) == Ordering::Equal
}

fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(items) => items.iter().all(is_blank),
        _ => false,
    }
}

impl Condition {
    /// Whether a note whose `field` is `value` (`None`: it has no such property) passes.
    /// On a list, `=` and `contains` hold when any item matches, and `!=` when none does.
    pub fn matches(&self, value: Option<&Value>) -> bool {
        let present = value.filter(|v| !v.is_null());
        match self.op {
            Op::Exists => present.is_some_and(|v| !is_blank(v)),
            Op::Empty => present.is_none_or(is_blank),
            Op::Eq => present.is_some_and(|v| self.equals(v)),
            Op::Ne => !present.is_some_and(|v| self.equals(v)),
            Op::Contains => present.is_some_and(|v| match v {
                Value::Array(items) => items.iter().any(|item| scalar_eq(item, &self.value)),
                other => value_text(other)
                    .to_lowercase()
                    .contains(&self.value.to_lowercase()),
            }),
            Op::Lt | Op::Le | Op::Gt | Op::Ge => present.is_some_and(|v| {
                if matches!(v, Value::Array(_)) || is_blank(v) {
                    return false;
                }
                let Some(ord) = compare_same_kind(&value_text(v), &self.value) else {
                    return false;
                };
                match self.op {
                    Op::Lt => ord == Ordering::Less,
                    Op::Le => ord != Ordering::Greater,
                    Op::Gt => ord == Ordering::Greater,
                    _ => ord != Ordering::Less,
                }
            }),
        }
    }

    fn equals(&self, value: &Value) -> bool {
        match value {
            Value::Array(items) => items.iter().any(|item| scalar_eq(item, &self.value)),
            other => scalar_eq(other, &self.value),
        }
    }
}

// ---- Markdown ----

/// Whether `source` has a ```` ```table ```` block (whose preview depends on other notes).
pub fn has_table_block(source: &str) -> bool {
    (source.contains("```") || source.contains("~~~"))
        && crate::pipeline::parse_fenced_blocks(source)
            .iter()
            .any(|b| b.lang == TABLE_BLOCK_LANG)
}

/// What Insert Property Table puts in a note.
pub const TABLE_BLOCK_SNIPPET: &str = "```table\nfrom: \ncolumns: name\nsort: name\n```\n";

/// Put a starter ```` ```table ```` block in place of `text[start..end]`, on lines of its own.
/// Returns the new text and the cursor, after `from: `.
pub fn insert_table_block(text: &str, start: usize, end: usize) -> (String, usize) {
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
    let out = format!("{before}{lead}{TABLE_BLOCK_SNIPPET}{trail}{after}");
    let cursor = start + lead.len() + "```table\nfrom: ".len();
    (out, cursor)
}

/// A table cell from plain text: `|` escaped (outside `[[wikilinks]]`, which the preview turns
/// into links before the table is read) and line breaks folded into spaces.
pub fn table_cell(text: &str) -> String {
    // Only links the preview will rewrite keep their `|` (an unclosed `[[`, one in inline
    // code or with a `[` in its target stays text, and its `|` would split the cell).
    let links: Vec<std::ops::Range<usize>> = crate::bridge::parse_wikilinks(text)
        .into_iter()
        .map(|l| l.byte_range)
        .collect();
    let mut out = String::with_capacity(text.len());
    for (i, ch) in text.char_indices() {
        match ch {
            '|' if !links.iter().any(|r| r.contains(&i)) => out.push_str("\\|"),
            '\r' => {}
            '\n' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

/// A cell linking to a vault note (`rel_slash` is its `/`-separated vault path).
pub fn note_link_cell(rel_slash: &str, title: &str) -> String {
    let mut label = String::with_capacity(title.len());
    for ch in title.chars() {
        if matches!(
            ch,
            '\\' | '[' | ']' | '|' | '*' | '_' | '`' | '<' | '>' | '~'
        ) {
            label.push('\\');
        }
        label.push(ch);
    }
    format!("[{label}](vault://note/{})", urlencoding::encode(rel_slash))
}

/// The Markdown for a table: a header from `columns`, one line per row of ready cells, and a
/// note when rows match but `hidden` of them are past the limit.
pub fn table_markdown(columns: &[String], rows: &[Vec<String>], hidden: usize) -> String {
    if rows.is_empty() {
        return "*No notes match this table.*\n".to_owned();
    }
    let mut out = String::new();
    out.push('|');
    for col in columns {
        out.push(' ');
        out.push_str(&table_cell(col));
        out.push_str(" |");
    }
    out.push_str("\n|");
    for _ in columns {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in rows {
        out.push('|');
        for cell in row {
            out.push(' ');
            out.push_str(cell);
            out.push_str(" |");
        }
        out.push('\n');
    }
    if hidden > 0 {
        let noun = if hidden == 1 { "note" } else { "notes" };
        out.push_str(&format!(
            "\n*{hidden} more {noun} match; raise `limit:` to see them.*\n"
        ));
    }
    out
}

/// What the preview shows in place of a query it cannot run.
pub fn query_error_markdown(error: &QueryError) -> String {
    format!(
        "> **Table query, line {}:** {}\n",
        error.line,
        error.message.replace('\n', " ")
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn cond(text: &str) -> Condition {
        parse_conditions(text).unwrap().remove(0)
    }

    #[test]
    fn table_block_replaces_a_backwards_selection() {
        let (out, _) = insert_table_block("a XYZ b", 5, 2);
        assert_eq!(out, format!("a \n\n{TABLE_BLOCK_SNIPPET}\n b"));
        let (out, _) = crate::chart::insert_chart_block("a XYZ b", 5, 2);
        assert!(!out.contains("XYZ"), "{out}");
    }

    #[test]
    fn parses_every_setting() {
        let q = parse_table_query(
            "from: Competitors, #Competitor, \"Market Research/\"\n\
             columns: name, website, \"due date\"\n\
             where: status != closed and pricing exists AND \"due date\" >= 2026-01-01\n\
             \n\
             sort: pricing desc\n\
             limit: 50\n",
        )
        .unwrap();
        assert_eq!(
            q.sources,
            vec![
                Source::Folder("Competitors".into()),
                Source::Tag("competitor".into()),
                Source::Folder("Market Research".into()),
            ]
        );
        assert_eq!(q.columns.unwrap(), vec!["name", "website", "due date"]);
        assert_eq!(
            q.conditions,
            vec![
                Condition {
                    field: "status".into(),
                    op: Op::Ne,
                    value: "closed".into()
                },
                Condition {
                    field: "pricing".into(),
                    op: Op::Exists,
                    value: String::new()
                },
                Condition {
                    field: "due date".into(),
                    op: Op::Ge,
                    value: "2026-01-01".into()
                },
            ]
        );
        assert_eq!(
            q.sort,
            Some(SortKey {
                field: "pricing".into(),
                descending: true
            })
        );
        assert_eq!(q.limit, Some(50));
        assert_eq!(parse_table_query("").unwrap(), TableQuery::default());
    }

    #[test]
    fn values_and_operators_need_no_spaces_and_quotes_keep_and() {
        assert_eq!(
            cond("stage=\"Rock and roll\""),
            Condition {
                field: "stage".into(),
                op: Op::Eq,
                value: "Rock and roll".into()
            }
        );
        assert_eq!(cond("n<=3").op, Op::Le);
        assert_eq!(cond("tags CONTAINS ai").op, Op::Contains);
        assert_eq!(parse_sort("name").unwrap().descending, false);
        assert_eq!(parse_sort("\"due date\" asc").unwrap().field, "due date");
    }

    #[test]
    fn mistakes_name_their_line() {
        let err = |body: &str| parse_table_query(body).unwrap_err().to_string();
        assert_eq!(
            err("from: X\nwhere: status ~ open"),
            "line 2: unknown operator `~` (use =, !=, <, <=, >, >=, contains, exists or empty)"
        );
        assert!(err("colums: a").starts_with("line 1: unknown setting `colums`"));
        assert_eq!(
            err("limit: 0"),
            "line 1: `limit` must be a whole number above 0, found `0`"
        );
        assert_eq!(err("sort: a\nsort: b"), "line 2: `sort` is given twice");
        assert_eq!(err("where: price >"), "line 1: `price >` needs a value");
        assert_eq!(
            err("where: price exists 3"),
            "line 1: `price exists` takes no value, found `3`"
        );
        assert_eq!(
            err("where: a = 1 and"),
            "line 1: `and` needs a condition on both sides"
        );
        assert_eq!(
            err("where: status"),
            "line 1: `status` needs an operator: =, !=, <, <=, >, >=, contains, exists or empty"
        );
        assert!(err("just words").starts_with("line 1: expected `setting: value`"));
        assert!(err("sort: name sideways").contains("`asc` or `desc`"));
        assert_eq!(err("from: #"), "line 1: `#` needs a tag name after it");
    }

    #[test]
    fn conditions_compare_numbers_dates_text_and_lists() {
        let v = json!(9);
        assert!(cond("n < 10").matches(Some(&v)));
        assert!(!cond("n > 10").matches(Some(&v)));
        assert!(cond("n = 9.0").matches(Some(&v)));
        let date = json!("2026-03-01");
        assert!(cond("d > 2026-02-28").matches(Some(&date)));
        assert!(cond("d <= 2026-03-01").matches(Some(&date)));
        let status = json!("Open");
        assert!(cond("s = open").matches(Some(&status)));
        assert!(cond("s contains PE").matches(Some(&status)));
        assert!(cond("s != closed").matches(Some(&status)));
        // Missing properties: only `!=` and `empty` hold.
        assert!(cond("s != closed").matches(None));
        assert!(cond("s empty").matches(None));
        assert!(!cond("s = open").matches(None));
        assert!(!cond("s < 3").matches(None));
        assert!(!cond("s exists").matches(None));
        assert!(cond("s empty").matches(Some(&json!(""))));
        assert!(!cond("s exists").matches(Some(&json!([]))));
        let tags = json!(["ai", "Pricing"]);
        assert!(cond("t = pricing").matches(Some(&tags)));
        assert!(cond("t contains ai").matches(Some(&tags)));
        assert!(!cond("t contains a").matches(Some(&tags)));
        assert!(!cond("t != ai").matches(Some(&tags)));
        assert!(!cond("t > a").matches(Some(&tags)));
        assert!(cond("b = true").matches(Some(&json!(true))));
        assert_eq!(compare_text("9", "10"), Ordering::Less);
        assert_eq!(compare_text("b", "A"), Ordering::Greater);
    }

    #[test]
    fn tables_escape_pipes_but_keep_wikilinks() {
        assert_eq!(table_cell("a|b\nc"), "a\\|b c");
        assert_eq!(
            table_cell("see [[Acme|the firm]] | x"),
            "see [[Acme|the firm]] \\| x"
        );
        assert_eq!(
            note_link_cell("Competitors/Acme [EU].md", "Acme [EU]"),
            "[Acme \\[EU\\]](vault://note/Competitors%2FAcme%20%5BEU%5D.md)"
        );
        let md = table_markdown(
            &["name".into(), "price".into()],
            &[vec!["A".into(), "1".into()]],
            2,
        );
        assert_eq!(
            md,
            "| name | price |\n| --- | --- |\n| A | 1 |\n\n*2 more notes match; raise `limit:` to see them.*\n"
        );
        assert_eq!(
            table_markdown(&["name".into()], &[], 0),
            "*No notes match this table.*\n"
        );
        let e = QueryError {
            line: 3,
            message: "unknown operator `~`".into(),
        };
        assert_eq!(
            query_error_markdown(&e),
            "> **Table query, line 3:** unknown operator `~`\n"
        );
    }

    #[test]
    fn the_starter_block_goes_on_its_own_lines() {
        let (text, at) = insert_table_block("# Board\nintro", 13, 13);
        assert_eq!(
            text,
            "# Board\nintro\n\n```table\nfrom: \ncolumns: name\nsort: name\n```\n"
        );
        assert_eq!(&text[at - 6..at], "from: ");
        let (text, _) = insert_table_block("a\n\nb", 3, 3);
        assert_eq!(
            text,
            "a\n\n```table\nfrom: \ncolumns: name\nsort: name\n```\n\nb"
        );
        assert!(has_table_block(&text));
        assert!(!has_table_block("```rust\nfn x() {}\n```\n"));
    }

    #[test]
    fn a_wikilink_in_a_cell_reaches_the_preview_as_a_link() {
        use crate::pipeline::{BlockReplacement, PreviewSegment, prepare_document};
        let source = "```table\nfrom: X\n```\n";
        let row = vec![table_cell("[[Acme|the firm]]"), table_cell("a|b")];
        let md = table_markdown(&["co".into(), "note".into()], &[row], 0);
        let doc = prepare_document(
            source,
            std::path::Path::new("/v"),
            std::path::Path::new("/v"),
            |t| (t == "Acme").then(|| "Acme.md".into()),
            |_| Some(BlockReplacement::Markdown(md.clone())),
        );
        let PreviewSegment::MarkdownChunk { markdown, .. } = &doc.segments[0] else {
            panic!("expected Markdown");
        };
        assert!(
            markdown.contains("| [the firm](vault://note/Acme.md) | a\\|b |"),
            "{markdown}"
        );
    }

    #[test]
    fn sorting_mixed_numbers_and_text_is_a_total_order() {
        let mut values: Vec<String> = (0..300)
            .map(|i| match i % 4 {
                0 => format!("{}", i * 7 % 101),
                1 => format!("{}x", i % 13),
                2 => "TBD".to_owned(),
                _ => format!("-{}.5", i % 9),
            })
            .collect();
        values.sort_by(|a, b| compare_text(a, b));
        let first_text = values.iter().position(|v| as_number(v).is_none()).unwrap();
        assert!(values[first_text..].iter().all(|v| as_number(v).is_none()));
        assert!(
            values
                .windows(2)
                .all(|w| compare_text(&w[0], &w[1]) != Ordering::Greater)
        );
        // A number and a text never pass `<` or `>`.
        assert!(!cond("price > 5").matches(Some(&json!("TBD"))));
        assert!(!cond("price < zzz").matches(Some(&json!(3))));
    }

    #[test]
    fn a_date_matches_date_times_on_that_day() {
        let at = json!("2026-12-20 14:32");
        assert!(cond("modified <= 2026-12-20").matches(Some(&at)));
        assert!(cond("modified = 2026-12-20").matches(Some(&at)));
        assert!(cond("modified >= 2026-12-20").matches(Some(&at)));
        assert!(!cond("modified < 2026-12-20").matches(Some(&at)));
        assert!(cond("modified > 2026-12-19").matches(Some(&at)));
        assert!(cond("modified < 2026-12-20 15:00").matches(Some(&at)));
    }

    #[test]
    fn pipes_stay_escaped_unless_the_preview_makes_a_link() {
        for text in ["[[oops | x", "`[[a|b]]`", "[[a[1]|b]]"] {
            let cell = table_cell(text);
            assert!(
                !cell.contains(" | ") && cell.contains("\\|"),
                "{text} -> {cell}"
            );
        }
        assert_eq!(table_cell("[[a|b]] | c"), "[[a|b]] \\| c");
        assert_eq!(
            note_link_cell("x.md", "*draft* <b>_x_"),
            "[\\*draft\\* \\<b\\>\\_x\\_](vault://note/x.md)"
        );
    }

    #[test]
    fn review_mistakes_are_caught() {
        let err = |body: &str| parse_table_query(body).unwrap_err().to_string();
        assert_eq!(
            err("where: a = x\"y and b = 1"),
            "line 1: a quote (\") is not closed"
        );
        assert_eq!(err("where: a = \"x"), "line 1: a quote (\") is not closed");
        assert!(err("where: a == 1").contains("unknown operator `==`"));
        assert!(err("where: a => 1").contains("unknown operator `=>`"));
        assert!(err("where: a <> 1").contains("unknown operator `<>`"));
        assert!(err("from: #a b").contains("a tag has no spaces"));
        assert!(err("sort: \"a\" \"b\"").contains("one property"));
        // An empty `from:` is the whole vault, so the starter block is valid at once.
        assert_eq!(parse_table_query("from: ").unwrap().sources, vec![]);
        assert!(
            parse_table_query(
                TABLE_BLOCK_SNIPPET
                    .trim_start_matches("```table\n")
                    .trim_end_matches("```\n")
            )
            .is_ok()
        );
        assert_eq!(
            parse_table_query("from: ./Competitors\\Sub/, .")
                .unwrap()
                .sources,
            vec![
                Source::Folder("Competitors/Sub".into()),
                Source::Folder(String::new())
            ]
        );
    }

    #[test]
    fn tilde_tables_are_found_and_insertion_snaps_to_characters() {
        assert!(has_table_block("~~~table\nfrom: X\n~~~\n"));
        let (text, at) = insert_table_block("é", 1, 1);
        // Byte 1 is inside `é`: the block goes before it.
        assert!(
            text.starts_with("```table") && text.ends_with("\né"),
            "{text}"
        );
        assert!(text.is_char_boundary(at));
    }
}
