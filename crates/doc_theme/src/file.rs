//! Theme files: TOML that names a theme, says which theme it builds on, and sets design values
//! by key, for both modes or for one.
//!
//! ```toml
//! name = "Harbour"
//! extends = "builtin:classic"
//!
//! [palette]
//! accent = "oklch(0.62 0.15 200)"
//! brand = "#0f766e"
//!
//! [row]
//! radius = "lg"                      # a step of the radius scale
//! selected_fill = "alpha(brand, 0.2)"
//!
//! [light]
//! surface.page = "#f3f4f7"
//!
//! [dark]
//! "surface.page" = "mix(#000, surface.base, 0.4)"
//! ```
//!
//! [`parse`] checks a file against the keys the design values have ([`crate::keys`]) and
//! reports what it can't use as [`Diagnostic`]s with a line and column; nothing in a file can
//! fail the whole theme except TOML that doesn't parse at all.

use std::collections::HashMap;

use crate::expr::{Expr, Raw, expr_for};
use crate::visit::{Kind, keys, kind_of};

/// How bad a problem is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    /// The value (or, for TOML that doesn't parse, the whole file) is not used.
    Error,
    /// Something is ignored, but the rest works (an unknown key).
    Warning,
}

/// A problem in a theme file, where it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    /// The file, as shown to the user.
    pub file: String,
    /// One-based; 0 when the problem isn't at one place (a theme that can't be found).
    pub line: usize,
    pub col: usize,
    pub severity: Severity,
    pub message: String,
}

impl Diagnostic {
    pub fn error(file: &str, (line, col): (usize, usize), message: impl Into<String>) -> Self {
        Diagnostic {
            file: file.to_owned(),
            line,
            col,
            severity: Severity::Error,
            message: message.into(),
        }
    }

    pub fn warning(file: &str, (line, col): (usize, usize), message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Warning,
            ..Diagnostic::error(file, (line, col), message)
        }
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "{}:{}:{}: {}",
                self.file, self.line, self.col, self.message
            )
        } else {
            write!(f, "{}: {}", self.file, self.message)
        }
    }
}

/// One value a file sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The value's key (`row.radius`, `palette.brand`).
    pub key: String,
    pub expr: Expr,
    /// Where the key is written: one-based line and column.
    pub at: (usize, usize),
}

/// A theme file, read: what it is called, what it builds on, and the values it sets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeDoc {
    /// The file, as shown to the user (also the [`Diagnostic::file`] of its problems).
    pub file: String,
    pub name: Option<String>,
    /// The theme it builds on (`builtin:classic`, or another theme's id). Unset, a theme
    /// builds on Classic.
    pub extends: Option<String>,
    pub description: Option<String>,
    /// Values for both modes.
    pub shared: Vec<Entry>,
    /// Values for the light mode only (they win over `shared`).
    pub light: Vec<Entry>,
    /// Values for the dark mode only.
    pub dark: Vec<Entry>,
    /// The TOML didn't parse: the file sets nothing. A theme already loaded from it should be
    /// kept rather than replaced by this.
    pub broken: bool,
}

impl ThemeDoc {
    /// The values for one mode, in the order they apply (shared ones first).
    pub fn entries(&self, dark: bool) -> impl Iterator<Item = &Entry> {
        self.shared
            .iter()
            .chain(if dark { &self.dark } else { &self.light })
    }
}

/// Keys a file may set besides design values.
const META: [&str; 3] = ["name", "extends", "description"];

/// Reads the theme file `src`; `file` names it in diagnostics.
pub fn parse(src: &str, file: &str) -> (ThemeDoc, Vec<Diagnostic>) {
    let mut doc = ThemeDoc {
        file: file.to_owned(),
        ..ThemeDoc::default()
    };
    let mut diags = Vec::new();
    let value = match rune_toml::parse(src) {
        Ok(v) => v,
        Err(e) => {
            doc.broken = true;
            diags.push(Diagnostic::error(
                file,
                (e.line, e.col),
                format!("this isn't valid TOML ({}); the theme is not used", e.kind),
            ));
            return (doc, diags);
        }
    };
    let places = locate(src);
    let at = |key: &str| places.get(key).copied().unwrap_or((1, 1));

    let mut leaves = Vec::new();
    flatten(&value, &mut Vec::new(), &mut leaves);
    for (key, raw) in leaves {
        let place = at(&key);
        if META.contains(&key.as_str()) {
            match (key.as_str(), raw) {
                ("name", Raw::Str(s)) => doc.name = Some(s),
                ("extends", Raw::Str(s)) => doc.extends = Some(s.trim().to_owned()),
                ("description", Raw::Str(s)) => doc.description = Some(s),
                (k, _) => diags.push(Diagnostic::error(file, place, format!("{k} must be text"))),
            }
            continue;
        }
        let (section, rest) = match key.split_once('.') {
            Some(("light", rest)) => (Some(false), rest),
            Some(("dark", rest)) => (Some(true), rest),
            _ => (None, key.as_str()),
        };
        let Some(kind) = key_kind(rest) else {
            diags.push(Diagnostic::warning(file, place, unknown_key_message(rest)));
            continue;
        };
        match expr_for(kind, &raw) {
            Ok(expr) => {
                let entry = Entry {
                    key: rest.to_owned(),
                    expr,
                    at: place,
                };
                match section {
                    None => doc.shared.push(entry),
                    Some(false) => doc.light.push(entry),
                    Some(true) => doc.dark.push(entry),
                }
            }
            Err(msg) => diags.push(Diagnostic::error(file, place, format!("{rest} {msg}"))),
        }
    }
    (doc, diags)
}

