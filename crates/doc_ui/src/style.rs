//! Helpers that put design values on elements, so views stay short and never write a
//! radius, colour or spacing of their own: `.surface(&t.dialog.surface)`,
//! `.list_row(t, selected)`, `.chip(&t.chip)`, `theme.sp(Space::S4)`.

use doc_theme::{
    BarTokens, BoxStyle, ChipTokens, Gradient, GradientShape, IconSize, PanelStyle, PillTokens, R,
    Space,
};
use rune::{BackdropBlur, Color, El};
use rune_kit::SplitPane;

use crate::theme::{AppTokens, EditorTheme};

/// Design values on an element.
pub trait Styled: Sized {
    /// A box's fill, border, corners, padding and gap.
    fn surface(self, b: &BoxStyle<Color>) -> Self;
    /// A box's fill, border and corners, keeping the element's own padding and gap.
    fn boxed(self, b: &BoxStyle<Color>) -> Self;
    /// A list row's padding and corners, filled when `selected`.
    fn list_row(self, t: &AppTokens, selected: bool) -> Self;
    /// A chip's padding and corners.
    fn chip(self, c: &ChipTokens<Color>) -> Self;
    /// A pill's padding and round ends.
    fn pill_box(self, p: &PillTokens<Color>) -> Self;
    /// A bar's height, side padding, gap and fill.
    fn bar(self, b: &BarTokens<Color>) -> Self;
    /// A rule `width` points wide on the given `sides` (see [`edges`]).
    fn rule(self, sides: [f32; 4], width: f32, color: Color) -> Self;
}

/// Which sides of a box a [`Styled::rule`] is drawn on, `[top, right, bottom, left]`.
pub mod edges {
    /// Along the top.
    pub const TOP: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
    /// Down the right.
    pub const RIGHT: [f32; 4] = [0.0, 1.0, 0.0, 0.0];
    /// Along the bottom.
    pub const BOTTOM: [f32; 4] = [0.0, 0.0, 1.0, 0.0];
    /// Down the left.
    pub const LEFT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    /// Along the top and the bottom.
    pub const TOP_BOTTOM: [f32; 4] = [1.0, 0.0, 1.0, 0.0];
}

impl Styled for El {
    fn surface(self, b: &BoxStyle<Color>) -> El {
        self.boxed(b).px(b.padding_x).py(b.padding_y).gap(b.gap)
    }

    fn boxed(self, b: &BoxStyle<Color>) -> El {
        let e = self.radius(b.radius).fill(b.fill);
        if b.border_width > 0.0 {
            e.border(b.border_width, b.border)
        } else {
            e
        }
    }

    fn list_row(self, t: &AppTokens, selected: bool) -> El {
        let r = &t.row;
        self.px(r.padding_x)
            .py(r.padding_y)
            .radius(r.radius)
            .fill(if selected {
                r.selected_fill
            } else {
                Color::TRANSPARENT
            })
    }

    fn chip(self, c: &ChipTokens<Color>) -> El {
        self.px(c.padding_x).py(c.padding_y).radius(c.radius)
    }

    fn pill_box(self, p: &PillTokens<Color>) -> El {
        self.px(p.padding_x).py(p.padding_y).radius(p.radius)
    }

    fn bar(self, b: &BarTokens<Color>) -> El {
        self.h(b.height).px(b.padding_x).gap(b.gap).fill(b.fill)
    }

    fn rule(self, sides: [f32; 4], width: f32, color: Color) -> El {
        self.border_sides(sides.map(|s| s * width), color)
    }
}

impl EditorTheme {
    /// Spacing step `s`, after density.
    pub fn sp(&self, s: Space) -> f32 {
        self.t.sp(s)
    }

    /// Radius step `r`.
    pub fn radius(&self, r: R) -> f32 {
        self.t.r(r)
    }

    /// Icon size step `s`.
    pub fn icon(&self, s: IconSize) -> f32 {
        self.t.icon_px(s)
    }

    /// Hairline border width.
    pub fn hairline(&self) -> f32 {
        self.t.border_width
    }

