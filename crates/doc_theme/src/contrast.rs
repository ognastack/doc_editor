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

/// Every pair a theme must keep readable, with its ratio: primary text at least 4.5:1, and
/// secondary text and the focus ring at least 3:1, on each surface they are drawn on.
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
                ratio: contrast(fg, bg),
                floor,
            });
        }
    }
    out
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
}
