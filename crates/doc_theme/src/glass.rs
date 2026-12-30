//! Frosted glass ([`crate::GlassTokens`]): what a translucent surface reads as over the
//! gradient page behind it, for contrast checks, and the opaque look a glass theme falls
//! back to when the system asks to reduce transparency.

use crate::color::{Rgba, srgb_decode, srgb_encode};
use crate::scale::Gradient;
use crate::tokens::Tokens;
use crate::visit::Slot;

/// Palette colours that are surfaces (the rest are text, edges, states and named hues).
const PALETTE_SURFACES: [&str; 7] = [
    "palette.bg",
    "palette.card",
    "palette.editor",
    "palette.preview",
    "palette.sidebar",
    "palette.chrome",
    "palette.statusbar",
];

/// Parts whose `….fill` colours are surfaces something is drawn on: popovers, dialogs, bars,
/// cards and the dashboard's tiles.
const FILLED_PARTS: [&str; 7] = [
    "popover.",
    "dialog.",
    "toolbar.",
    "statusbar.bar.",
    "welcome.card.",
    "welcome.tile.",
    "card.",
];

/// Whether the colour at `key` is a surface that glass makes translucent.
fn is_surface(key: &str) -> bool {
    key.starts_with("surface.")
        || key == "panel.page"
        || PALETTE_SURFACES.contains(&key)
        || (key.ends_with(".fill") && FILLED_PARTS.iter().any(|p| key.starts_with(p)))
}

/// `c` painted over the opaque `under`: an opaque colour.
fn over(c: Rgba, under: Rgba) -> Rgba {
    let [r, g, b] = c.over(under);
    Rgba::linear(r, g, b, 1.0)
}

/// What the page behind glass can show, for the darkest and the brightest a surface over it
/// reads as. Painting a colour over another moves each channel (sRGB-encoded, the space
/// windows blend in) one way for every colour under it: a colour no channel of which is
/// above another's paints, under anything, no lighter than it. So only the colours with no
/// darker one (each channel at most) can give the darkest, and only those with no brighter
/// one the brightest: kept layer by layer, they give both exactly however many layers and
/// stops there are. A blur only averages colours, which then lie between.
#[derive(Clone, Debug, PartialEq)]
pub struct PageRange {
    /// The colours with none darker in every channel, sRGB-encoded.
    low: Vec<[f32; 3]>,
    /// The colours with none brighter in every channel, sRGB-encoded.
    high: Vec<[f32; 3]>,
}

/// At most so many colours are kept on each side; past it, the side is one colour with each
/// channel at its extreme, which no page colour passes (a bound, not a colour shown).
const MAX_FRONT: usize = 256;

/// The colours of `colours` that no other one is below (`low`) or above in every channel.
fn front(colours: Vec<[f32; 3]>, low: bool) -> Vec<[f32; 3]> {
    let beyond = |a: &[f32; 3], b: &[f32; 3]| {
        // `b` is at least as dark (or bright) as `a` in every channel, and not the same.
        a != b && (0..3).all(|i| if low { b[i] <= a[i] } else { b[i] >= a[i] })
    };
    let mut out: Vec<[f32; 3]> = Vec::new();
    for c in &colours {
        if !colours.iter().any(|o| beyond(c, o)) && !out.contains(c) {
            out.push(*c);
        }
    }
    if out.len() > MAX_FRONT {
        let pick = |i: usize| {
            let it = out.iter().map(|c| c[i]);
            if low {
                it.fold(f32::INFINITY, f32::min)
            } else {
                it.fold(f32::NEG_INFINITY, f32::max)
            }
        };
        return vec![[pick(0), pick(1), pick(2)]];
    }
    out
}

fn encoded(c: Rgba) -> ([f32; 3], f32) {
    let [r, g, b, a] = c.to_linear();
    ([r, g, b].map(srgb_encode), a)
}

fn decoded(c: [f32; 3]) -> Rgba {
    let [r, g, b] = c.map(srgb_decode);
    Rgba::linear(r, g, b, 1.0)
}

impl PageRange {
    /// `layers` painted over the opaque `base`, each stop over anything the layers under it
    /// can show (and those showing where the layer is clear).
    fn of(base: Rgba, layers: &[Gradient]) -> PageRange {
        let start = encoded(base).0;
        let (mut low, mut high) = (vec![start], vec![start]);
        let paint = |side: &[[f32; 3]], layer: &Gradient| -> Vec<[f32; 3]> {
            let mut next = side.to_vec();
            for (_, c) in &layer.stops {
                let (top, a) = encoded(*c);
                next.extend(
                    side.iter()
                        .map(|u| [0, 1, 2].map(|i| top[i] * a + u[i] * (1.0 - a))),
                );
            }
            next
        };
        for layer in layers {
            low = front(paint(&low, layer), true);
            high = front(paint(&high, layer), false);
        }
        PageRange { low, high }
    }

    /// The darkest `bg` reads as over the page, and the brightest (opaque).
    pub fn extremes_under(&self, bg: Rgba) -> (Rgba, Rgba) {
        let pick = |side: &[[f32; 3]], darkest: bool| {
            side.iter()
                .map(|c| over(bg, decoded(*c)))
                .reduce(|a, b| {
                    let darker = b.luminance() < a.luminance();
                    if darker == darkest { b } else { a }
                })
                .unwrap_or(bg)
        };
        (pick(&self.low, true), pick(&self.high, false))
    }
}

