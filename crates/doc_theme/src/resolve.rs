//! Working out a theme: the values of a chain of theme files (Classic first, the chosen theme
//! last), then style snippets, then the user's preferences, into one [`Tokens`].
//!
//! Each key takes the value of the last file that sets it. Values may name other values (a
//! palette colour, another key, a scale step), which are worked out first, whichever file set
//! them; a value that can't be worked out (a name nothing defines, a loop) is reported and the
//! key keeps the value from the file before.

use std::collections::{HashMap, HashSet};

use crate::expr::{ColorExpr, Expr, GradientExpr, ShadowExpr, parse_color};
use crate::file::{Diagnostic, Entry, MAX_DIAGNOSTICS, ThemeDoc};
use crate::scale::{Gradient, Shadow};
use crate::tokens::{PanelStyle, Tokens};
use crate::visit::{Kind, Slot, kind_of};
use crate::{Density, Rgba};

/// How round corners are, on top of the theme's own radii.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Corners {
    /// Nearly square.
    Sharp,
    /// As the theme has them.
    #[default]
    Default,
    /// Rounder.
    Round,
}

impl Corners {
    /// What the radius scale's steps (`xs` to `xxl`) are multiplied by.
    pub fn factor(self) -> f32 {
        match self {
            Corners::Sharp => 0.4,
            Corners::Default => 1.0,
            Corners::Round => 1.6,
        }
    }
}

/// The user's appearance choices that apply over any theme.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prefs {
    /// A colour expression (`#0f766e`, `oklch(0.6 0.15 200)`) for the accent.
    pub accent: Option<String>,
    pub density: Option<Density>,
    pub corners: Corners,
    pub ui_font: Option<String>,
    pub mono_font: Option<String>,
    /// The note editor's text size, in points.
    pub editor_font_size: Option<f32>,
    /// The rendered note's column width, in points.
    pub prose_width: Option<f32>,
    /// Flat panes or card panes over the theme's own choice (`panel.style`).
    pub panel_style: Option<PanelStyle>,
}

/// The file name preference problems are reported under.
pub const PREFS_FILE: &str = "Appearance settings";

/// Inheritance deeper than this is a mistake (or a loop).
pub const MAX_DEPTH: usize = 8;

/// A value that names another value, which names another… is followed at most this deep.
pub const MAX_REF_DEPTH: usize = 64;

/// A value, worked out.
#[derive(Clone, Debug, PartialEq)]
enum Val {
    Color(Rgba),
    OptColor(Option<Rgba>),
    Number(f32),
    Bool(bool),
    Font(Option<String>),
    Density(Density),
    PanelStyle(PanelStyle),
    Pair(Option<[f32; 2]>),
    Shadows(Vec<Shadow>),
    Gradients(Vec<Gradient>),
}

impl Val {
    fn kind(&self) -> Kind {
        match self {
            Val::Color(_) => Kind::Color,
            Val::OptColor(_) => Kind::OptColor,
            Val::Number(_) => Kind::Number,
            Val::Bool(_) => Kind::Bool,
            Val::Font(_) => Kind::Font,
            Val::Density(_) => Kind::Density,
            Val::PanelStyle(_) => Kind::PanelStyle,
            Val::Pair(_) => Kind::Pair,
            Val::Shadows(_) => Kind::Shadows,
            Val::Gradients(_) => Kind::Gradients,
        }
    }

    fn color(&self) -> Option<Rgba> {
        match self {
            Val::Color(c) | Val::OptColor(Some(c)) => Some(*c),
            _ => None,
        }
    }
}

/// One value a file sets, with the file it is in.
#[derive(Clone)]
struct Setting {
    entry: Entry,
    file: String,
    /// Which file: its place in the chain, then the snippets after it, or [`PREFS_SRC`].
    src: usize,
}

/// The [`Setting::src`] of the user's preferences.
const PREFS_SRC: usize = usize::MAX;

/// Where the value a key ends up with is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// By a theme of the chain, by its place in it (the chosen theme last).
    Theme(usize),
    /// By a style snippet, by its place in the snippets.
    Snippet(usize),
    /// By the user's appearance preferences (accent, density, corners, fonts…).
    Prefs,
}