    /// Whether panes are rounded cards on the page (`panel.style = "card"`), not flat.
    pub fn cards(&self) -> bool {
        self.t.panel.style == PanelStyle::Card
    }

    /// The gutter between card panes and around them; none under flat panes.
    pub fn gutter(&self) -> f32 {
        if self.cards() {
            self.t.panel.gutter
        } else {
            0.0
        }
    }

    /// `pane` as a card: the theme's card corners (its content clipped to them), a hairline
    /// edge and the raised shadow. A theme whose raised shadow already draws a ring round it
    /// (Classic's) gets no edge as well, so the card isn't outlined twice. Under glass, the
    /// card blurs the page behind it (`glass.blur`) under the glass's rim. Under flat panes,
    /// `pane` exactly as it is.
    pub fn pane(&self, pane: El) -> El {
        self.card_pane(pane, self.t.glass.blur)
    }

    /// The editor's pane: [`Self::pane`], with the editor's own blur (`glass.editor_blur`).
    pub fn editor_pane(&self, pane: El) -> El {
        self.card_pane(pane, self.t.glass.editor_blur)
    }

    fn card_pane(&self, pane: El, blur: f32) -> El {
        if !self.cards() {
            return pane;
        }
        let p = &self.t.panel;
        let pane = pane.radius(p.card_radius).clip_rounded(p.card_radius);
        let ringed = self
            .t
            .elevation
            .raised
            .iter()
            .any(|s| !s.inset && s.blur == 0.0 && s.spread > 0.0 && s.x == 0.0 && s.y == 0.0);
        let pane = if p.card_border_width > 0.0 && !ringed {
            pane.border(p.card_border_width, self.kit.c.border_muted)
        } else {
            pane
        };
        self.glass(self.kit.elevate(pane, &self.kit.elevation.raised), blur)
    }

    /// `card` floating over the window (a dialog, the command palette, a menu): the overlay
    /// shadow, and under glass, a blur of what is behind it (`glass.overlay_blur`) and the
    /// glass's rim.
    pub fn float(&self, card: El) -> El {
        let card = self.kit.elevate(card, &self.kit.elevation.overlay);
        self.glass(card, self.t.glass.overlay_blur)
    }

    /// `el` as glass: the rim when the theme draws one (`glass.edge_width`), and a blur of
    /// what is behind it `sigma` points wide, its colour deepened by `glass.saturate`.
    /// Without glass, `el` as it is.
    pub fn glass(&self, el: El, sigma: f32) -> El {
        let g = &self.t.glass;
        let el = if g.edge_width > 0.0 {
            el.border_gradient(g.edge_width, g.edge, g.edge_low)
        } else {
            el
        };
        if sigma <= 0.0 {
            return el;
        }
        let blur = BackdropBlur::new(sigma);
        el.backdrop_blur(if g.saturate == 1.0 {
            blur
        } else {
            blur.saturate(g.saturate)
        })
    }

    /// `root`, a window's root box, filled with the theme's page: its gradient layers
    /// (`glass.page`) over `panel.page`, sized to the window, `size`. A theme without a
    /// gradient page leaves `root` as it is. Call it before adding the root's children, so
    /// the layers lie under them.
    pub fn page(&self, root: El, size: (f32, f32)) -> El {
        let layers = &self.t.glass.page;
        if layers.is_empty() {
            return root;
        }
        let mut root = root.fill(self.t.panel.page);
        for layer in layers {
            let fill = rune::el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
            root = root.child(paint_gradient(fill, layer, size));
        }
        root
    }

    /// The accent's gradient (`glass.accent`, its first layer, along its line: a radial one
    /// runs left to right), at `opacity`, for what the views paint with it; none when the theme
    /// uses a flat accent.
    pub fn accent_gradient(&self, opacity: f32) -> Option<rune::Gradient> {
        let g = self.t.glass.accent.first()?;
        let angle = match g.shape {
            GradientShape::Linear { angle } => angle,
            GradientShape::Radial { .. } => 90.0,
        };
        let stops: Vec<(f32, Color)> = g
            .stops
            .iter()
            .map(|&(t, c)| (t, c.alpha(c.a * opacity)))
            .collect();
        Some(rune::Gradient::linear_deg(angle, stops))
    }

