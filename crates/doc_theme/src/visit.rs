//! Every design value by its key: the dotted path a theme file writes it under
//! (`row.radius`, `states.danger.bg`, `button.sizes.regular.height`).
//!
//! The keys come from the token structs themselves: each group's [`Visit`] impl is generated
//! by the `group!` macros from the same field list as the struct, so a new token has a key
//! the moment it exists, and no hand-written list can drift.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::scale::{
    Elevation, Fonts, Gradient, IconScale, Motion, RadiusScale, Shadow, SpaceScale, Spring,
    TextStyle, Typography,
};
use crate::tokens::{ControlBox, PanelStyle, SwitchBox, Tokens};
use crate::{Density, Rgba};

/// What kind of value a key holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Color,
    /// A colour a theme may leave unset (`"none"`).
    OptColor,
    Number,
    Bool,
    /// A font family name, or `"default"` for the platform's.
    Font,
    Density,
    PanelStyle,
    /// `[width, offset]`, or `"none"`.
    Pair,
    /// A list of shadow layers.
    Shadows,
    /// A list of gradient layers.
    Gradients,
}

/// One value, borrowed for reading or writing.
pub enum Slot<'a> {
    Color(&'a mut Rgba),
    OptColor(&'a mut Option<Rgba>),
    Number(&'a mut f32),
    Bool(&'a mut bool),
    Font(&'a mut Option<String>),
    Density(&'a mut Density),
    PanelStyle(&'a mut PanelStyle),
    Pair(&'a mut Option<[f32; 2]>),
    Shadows(&'a mut Vec<Shadow>),
    Gradients(&'a mut Vec<Gradient>),
}

impl Slot<'_> {
    pub fn kind(&self) -> Kind {
        match self {
            Slot::Color(_) => Kind::Color,
            Slot::OptColor(_) => Kind::OptColor,
            Slot::Number(_) => Kind::Number,
            Slot::Bool(_) => Kind::Bool,
            Slot::Font(_) => Kind::Font,
            Slot::Density(_) => Kind::Density,
            Slot::PanelStyle(_) => Kind::PanelStyle,
            Slot::Pair(_) => Kind::Pair,
            Slot::Shadows(_) => Kind::Shadows,
            Slot::Gradients(_) => Kind::Gradients,
        }
    }
}

/// A value with keys: calls `f` once per value inside it, with the value's full key.
pub trait Visit {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>));

    /// Calls `f` with the key of each value or group inside that has a doc comment, and the
    /// comment (a group's own comment under the group's key). Values without one say nothing.
    fn describe(&self, path: &mut String, f: &mut dyn FnMut(&str, &str)) {
        let _ = (path, f);
    }
}

/// Describes `value` under `path.name`: `docs` (the field's attributes, as `stringify!` writes
/// them) first, then whatever the value says of itself.
pub fn describe_field<T: Visit + ?Sized>(
    path: &mut String,
    name: &str,
    docs: &str,
    value: &T,
    f: &mut dyn FnMut(&str, &str),
) {
    let len = path.len();
    if len > 0 {
        path.push('.');
    }
    path.push_str(name);
    describe_here(path, docs, f);
    value.describe(path, f);
    path.truncate(len);
}

/// Calls `f` with `path` and the doc comment in `attrs` (attributes as `stringify!` writes
/// them), if they hold one. Nothing for the root.
pub fn describe_here(path: &str, attrs: &str, f: &mut dyn FnMut(&str, &str)) {
    if path.is_empty() {
        return;
    }
    let doc = doc_text(attrs);
    if !doc.is_empty() {
        f(path, &doc);
    }
}

/// A doc comment's line as shown to a user: no code marks or Rust paths.
fn clean_doc(line: &str) -> String {
    let mut out = line
        .replace("crate::", "")
        .replace("[`", "")
        .replace("`]", "");
    out.retain(|c| c != '`');
    out.trim().to_owned()
}

/// The text of every `doc = "…"` in `attrs` (plain or raw string literals), one line each,
/// joined into one paragraph.
pub fn doc_text(attrs: &str) -> String {
    let mut lines = Vec::new();
    let mut rest = attrs;
    while let Some(at) = rest.find("doc") {
        rest = &rest[at + 3..];
        let Some(after) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let after = after.trim_start();
        let (line, used) = if let Some(raw) = after.strip_prefix('r') {
            let hashes = raw.len() - raw.trim_start_matches('#').len();
            let Some(body) = raw[hashes..].strip_prefix('"') else {
                continue;
            };
            let close = format!("\"{}", "#".repeat(hashes));
            match body.find(&close) {
                Some(end) => (body[..end].to_owned(), &body[end + close.len()..]),
                None => (body.to_owned(), ""),
            }
        } else if let Some(body) = after.strip_prefix('"') {
            let mut line = String::new();
            let mut chars = body.char_indices();
            let mut end = body.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    '\\' => match chars.next().map(|(_, c)| c) {
                        Some('n' | 't') => line.push(' '),
                        Some(c) => line.push(c),
                        None => {}
                    },
                    c => line.push(c),
                }
            }
            (line, &body[end.min(body.len())..])
        } else {
            continue;
        };
        lines.push(clean_doc(&line));
        rest = used;
    }
    lines
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Visits `value` under `path.name`.
pub fn field<T: Visit + ?Sized>(
    path: &mut String,
    name: &str,
    value: &mut T,
    f: &mut dyn FnMut(&str, Slot<'_>),
) {
    let len = path.len();
    if len > 0 {
        path.push('.');
    }
    path.push_str(name);
    value.visit(path, f);
    path.truncate(len);
}

macro_rules! leaf {
    ($ty:ty, $slot:ident) => {
        impl Visit for $ty {
            fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
                f(path, Slot::$slot(self));
            }
        }
    };
}

leaf!(Rgba, Color);
leaf!(Option<Rgba>, OptColor);
leaf!(f32, Number);
leaf!(bool, Bool);
leaf!(Option<String>, Font);
leaf!(Density, Density);
leaf!(PanelStyle, PanelStyle);
leaf!(Option<[f32; 2]>, Pair);
leaf!(Vec<Shadow>, Shadows);
leaf!(Vec<Gradient>, Gradients);

/// The toolkit's five control sizes, smallest first.
pub const SIZE_NAMES: [&str; 5] = ["mini", "small", "regular", "large", "xl"];

impl<T: Visit> Visit for [T; 5] {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        for (name, v) in SIZE_NAMES.iter().zip(self.iter_mut()) {
            field(path, name, v, f);
        }
    }
}

/// The terminal's sixteen ANSI colours, in order.
pub const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

impl Visit for [Rgba; 16] {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        for (name, v) in ANSI_NAMES.iter().zip(self.iter_mut()) {
            field(path, name, v, f);
        }
    }
}

/// Names of the radius steps, as a value may name them (`"md"`).
pub const RADIUS_NAMES: [&str; 8] = ["none", "xs", "sm", "md", "lg", "xl", "xxl", "full"];

impl Visit for RadiusScale {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        let RadiusScale {
            none,
            xs,
            sm,
            md,
            lg,
            xl,
            xxl,
            full,
        } = self;
        for (name, v) in RADIUS_NAMES
            .iter()
            .zip([none, xs, sm, md, lg, xl, xxl, full])
        {
            field(path, name, v, f);
        }
    }
}

/// Names of the spacing steps, as a value may name them (`"s4"`), in [`crate::Space::ALL`]
/// order.
pub const SPACE_NAMES: [&str; 15] = [
    "hair", "s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s10", "s12", "s14", "s16", "s20",
    "s40",
];

impl Visit for SpaceScale {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        for (name, v) in SPACE_NAMES.iter().zip(self.steps.iter_mut()) {
            field(path, name, v, f);
        }
    }
}

impl Visit for IconScale {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        let IconScale { xs, sm, md, lg, xl } = self;
        for (name, v) in ["xs", "sm", "md", "lg", "xl"]
            .iter()
            .zip([xs, sm, md, lg, xl])
        {
            field(path, name, v, f);
        }
    }
}