/// Where a key's value is set, and as what.
#[derive(Clone, Debug, PartialEq)]
pub struct Provenance {
    pub origin: Origin,
    /// The value as that file writes it.
    pub expr: Expr,
}

struct Ctx {
    /// Per key, every file's value, the first file's first.
    stacks: HashMap<String, Vec<Setting>>,
    done: HashMap<String, Result<Val, String>>,
    /// Per key worked out, which of its settings gave the value (the last that works).
    chosen: HashMap<String, usize>,
    busy: HashSet<String>,
    /// How many values [`Self::get`] is inside.
    depth: usize,
    diags: Vec<Diagnostic>,
}

impl Ctx {
    fn new() -> Self {
        Ctx {
            stacks: HashMap::new(),
            done: HashMap::new(),
            chosen: HashMap::new(),
            busy: HashSet::new(),
            depth: 0,
            diags: Vec::new(),
        }
    }

    fn push(&mut self, entry: &Entry, file: &str, src: usize) {
        self.stacks
            .entry(entry.key.clone())
            .or_default()
            .push(Setting {
                entry: entry.clone(),
                file: file.to_owned(),
                src,
            });
    }

    /// The value of `key`: the last file's that works, or `Err` when none is set (or none
    /// works).
    fn get(&mut self, key: &str) -> Result<Val, String> {
        if let Some(v) = self.done.get(key) {
            return v.clone();
        }
        if self.busy.contains(key) {
            return Err(format!("{key} refers back to itself"));
        }
        if self.depth >= MAX_REF_DEPTH {
            // Not kept: from a shallower start the same key may work out.
            return Err(format!(
                "{key} is reached through more than {MAX_REF_DEPTH} other values"
            ));
        }
        self.busy.insert(key.to_owned());
        self.depth += 1;
        let settings = self.stacks.get(key).cloned().unwrap_or_default();
        let mut result = Err(if settings.is_empty() {
            format!("nothing sets {key}")
        } else {
            format!("{key} can't be worked out")
        });
        for (i, s) in settings.iter().enumerate().rev() {
            match self.eval(key, &s.entry.expr) {
                Ok(v) => {
                    result = Ok(v);
                    self.chosen.insert(key.to_owned(), i);
                    break;
                }
                Err(msg) => {
                    let fallback = if settings.len() > 1 {
                        "; using the value it builds on"
                    } else {
                        ""
                    };
                    self.diags.push(Diagnostic::error(
                        &s.file,
                        s.entry.at,
                        format!("{key}: {msg}{fallback}"),
                    ))
                }
            }
        }
        self.depth -= 1;
        self.busy.remove(key);
        self.done.insert(key.to_owned(), result.clone());
        result
    }

    fn eval(&mut self, key: &str, expr: &Expr) -> Result<Val, String> {
        let kind = kind_of(key).unwrap_or(Kind::Color);
        Ok(match expr {
            Expr::Color(c) => Val::Color(self.color(c)?),
            Expr::OptColor(None) => Val::OptColor(None),
            Expr::OptColor(Some(c)) => Val::OptColor(Some(self.color(c)?)),
            Expr::Number(n) => Val::Number(*n),
            Expr::Bool(b) => Val::Bool(*b),
            Expr::Font(f) => Val::Font(f.clone()),
            Expr::Density(d) => Val::Density(*d),
            Expr::PanelStyle(p) => Val::PanelStyle(*p),
            Expr::Pair(p) => Val::Pair(*p),
            Expr::Shadows(list) => Val::Shadows(
                list.iter()
                    .map(|s| self.shadow(s))
                    .collect::<Result<_, _>>()?,
            ),
            Expr::Gradients(list) => Val::Gradients(
                list.iter()
                    .map(|g| self.gradient(g))
                    .collect::<Result<_, _>>()?,
            ),
            Expr::Ref(other) => {
                let other_kind =
                    kind_of(other).ok_or_else(|| format!("there's no value called {other}"))?;
                let v = self.get(other)?;
                match (kind, v) {
                    (Kind::Color, v) if v.color().is_some() => {
                        Val::Color(v.color().unwrap_or_default())
                    }
                    (Kind::OptColor, Val::Color(c)) => Val::OptColor(Some(c)),
                    (k, v) if v.kind() == k => v,
                    _ => {
                        return Err(format!(
                            "{other} is a different kind of value ({other_kind:?}, not {kind:?})"
                        ));
                    }
                }
            }
        })
    }

