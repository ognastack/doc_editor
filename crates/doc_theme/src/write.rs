//! Writing a theme out as a theme file: every value of both modes, each in the form that
//! reads back to exactly the same value. Values equal in both modes go in the shared part,
//! the rest under `[light]` and `[dark]`.
//!
//! Colours that are a palette colour (at some opacity) are written as the palette name
//! (`"alpha(accent, 0.18)"`), corners that are a step of the radius scale as the step
//! (`"md"`), and padding and gaps that are a step of the spacing scale as the step (`"s4"`):
//! so a theme that builds on the file and changes the accent or a scale changes everything
//! drawn from it.

use std::fmt::Write as _;

use crate::scale::Shadow;
use crate::tokens::{PanelStyle, Tokens};
use crate::visit::{RADIUS_NAMES, SPACE_NAMES, Slot};
use crate::{Density, Rgba, Source};

/// A number in the shortest form that reads back as the same `f32`.
pub fn number(v: f32) -> String {
    format!("{v}")
}

/// A colour literal that reads back exactly: `#rrggbb[aa]`, `oklch(…)` or `linear(…)`, as it
/// was written.
pub fn color_literal(c: Rgba) -> String {
    let a = c.alpha;
    let tail = |s: String| {
        if a == 1.0 {
            format!("{s})")
        } else {
            format!("{s} / {})", number(a))
        }
    };
    match c.source {
        Source::Srgb8([r, g, b]) => {
            let hex = format!("#{r:02x}{g:02x}{b:02x}");
            let byte = (a * 255.0).round();
            if a == 1.0 {
                hex
            } else if (0.0..=255.0).contains(&byte) && f32::from(byte as u8) / 255.0 == a {
                format!("{hex}{:02x}", byte as u8)
            } else {
                format!("alpha({hex}, {})", number(a))
            }
        }
        Source::Oklch([l, ch, h]) => {
            tail(format!("oklch({} {} {}", number(l), number(ch), number(h)))
        }
        Source::Linear([r, g, b]) => {
            tail(format!("linear({} {} {}", number(r), number(g), number(b)))
        }
    }
}

/// `c` as a palette name when one has its channels (at its opacity or another), else as a
/// literal.
fn color_in(c: Rgba, palette: &[(String, Rgba)]) -> String {
    if let Some((name, _)) = palette.iter().find(|(_, p)| *p == c) {
        return name.clone();
    }
    match palette.iter().find(|(_, p)| p.source == c.source) {
        Some((name, _)) => format!("alpha({name}, {})", number(c.alpha)),
        None => color_literal(c),
    }
}

fn shadow(s: &Shadow, palette: &[(String, Rgba)]) -> String {
    let mut out = format!(
        "{} {} {} {} {}",
        number(s.x),
        number(s.y),
        number(s.blur),
        number(s.spread),
        color_in(s.color, palette)
    );
    if s.inset {
        out.push_str(" inset");
    }
    out
}

fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether a number at `key` is a spacing (padding, a gap…) that may be written as a step.
fn is_spacing(key: &str) -> bool {
    let last = key.rsplit('.').next().unwrap_or(key);
    !key.starts_with("space.")
        && ["padding", "gap", "margin", "spacing", "indent"]
            .iter()
            .any(|w| last.contains(w))
}