impl Visit for ControlBox {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "height", &mut self.height, f);
        field(path, "padding_x", &mut self.padding_x, f);
        field(path, "radius", &mut self.radius, f);
        field(path, "icon", &mut self.icon, f);
    }
}

impl Visit for SwitchBox {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "track_width", &mut self.track_width, f);
        field(path, "track_height", &mut self.track_height, f);
        field(path, "knob_width", &mut self.knob_width, f);
        field(path, "knob_height", &mut self.knob_height, f);
        field(path, "inset", &mut self.inset, f);
    }
}

impl Visit for Elevation {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "raised", &mut self.raised, f);
        field(path, "floating", &mut self.floating, f);
        field(path, "overlay", &mut self.overlay, f);
        field(path, "button", &mut self.button, f);
        field(path, "button_contrast", &mut self.button_contrast, f);
        field(path, "elements", &mut self.elements, f);
        field(path, "md", &mut self.md, f);
        field(path, "knob", &mut self.knob, f);
    }
}

impl Visit for TextStyle {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "size", &mut self.size, f);
        field(path, "weight", &mut self.weight, f);
        field(path, "line_height", &mut self.line_height, f);
        field(path, "mono", &mut self.mono, f);
    }
}

impl Visit for Fonts {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "ui", &mut self.ui, f);
        field(path, "mono", &mut self.mono, f);
        field(path, "prose", &mut self.prose, f);
    }
}