    fn shadow(&mut self, s: &ShadowExpr) -> Result<Shadow, String> {
        Ok(Shadow {
            x: s.x,
            y: s.y,
            blur: s.blur,
            spread: s.spread,
            color: self.color(&s.color)?,
            inset: s.inset,
        })
    }

    fn gradient(&mut self, g: &GradientExpr) -> Result<Gradient, String> {
        Ok(Gradient {
            shape: g.shape,
            stops: g
                .stops
                .iter()
                .map(|(t, c)| Ok((*t, self.color(c)?)))
                .collect::<Result<_, String>>()?,
        })
    }

    fn color(&mut self, c: &ColorExpr) -> Result<Rgba, String> {
        match c {
            ColorExpr::Lit(c) => Ok(*c),
            ColorExpr::Name(name) => {
                let key = format!("palette.{name}");
                if !self.stacks.contains_key(&key) && name == "transparent" {
                    return Ok(Rgba::TRANSPARENT);
                }
                match self.get(&key) {
                    Ok(v) => v.color().ok_or_else(|| format!("{name} isn't a colour")),
                    Err(_) if !self.stacks.contains_key(&key) => {
                        Err(format!("there's no colour called {name} in the palette"))
                    }
                    Err(e) => Err(e),
                }
            }
            ColorExpr::Ref(key) => {
                if kind_of(key).is_none() && !self.stacks.contains_key(key) {
                    return Err(format!("there's no value called {key}"));
                }
                let v = self.get(key)?;
                v.color()
                    .ok_or_else(|| format!("{key} isn't a colour (or isn't set)"))
            }
            ColorExpr::Mix(a, b, t) => Ok(self.color(a)?.mix(self.color(b)?, *t)),
            ColorExpr::Alpha(c, a) => Ok(self.color(c)?.alpha(a.clamp(0.0, 1.0))),
        }
    }
}

/// The themes `chain` (the one it all builds on first, the chosen theme last), then the style
/// snippets `styles` in order, then `prefs`, in the `dark` or light mode, with density applied
/// ([`Tokens::densified`]). Problems are reported, never fatal: a value that can't be worked
/// out keeps the one before it.
pub fn resolve(
    chain: &[&ThemeDoc],
    styles: &[&ThemeDoc],
    dark: bool,
    prefs: &Prefs,
) -> (Tokens, Vec<Diagnostic>) {
    let (t, diags) = resolve_raw(chain, styles, dark, prefs);
    (t.densified(), diags)
}

/// As [`resolve`], without density applied: the values as the files set them (with
/// `density` itself as chosen), for an editor that writes them back.
pub fn resolve_raw(
    chain: &[&ThemeDoc],
    styles: &[&ThemeDoc],
    dark: bool,
    prefs: &Prefs,
) -> (Tokens, Vec<Diagnostic>) {
    let mut ctx = Ctx::new();
    push_all(&mut ctx, chain, styles, dark);
    apply_prefs(&mut ctx, prefs);

    let mut t = Tokens {
        name: chain
            .iter()
            .rev()
            .find_map(|d| d.name.clone())
            .unwrap_or_else(|| "Untitled".into()),
        dark,
        ..Tokens::default()
    };
    t.for_each_slot(|key, slot| {
        let Ok(v) = ctx.get(key) else {
            return;
        };
        match (slot, v) {
            (Slot::Color(s), Val::Color(v)) => *s = v,
            (Slot::OptColor(s), Val::OptColor(v)) => *s = v,
            (Slot::Number(s), Val::Number(v)) => *s = v,
            (Slot::Bool(s), Val::Bool(v)) => *s = v,
            (Slot::Font(s), Val::Font(v)) => *s = v,
            (Slot::Density(s), Val::Density(v)) => *s = v,
            (Slot::PanelStyle(s), Val::PanelStyle(v)) => *s = v,
            (Slot::Pair(s), Val::Pair(v)) => *s = v,
            (Slot::Shadows(s), Val::Shadows(v)) => *s = v,
            (Slot::Gradients(s), Val::Gradients(v)) => *s = v,
            _ => {}
        }
    });
    // Keep every value drawable, saying where each one that had to move was set.
    for (key, why) in t.sanitize() {
        let (file, at) = ctx
            .stacks
            .get(&key)
            .and_then(|s| s.last())
            .map(|s| (s.file.clone(), s.entry.at))
            .unwrap_or_else(|| (PREFS_FILE.to_owned(), (0, 0)));
        ctx.diags
            .push(Diagnostic::warning(&file, at, format!("{key}: {why}")));
    }
    let mut diags = ctx.diags;
    let mut seen = HashSet::new();
    diags.retain(|d| seen.insert(d.clone()));
    sort_problems(&mut diags);
    (t, diags)
}