/// The kind of value `key` holds: a design value's, or a colour for any `palette.<name>`.
fn key_kind(key: &str) -> Option<Kind> {
    if let Some(kind) = kind_of(key) {
        return Some(kind);
    }
    let name = key.strip_prefix("palette.")?;
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then_some(Kind::Color)
}

fn unknown_key_message(key: &str) -> String {
    match suggest(key) {
        Some(near) => format!("there's no value called {key}: did you mean {near}?"),
        None => format!("there's no value called {key}; it is ignored"),
    }
}

/// The known key closest to `key`, if one is close enough to be a likely typo.
pub fn suggest(key: &str) -> Option<&'static str> {
    let last = key.rsplit('.').next().unwrap_or(key);
    let mut best: Option<(usize, &'static str)> = None;
    for (k, _) in keys() {
        let d = distance(key, k);
        // The same name in another group (`row.radus` → `row.radius`, `radius` under the
        // wrong group) counts as close too.
        let d = if k.rsplit('.').next() == Some(last) {
            d.min(2)
        } else {
            d
        };
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, k.as_str()));
        }
    }
    let (d, k) = best?;
    (d <= (key.len() / 4).clamp(2, 4)).then_some(k)
}

/// Levenshtein distance, by characters.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Every value in `v` with its full dotted key. Keys written with dots inside quotes
/// (`"row.radius" = 4`) split like dotted keys.
fn flatten(v: &rune_toml::Value, path: &mut Vec<String>, out: &mut Vec<(String, Raw)>) {
    use rune_toml::Value;
    match v {
        Value::Table(entries) => {
            for (k, child) in entries {
                let len = path.len();
                path.extend(k.split('.').map(str::to_owned));
                flatten(child, path, out);
                path.truncate(len);
            }
        }
        leaf => out.push((path.join("."), raw(leaf))),
    }
}

fn raw(v: &rune_toml::Value) -> Raw {
    use rune_toml::Value;
    match v {
        Value::String(s) => Raw::Str(s.clone()),
        Value::Integer(i) => Raw::Num(*i as f64),
        Value::Float(f) => Raw::Num(*f),
        Value::Bool(b) => Raw::Bool(*b),
        Value::Array(items) => Raw::Array(items.iter().map(raw).collect()),
        _ => Raw::Other,
    }
}

/// Where each key is written: its full dotted key (with the table it is in) to the one-based
/// line and column of the key. A small scan of the lines, run on text that already parsed, so
/// it only has to follow table headers, keys and values that run over several lines.
fn locate(src: &str) -> HashMap<String, (usize, usize)> {
    let mut out = HashMap::new();
    let mut table: Vec<String> = Vec::new();
    // Open brackets of a value that runs on (a list over several lines).
    let mut depth = 0i32;
    let mut in_long_string = false;
    for (n, line) in src.lines().enumerate() {
        let line_no = n + 1;
        if in_long_string {
            if line.matches("\"\"\"").count() % 2 == 1 || line.matches("'''").count() % 2 == 1 {
                in_long_string = false;
            }
            continue;
        }
        if depth > 0 {
            depth += bracket_balance(line);
            continue;
        }
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(header) = trimmed.strip_prefix('[') {
            let header = header.trim_start_matches('[');
            let end = header.find(']').unwrap_or(header.len());
            table = key_segments(&header[..end]);
            continue;
        }
        let Some(eq) = find_unquoted(trimmed, '=') else {
            continue;
        };
        let mut full = table.clone();
        full.extend(key_segments(&trimmed[..eq]));
        let col = line[..indent].chars().count() + 1;
        out.entry(full.join(".")).or_insert((line_no, col));
        let value = &trimmed[eq + 1..];
        if value.matches("\"\"\"").count() % 2 == 1 || value.matches("'''").count() % 2 == 1 {
            in_long_string = true;
        }
        depth = bracket_balance(value).max(0);
    }
    out
}

/// The segments of a (possibly dotted, possibly quoted) key, each split again at dots.
fn key_segments(key: &str) -> Vec<String> {
    let mut segs = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in key.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '.' => {
                segs.push(std::mem::take(&mut cur));
            }
            None if c.is_whitespace() => {}
            None => cur.push(c),
        }
    }
    segs.push(cur);
    segs.into_iter()
        .flat_map(|s| s.split('.').map(str::to_owned).collect::<Vec<_>>())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The byte index of the first `c` outside quotes.