impl Visit for Typography {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "fonts", &mut self.fonts, f);
        field(path, "ui", &mut self.ui, f);
        field(path, "ui_medium", &mut self.ui_medium, f);
        field(path, "ui_compact", &mut self.ui_compact, f);
        field(path, "small", &mut self.small, f);
        field(path, "small_medium", &mut self.small_medium, f);
        field(path, "body", &mut self.body, f);
        field(path, "body_medium", &mut self.body_medium, f);
        field(path, "text_small", &mut self.text_small, f);
        field(path, "text_small_medium", &mut self.text_small_medium, f);
        field(path, "text_xsmall", &mut self.text_xsmall, f);
        field(path, "text_xsmall_medium", &mut self.text_xsmall_medium, f);
        field(path, "mono", &mut self.mono, f);
        field(path, "editor", &mut self.editor, f);
        field(path, "ui_scale", &mut self.ui_scale, f);
    }
}

impl Visit for Spring {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "duration", &mut self.duration, f);
        field(path, "bounce", &mut self.bounce, f);
    }
}

impl Visit for Motion {
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "control", &mut self.control, f);
        field(path, "overlay", &mut self.overlay, f);
        field(path, "disclosure", &mut self.disclosure, f);
        field(path, "reduced", &mut self.reduced, f);
    }
}

/// Every group of [`Tokens`] with its key, in order, and what it is for when its own type
/// doesn't say (the scales and the standalone values).
macro_rules! token_fields {
    ($m:ident) => {
        $m! {
            palette: "Named colours the rest of the theme is built from.",
            surface: "",
            fill: "",
            text: "",
            icon: "",
            border: "",
            accent: "",
            interaction: "",
            states: "",
            selection: "",
            find: "",
            wikilinks: "",
            radius: "Corner radii, from none to fully round, in points. Parts name a step (\"md\").",
            space: "Spacing steps, in points before density. Parts name a step (\"s4\").",
            density: "How roomy the app is: compact, regular or comfortable.",
            border_width: "Hairline borders, in points.",
            icon_size: "Icon sizes, in points.",
            elevation: "Shadows: \"x y blur spread colour\" layers, \"inset\" for inner ones.",
            typography: "Fonts and text styles: size, weight, line height.",
            motion: "Animation lengths and springs.",
            button: "Buttons: their sizes.",
            field: "Text fields: their sizes.",
            card: "",
            row: "",
            tree_row: "",
            chip: "",
            pill: "",
            panel: "",
            glass: "Frosted glass: the page gradient behind it, blur, rim and accent gradient. None/0 draws opaque.",
            popover: "",
            dialog: "",
            toolbar: "",
            statusbar: "",
            banner: "",
            editor: "",
            preview: "",
            syntax: "",
            terminal: "",
            graph: "",
            diagram: "",
            callout: "",
            embed: "",
            drawing: "",
            sidebar: "",
            file_view: "",
            review: "",
            appearance: "",
            customize: "",
            links: "",
            welcome: "",
            plugin_ui: "",
            agent: "",
            controls: "",
        }
    };
}