    /// `el` painted with the accent's gradient at `opacity` over a clear fill; with a flat
    /// accent, filled with `flat`.
    pub fn accent_fill(&self, el: El, flat: Color, opacity: f32) -> El {
        match self.accent_gradient(opacity) {
            Some(g) => el
                .fill(Color::TRANSPARENT)
                .linear_gradient(g.angle(), g.stops()),
            None => el.fill(flat),
        }
    }

    /// A scroll bar on `viewport`. Under card panes its track keeps clear of the card's round
    /// corners, so a thumb at either end isn't cut by them; under flat panes the kit's own.
    pub fn scroll_bar(&self, viewport: El) -> El {
        use rune_kit::{ScrollBar, ScrollBarStyle};
        if !self.cards() {
            return viewport.scroll_bar(&self.kit);
        }
        let style = ScrollBarStyle::from_kit(&self.kit).track_inset(self.t.panel.card_radius / 2.0);
        viewport.scroll_bar_styled(style)
    }

    /// A split between two panes: under card panes its divider is the gutter between them,
    /// drawn in nothing at rest, a faint hover under the pointer and the focus colour, softened,
    /// while dragged; the whole gutter is its handle. Under flat panes, `split` as it is.
    pub fn split(&self, split: SplitPane) -> SplitPane {
        if !self.cards() {
            return split;
        }
        let c = &self.kit.c;
        split
            .divider_width(self.t.panel.gutter)
            .handle_size(self.t.panel.gutter)
            .divider_color(Color::TRANSPARENT)
            .hover_color(c.hover)
            .active_color(self.kit.alpha(c.border_focus, 0.35))
    }

    /// A split between two parts of one card (a note's editor and preview, a diagram's source
    /// and picture): a hairline in the separator colour, the same in every window.
    pub fn inner_split(&self, split: SplitPane) -> SplitPane {
        split
            .divider_width(self.hairline())
            .divider_color(self.kit.c.border_muted)
    }

    /// The width of a rule between a window's chrome (its top bar, status bar) and its panes:
    /// a hairline under flat panes, none between cards, whose own edges part them.
    pub fn chrome_rule(&self) -> f32 {
        if self.cards() { 0.0 } else { self.hairline() }
    }

    /// What a window is filled with behind its panes: the page under card panes
    /// (`panel.page`), `flat` otherwise.
    pub fn backdrop(&self, flat: Color) -> Color {
        if self.cards() {
            self.t.panel.page
        } else {
            flat
        }
    }

    /// `content` set in the window as one card with a gutter around it; under flat panes,
    /// `content` as it is.
    pub fn card_window(&self, content: El) -> El {
        if !self.cards() {
            return content;
        }
        rune::col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(self.gutter())
            .child(self.editor_pane(content))
    }
}

/// `el` painted with the gradient `g`; a radial gradient's centre and radii are fractions of
/// `size`, the box it fills.
fn paint_gradient(el: El, g: &Gradient<Color>, size: (f32, f32)) -> El {
    match g.shape {
        GradientShape::Linear { angle } => el.linear_gradient(angle.to_radians(), &g.stops),
        GradientShape::Radial { center, radius } => el.radial_gradient(
            center,
            [(radius[0] * size.0).max(1.0), (radius[1] * size.1).max(1.0)],
            &g.stops,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::ThemeMode;

    #[test]
    fn classic_scales_match_the_old_literals() {
        let t = EditorTheme::build(ThemeMode::Dark);
        assert_eq!(t.sp(Space::S4), 8.0);
        assert_eq!(t.sp(Space::S5), 10.0);
        assert_eq!(t.sp(Space::Hair), 1.0);
        assert_eq!(t.radius(R::Full), 999.0);
        assert_eq!(t.radius(R::Xxl), 12.0);
        assert_eq!(t.icon(IconSize::Md), 14.0);
        assert_eq!(t.hairline(), 1.0);
    }
}