fn push_all(ctx: &mut Ctx, chain: &[&ThemeDoc], styles: &[&ThemeDoc], dark: bool) {
    for (src, doc) in chain.iter().chain(styles).enumerate() {
        for entry in doc.entries(dark) {
            ctx.push(entry, &doc.file, src);
        }
    }
}

/// For every key some file (or a preference) sets, where the value it ends up with is set,
/// with the same files as [`resolve`]: the last one that sets the key with a value that works
/// out (one that doesn't falls back to the one before it, as [`resolve`] does).
pub fn provenance(
    chain: &[&ThemeDoc],
    styles: &[&ThemeDoc],
    dark: bool,
    prefs: &Prefs,
) -> HashMap<String, Provenance> {
    let mut ctx = Ctx::new();
    push_all(&mut ctx, chain, styles, dark);
    apply_prefs(&mut ctx, prefs);
    let keys: Vec<String> = ctx.stacks.keys().cloned().collect();
    for key in &keys {
        let _ = ctx.get(key);
    }
    ctx.stacks
        .iter()
        .filter_map(|(key, stack)| {
            // None works out: the last file's, whose problem is reported.
            let used = ctx
                .chosen
                .get(key)
                .and_then(|i| stack.get(*i))
                .or(stack.last())?;
            let origin = match used.src {
                PREFS_SRC => Origin::Prefs,
                i if i < chain.len() => Origin::Theme(i),
                i => Origin::Snippet(i - chain.len()),
            };
            Some((
                key.clone(),
                Provenance {
                    origin,
                    expr: used.entry.expr.clone(),
                },
            ))
        })
        .collect()
}

/// Sorts problems the way they are listed: by file, then where in it, then by message, with
/// repeats dropped.
pub fn sort_problems(diags: &mut Vec<Diagnostic>) {
    diags.sort_by(|a, b| {
        (&a.file, a.line, a.col, &a.message).cmp(&(&b.file, b.line, b.col, &b.message))
    });
    diags.dedup();
    // At most so many per file, with the rest counted.
    let mut out: Vec<Diagnostic> = Vec::with_capacity(diags.len());
    let mut i = 0;
    while i < diags.len() {
        let file = diags[i].file.clone();
        let end = diags[i..]
            .iter()
            .position(|d| d.file != file)
            .map_or(diags.len(), |n| i + n);
        let n = end - i;
        out.extend(diags[i..end].iter().take(MAX_DIAGNOSTICS).cloned());
        if n > MAX_DIAGNOSTICS {
            let more = n - MAX_DIAGNOSTICS;
            out.push(Diagnostic::warning(
                &file,
                (0, 0),
                format!(
                    "…and {more} more {}",
                    if more == 1 { "problem" } else { "problems" }
                ),
            ));
        }
        i = end;
    }
    *diags = out;
}

