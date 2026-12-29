//! WCAG contrast checks for a theme: is its text readable on every surface it sits on?

use crate::color::{Rgba, contrast};
use crate::tokens::Tokens;

/// One pair checked: a foreground on a background, and the ratio it needs.
#[derive(Clone, Debug, PartialEq)]
pub struct ContrastCheck {
    /// What is drawn, e.g. `text.base`.
    pub fg: &'static str,
    /// What it is drawn on, e.g. `surface.editor`.
    pub bg: &'static str,
    pub ratio: f32,
    /// The least ratio it needs: 4.5 for body text, 3 for secondary text and focus rings.
    pub floor: f32,
}

impl ContrastCheck {
    /// Whether the pair reaches its floor.
    pub fn passes(&self) -> bool {
        self.ratio >= self.floor
    }
}

/// A pair that falls short of its floor.
pub type Shortfall = ContrastCheck;

/// The contrast of `fg` on `bg` where it is drawn: on a translucent surface over a gradient
/// page (glass), the least it reaches over any part of the page ([`Tokens::reads_as`]).
pub fn contrast_in(t: &Tokens, fg: Rgba, bg: Rgba) -> f32 {
    t.reads_as(bg)
        .into_iter()
        .map(|bg| contrast(fg, bg))
        .fold(f32::INFINITY, f32::min)
}

/// Every pair a theme must keep readable, with its ratio: primary text at least 4.5:1, and
/// secondary text and the focus ring at least 3:1, on each surface they are drawn on (glass
/// over the brightest and darkest parts of the page behind it).
pub fn check_contrast(t: &Tokens) -> Vec<ContrastCheck> {
    let s = &t.surface;
    let surfaces: [(&'static str, Rgba); 10] = [
        ("surface.page", s.page),
        ("surface.sunken", s.sunken),
        ("surface.base", s.base),
        ("surface.raised", s.raised),
        ("surface.overlay", s.overlay),
        ("surface.chrome", s.chrome),
        ("surface.sidebar", s.sidebar),
        ("surface.statusbar", s.statusbar),
        ("surface.editor", s.editor),
        ("surface.preview", s.preview),
    ];
    let pairs: [(&'static str, Rgba, f32); 3] = [
        ("text.base", t.text.base, 4.5),
        ("text.muted", t.text.muted, 3.0),
        ("border.focus", t.border.focus, 3.0),
    ];
    let mut out = Vec::new();
    for (fg_name, fg, floor) in pairs {
        for (bg_name, bg) in surfaces {
            out.push(ContrastCheck {
                fg: fg_name,
                bg: bg_name,
                ratio: contrast_in(t, fg, bg),
                floor,
            });
        }
    }
    out
}

/// The least contrast core text keeps on the surfaces it sits on in a theme that isn't built
/// in: below it, text is unreadable rather than merely soft. Body text aims for 4.5:1
/// ([`check_contrast`]); this is the floor a theme can't go under.
pub const TEXT_FLOOR: f32 = 3.0;

/// The surfaces core text is drawn on, checked against [`TEXT_FLOOR`].
fn text_surfaces(t: &Tokens) -> [(&'static str, Rgba); 7] {
    let s = &t.surface;
    [
        ("surface.base", s.base),
        ("surface.raised", s.raised),
        ("surface.overlay", s.overlay),
        ("surface.chrome", s.chrome),
        ("surface.sidebar", s.sidebar),
        ("surface.editor", s.editor),
        ("surface.preview", s.preview),
    ]
}

/// The surface `text.base` reads worst on, and the ratio there, if it is under the floor.
fn worst_text_surface(t: &Tokens) -> Option<(&'static str, f32)> {
    text_surfaces(t)
        .into_iter()
        .map(|(name, bg)| (name, contrast_in(t, t.text.base, bg)))
        .filter(|(_, ratio)| *ratio < TEXT_FLOOR)
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Keeps a theme's core text readable: when `text.base` falls under [`TEXT_FLOOR`] on a
/// surface it sits on, every text colour is replaced with Classic's, from the mode (light or
/// dark) whose text reads better on the theme's surfaces. Returns what was wrong, if
/// anything was.
pub fn keep_text_readable(t: &mut Tokens) -> Option<String> {
    let (surface, ratio) = worst_text_surface(t)?;
    let score = |text: &crate::TextColors| {
        text_surfaces(t)
            .into_iter()
            .map(|(_, bg)| contrast_in(t, text.base, bg))
            .fold(f32::INFINITY, f32::min)
    };
    let light = crate::classic(false).text;
    let dark = crate::classic(true).text;
    t.text = if score(&light) >= score(&dark) {
        light
    } else {
        dark
    };
    Some(format!(
        "text.base is too faint on {surface} ({ratio:.1}:1, it needs at least {TEXT_FLOOR}:1); \
         using Classic's text colours"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classic;

    fn report(dark: bool) -> (String, Vec<ContrastCheck>) {
        let checks = check_contrast(&classic(dark));
        let mut table = String::new();
        for c in &checks {
            table.push_str(&format!(
                "{:>5} {:<13} on {:<18} {:>5.2}:1 (needs {})\n",
                if c.passes() { "ok" } else { "SHORT" },
                c.fg,
                c.bg,
                c.ratio,
                c.floor
            ));
        }
        let short = checks.into_iter().filter(|c| !c.passes()).collect();
        (table, short)
    }

    #[test]
    fn classic_dark_text_is_readable() {
        let (table, short) = report(true);
        println!("Classic dark:\n{table}");
        assert!(short.is_empty(), "Classic dark falls short:\n{table}");
    }

    #[test]
    fn classic_light_text_is_readable() {
        let (table, short) = report(false);
        println!("Classic light:\n{table}");
        assert!(short.is_empty(), "Classic light falls short:\n{table}");
    }

    #[test]
    fn a_low_contrast_pair_is_reported() {
        let mut t = classic(false);
        t.text.base = t.surface.editor;
        let short: Vec<_> = check_contrast(&t)
            .into_iter()
            .filter(|c| !c.passes())
            .collect();
        assert!(
            short
                .iter()
                .any(|c| c.fg == "text.base" && c.bg == "surface.editor")
        );
    }

    #[test]
    fn unreadable_text_falls_back_to_classics() {
        let mut t = classic(true);
        assert_eq!(keep_text_readable(&mut t), None, "Classic is readable");
        assert_eq!(t, classic(true));

        // Text the colour of the page: Classic's dark-mode text, which reads on dark surfaces.
        t.text.base = t.surface.editor;
        t.text.muted = t.surface.editor;
        let why = keep_text_readable(&mut t).expect("reported");
        assert!(why.contains("text.base"), "{why}");
        assert_eq!(t.text, classic(true).text);

        // A "dark" theme with light surfaces gets the light mode's text.
        let mut t = classic(true);
        t.surface = classic(false).surface;
        assert!(keep_text_readable(&mut t).is_some());
        assert_eq!(t.text, classic(false).text);
        assert!(worst_text_surface(&t).is_none());
    }
}