macro_rules! visit_tokens {
    ($($name:ident: $doc:literal),* $(,)?) => {
        impl Visit for Tokens {
            /// Every value but `name` and `dark`, which say which theme and mode these are.
            fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
                $(field(path, stringify!($name), &mut self.$name, f);)*
            }

            fn describe(&self, path: &mut String, f: &mut dyn FnMut(&str, &str)) {
                $(
                    let len = path.len();
                    path.push_str(stringify!($name));
                    if !$doc.is_empty() {
                        f(path, $doc);
                    }
                    self.$name.describe(path, f);
                    path.truncate(len);
                )*
            }
        }
    };
}

token_fields!(visit_tokens);

impl Tokens {
    /// Calls `f` with every value's key and the value.
    pub fn for_each_slot(&mut self, mut f: impl FnMut(&str, Slot<'_>)) {
        let mut path = String::new();
        self.visit(&mut path, &mut f);
    }
}

/// Every key a theme can set, in the order the token structs declare them, with its kind.
pub fn keys() -> &'static [(String, Kind)] {
    static KEYS: OnceLock<Vec<(String, Kind)>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let mut out = Vec::new();
        Tokens::default().for_each_slot(|key, slot| out.push((key.to_owned(), slot.kind())));
        out
    })
}

/// Every key (of a value or a group) that has a description, with it: the doc comments the
/// token structs carry.
pub fn docs() -> &'static HashMap<String, String> {
    static DOCS: OnceLock<HashMap<String, String>> = OnceLock::new();
    DOCS.get_or_init(|| {
        let mut out: HashMap<String, String> = HashMap::new();
        let mut path = String::new();
        Tokens::default().describe(&mut path, &mut |key, doc| {
            // A field's own comment comes before its type's, and wins.
            out.entry(key.to_owned()).or_insert_with(|| doc.to_owned());
        });
        out
    })
}

/// What the value at `key` is for: its own description, else the nearest group's it is in.
pub fn doc_of(key: &str) -> Option<&'static str> {
    let docs = docs();
    let mut k = key;
    loop {
        if let Some(d) = docs.get(k) {
            return Some(d.as_str());
        }
        k = &k[..k.rfind('.')?];
    }
}

