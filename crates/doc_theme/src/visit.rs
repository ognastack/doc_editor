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

impl Visit for Tokens {
    /// Every value but `name` and `dark`, which say which theme and mode these are.
    fn visit(&mut self, path: &mut String, f: &mut dyn FnMut(&str, Slot<'_>)) {
        field(path, "palette", &mut self.palette, f);
        field(path, "surface", &mut self.surface, f);
        field(path, "fill", &mut self.fill, f);
        field(path, "text", &mut self.text, f);
        field(path, "icon", &mut self.icon, f);
        field(path, "border", &mut self.border, f);
        field(path, "accent", &mut self.accent, f);
        field(path, "interaction", &mut self.interaction, f);
        field(path, "states", &mut self.states, f);
        field(path, "selection", &mut self.selection, f);
        field(path, "find", &mut self.find, f);
        field(path, "wikilinks", &mut self.wikilinks, f);
        field(path, "radius", &mut self.radius, f);
        field(path, "space", &mut self.space, f);
        field(path, "density", &mut self.density, f);
        field(path, "border_width", &mut self.border_width, f);
        field(path, "icon_size", &mut self.icon_size, f);
        field(path, "elevation", &mut self.elevation, f);
        field(path, "typography", &mut self.typography, f);
        field(path, "motion", &mut self.motion, f);
        field(path, "button", &mut self.button, f);
        field(path, "field", &mut self.field, f);
        field(path, "card", &mut self.card, f);
        field(path, "row", &mut self.row, f);
        field(path, "tree_row", &mut self.tree_row, f);
        field(path, "chip", &mut self.chip, f);
        field(path, "pill", &mut self.pill, f);
        field(path, "panel", &mut self.panel, f);
        field(path, "glass", &mut self.glass, f);
        field(path, "popover", &mut self.popover, f);
        field(path, "dialog", &mut self.dialog, f);
        field(path, "toolbar", &mut self.toolbar, f);
        field(path, "statusbar", &mut self.statusbar, f);
        field(path, "banner", &mut self.banner, f);
        field(path, "editor", &mut self.editor, f);
        field(path, "preview", &mut self.preview, f);
        field(path, "syntax", &mut self.syntax, f);
        field(path, "terminal", &mut self.terminal, f);
        field(path, "graph", &mut self.graph, f);
        field(path, "diagram", &mut self.diagram, f);
        field(path, "callout", &mut self.callout, f);
        field(path, "drawing", &mut self.drawing, f);
        field(path, "sidebar", &mut self.sidebar, f);
        field(path, "file_view", &mut self.file_view, f);
        field(path, "review", &mut self.review, f);
        field(path, "appearance", &mut self.appearance, f);
        field(path, "links", &mut self.links, f);
        field(path, "welcome", &mut self.welcome, f);
        field(path, "plugin_ui", &mut self.plugin_ui, f);
        field(path, "agent", &mut self.agent, f);
        field(path, "controls", &mut self.controls, f);
    }
}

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
