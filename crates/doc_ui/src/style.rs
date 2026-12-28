//! Helpers that put design values on elements, so views stay short and never write a
//! radius, colour or spacing of their own: `.surface(&t.dialog.surface)`,
//! `.list_row(t, selected)`, `.chip(&t.chip)`, `theme.sp(Space::S4)`.

use doc_theme::{BarTokens, BoxStyle, ChipTokens, IconSize, PillTokens, R, Space};
use rune::{Color, El};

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
