//! Helpers that put design values on elements, so views stay short and never write a
//! radius, colour or spacing of their own: `.surface(&t.dialog.surface)`,
//! `.list_row(t, selected)`, `.chip(&t.chip)`, `theme.sp(Space::S4)`.

use doc_theme::{BarTokens, BoxStyle, ChipTokens, IconSize, PanelStyle, PillTokens, R, Space};
use rune::{Color, El};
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
    /// (Classic's) gets no edge as well, so the card isn't outlined twice. Under flat panes,
    /// `pane` exactly as it is.
    pub fn pane(&self, pane: El) -> El {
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
        self.kit.elevate(pane, &self.kit.elevation.raised)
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
            .child(self.pane(content))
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