/// Puts the preferences on top of every file: as values of their own, so whatever names the
/// accent (row fills, links, focus rings) follows it.
fn apply_prefs(ctx: &mut Ctx, prefs: &Prefs) {
    let set = |ctx: &mut Ctx, key: &str, expr: Expr| {
        ctx.push(
            &Entry {
                key: key.to_owned(),
                expr,
                at: (0, 0),
            },
            PREFS_FILE,
            PREFS_SRC,
        )
    };
    if let Some(accent) = prefs.accent.as_deref().filter(|a| !a.trim().is_empty()) {
        match parse_color(accent) {
            Ok(c) => {
                set(ctx, "palette.accent", Expr::Color(c.clone()));
                set(ctx, "accent.solid", Expr::Color(c));
            }
            Err(msg) => ctx.diags.push(Diagnostic::error(
                PREFS_FILE,
                (0, 0),
                format!("the accent colour: {msg}"),
            )),
        }
    }
    if let Some(d) = prefs.density {
        set(ctx, "density", Expr::Density(d));
    }
    if let Some(font) = &prefs.ui_font {
        set(ctx, "typography.fonts.ui", Expr::Font(Some(font.clone())));
    }
    if let Some(font) = &prefs.mono_font {
        set(ctx, "typography.fonts.mono", Expr::Font(Some(font.clone())));
    }
    if let Some(style) = prefs.panel_style {
        set(ctx, "panel.style", Expr::PanelStyle(style));
    }
    if let Some(w) = prefs.prose_width.filter(|w| *w > 0.0) {
        set(ctx, "preview.prose_width", Expr::Number(w));
    }
    // These scale what the theme has, so they read it first, then start over with the new
    // values on top.
    let mut scaled = Vec::new();
    let k = prefs.corners.factor();
    if k != 1.0 {
        for step in ["xs", "sm", "md", "lg", "xl", "xxl"] {
            let key = format!("radius.{step}");
            if let Ok(Val::Number(r)) = ctx.get(&key) {
                scaled.push((key, (r * k).round()));
            }
        }
    }
    if let Some(size) = prefs.editor_font_size.filter(|s| *s > 0.0) {
        let line = match (
            ctx.get("typography.editor.size"),
            ctx.get("typography.editor.line_height"),
        ) {
            (Ok(Val::Number(s)), Ok(Val::Number(l))) if s > 0.0 => (size * l / s).round(),
            _ => (size * 1.5).round(),
        };
        scaled.push(("typography.editor.size".into(), size));
        scaled.push(("typography.editor.line_height".into(), line));
    }
    if !scaled.is_empty() {
        ctx.done.clear();
        for (key, v) in scaled {
            set(ctx, &key, Expr::Number(v));
        }
    }
}

