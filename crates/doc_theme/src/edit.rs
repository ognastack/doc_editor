//! Editing a theme file in place: setting one value, or taking it out so the value it builds
//! on shows again, while every comment, blank line and the order of the rest stay as written.
//!
//! A key can be written several ways (`[row] radius = 4`, `"row.radius" = 4`,
//! `row.radius = 4`, or under `[dark]`); an edit finds it however it is written. A value new
//! to the file goes in the table already holding its group when there is one, else in a new
//! table at the end. A file's line endings (`\r\n`) and byte order mark stay as they were.
//!
//! Also what an editor needs to show a value: [`expr_text`] writes a value as a theme file
//! does, [`parse_input`] reads what was typed for a key, checked as a theme file's value is
//! (and numbers against [`crate::number_range`]), and [`scale_of`] says which steps a number
//! may name.

use rune_toml::{DocumentMut, Value};

use crate::expr::{ColorExpr, Expr, GradientExpr, expr_for};
use crate::file::{key_kind, raw};
use crate::sanitize::number_range;
use crate::scale::{Density, GradientShape};
use crate::tokens::PanelStyle;
use crate::visit::Kind;
use crate::write::{color_literal, fraction, number, toml_string};

/// Where in a file a value is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// For both modes (outside `[light]` and `[dark]`).
    Shared,
    Light,
    Dark,
}

impl Scope {
    /// The mode table's name, if the scope is one mode.
    fn table(self) -> Option<&'static str> {
        match self {
            Scope::Shared => None,
            Scope::Light => Some("light"),
            Scope::Dark => Some("dark"),
        }
    }

    /// The scope of mode `dark`.
    pub fn of_mode(dark: bool) -> Scope {
        if dark { Scope::Dark } else { Scope::Light }
    }
}

/// The steps a number may name instead of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// `none`, `xs` … `full`: a corner radius.
    Radius,
    /// `hair`, `s1` … `s40`: a spacing.
    Space,
}

impl Scale {
    /// The step names, smallest first.
    pub fn steps(self) -> &'static [&'static str] {
        match self {
            Scale::Radius => &crate::visit::RADIUS_NAMES,
            Scale::Space => &crate::visit::SPACE_NAMES,
        }
    }

    /// The key a step names (`radius.md`).
    pub fn key_of(self, step: &str) -> String {
        match self {
            Scale::Radius => format!("radius.{step}"),
            Scale::Space => format!("space.{step}"),
        }
    }
}

/// The scale whose steps a number at `key` is usually written as: corners as radius steps,
/// padding and gaps as spacing steps. The scales' own steps are plain numbers.
pub fn scale_of(key: &str) -> Option<Scale> {
    if key_kind(key) != Some(Kind::Number)
        || key.starts_with("radius.")
        || key.starts_with("space.")
    {
        return None;
    }
    let last = key.rsplit('.').next().unwrap_or(key);
    if last.contains("radius") {
        Some(Scale::Radius)
    } else if [
        "padding", "gap", "margin", "spacing", "indent", "inset", "gutter",
    ]
    .iter()
    .any(|w| last.contains(w))
    {
        Some(Scale::Space)
    } else {
        None
    }
}

/// A value as a theme file writes it, without the quotes a string has: what an editor's field
/// shows (`#1f2937`, `alpha(accent, 0.2)`, `md`, `12`, `["0 1 2 0 shadow"]`).
pub fn expr_text(e: &Expr) -> String {
    match e {
        Expr::Color(c) => color_text(c),
        Expr::OptColor(None) => "none".into(),
        Expr::OptColor(Some(c)) => color_text(c),
        Expr::Number(n) => number(*n),
        Expr::Bool(b) => b.to_string(),
        Expr::Font(None) => "default".into(),
        Expr::Font(Some(f)) => f.clone(),
        Expr::Density(d) => density_name(*d).into(),
        Expr::PanelStyle(p) => panel_style_name(*p).into(),
        Expr::Pair(None) => "none".into(),
        Expr::Pair(Some([w, o])) => format!("[{}, {}]", number(*w), number(*o)),
        Expr::Shadows(list) if list.is_empty() => "none".into(),
        Expr::Shadows(list) => {
            let layers: Vec<String> = list
                .iter()
                .map(|s| {
                    let mut out = format!(
                        "{} {} {} {} {}",
                        number(s.x),
                        number(s.y),
                        number(s.blur),
                        number(s.spread),
                        color_text(&s.color)
                    );
                    if s.inset {
                        out.push_str(" inset");
                    }
                    toml_string(&out)
                })
                .collect();
            format!("[{}]", layers.join(", "))
        }
        Expr::Gradients(list) if list.is_empty() => "none".into(),
        Expr::Gradients(list) => match list.as_slice() {
            [one] => gradient_text(one),
            list => {
                let layers: Vec<String> = list
                    .iter()
                    .map(|g| toml_string(&gradient_text(g)))
                    .collect();
                format!("[{}]", layers.join(", "))
            }
        },
        Expr::Ref(k) => short_ref(k),
    }
}