/// Every value of `t` as `(key, TOML value)`, in declaration order.
fn values(t: &Tokens) -> Vec<(String, String)> {
    let mut t = t.clone();
    let mut palette = Vec::new();
    t.palette
        .clone()
        .for_each_palette(|name, c| palette.push((name.to_owned(), c)));
    let radius: Vec<(&str, f32)> = RADIUS_NAMES
        .iter()
        .copied()
        .zip([
            t.radius.none,
            t.radius.xs,
            t.radius.sm,
            t.radius.md,
            t.radius.lg,
            t.radius.xl,
            t.radius.xxl,
            t.radius.full,
        ])
        .collect();
    let space: Vec<(&str, f32)> = SPACE_NAMES.iter().copied().zip(t.space.steps).collect();
    let mut out = Vec::new();
    t.for_each_slot(|key, slot| {
        let in_palette = key.starts_with("palette.");
        let v = match slot {
            Slot::Color(c) if in_palette => quoted(&color_literal(*c)),
            Slot::Color(c) => quoted(&color_in(*c, &palette)),
            Slot::OptColor(None) => quoted("none"),
            Slot::OptColor(Some(c)) => quoted(&color_in(*c, &palette)),
            Slot::Number(n) => {
                let last = key.rsplit('.').next().unwrap_or(key);
                let step = if last.contains("radius") && !key.starts_with("radius.") {
                    radius.iter().find(|(_, r)| r == n).map(|(s, _)| *s)
                } else if is_spacing(key) {
                    space.iter().find(|(_, r)| r == n).map(|(s, _)| *s)
                } else {
                    None
                };
                match step {
                    Some(s) => quoted(s),
                    None => number(*n),
                }
            }
            Slot::Bool(b) => b.to_string(),
            Slot::Font(None) => quoted("default"),
            Slot::Font(Some(f)) => quoted(f),
            Slot::Density(d) => quoted(match d {
                Density::Compact => "compact",
                Density::Regular => "regular",
                Density::Comfortable => "comfortable",
            }),
            Slot::PanelStyle(p) => quoted(match p {
                PanelStyle::Flat => "flat",
                PanelStyle::Card => "card",
            }),
            Slot::Pair(None) => quoted("none"),
            Slot::Pair(Some([a, b])) => format!("[{}, {}]", number(*a), number(*b)),
            Slot::Shadows(list) if list.is_empty() => "[]".into(),
            Slot::Shadows(list) => {
                let items: Vec<String> =
                    list.iter().map(|s| quoted(&shadow(s, &palette))).collect();
                format!("[{}]", items.join(", "))
            }
        };
        out.push((key.to_owned(), v));
    });
    out
}

impl crate::tokens::Palette {
    /// Calls `f` with each palette colour's name and value, in order.
    pub fn for_each_palette(&mut self, mut f: impl FnMut(&str, Rgba)) {
        use crate::Visit;
        let mut path = String::new();
        self.visit(&mut path, &mut |key, slot| {
            if let Slot::Color(c) = slot {
                f(key, *c);
            }
        });
    }
}

/// Writes `(key, value)` lines grouped into tables by their first segment, under `prefix`
/// (`""`, `"light."` or `"dark."`): top-level values first.
fn write_tables(out: &mut String, prefix: &str, values: &[(String, String)]) {
    let (top, grouped): (Vec<_>, Vec<_>) = values.iter().partition(|(k, _)| !k.contains('.'));
    if !top.is_empty() && !prefix.is_empty() {
        let _ = writeln!(out, "\n[{}]", prefix.trim_end_matches('.'));
    }
    for (key, v) in top {
        let _ = writeln!(out, "{key} = {v}");
    }
    let mut table = "";
    for (key, v) in grouped {
        let (group, rest) = key.split_once('.').unwrap_or(("", key));
        if group != table {
            let _ = writeln!(out, "\n[{prefix}{group}]");
            table = group;
        }
        let _ = writeln!(out, "{rest} = {v}");
    }
}

/// `light` and `dark` (the same theme in its two modes) as a theme file named `name`, which
/// [`crate::parse`] and [`crate::resolve`] read back to exactly these values.
pub fn write_theme(name: &str, header: &str, light: &Tokens, dark: &Tokens) -> String {
    let l = values(light);
    let d = values(dark);
    let mut shared = Vec::new();
    let mut only_light = Vec::new();
    let mut only_dark = Vec::new();
    for ((key, lv), (_, dv)) in l.iter().zip(&d) {
        if lv == dv {
            shared.push((key.clone(), lv.clone()));
        } else {
            only_light.push((key.clone(), lv.clone()));
            only_dark.push((key.clone(), dv.clone()));
        }
    }
    let mut out = String::new();
    for line in header.lines() {
        let _ = writeln!(out, "{}", format!("# {line}").trim_end());
    }
    let _ = writeln!(out, "name = {}", quoted(name));
    write_tables(&mut out, "", &shared);
    let _ = writeln!(out, "\n# The light mode.");
    write_tables(&mut out, "light.", &only_light);
    let _ = writeln!(out, "\n# The dark mode.");
    write_tables(&mut out, "dark.", &only_dark);
    out
}
