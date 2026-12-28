//! Views take their look from the theme's design values, never from literals. This parses
//! `src/views/**` and `src/plugin_ui.rs` (leaving out `#[cfg(test)]` items, braces and all)
//! and looks at every expression, however it is laid out across lines:
//!
//! - **Banned** (must stay at none): a number in a style call (corner radius, opacity or
//!   tint, border width or sides, clip radius, colour mix, padding, gap or margin); a number
//!   as an icon's size or a `fade` amount; a colour built in a view (`Color::srgb*`,
//!   `oklch`/`oklcha`, `Color { .. }`, `Color::WHITE`/`BLACK`); and a `const` or `static`
//!   decimal in a view (a design value hiding behind a name; counts are fine).
//! - **Sizes** (a ratchet that may only go down): a number in a width, height or size
//!   call.
//!
//! Zero is not a design value and never counts, nor does a number that only multiplies or
//! divides (`2.0 * padding`). A line that has to keep a literal says why with
//! `// style-ok: <reason>` (a colour the user picked, a fixed standard palette); the
//! comment goes on the number's line or on the call's first line.

use std::path::{Path, PathBuf};

use proc_macro2::Span;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// How many literal sizes the views still have. Lower it when you remove some; it may never
/// rise.
const MAX_SIZE_LITERALS: usize = 17;

/// Calls whose numbers are design values.
const STYLE_METHODS: &[&str] = &[
    "radius",
    "radii",
    "alpha",
    "opacity",
    "border",
    "border_sides",
    "rule",
    "clip_rounded",
    "mix",
    "outline",
    "focus_ring",
    "shadow",
    "gap",
    "gap_x",
    "gap_y",
    "padding",
    "px",
    "py",
    "pt",
    "pb",
    "pl",
    "pr",
    "m",
    "mx",
    "my",
    "mt",
    "mb",
    "ml",
    "mr",
    "margin",
];

/// Calls whose numbers are sizes.
const SIZE_METHODS: &[&str] = &[
    "w", "h", "size", "min_w", "max_w", "min_h", "max_h", "width", "height",
];

/// Functions whose numbers are design values: an icon's size, how much a colour fades.
const STYLE_FNS: &[&str] = &["icon", "fade"];

/// Colour constructors a view must not call.
const COLOR_FNS: &[&str] = &[
    "srgb",
    "srgba",
    "srgb_u8",
    "srgba_u8",
    "oklch",
    "oklcha",
    "from_oklab",
    "rgb",
    "rgba",
    "hex",
    "from_hex",
    "linear",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Banned,
    Size,
}

#[derive(Debug)]
struct Finding {
    kind: Kind,
    line: usize,
    what: String,
}

struct Lint<'a> {
    lines: Vec<&'a str>,
    found: Vec<Finding>,
}

fn line_of(span: Span) -> usize {
    span.start().line
}

impl Lint<'_> {
    fn excused(&self, lines: &[usize]) -> bool {
        lines.iter().any(|&l| {
            self.lines
                .get(l.wrapping_sub(1))
                .is_some_and(|s| s.contains("// style-ok:"))
        })
    }

    fn report(&mut self, kind: Kind, call_line: usize, line: usize, what: String) {
        if !self.excused(&[call_line, line]) {
            self.found.push(Finding { kind, line, what });
        }
    }

    /// Every non-zero number in `e` that is not only a factor, with its line.
    fn literals(e: &syn::Expr) -> Vec<(usize, String)> {
        struct Nums(Vec<(usize, String)>);
        impl<'ast> Visit<'ast> for Nums {
            fn visit_expr_binary(&mut self, b: &'ast syn::ExprBinary) {
                let factor = matches!(b.op, syn::BinOp::Mul(_) | syn::BinOp::Div(_));
                for side in [&*b.left, &*b.right] {
                    if factor && is_number(side) {
                        continue;
                    }
                    self.visit_expr(side);
                }
            }
            fn visit_lit(&mut self, l: &'ast syn::Lit) {
                if let Some(text) = nonzero_number(l) {
                    self.0.push((line_of(l.span()), text));
                }
            }
        }
        let mut n = Nums(Vec::new());
        n.visit_expr(e);
        n.0
    }

    fn check_args<'a>(
        &mut self,
        kind: Kind,
        name: &str,
        call: Span,
        args: impl IntoIterator<Item = &'a syn::Expr>,
    ) {
        for arg in args {
            for (line, text) in Self::literals(arg) {
                self.report(
                    kind,
                    line_of(call),
                    line,
                    format!("`{text}` in `{name}(..)`"),
                );
            }
        }
    }
}

fn is_number(e: &syn::Expr) -> bool {
    matches!(e, syn::Expr::Lit(l) if matches!(l.lit, syn::Lit::Float(_) | syn::Lit::Int(_)))
}

fn nonzero_number(l: &syn::Lit) -> Option<String> {
    let text = match l {
        syn::Lit::Float(f) => f.base10_digits().to_owned(),
        syn::Lit::Int(i) => i.base10_digits().to_owned(),
        _ => return None,
    };
    (text.parse::<f64>().ok()? != 0.0).then_some(text)
}

fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg") && {
            let t = a.meta.require_list().map(|l| l.tokens.to_string());
            t.is_ok_and(|t| {
                t.split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|w| w == "test")
            })
        }
    })
}

fn last_segment(p: &syn::Path) -> String {
    p.segments
        .last()
        .map(|s| s.ident.to_string())
        .unwrap_or_default()
}

fn names_color(p: &syn::Path) -> bool {
    p.segments.iter().any(|s| s.ident == "Color")
}

impl<'ast> Visit<'ast> for Lint<'_> {
    fn visit_item(&mut self, i: &'ast syn::Item) {
        let attrs: &[syn::Attribute] = match i {
            syn::Item::Mod(m) => &m.attrs,
            syn::Item::Fn(f) => &f.attrs,
            syn::Item::Impl(m) => &m.attrs,
            syn::Item::Const(c) => &c.attrs,
            syn::Item::Static(s) => &s.attrs,
            syn::Item::Struct(s) => &s.attrs,
            syn::Item::Use(u) => &u.attrs,
            _ => &[],
        };
        if is_cfg_test(attrs) {
            return;
        }
        match i {
            syn::Item::Const(c) => self.number_item("const", &c.ident, &c.expr, c.span()),
            syn::Item::Static(s) => self.number_item("static", &s.ident, &s.expr, s.span()),
            _ => {}
        }
        visit::visit_item(self, i);
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        if !is_cfg_test(&f.attrs) {
            visit::visit_impl_item_fn(self, f);
        }
    }

    fn visit_stmt(&mut self, s: &'ast syn::Stmt) {
        if let syn::Stmt::Item(syn::Item::Const(c)) = s {
            self.number_item("const", &c.ident, &c.expr, c.span());
            return;
        }
        visit::visit_stmt(self, s);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let name = m.method.to_string();
        let kind = if STYLE_METHODS.contains(&name.as_str()) {
            Some(Kind::Banned)
        } else if SIZE_METHODS.contains(&name.as_str()) {
            Some(Kind::Size)
        } else {
            None
        };
        if let Some(kind) = kind {
            self.check_args(kind, &name, m.method.span(), m.args.iter());
        }
        visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            let name = last_segment(&p.path);
            if STYLE_FNS.contains(&name.as_str()) {
                // The first argument is what is drawn or faded; the rest are amounts.
                self.check_args(Kind::Banned, &name, c.span(), c.args.iter().skip(1));
            }
            if COLOR_FNS.contains(&name.as_str())
                && (names_color(&p.path) || name.starts_with("oklch"))
            {
                self.report(
                    Kind::Banned,
                    line_of(c.span()),
                    line_of(c.span()),
                    format!("a colour built in a view (`{name}`)"),
                );
            }
        }
        visit::visit_expr_call(self, c);
    }

    fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
        let name = last_segment(&p.path);
        if names_color(&p.path) && matches!(name.as_str(), "WHITE" | "BLACK") {
            let line = line_of(p.span());
            self.report(Kind::Banned, line, line, format!("`Color::{name}`"));
        }
        visit::visit_expr_path(self, p);
    }

    fn visit_expr_struct(&mut self, s: &'ast syn::ExprStruct) {
        if last_segment(&s.path) == "Color" {
            let line = line_of(s.span());
            self.report(
                Kind::Banned,
                line,
                line,
                "a colour built in a view (`Color { .. }`)".into(),
            );
        }
        visit::visit_expr_struct(self, s);
    }
}

impl Lint<'_> {
    /// A named number in a view (`const ROW_GAP: f32 = 8.0`): a design value out of the
    /// theme's reach.
    /// Counts (`const ROWS: usize = 18`) are not looks, so only decimals count here.
    fn number_item(&mut self, what: &str, name: &syn::Ident, e: &syn::Expr, span: Span) {
        let decimals = Self::literals(e)
            .into_iter()
            .filter(|(_, text)| text.contains('.') || text.contains('e'));
        for (line, text) in decimals {
            self.report(
                Kind::Banned,
                line_of(span),
                line,
                format!("{what} `{name}` holds `{text}`"),
            );
        }
    }
}

fn lint_source(src: &str) -> Vec<Finding> {
    let file = syn::parse_file(src).expect("a view parses");
    let mut lint = Lint {
        lines: src.lines().collect(),
        found: Vec::new(),
    };
    lint.visit_file(&file);
    lint.found
}