/// One gradient layer as written (`linear(160deg, #0b0820 0%, violet 100%)`), every stop
/// with its position.
fn gradient_text(g: &GradientExpr) -> String {
    let mut out = match g.shape {
        GradientShape::Linear { angle } => format!("linear({}deg", number(angle)),
        GradientShape::Radial { center, radius } => format!(
            "radial({} {}, {} {}",
            fraction(center[0]),
            fraction(center[1]),
            fraction(radius[0]),
            fraction(radius[1])
        ),
    };
    for (t, c) in &g.stops {
        out.push_str(&format!(", {} {}", color_text(c), fraction(*t)));
    }
    out.push(')');
    out
}

/// A key another value names, as written: a scale's step by its name alone.
fn short_ref(k: &str) -> String {
    k.strip_prefix("radius.")
        .or_else(|| k.strip_prefix("space."))
        .unwrap_or(k)
        .to_owned()
}

fn color_text(c: &ColorExpr) -> String {
    match c {
        ColorExpr::Lit(c) => color_literal(*c),
        ColorExpr::Name(n) => n.clone(),
        ColorExpr::Ref(k) => k.clone(),
        ColorExpr::Mix(a, b, t) => {
            format!("mix({}, {}, {})", color_text(a), color_text(b), number(*t))
        }
        ColorExpr::Alpha(c, a) => format!("alpha({}, {})", color_text(c), number(*a)),
    }
}

/// A density as a theme file names it.
pub fn density_name(d: Density) -> &'static str {
    match d {
        Density::Compact => "compact",
        Density::Regular => "regular",
        Density::Comfortable => "comfortable",
    }
}

/// A pane style as a theme file names it.
pub fn panel_style_name(p: PanelStyle) -> &'static str {
    match p {
        PanelStyle::Flat => "flat",
        PanelStyle::Card => "card",
    }
}

