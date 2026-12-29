//! Frosted glass ([`crate::GlassTokens`]): what a translucent surface reads as over the
//! gradient page behind it, for contrast checks, and the opaque look a glass theme falls
//! back to when the system asks to reduce transparency.

use crate::color::Rgba;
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

/// Every colour `layers` can leave on the opaque `base`: each layer's stops painted over what
/// the layers under it can show (and what shows where the layer is clear). A blur only
/// averages them, so what the page shows lies between these. At most `cap` colours.
fn samples(base: Rgba, layers: &[Gradient], cap: usize) -> Vec<Rgba> {
    let mut out = vec![base];
    for layer in layers {
        let mut next = out.clone();
        for under in &out {
            for (_, c) in &layer.stops {
                next.push(over(*c, *under));
            }
        }
        next.dedup();
        next.truncate(cap);
        out = next;
    }
    out
}

impl Tokens {
    /// Whether the theme draws glass: a gradient page or a blur. (A rim alone is only an
    /// edge, which reduced transparency keeps.) [`Self::solidified`] never has glass.
    pub fn has_glass(&self) -> bool {
        let g = &self.glass;
        !g.page.is_empty() || g.blur > 0.0 || g.editor_blur > 0.0 || g.overlay_blur > 0.0
    }

    /// The colours the page can show behind glass, its gradient's extremes: a translucent
    /// surface reads as itself over each of these. Empty without a gradient page.
    pub fn page_samples(&self) -> Vec<Rgba> {
        if self.glass.page.is_empty() {
            return Vec::new();
        }
        let base = over(self.panel.page, self.glass.solid.alpha(1.0));
        samples(base, &self.glass.page, 4096)
    }

    /// What the colour `bg` reads as where it is drawn: itself when opaque or without a
    /// gradient page, else itself over each colour the page can show.
    pub fn reads_as(&self, bg: Rgba) -> Vec<Rgba> {
        let page = self.page_samples();
        if bg.alpha >= 1.0 || page.is_empty() {
            return vec![bg];
        }
        page.into_iter().map(|p| over(bg, p)).collect()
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
                assert!(t.page_samples().is_empty());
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
        let page = t.page_samples();
        assert!(page.contains(&Rgba::linear(0.0, 0.0, 0.0, 1.0)));
        assert!(page.contains(&Rgba::linear(1.0, 1.0, 1.0, 1.0)));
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