fn find_unquoted(s: &str, c: char) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, ch) in s.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == c => return Some(i),
            None => {}
        }
    }
    None
}

/// Opening minus closing brackets outside strings and comments.
fn bracket_balance(s: &str) -> i32 {
    let mut quote: Option<char> = None;
    let mut n = 0;
    for ch in s.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '#' => break,
            None if ch == '[' || ch == '{' => n += 1,
            None if ch == ']' || ch == '}' => n -= 1,
            None => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rgba;
    use crate::expr::ColorExpr;

    const SAMPLE: &str = r##"# A test theme
name = "Harbour"
extends = "builtin:classic"

[palette]
brand = "#0f766e"

[row]
radius = "lg"
"padding_x" = 12

[light]
surface.page = "#f3f4f7"

[dark]
"surface.page" = "#101114"
elevation.raised = [
    "0 1 2 0 alpha(black, 0.3)",
]
chip.radius = 3
"##;

    #[test]
    fn reads_name_extends_and_sections() {
        let (doc, diags) = parse(SAMPLE, "harbour.toml");
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(doc.name.as_deref(), Some("Harbour"));
        assert_eq!(doc.extends.as_deref(), Some("builtin:classic"));
        let keys = |v: &[Entry]| v.iter().map(|e| e.key.clone()).collect::<Vec<_>>();
        assert_eq!(
            keys(&doc.shared),
            ["palette.brand", "row.radius", "row.padding_x"]
        );
        assert_eq!(keys(&doc.light), ["surface.page"]);
        assert_eq!(
            keys(&doc.dark),
            ["surface.page", "elevation.raised", "chip.radius"]
        );
        assert_eq!(doc.shared[1].expr, Expr::Ref("radius.lg".into()));
        assert_eq!(
            doc.light[0].expr,
            Expr::Color(ColorExpr::Lit(Rgba::srgb_u8(0xf3, 0xf4, 0xf7)))
        );
    }

    #[test]
    fn knows_where_each_key_is() {
        let (doc, _) = parse(SAMPLE, "harbour.toml");
        assert_eq!(doc.shared[0].at, (6, 1), "palette.brand");
        assert_eq!(doc.shared[2].at, (10, 1), "quoted key");
        assert_eq!(doc.light[0].at, (13, 1));
        assert_eq!(doc.dark[0].at, (16, 1));
        // After a list over several lines.
        assert_eq!(doc.dark[2].at, (20, 1));
    }

    #[test]
    fn unknown_keys_are_warnings_with_a_suggestion() {
        let src = "[row]\nradus = 4\n\n[surface]\n  pagee = \"#fff\"\n[nothing]\nat_all = 1\n";
        let (doc, diags) = parse(src, "t.toml");
        assert!(doc.shared.is_empty());
        assert_eq!(diags.len(), 3, "{diags:?}");
        assert!(diags.iter().all(|d| d.severity == Severity::Warning));
        assert_eq!((diags[0].line, diags[0].col), (2, 1));
        assert!(
            diags[0].message.contains("did you mean row.radius?"),
            "{}",
            diags[0]
        );
        assert_eq!((diags[1].line, diags[1].col), (5, 3));
        assert!(diags[1].message.contains("surface.page"), "{}", diags[1]);
        assert!(!diags[2].message.contains("did you mean"), "{}", diags[2]);
        assert_eq!(suggest("row.radius"), Some("row.radius"));
        assert_eq!(suggest("chips.radius"), Some("chip.radius"));
    }

    #[test]
    fn bad_values_are_errors_where_they_are() {
        let src =
            "[row]\nradius = true\nselected_fill = \"#12\"\n[accent]\nbase = \"oklch(1 2)\"\n";
        let (doc, diags) = parse(src, "t.toml");
        assert!(doc.shared.is_empty() && !doc.broken);
        let at: Vec<_> = diags.iter().map(|d| (d.line, d.severity)).collect();
        assert_eq!(
            at,
            [
                (2, Severity::Error),
                (3, Severity::Error),
                (5, Severity::Error)
            ]
        );
        assert!(
            diags[0].message.contains("expects a number"),
            "{}",
            diags[0]
        );
    }

    #[test]
    fn toml_that_does_not_parse_breaks_the_file() {
        let (doc, diags) = parse("name = \"x\"\n[row\nradius = 4\n", "t.toml");
        assert!(doc.broken);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, Severity::Error);
        assert_eq!(diags[0].line, 2);
        assert!(diags[0].to_string().starts_with("t.toml:2:"));
    }

    #[test]
    fn free_palette_names_are_colours() {
        let (doc, diags) = parse("[palette]\nbrand-2 = \"#000\"\n", "t.toml");
        assert!(diags.is_empty());
        assert_eq!(doc.shared[0].key, "palette.brand-2");
    }
}