impl Tokens {
    /// Whether the theme draws glass: a gradient page or a blur. (A rim alone is only an
    /// edge, which reduced transparency keeps.) [`Self::solidified`] never has glass.
    pub fn has_glass(&self) -> bool {
        let g = &self.glass;
        !g.page.is_empty() || g.blur > 0.0 || g.editor_blur > 0.0 || g.overlay_blur > 0.0
    }

    /// What the page can show behind glass ([`PageRange`]); none without a gradient page.
    pub fn page_range(&self) -> Option<PageRange> {
        if self.glass.page.is_empty() {
            return None;
        }
        let base = over(self.panel.page, self.glass.solid.alpha(1.0));
        Some(PageRange::of(base, &self.glass.page))
    }

    /// What the colour `bg` reads as where it is drawn: itself when opaque or without a
    /// gradient page, else itself over the page, darkest first then brightest (everything it
    /// reads as lies between).
    pub fn reads_as(&self, bg: Rgba) -> Vec<Rgba> {
        match self.page_range() {
            Some(page) if bg.alpha < 1.0 => {
                let (dark, bright) = page.extremes_under(bg);
                vec![dark, bright]
            }
            _ => vec![bg],
        }
    }

    /// This theme as it draws when the system asks to reduce transparency: no gradient page
    /// and no blur, the page `glass.solid`, and every translucent surface (`surface.*`, the
    /// palette's surfaces, the page under card panes, and popovers', dialogs', bars' and
    /// cards' fills) made opaque over it, so nothing behind a pane or an overlay shows through.
    /// Clear parts' fills stay clear, as they show the surface they sit on (a clear surface,
    /// such as the page or the bars on it, turns `glass.solid`). A theme without glass comes
    /// back as it is.
    pub fn solidified(&self) -> Tokens {
        let mut t = self.clone();
        if !self.has_glass() {
            return t;
        }
        let solid = self.glass.solid.alpha(1.0);
        t.glass.page.clear();
        t.glass.blur = 0.0;
        t.glass.editor_blur = 0.0;
        t.glass.overlay_blur = 0.0;
        t.for_each_slot(|key, slot| {
            if let Slot::Color(c) = slot
                && is_surface(key)
                && c.alpha < 1.0
                && (c.alpha > 0.0 || !key.ends_with(".fill"))
            {
                *c = over(*c, solid);
            }
        });
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scale::GradientShape;
    use crate::{classic, modern};

    #[test]
    fn themes_without_glass_are_left_alone() {
        for dark in [false, true] {
            for t in [classic(dark), modern(dark)] {
                assert!(!t.has_glass());
                assert_eq!(t.solidified(), t);
                assert!(t.page_range().is_none());
                assert_eq!(t.reads_as(t.surface.editor), vec![t.surface.editor]);
            }
        }
    }

    #[test]
    fn glass_reads_as_itself_over_the_page() {
        let mut t = classic(true);
        t.panel.page = Rgba::TRANSPARENT;
        t.glass.solid = Rgba::BLACK;
        t.glass.page = vec![Gradient {
            shape: GradientShape::Linear { angle: 90.0 },
            stops: vec![(0.0, Rgba::BLACK), (1.0, Rgba::WHITE)],
        }];
        let (dark, bright) = t.page_range().unwrap().extremes_under(Rgba::TRANSPARENT);
        assert_eq!(dark, Rgba::linear(0.0, 0.0, 0.0, 1.0));
        assert_eq!(bright, Rgba::linear(1.0, 1.0, 1.0, 1.0));
        let glass = Rgba::WHITE.alpha(0.5);
        let reads = t.reads_as(glass);
        assert!(reads.iter().all(|c| c.alpha == 1.0));
        let lums: Vec<f32> = reads.iter().map(|c| c.luminance()).collect();
        assert!(lums.iter().any(|l| *l > 0.99) && lums.iter().any(|l| *l < 0.5));
    }

    #[test]
    fn reduced_transparency_makes_surfaces_opaque() {
        let mut t = classic(true);
        t.glass.solid = Rgba::hex(0x101020);
        t.glass.blur = 20.0;
        t.glass.page = vec![Gradient::default()];
        t.panel.page = Rgba::TRANSPARENT;
        t.surface.editor = Rgba::WHITE.alpha(0.1);
        t.popover.palette.fill = Rgba::WHITE.alpha(0.2);
        t.toolbar.header.fill = Rgba::TRANSPARENT;
        t.row.selected_fill = Rgba::WHITE.alpha(0.2);
        let s = t.solidified();
        assert!(s.glass.page.is_empty() && s.glass.blur == 0.0);
        assert_eq!(s.panel.page.alpha, 1.0, "the page is solid");
        assert_eq!(s.surface.editor.alpha, 1.0);
        assert_eq!(s.popover.palette.fill.alpha, 1.0);
        assert_eq!(
            s.toolbar.header.fill,
            Rgba::TRANSPARENT,
            "clear stays clear"
        );
        assert_eq!(
            s.row.selected_fill, t.row.selected_fill,
            "highlights stay tints"
        );
        assert!(s.surface.editor.luminance() > t.glass.solid.luminance());
        assert!(!s.has_glass(), "solid is solid");
        assert_eq!(s.solidified(), s);
    }
}