/// The kind of the value at `key`, if a theme can set it.
pub fn kind_of(key: &str) -> Option<Kind> {
    static INDEX: OnceLock<HashMap<&'static str, Kind>> = OnceLock::new();
    INDEX
        .get_or_init(|| keys().iter().map(|(k, kind)| (k.as_str(), *kind)).collect())
        .get(key)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every value of the token structs has a key: with every key set to a value no default
    /// has, nothing in the debug dump is left at its default.
    #[test]
    fn every_token_has_a_key() {
        let mut t = Tokens {
            dark: true,
            name: "x".into(),
            ..Tokens::default()
        };
        t.for_each_slot(|_, slot| match slot {
            Slot::Color(c) => *c = Rgba::srgb_u8(1, 2, 3),
            Slot::OptColor(c) => *c = Some(Rgba::srgb_u8(1, 2, 3)),
            Slot::Number(n) => *n = 12345.0,
            Slot::Bool(b) => *b = true,
            Slot::Font(s) => *s = Some("x".into()),
            Slot::Density(d) => *d = Density::Comfortable,
            Slot::PanelStyle(p) => *p = PanelStyle::Card,
            Slot::Pair(p) => *p = Some([12345.0, 12345.0]),
            Slot::Shadows(v) => {
                *v = vec![Shadow {
                    x: 12345.0,
                    y: 12345.0,
                    blur: 12345.0,
                    spread: 12345.0,
                    color: Rgba::srgb_u8(1, 2, 3),
                    inset: true,
                }]
            }
            Slot::Gradients(v) => {
                *v = vec![Gradient {
                    shape: crate::GradientShape::Radial {
                        center: [12345.0, 12345.0],
                        radius: [12345.0, 12345.0],
                    },
                    stops: vec![(12345.0, Rgba::srgb_u8(1, 2, 3))],
                }]
            }
        });
        let dump = format!("{t:?}");
        for default in ["0.0", "None", "false", "Regular", "Flat", "[]"] {
            assert!(
                !dump.contains(default),
                "a value without a key is still {default}: {}",
                &dump[dump.find(default).unwrap().saturating_sub(120)..][..160]
            );
        }
    }

    #[test]
    fn doc_comments_describe_values_and_groups() {
        assert_eq!(
            doc_of("surface.page"),
            Some("The window behind everything.")
        );
        // A value without its own comment takes its group's.
        assert_eq!(
            doc_of("states.danger.bg"),
            Some("One status: a tinted background, its text, border and icon.")
        );
        assert_eq!(
            doc_of("surface"),
            Some("Surfaces from the deepest to the top-most.")
        );
        assert!(doc_of("radius.md").is_some_and(|d| d.contains("Corner radii")));
        assert!(
            doc_of("panel.style").is_some_and(|d| d.starts_with("Flat panes")),
            "{:?}",
            doc_of("panel.style")
        );
        // Every key has some description.
        for (key, _) in keys() {
            assert!(doc_of(key).is_some(), "{key} has no description");
        }
        assert_eq!(
            doc_text(r#"# [doc = " A \"quoted\" `code` line."] # [doc = r" Two."]"#),
            "A \"quoted\" code line. Two."
        );
        assert_eq!(doc_text(r###"doc = r#" Raw "here"."#"###), r#"Raw "here"."#);
    }

    #[test]
    fn keys_are_unique_and_read_as_written() {
        let keys = keys();
        let mut names: Vec<&str> = keys.iter().map(|(k, _)| k.as_str()).collect();
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n, "no key twice");
        assert!(n > 700, "{n} keys");
        assert_eq!(kind_of("row.radius"), Some(Kind::Number));
        assert_eq!(kind_of("surface.page"), Some(Kind::Color));
        assert_eq!(kind_of("states.danger.bg"), Some(Kind::Color));
        assert_eq!(kind_of("button.sizes.regular.height"), Some(Kind::Number));
        assert_eq!(kind_of("terminal.ansi.bright_red"), Some(Kind::Color));
        assert_eq!(kind_of("radius.md"), Some(Kind::Number));
        assert_eq!(kind_of("space.s4"), Some(Kind::Number));
        assert_eq!(kind_of("panel.style"), Some(Kind::PanelStyle));
        assert_eq!(kind_of("density"), Some(Kind::Density));
        assert_eq!(kind_of("elevation.raised"), Some(Kind::Shadows));
        assert_eq!(kind_of("selection.caret"), Some(Kind::OptColor));
        assert_eq!(kind_of("typography.fonts.ui"), Some(Kind::Font));
        assert_eq!(kind_of("controls.focus_ring"), Some(Kind::Pair));
        assert_eq!(kind_of("glass.page"), Some(Kind::Gradients));
        assert_eq!(kind_of("glass.accent"), Some(Kind::Gradients));
        assert_eq!(kind_of("glass.blur"), Some(Kind::Number));
        assert_eq!(kind_of("glass.edge"), Some(Kind::Color));
        assert_eq!(kind_of("row"), None);
        assert_eq!(kind_of("name"), None);
    }
}