/// The chain of themes `leaf` builds on, the first one first and `leaf` last, found with
/// `lookup` (which says why when it can't give a theme: "which isn't a theme here"). A theme
/// that names no theme to build on builds on `fallback` (Classic), unless it is `fallback`. A
/// missing theme, a loop, or a chain deeper than [`MAX_DEPTH`] is reported, and the chain
/// stops there and builds on `fallback`.
pub fn chain<'a>(
    leaf: &'a ThemeDoc,
    leaf_id: &str,
    fallback: &'a ThemeDoc,
    fallback_id: &str,
    lookup: impl Fn(&str) -> Result<&'a ThemeDoc, String>,
) -> (Vec<&'a ThemeDoc>, Vec<Diagnostic>) {
    let mut out = vec![leaf];
    let mut ids = vec![leaf_id.to_owned()];
    let mut diags = Vec::new();
    let mut cur = leaf;
    loop {
        if ids.last().is_some_and(|id| id == fallback_id) {
            break;
        }
        let parent_id = cur
            .extends
            .clone()
            .unwrap_or_else(|| fallback_id.to_owned());
        if ids.contains(&parent_id) {
            diags.push(Diagnostic::error(
                &cur.file,
                (0, 0),
                format!(
                    "the themes build on each other in a loop ({} → {}); building on \
                     {fallback_id} instead",
                    ids.iter()
                        .map(|id| crate::expr::shown(id))
                        .collect::<Vec<_>>()
                        .join(" → "),
                    crate::expr::shown(&parent_id)
                ),
            ));
            out.push(fallback);
            break;
        }
        if out.len() > MAX_DEPTH {
            diags.push(Diagnostic::error(
                &cur.file,
                (0, 0),
                format!(
                    "the themes build on more than {MAX_DEPTH} others; building on \
                     {fallback_id} instead"
                ),
            ));
            out.push(fallback);
            break;
        }
        let parent = if parent_id == fallback_id {
            Ok(fallback)
        } else {
            lookup(&parent_id)
        };
        match parent {
            Ok(p) => {
                out.push(p);
                ids.push(parent_id);
                cur = p;
            }
            Err(why) => {
                diags.push(Diagnostic::error(
                    &cur.file,
                    (0, 0),
                    format!(
                        "it builds on \"{}\", {why}; building on {fallback_id} instead",
                        crate::expr::shown(&parent_id)
                    ),
                ));
                out.push(fallback);
                break;
            }
        }
    }
    out.reverse();
    (out, diags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{Severity, parse};
    use crate::{CLASSIC_ID, classic, classic_doc};

    fn doc(src: &str) -> ThemeDoc {
        let (doc, diags) = parse(src, "t.toml");
        assert!(diags.is_empty(), "{diags:?}");
        doc
    }

    fn on_classic(src: &str, dark: bool, prefs: &Prefs) -> (Tokens, Vec<Diagnostic>) {
        let d = doc(src);
        resolve(&[classic_doc(), &d], &[], dark, prefs)
    }

    #[test]
    fn a_theme_changes_only_what_it_sets() {
        let (t, diags) = on_classic(
            "name = \"T\"\n[row]\nradius = 20\n",
            true,
            &Prefs::default(),
        );
        assert!(diags.is_empty(), "{diags:?}");
        let mut want = classic(true);
        want.row.radius = 20.0;
        want.name = "T".into();
        assert_eq!(t, want);
    }

    #[test]
    fn provenance_names_the_last_file_that_sets_each_value() {
        let mine = doc("[row]\nradius = \"lg\"\n[dark]\nsurface.page = \"#111111\"\n");
        let snippet = doc("[chip]\nradius = 0\n");
        let prefs = Prefs {
            density: Some(Density::Compact),
            ..Prefs::default()
        };
        let p = provenance(&[classic_doc(), &mine], &[&snippet], true, &prefs);
        assert_eq!(p["row.radius"].origin, Origin::Theme(1));
        assert_eq!(p["row.radius"].expr, Expr::Ref("radius.lg".into()));
        assert_eq!(p["surface.page"].origin, Origin::Theme(1));
        assert_eq!(p["text.base"].origin, Origin::Theme(0));
        assert_eq!(p["chip.radius"].origin, Origin::Snippet(0));
        assert_eq!(p["density"].origin, Origin::Prefs);
        let light = provenance(&[classic_doc(), &mine], &[], false, &Prefs::default());
        assert_eq!(light["surface.page"].origin, Origin::Theme(0));
        // A value that can't be worked out falls back to the file before: that one is named.
        let broken = doc("[row]\nradius = \"radius.nope\"\n");
        let p = provenance(&[classic_doc(), &broken], &[], true, &Prefs::default());
        assert_eq!(p["row.radius"].origin, Origin::Theme(0));
    }

    #[test]
    fn mode_sections_win_over_shared_values() {
        let src = "[surface]\npage = \"#111111\"\n[light]\nsurface.page = \"#eeeeee\"\n";
        let (dark, _) = on_classic(src, true, &Prefs::default());
        let (light, _) = on_classic(src, false, &Prefs::default());
        assert_eq!(dark.surface.page, Rgba::hex(0x111111));
        assert_eq!(light.surface.page, Rgba::hex(0xeeeeee));
    }

    #[test]
    fn values_follow_what_they_name() {
        let src = r##"
[palette]
brand = "#336699"
accent = "brand"
[row]
selected_fill = "alpha(brand, 0.5)"
radius = "chip.radius"
[chip]
radius = "xl"
[card]
selected_fill = "mix(#000000, #ffffff, 0.5)"
"##;
        let (t, diags) = on_classic(src, false, &Prefs::default());
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(t.palette.accent, Rgba::hex(0x336699));
        // Classic writes these as the accent, so they follow it.
        assert_eq!(t.accent.base, Rgba::hex(0x336699));
        assert_eq!(t.text.accent, Rgba::hex(0x336699));
        assert_eq!(t.row.selected_fill, Rgba::hex(0x336699).alpha(0.5));
        // Set after it is named, in the same file: the later value is used.
        assert_eq!(t.chip.radius, 10.0);
        assert_eq!(t.row.radius, 10.0);
        // Half way from black to white in OKLab: lightness 0.5.
        assert_eq!(t.card.selected_fill.to_hex(), "#636363");
    }

    #[test]
    fn a_value_that_fails_keeps_the_one_it_builds_on() {
        let src =
            "[row]\nselected_fill = \"alpha(nope, 0.5)\"\n[surface]\npage = \"text.nothing\"\n";
        let (t, diags) = on_classic(src, true, &Prefs::default());
        assert_eq!(t.row.selected_fill, classic(true).row.selected_fill);
        assert_eq!(t.surface.page, classic(true).surface.page);
        assert_eq!(diags.len(), 2, "{diags:#?}");
        assert_eq!(diags[0].line, 2);
        assert!(
            diags[0].message.contains("no colour called nope"),
            "{}",
            diags[0]
        );
        assert!(diags.iter().all(|d| d.severity == Severity::Error));
    }

    #[test]
    fn loops_are_caught() {
        let src = "[row]\nradius = \"chip.radius\"\n[chip]\nradius = \"row.radius\"\n";
        let (t, diags) = on_classic(src, true, &Prefs::default());
        assert!(!diags.is_empty());
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("refers back to itself"))
        );
        // The loop is broken where it closes: the chip keeps Classic's corners, and the row
        // follows the chip.
        assert_eq!(t.chip.radius, classic(true).chip.radius);
        assert_eq!(t.row.radius, t.chip.radius);
    }

    #[test]
    fn preferences_go_on_top() {
        let prefs = Prefs {
            accent: Some("#0f766e".into()),
            density: Some(Density::Compact),
            corners: Corners::Round,
            ui_font: Some("Inter".into()),
            mono_font: Some("JetBrains Mono".into()),
            editor_font_size: Some(16.0),
            prose_width: Some(900.0),
            panel_style: Some(PanelStyle::Card),
        };
        let (t, diags) = on_classic("[row]\nradius = \"md\"\n", true, &prefs);
        assert!(diags.is_empty(), "{diags:?}");
        let base = classic(true);
        assert_eq!(t.accent.base, Rgba::hex(0x0f766e));
        assert_eq!(t.accent.solid, Rgba::hex(0x0f766e));
        assert_eq!(t.row.selected_fill, Rgba::hex(0x0f766e).alpha(0.18));
        assert_eq!(t.radius.md, (base.radius.md * 1.6).round());
        assert_eq!(t.row.radius, t.radius.md, "a step follows the scale");
        assert_eq!(t.radius.full, base.radius.full);
        assert_eq!(t.row.padding_x, (base.row.padding_x * 0.8).round());
        assert_eq!(t.density, Density::Regular, "applied");
        assert_eq!(t.typography.fonts.ui.as_deref(), Some("Inter"));
        assert_eq!(t.typography.fonts.mono.as_deref(), Some("JetBrains Mono"));
        assert_eq!(t.typography.editor.size, 16.0);
        assert_eq!(t.typography.editor.line_height, 24.0);
        assert_eq!(t.typography.mono, base.typography.mono);
        assert_eq!(t.preview.prose_width, 900.0);
        assert_eq!(t.panel.style, PanelStyle::Card);

        let (t, diags) = on_classic(
            "",
            true,
            &Prefs {
                accent: Some("nonsense(".into()),
                ..Prefs::default()
            },
        );
        assert_eq!(t.accent.base, base.accent.base);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].file, PREFS_FILE);
    }

    #[test]
    fn styles_apply_after_the_theme() {
        let theme = doc("[row]\nradius = 20\npadding_x = 30\n");
        let style = doc("[row]\nradius = 2\n");
        let (t, _) = resolve(&[classic_doc(), &theme], &[&style], true, &Prefs::default());
        assert_eq!((t.row.radius, t.row.padding_x), (2.0, 30.0));
    }

    #[test]
    fn chains_follow_extends_and_catch_loops() {
        let a = doc("name = \"A\"\nextends = \"b\"\n");
        let b = doc("name = \"B\"\nextends = \"a\"\n");
        let c = doc("name = \"C\"\n");
        let lookup = |id: &str| match id {
            "a" => Ok(&a),
            "b" => Ok(&b),
            "c" => Ok(&c),
            _ => Err("which isn't a theme here".to_owned()),
        };
        let (ch, diags) = chain(&c, "c", classic_doc(), CLASSIC_ID, lookup);
        assert!(diags.is_empty());
        assert_eq!(ch.len(), 2, "c builds on Classic");
        let (ch, diags) = chain(&a, "a", classic_doc(), CLASSIC_ID, lookup);
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert!(diags[0].message.contains("loop"), "{}", diags[0]);
        assert_eq!(ch.first().map(|d| d.name.as_deref()), Some(Some("Classic")));

        let missing = doc("extends = \"gone\"\n");
        let (ch, diags) = chain(&missing, "m", classic_doc(), CLASSIC_ID, lookup);
        assert_eq!(ch.len(), 2);
        assert!(diags[0].message.contains("\"gone\""), "{}", diags[0]);

        let (ch, _) = chain(classic_doc(), CLASSIC_ID, classic_doc(), CLASSIC_ID, lookup);
        assert_eq!(ch.len(), 1, "Classic builds on nothing");
    }

    #[test]
    fn chains_stop_at_eight() {
        let docs: Vec<ThemeDoc> = (0..12)
            .map(|i| doc(&format!("extends = \"t{}\"\n", i + 1)))
            .collect();
        let lookup = |id: &str| {
            id.strip_prefix('t')
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| docs.get(n))
                .ok_or_else(|| "which isn't a theme here".to_owned())
        };
        let (ch, diags) = chain(&docs[0], "t0", classic_doc(), CLASSIC_ID, lookup);
        assert!(ch.len() <= MAX_DEPTH + 2);
        assert!(diags[0].message.contains("more than 8"), "{}", diags[0]);
    }

    #[test]
    fn long_chains_of_names_stop_without_running_out_of_stack() {
        // Each palette colour names the next: far more than any theme needs.
        let mut src = String::from("[palette]\n");
        for i in 0..(crate::MAX_PALETTE - 1) {
            src.push_str(&format!("a{i} = \"a{}\"\n", i + 1));
        }
        src.push_str(&format!("a{} = \"#123456\"\n", crate::MAX_PALETTE - 1));
        src.push_str("[surface]\npage = \"a0\"\n");
        let (doc, _) = parse(&src, "t.toml");
        let (t, diags) = resolve(&[classic_doc(), &doc], &[], true, &Prefs::default());
        assert_eq!(t.surface.page, classic(true).surface.page);
        // The values the chain passes through are reported, at most so many.
        assert_eq!(diags.len(), crate::MAX_DIAGNOSTICS + 1);
        assert!(
            diags[0].message.contains("can't be worked out"),
            "{}",
            diags[0]
        );
        assert!(diags.last().unwrap().message.contains("more problems"));
        // A short chain works.
        let (doc, _) = parse(
            "[palette]\na = \"b\"\nb = \"#123456\"\n[surface]\npage = \"a\"\n",
            "t.toml",
        );
        let (t, _) = resolve(&[classic_doc(), &doc], &[], true, &Prefs::default());
        assert_eq!(t.surface.page, Rgba::hex(0x123456));
    }

    #[test]
    fn values_out_of_range_are_clamped_and_reported_where_they_are() {
        let (t, diags) = on_classic(
            "[typography]\nui_scale = 0.02\n[row]\nradius = 50000\n",
            true,
            &Prefs::default(),
        );
        assert_eq!(t.typography.ui_scale, 0.5);
        assert_eq!(t.row.radius, 999.0);
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert_eq!((diags[0].file.as_str(), diags[0].line), ("t.toml", 2));
        assert!(diags[0].message.contains("out of range"), "{}", diags[0]);
        assert_eq!(diags[1].line, 4);
        assert!(diags.iter().all(|d| d.severity == Severity::Warning));
    }
}