fn sources() -> Vec<PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.join("plugin_ui.rs")];
    let mut dirs = vec![src.join("views")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn findings(kind: Kind) -> Vec<String> {
    let mut out = Vec::new();
    for file in sources() {
        let text = std::fs::read_to_string(&file).unwrap();
        let rel = file
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .unwrap_or(&file)
            .display()
            .to_string();
        for f in lint_source(&text).into_iter().filter(|f| f.kind == kind) {
            out.push(format!("{rel}:{}: {}", f.line, f.what));
        }
    }
    out
}

#[test]
fn views_use_design_values_not_literals() {
    let found = findings(Kind::Banned);
    assert!(
        found.is_empty(),
        "use a design value from the theme (or say why not with `// style-ok: <reason>`):\n{}",
        found.join("\n")
    );
}

#[test]
fn literal_sizes_only_go_down() {
    let found = findings(Kind::Size);
    let count = found.len();
    assert!(
        count <= MAX_SIZE_LITERALS,
        "{count} literal sizes, more than the {MAX_SIZE_LITERALS} allowed: use a part's size \
         from the theme:\n{}",
        found.join("\n")
    );
    assert!(
        count == MAX_SIZE_LITERALS,
        "{count} literal sizes left: lower MAX_SIZE_LITERALS to {count}:\n{}",
        found.join("\n")
    );
}

/// The kinds of finding in `src`, one per finding.
fn kinds(src: &str) -> Vec<Kind> {
    lint_source(src).into_iter().map(|f| f.kind).collect()
}

#[test]
fn finds_style_numbers_in_calls() {
    assert_eq!(kinds("fn f() { x.radius(7.0); }"), [Kind::Banned]);
    assert_eq!(kinds("fn f() { x.gap(t.row.gap).px(t.a); }"), []);
    assert_eq!(kinds("fn f() { x.mt(4.0).ml(2.0); }"), [Kind::Banned; 2]);
    assert_eq!(kinds("fn f() { a.mix(b, 0.35); }"), [Kind::Banned]);
    assert_eq!(
        kinds("fn f() { a.alpha(a.a * 0.5); }"),
        [],
        "a factor is no design value"
    );
    assert_eq!(
        kinds("fn f() { x.min_w(0.0).gap(0.0); }"),
        [],
        "zero is no design value"
    );
}

#[test]
fn finds_numbers_in_if_expressions() {
    assert_eq!(
        kinds("fn f() { x.mt(if a { 8.0 } else { 12.0 }); }"),
        [Kind::Banned; 2]
    );
}

#[test]
fn finds_numbers_across_lines() {
    let src = "fn f() {\n    x.border(\n        1.0,\n        c,\n    );\n}\n";
    let found = lint_source(src);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].line, 3);
}

#[test]
fn finds_icon_sizes_and_fades() {
    assert_eq!(kinds("fn f() { icon(&icons::X, 14.0); }"), [Kind::Banned]);
    assert_eq!(kinds("fn f() { rune::icon(&X, 12.0); }"), [Kind::Banned]);
    assert_eq!(kinds("fn f() { icon(&X, t.row.icon); }"), []);
    assert_eq!(kinds("fn f() { fade(c, 0.5); }"), [Kind::Banned]);
}

#[test]
fn finds_colours_built_in_views() {
    assert_eq!(kinds("fn f() { Color::srgb_u8(1, 2, 3); }"), [Kind::Banned]);
    assert_eq!(
        kinds("fn f() { rune::oklcha(0.5, 0.1, 20.0, 1.0); }"),
        [Kind::Banned]
    );
    assert_eq!(kinds("fn f() { oklch(0.5, 0.1, 20.0); }"), [Kind::Banned]);
    assert_eq!(
        kinds("fn f() { Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }; }"),
        [Kind::Banned]
    );
    assert_eq!(kinds("fn f() { Color::WHITE; }"), [Kind::Banned]);
    assert_eq!(kinds("fn f() { Color::TRANSPARENT; }"), []);
}

#[test]
fn finds_named_numbers() {
    assert_eq!(kinds("const ROW_GAP: f32 = 8.0;"), [Kind::Banned]);
    assert_eq!(kinds("fn f() { const W: f32 = 30.0; }"), [Kind::Banned]);
    assert_eq!(kinds("static S: f32 = 2.0;"), [Kind::Banned]);
    assert_eq!(kinds("const ROWS: usize = 18;"), [], "a count is no look");
}

#[test]
fn counts_sizes_apart() {
    assert_eq!(kinds("fn f() { x.w(420.0).h(36.0); }"), [Kind::Size; 2]);
    assert_eq!(kinds("fn f() { x.max_h(fit(440.0, h)); }"), [Kind::Size]);
}

#[test]
fn skips_only_the_test_items() {
    let src = "#[cfg(test)]\nmod tests {\n    fn t() { x.radius(3.0); }\n}\nfn after() { x.radius(4.0); }\n";
    let found = lint_source(src);
    assert_eq!(found.len(), 1, "code after the tests is still checked");
    assert_eq!(found[0].line, 5);
    assert_eq!(kinds("#[cfg(test)]\nfn helper() { x.gap(3.0); }"), []);
    assert_eq!(
        kinds("#[cfg(all(test, unix))]\nmod t { fn a() { x.gap(3.0); } }"),
        []
    );
}

#[test]
fn a_reason_excuses_a_line() {
    assert_eq!(
        kinds("fn f() { Color::srgb_u8(1, 2, 3) // style-ok: a user's colour\n; }"),
        []
    );
    let src = "fn f() {\n    x.border( // style-ok: the call's own line\n        1.0,\n        c,\n    );\n}\n";
    assert_eq!(kinds(src), []);
}