/// What was typed for `key`, as the TOML value to write: TOML (`12`, `true`, `[1, 0]`,
/// `"Inter"`) when it reads as TOML, else the text itself (`#1f2937`, `md`, `Inter Display`).
/// It is checked as a theme file's value would be, and a number must be in the key's range:
/// a value that couldn't be used is refused with why.
pub fn parse_input(key: &str, text: &str) -> Result<Value, String> {
    let kind = key_kind(key).ok_or_else(|| format!("there's no value called {key}"))?;
    let text = text.trim();
    if text.is_empty() {
        return Err("Write a value, or reset it to use the one it builds on".into());
    }
    let parsed = rune_toml::parse(&format!("v = {text}")).ok();
    let value = match parsed.as_ref().and_then(|t| t.as_table()) {
        Some([(_, v)]) if !v.is_table() => v.clone(),
        _ => Value::String(text.to_owned()),
    };
    let expr = expr_for(kind, &raw(&value)).map_err(|e| {
        let e = e
            .strip_prefix("expects ")
            .map_or(e.clone(), |rest| format!("Expects {rest}"));
        capitalise(&e)
    })?;
    if let Expr::Number(n) = expr {
        let (lo, hi) = number_range(key);
        if !(lo..=hi).contains(&n) {
            return Err(format!(
                "Use a number from {} to {}",
                number(lo),
                number(hi)
            ));
        }
    }
    Ok(value)
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Every place `key` is set in `scope`, as the document's own key paths (`["row", "radius"]`,
/// `["row.radius"]`, `["dark", "surface", "page"]`), in file order.
fn places(doc: &DocumentMut, scope: Scope, key: &str) -> Vec<Vec<String>> {
    fn walk(
        v: &Value,
        toml: &mut Vec<String>,
        logical: &mut Vec<String>,
        out: &mut Vec<(Vec<String>, String)>,
    ) {
        match v {
            Value::Table(entries) => {
                for (k, child) in entries {
                    let len = logical.len();
                    toml.push(k.clone());
                    logical.extend(k.split('.').map(str::to_owned));
                    walk(child, toml, logical, out);
                    toml.pop();
                    logical.truncate(len);
                }
            }
            _ => out.push((toml.clone(), logical.join("."))),
        }
    }
    let mut all = Vec::new();
    walk(doc.as_value(), &mut Vec::new(), &mut Vec::new(), &mut all);
    let want = match scope.table() {
        Some(mode) => format!("{mode}.{key}"),
        None => key.to_owned(),
    };
    all.into_iter()
        .filter(|(_, logical)| *logical == want)
        .map(|(toml, _)| toml)
        .collect()
}

fn edit_error(e: rune_toml::TomlError) -> String {
    format!("The file can't be changed there ({})", e.kind)
}

/// `src` with `key` set to `value` in `scope`: where the file sets it already (every place,
/// if it sets it more than once), else in a new line. Comments and everything else stay.
pub fn set_value(src: &str, scope: Scope, key: &str, value: &Value) -> Result<String, String> {
    keeping_bom(src, |src| set_value_in(src, scope, key, value))
}

/// `edit` of `src` without its byte order mark, with the mark put back if it had one. (Line
/// endings need no help: the document keeps a file's `\r\n`.)
fn keeping_bom(
    src: &str,
    edit: impl FnOnce(&str) -> Result<String, String>,
) -> Result<String, String> {
    match src.strip_prefix('\u{feff}') {
        Some(rest) => edit(rest).map(|out| format!("\u{feff}{out}")),
        None => edit(src),
    }
}

fn set_value_in(src: &str, scope: Scope, key: &str, value: &Value) -> Result<String, String> {
    let mut doc = DocumentMut::parse(src)
        .map_err(|e| format!("The file isn't valid TOML ({}); fix it first", e.kind))?;
    let found = places(&doc, scope, key);
    if found.is_empty() {
        let mut path: Vec<&str> = scope.table().into_iter().collect();
        path.extend(key.split('.'));
        doc.insert(&path, value.clone()).map_err(edit_error)?;
    } else {
        for p in &found {
            let p: Vec<&str> = p.iter().map(String::as_str).collect();
            doc.set(&p, value.clone()).map_err(edit_error)?;
        }
    }
    Ok(doc.into_string())
}

/// `src` without `key` in `scope`, wherever and however often it is written, so the value it
/// builds on shows again. Comments and everything else stay. Unchanged if it isn't set there.
pub fn remove_value(src: &str, scope: Scope, key: &str) -> Result<String, String> {
    keeping_bom(src, |src| remove_value_in(src, scope, key))
}

fn remove_value_in(src: &str, scope: Scope, key: &str) -> Result<String, String> {
    let mut doc = DocumentMut::parse(src)
        .map_err(|e| format!("The file isn't valid TOML ({}); fix it first", e.kind))?;
    for p in places(&doc, scope, key).iter().rev() {
        let p: Vec<&str> = p.iter().map(String::as_str).collect();
        doc.remove(&p).map_err(edit_error)?;
    }
    Ok(doc.into_string())
}

/// Whether `src` sets `key` in `scope`.
pub fn is_set(src: &str, scope: Scope, key: &str) -> bool {
    DocumentMut::parse(src.strip_prefix('\u{feff}').unwrap_or(src))
        .is_ok_and(|doc| !places(&doc, scope, key).is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    const FILE: &str = r##"# My theme: a comment at the top.
name = "Mine"
extends = "builtin:classic"
"chip.radius" = 0

[palette]
# The brand colour.
brand = "#0f766e" # inline comment
accent = "brand"

[row]
radius = "md"   # rounded rows
padding_y = "s2"

[dark]
surface.page = "#101114"

[light.surface]
page = "#f3f4f7"
"##;

    fn value_of(src: &str, dark: bool, key: &str) -> Option<String> {
        let (doc, diags) = parse(src, "t.toml");
        assert!(diags.is_empty(), "{diags:?}");
        doc.entries(dark)
            .filter(|e| e.key == key)
            .last()
            .map(|e| expr_text(&e.expr))
    }

    #[test]
    fn setting_a_value_keeps_every_comment_and_the_order() {
        let v = parse_input("row.radius", "lg").unwrap();
        let out = set_value(FILE, Scope::Shared, "row.radius", &v).unwrap();
        assert_eq!(out, FILE.replace("radius = \"md\"", "radius = \"lg\""));
        assert_eq!(value_of(&out, true, "row.radius").as_deref(), Some("lg"));

        // A key written with quotes is found too.
        let v = parse_input("chip.radius", "4").unwrap();
        let out = set_value(FILE, Scope::Shared, "chip.radius", &v).unwrap();
        assert!(out.contains("\"chip.radius\" = 4"), "{out}");
        assert!(out.contains("# inline comment") && out.contains("# rounded rows"));
    }

    #[test]
    fn a_new_value_goes_into_its_group_or_a_new_table() {
        let v = parse_input("row.selected_fill", "alpha(brand, 0.2)").unwrap();
        let out = set_value(FILE, Scope::Shared, "row.selected_fill", &v).unwrap();
        assert!(out.starts_with("# My theme: a comment at the top.\n"));
        let row = out.find("[row]").unwrap();
        let dark = out.find("[dark]").unwrap();
        let at = out.find("selected_fill").unwrap();
        assert!(row < at && at < dark, "{out}");
        assert_eq!(
            value_of(&out, false, "row.selected_fill").as_deref(),
            Some("alpha(brand, 0.2)")
        );

        let v = parse_input("statusbar.group_gap", "s3").unwrap();
        let out = set_value(FILE, Scope::Shared, "statusbar.group_gap", &v).unwrap();
        assert!(out.ends_with("[statusbar]\ngroup_gap = \"s3\"\n"), "{out}");
        assert_eq!(
            value_of(&out, true, "statusbar.group_gap").as_deref(),
            Some("s3")
        );
    }

    #[test]
    fn each_mode_has_its_own_value() {
        let v = parse_input("surface.page", "#000000").unwrap();
        let out = set_value(FILE, Scope::Dark, "surface.page", &v).unwrap();
        assert_eq!(
            value_of(&out, true, "surface.page").as_deref(),
            Some("#000000")
        );
        assert_eq!(
            value_of(&out, false, "surface.page").as_deref(),
            Some("#f3f4f7")
        );
        let out = set_value(&out, Scope::Light, "text.base", &v).unwrap();
        assert_eq!(
            value_of(&out, false, "text.base").as_deref(),
            Some("#000000")
        );
        assert_eq!(value_of(&out, true, "text.base"), None);
        assert!(is_set(&out, Scope::Light, "text.base"));
        assert!(!is_set(&out, Scope::Shared, "text.base"));
    }

    #[test]
    fn resetting_takes_the_key_out_and_nothing_else() {
        let out = remove_value(FILE, Scope::Shared, "row.radius").unwrap();
        assert_eq!(out, FILE.replace("radius = \"md\"   # rounded rows\n", ""));
        assert_eq!(value_of(&out, true, "row.radius"), None);
        let out = remove_value(&out, Scope::Dark, "surface.page").unwrap();
        assert_eq!(value_of(&out, true, "surface.page"), None);
        assert_eq!(
            value_of(&out, false, "surface.page").as_deref(),
            Some("#f3f4f7")
        );
        assert!(out.contains("# The brand colour."));
        // Not set there: unchanged.
        assert_eq!(
            remove_value(FILE, Scope::Light, "row.radius").unwrap(),
            FILE
        );
    }

    #[test]
    fn typed_values_are_checked_and_kept_in_range() {
        assert!(matches!(
            parse_input("row.radius", "12"),
            Ok(Value::Integer(12))
        ));
        assert!(matches!(
            parse_input("row.radius", "md"),
            Ok(Value::String(_))
        ));
        assert!(
            parse_input("row.radius", "5000")
                .unwrap_err()
                .contains("0 to 999")
        );
        assert!(
            parse_input("typography.ui_scale", "9")
                .unwrap_err()
                .contains("0.5 to 3")
        );
        assert!(parse_input("surface.page", "nope(").is_err());
        assert!(parse_input("surface.page", "oklch(0.5 0.1 200)").is_ok());
        assert!(parse_input("surface.page", "mix(accent, #fff, 0.5)").is_ok());
        assert!(parse_input("density", "roomy").is_err());
        assert!(parse_input("panel.style", "card").is_ok());
        assert!(parse_input("elevation.raised", r#"["0 1 2 0 shadow"]"#).is_ok());
        assert!(parse_input("typography.fonts.ui", "Inter Display").is_ok());
        assert!(parse_input("no.such.key", "1").is_err());
        assert!(parse_input("row.radius", " ").is_err());
    }

    #[test]
    fn values_read_back_as_typed() {
        for (key, text) in [
            ("row.radius", "md"),
            ("row.radius", "7"),
            ("surface.page", "#0f766e"),
            ("surface.page", "alpha(accent, 0.2)"),
            ("surface.page", "mix(accent, surface.base, 0.5)"),
            ("selection.caret", "none"),
            ("density", "compact"),
            ("panel.style", "card"),
            ("controls.focus_ring", "[2, 1]"),
            (
                "elevation.raised",
                r#"["0 1 2 0 shadow", "0 0 0 1 card_border inset"]"#,
            ),
        ] {
            let v = parse_input(key, text).unwrap();
            let out = set_value("", Scope::Shared, key, &v).unwrap();
            assert_eq!(value_of(&out, true, key).as_deref(), Some(text), "{out}");
        }
        assert_eq!(scale_of("row.radius"), Some(Scale::Radius));
        assert_eq!(scale_of("row.padding_y"), Some(Scale::Space));
        assert_eq!(scale_of("radius.md"), None);
        assert_eq!(scale_of("surface.page"), None);
    }

    #[test]
    fn gradients_are_set_removed_and_read_back() {
        let one = "linear(160deg, #0b0820 0%, violet 100%)";
        let two = r#"["linear(150deg, oklch(0.95 0.035 220) 0%, #241a5c 60%, accent 100%)", "radial(20% 15%, 60% 55%, alpha(violet, 0.5) 0%, alpha(violet, 0) 100%)"]"#;
        for text in [one, two, "none", "glass.accent"] {
            let v = parse_input("glass.page", text).unwrap();
            let out = set_value(FILE, Scope::Dark, "glass.page", &v).unwrap();
            assert_eq!(
                value_of(&out, true, "glass.page").as_deref(),
                Some(text),
                "{out}"
            );
            assert_eq!(value_of(&out, false, "glass.page"), None);
            assert!(out.contains("# The brand colour."), "{out}");
            let back = remove_value(&out, Scope::Dark, "glass.page").unwrap();
            assert_eq!(value_of(&back, true, "glass.page"), None);
            assert!(!is_set(&back, Scope::Dark, "glass.page"));
        }

        // Stops written without positions read back with them, as the same gradient.
        let v = parse_input("glass.accent", "linear(110deg, accent, #3b82f6)").unwrap();
        let out = set_value("", Scope::Shared, "glass.accent", &v).unwrap();
        let shown = value_of(&out, false, "glass.accent").unwrap();
        assert_eq!(shown, "linear(110deg, accent 0%, #3b82f6 100%)");
        let again = set_value(
            "",
            Scope::Shared,
            "glass.accent",
            &parse_input("glass.accent", &shown).unwrap(),
        )
        .unwrap();
        assert_eq!(value_of(&again, false, "glass.accent"), Some(shown));

        // A bad gradient is refused with why.
        for bad in [
            "linear(160deg)",
            "conic(0deg, #000, #fff)",
            "linear(160deg, #000, nope(",
            "[1, 2]",
            "12",
        ] {
            let e = parse_input("glass.page", bad).unwrap_err();
            assert!(!e.is_empty(), "{bad}");
        }
        assert!(
            parse_input("glass.page", "linear(160deg)")
                .unwrap_err()
                .contains("no colours")
        );
        assert!(
            parse_input("glass.page", "conic(0deg, #000)")
                .unwrap_err()
                .contains("linear or radial")
        );

        // Gradients name no scale step, and neither do the glass group's numbers.
        for key in [
            "glass.page",
            "glass.accent",
            "glass.blur",
            "glass.edge_width",
        ] {
            assert_eq!(scale_of(key), None, "{key}");
        }
    }

    #[test]
    fn crlf_files_keep_their_line_endings() {
        let src = FILE.replace('\n', "\r\n");
        let v = parse_input("row.radius", "lg").unwrap();
        let out = set_value(&src, Scope::Shared, "row.radius", &v).unwrap();
        assert_eq!(out, src.replace("radius = \"md\"", "radius = \"lg\""));
        let v = parse_input("statusbar.group_gap", "s3").unwrap();
        let out = set_value(&src, Scope::Shared, "statusbar.group_gap", &v).unwrap();
        assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
        assert_eq!(
            value_of(&out, true, "statusbar.group_gap").as_deref(),
            Some("s3")
        );
        let out = remove_value(&src, Scope::Shared, "row.radius").unwrap();
        assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
        assert_eq!(value_of(&out, true, "row.radius"), None);
    }

    #[test]
    fn a_byte_order_mark_stays() {
        let src = format!("\u{feff}{FILE}");
        let v = parse_input("row.radius", "lg").unwrap();
        let out = set_value(&src, Scope::Shared, "row.radius", &v).unwrap();
        assert!(out.starts_with("\u{feff}# My theme"), "{out:?}");
        assert_eq!(
            value_of(&out[3..], true, "row.radius").as_deref(),
            Some("lg")
        );
        let out = remove_value(&src, Scope::Shared, "row.radius").unwrap();
        assert!(out.starts_with('\u{feff}'));
        assert!(is_set(&src, Scope::Shared, "chip.radius"));
    }

    #[test]
    fn inline_tables_and_quoted_dotted_keys_are_edited_where_they_are() {
        let src = "name = \"T\"\nrow = { radius = 4, padding_y = \"s2\" } # inline\n\"chip.radius\" = 1\n";
        let v = parse_input("row.radius", "9").unwrap();
        let out = set_value(src, Scope::Shared, "row.radius", &v).unwrap();
        assert!(
            out.contains("radius = 9") && out.contains("# inline"),
            "{out}"
        );
        assert_eq!(value_of(&out, true, "row.radius").as_deref(), Some("9"));
        assert_eq!(value_of(&out, true, "row.padding_y").as_deref(), Some("s2"));
        let out = remove_value(src, Scope::Shared, "row.radius").unwrap();
        assert_eq!(value_of(&out, true, "row.radius"), None);
        assert_eq!(value_of(&out, true, "row.padding_y").as_deref(), Some("s2"));
        let v = parse_input("chip.radius", "6").unwrap();
        let out = set_value(src, Scope::Shared, "chip.radius", &v).unwrap();
        assert!(out.contains("\"chip.radius\" = 6"), "{out}");
        assert_eq!(
            out.matches("radius").count(),
            2,
            "not added a second time: {out}"
        );
        let out = remove_value(src, Scope::Shared, "chip.radius").unwrap();
        assert!(!out.contains("chip"), "{out}");
    }

    #[test]
    fn a_mode_tables_sub_table_is_found() {
        let src = "name = \"T\"\n\n[dark.row]\n# dark rows\nradius = 3\n";
        let v = parse_input("row.radius", "5").unwrap();
        let out = set_value(src, Scope::Dark, "row.radius", &v).unwrap();
        assert_eq!(out, src.replace("radius = 3", "radius = 5"));
        assert_eq!(value_of(&out, true, "row.radius").as_deref(), Some("5"));
        assert_eq!(value_of(&out, false, "row.radius"), None);
        assert!(is_set(src, Scope::Dark, "row.radius"));
        assert!(!is_set(src, Scope::Shared, "row.radius"));
        let out = remove_value(src, Scope::Dark, "row.radius").unwrap();
        assert!(
            out.contains("# dark rows") && !out.contains("radius"),
            "{out}"
        );
    }

    #[test]
    fn a_key_set_both_shared_and_for_a_mode_is_edited_only_in_the_scope_asked() {
        let src = "[row]\nradius = 4\n\n[dark]\nrow.radius = 8\n";
        let v = parse_input("row.radius", "6").unwrap();
        let out = set_value(src, Scope::Dark, "row.radius", &v).unwrap();
        assert!(
            out.contains("radius = 4") && out.contains("row.radius = 6"),
            "{out}"
        );
        let out = set_value(src, Scope::Shared, "row.radius", &v).unwrap();
        assert!(
            out.contains("radius = 6") && out.contains("row.radius = 8"),
            "{out}"
        );
        assert_eq!(
            value_of(&out, true, "row.radius").as_deref(),
            Some("8"),
            "the mode's wins"
        );
        assert_eq!(value_of(&out, false, "row.radius").as_deref(), Some("6"));
        let out = remove_value(src, Scope::Dark, "row.radius").unwrap();
        assert_eq!(value_of(&out, true, "row.radius").as_deref(), Some("4"));
        let out = remove_value(src, Scope::Shared, "row.radius").unwrap();
        assert_eq!(value_of(&out, false, "row.radius"), None);
        assert_eq!(value_of(&out, true, "row.radius").as_deref(), Some("8"));
    }
}
