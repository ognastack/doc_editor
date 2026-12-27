//! The app's look: design values ([`doc_theme::Tokens`]) mapped onto the UI toolkit's `Kit`
//! and the few colours the views read directly.

use std::sync::Arc;

use doc_storage::config::ThemeMode;
use doc_theme::{Rgba, Source, Tokens};
use rune::{Color, LinkPaint, Shadow, Span, TextStyle, oklcha};
use rune_kit::syntax::Syntax;
use rune_kit::{
    ButtonMetrics, BySize, DialogMetrics, FieldMetrics, IconButtonMetrics, Kit, KitExt,
    MarkdownStyle, PopoverMetrics, PopupRowMetrics, Radius, TabStripMetrics,
};

/// A theme's tokens with toolkit colours, as the views read them.
pub type AppTokens = Tokens<Color>;

/// The app's tokens attached to a [`Kit`] (`kit.ext::<KitTokens>()`), so code that only
/// holds the kit, such as a preview drawn with another kit, still finds them.
#[derive(Clone, Debug)]
pub struct KitTokens(pub Arc<AppTokens>);

impl KitExt for KitTokens {
    fn derive(kit: &Kit) -> Self {
        KitTokens(Arc::new(resolve(&doc_theme::classic(kit.dark))))
    }
}

/// A theme colour as the toolkit's: converted with the same function the value was written
/// for (OKLCH, 8-bit sRGB or linear), so a built-in theme draws bit for bit as before.
pub fn color(c: Rgba) -> Color {
    match c.source {
        Source::Oklch([l, ch, h]) => oklcha(l, ch, h, c.alpha),
        Source::Srgb8([r, g, b]) => {
            let opaque = Color::srgb_u8(r, g, b);
            if c.alpha == 1.0 {
                opaque
            } else {
                opaque.alpha(c.alpha)
            }
        }
        Source::Linear([r, g, b]) => Color {
            r,
            g,
            b,
            a: c.alpha,
        },
    }
}

/// `t` with toolkit colours.
pub fn resolve(t: &Tokens) -> AppTokens {
    t.map_colors(color)
}

pub struct EditorTheme {
    pub kit: Kit,
    /// Every design value, with toolkit colours.
    pub t: Arc<AppTokens>,
    pub accent: Color,
    pub wikilink_resolved: Color,
    pub wikilink_missing: Color,
    pub find_match_bg: Color,
    pub find_current_bg: Color,
    pub find_current_ring: Color,
    pub editor_bg: Color,
    pub preview_bg: Color,
    pub sidebar_bg: Color,
    pub chrome_bg: Color,
    pub status_bg: Color,
}

impl EditorTheme {
    /// Classic in `mode`.
    pub fn build(mode: ThemeMode) -> Self {
        Self::from_tokens(&doc_theme::classic(mode.is_dark()))
    }

    /// The theme `tokens` describe: mapped onto the toolkit's `Kit` (colours, radii, shadows,
    /// type, motion and control metrics) and onto the colours the views read.
    pub fn from_tokens(tokens: &Tokens) -> Self {
        let t = Arc::new(resolve(tokens));
        let kit = kit_from(&t).with_ext(KitTokens(t.clone()));
        Self {
            kit,
            accent: t.accent.base,
            wikilink_resolved: t.wikilinks.resolved,
            wikilink_missing: t.wikilinks.missing,
            find_match_bg: t.find.match_bg,
            find_current_bg: t.find.current_bg,
            find_current_ring: t.find.current_ring,
            editor_bg: t.surface.editor,
            preview_bg: t.surface.preview,
            sidebar_bg: t.surface.sidebar,
            chrome_bg: t.surface.chrome,
            status_bg: t.surface.statusbar,
            t,
        }
    }

    pub fn markdown_style(&self, scale: f32, col_width: Option<f32>) -> MarkdownStyle {
        let k = &self.kit;
        let p = &self.t.preview;
        let mut s = MarkdownStyle::from_kit(k)
            .prose_width(p.prose_width)
            .prose_center(true)
            .link(self.accent)
            .link_hover(self.accent)
            .heading_rule(1, p.h1_rule, p.h1_rule_width)
            .heading_rule(2, p.h2_rule, p.h2_rule_width)
            .shortcut_keycaps(true)
            .math_scale(scale)
            .diagram_min_scale(p.diagram_min_scale)
            .diagram_hover(self.t.diagram.hover, true);
        let sx = &self.t.syntax;
        for (kind, c) in [
            (Syntax::Keyword, sx.keyword),
            (Syntax::String, sx.string),
            (Syntax::Number, sx.number),
            (Syntax::Comment, sx.comment),
            (Syntax::Type, sx.type_name),
            (Syntax::Function, sx.function),
            (Syntax::Property, sx.property),
            (Syntax::Punctuation, sx.punctuation),
            (Syntax::Heading, sx.heading),
            (Syntax::Link, sx.link),
        ] {
            if let Some(c) = c {
                s = s.syntax(kind, c);
            }
        }
        if let Some(w) = col_width {
            s = s.text_width(w).diagram_max_width(w);
        }
        s
    }

    pub fn wikilink_link_style_fn(&self) -> impl Fn(&str) -> Option<(Span, LinkPaint)> + 'static {
        let w = self.t.wikilinks.clone();
        move |url: &str| {
            if url.starts_with("vault://note/") {
                let mut rest = Span::new(0, 0).color(w.resolved);
                rest.bg = Some(w.resolved_bg);
                rest.bg_pad = w.pad;
                let hover = LinkPaint::new()
                    .color(w.resolved)
                    .bg(w.resolved_hover_bg)
                    .underline(w.resolved);
                Some((rest, hover))
            } else if url.starts_with("vault://missing/") {
                let mut rest = Span::new(0, 0).color(w.missing);
                rest.bg = Some(w.missing_bg);
                rest.bg_pad = w.pad;
                let hover = LinkPaint::new()
                    .color(w.resolved)
                    .bg(w.missing_hover_bg)
                    .underline(w.missing);
                Some((rest, hover))
            } else {
                None
            }
        }
    }
}

/// The toolkit's `Kit` for `t`: its neutral kit with every value the tokens carry in place.
fn kit_from(t: &AppTokens) -> Kit {
    let mut kit = Kit::neutral(t.dark).with_fill_fields(true);
    let c = &mut kit.c;
    let (s, f, tx, ic, b) = (&t.surface, &t.fill, &t.text, &t.icon, &t.border);

    c.page = s.page;
    c.bg_base = s.base;
    c.bg_deep = s.sunken;
    c.layer_01 = s.sunken;
    c.layer_02 = f.subtle;
    c.layer_03 = f.muted;
    c.layer_04 = f.strong;
    c.bg_inverse = s.inverse;
    c.bg_contrast = s.inverse;
    c.bg_button_neutral = s.base;
    c.bg_icon_button_contrast = s.inverse;
    c.bg_accent = t.accent.solid;
    c.submit_fg = t.accent.on_solid;
    c.submit_icon = t.accent.on_solid;

    c.text_base = tx.base;
    c.text_muted = tx.muted;
    c.text_faint = tx.faint;
    c.text_inverse = tx.inverse;
    c.text_contrast = tx.inverse;
    c.text_accent = tx.accent;

    c.icon_base = ic.base;
    c.icon_muted = ic.muted;
    c.icon_faint = ic.faint;
    c.icon_inverse = ic.inverse;
    c.icon_contrast = ic.inverse;
    c.icon_accent = ic.accent;

    c.border_muted = b.muted;
    c.border_base = b.base;
    c.border_strong = b.strong;
    c.border_focus = b.focus;

    c.hover = t.interaction.hover;
    c.pressed = t.interaction.pressed;
    c.scrim = t.interaction.scrim;
    c.knob = t.palette.knob;
    c.knob_on = t.palette.knob;

    let state = |st: &doc_theme::StateColors<Color>| rune_kit::kit::StateColors {
        bg: st.bg,
        fg: st.fg,
        border: st.border,
        icon: st.icon,
    };
    c.success = state(&t.states.success);
    c.warning = state(&t.states.warning);
    c.danger = state(&t.states.danger);
    c.info = state(&t.states.info);

    // The older roles, from the same tokens as the toolkit's neutral theme derives them.
    c.surface_base = f.subtle;
    c.surface_weak = f.subtle;
    c.surface_hover = t.interaction.hover;
    c.surface_raised = s.raised;
    c.surface_raised_base = s.raised;
    c.surface_raised_hover = t.interaction.hover;
    c.surface_float = s.inverse;
    c.surface_disabled = f.subtle;
    c.border_weak = b.muted;
    c.border_hover = b.base;
    c.border_active = t.accent.solid;
    c.border_disabled = b.muted;
    c.text_strong = tx.base;
    c.text_weak = tx.muted;
    c.text_invert_strong = tx.inverse;
    c.icon_weaker = ic.muted;
    c.std_border = b.base;
    c.std_icon = ic.muted;
    c.std_icon_invert = ic.inverse;
    c.std_icon_strong = ic.base;
    c.std_text = tx.base;

    let r = &t.radius;
    kit.radius = Radius {
        xs: r.xs,
        sm: r.sm,
        md: r.md,
        lg: r.lg,
        xl: r.xl,
    };

    let e = &t.elevation;
    let shadows = |list: &[doc_theme::Shadow<Color>]| -> Vec<Shadow> {
        list.iter()
            .map(|s| Shadow {
                x: s.x,
                y: s.y,
                blur: s.blur,
                spread: s.spread,
                color: s.color,
                inset: s.inset,
            })
            .collect()
    };
    kit.elevation.raised = shadows(&e.raised);
    kit.elevation.floating = shadows(&e.floating);
    kit.elevation.overlay = shadows(&e.overlay);
    kit.elevation.button_neutral = shadows(&e.button);
    kit.elevation.button_contrast = shadows(&e.button_contrast);
    kit.elevation.elements = shadows(&e.elements);
    kit.elevation.md = shadows(&e.md);
    kit.elevation.knob = shadows(&e.knob);

    let ty = &t.typography;
    let style = |s: &doc_theme::TextStyle| {
        let st = TextStyle::new(s.size, s.weight).lh(s.line_height);
        if s.mono { st.mono() } else { st }
    };
    kit.ty.ui = style(&ty.ui);
    kit.ty.ui_medium = style(&ty.ui_medium);
    kit.ty.ui_compact = style(&ty.ui_compact);
    kit.ty.small = style(&ty.small);
    kit.ty.small_medium = style(&ty.small_medium);
    kit.ty.body = style(&ty.body);
    kit.ty.body_medium = style(&ty.body_medium);
    kit.ty.text_small = style(&ty.text_small);
    kit.ty.text_small_medium = style(&ty.text_small_medium);
    kit.ty.text_xsmall = style(&ty.text_xsmall);
    kit.ty.text_xsmall_medium = style(&ty.text_xsmall_medium);
    kit.ty.mono = style(&ty.mono);

    let spring = |s: doc_theme::Spring| rune::Spring::new(s.duration, s.bounce);
    kit.motion.control = spring(t.motion.control);
    kit.motion.overlay = spring(t.motion.overlay);
    kit.motion.disclosure = spring(t.motion.disclosure);

    let five = |b: &doc_theme::BySize<doc_theme::ControlBox>| BySize {
        mini: b[0],
        small: b[1],
        regular: b[2],
        large: b[3],
        extra_large: b[4],
    };
    let buttons = five(&t.button.sizes);
    kit.metrics.button = Some(BySize {
        mini: button(&buttons.mini),
        small: button(&buttons.small),
        regular: button(&buttons.regular),
        large: button(&buttons.large),
        extra_large: button(&buttons.extra_large),
    });
    let icons = five(&t.button.icon_sizes);
    kit.metrics.icon_button = Some(BySize {
        mini: icon_button(&icons.mini),
        small: icon_button(&icons.small),
        regular: icon_button(&icons.regular),
        large: icon_button(&icons.large),
        extra_large: icon_button(&icons.extra_large),
    });
    let fd = &t.field;
    kit.metrics.field = Some(FieldMetrics {
        height: fd.height,
        large_height: fd.large_height,
        padding_x: fd.padding_x,
        radius: fd.radius,
        focus_width: fd.focus_width,
        focus_offset: fd.focus_offset,
    });
    kit.metrics.dialog = Some(DialogMetrics {
        radius: t.dialog.kit_radius,
        padding: t.dialog.kit_padding,
        ..DialogMetrics::kit(&kit)
    });
    kit.metrics.popup_row = Some(PopupRowMetrics {
        height: t.dialog.menu_row_height,
        radius: t.dialog.menu_row_radius,
        ..PopupRowMetrics::kit(&kit)
    });
    kit.metrics.popover = Some(PopoverMetrics {
        min_width: t.popover.min_width,
        max_width: t.popover.max_width,
        border_width: t.popover.border_width,
        ..PopoverMetrics::kit(&kit)
    });
    kit.metrics.tab_strip = Some(TabStripMetrics {
        radius: t.radius.md,
    });
    kit
}

fn button(m: &doc_theme::ControlBox) -> ButtonMetrics {
    ButtonMetrics {
        height: m.height,
        padding_x: m.padding_x,
        radius: m.radius,
        icon: m.icon,
    }
}

fn icon_button(m: &doc_theme::ControlBox) -> IconButtonMetrics {
    IconButtonMetrics {
        size: m.height,
        radius: m.radius,
        icon: m.icon,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the app drew with before its look was written as tokens.
    fn old_kit(dark: bool) -> Kit {
        let mut kit = Kit::neutral(dark).with_fill_fields(true);
        let accent = if dark {
            rune::oklch(0.72, 0.16, 282.0)
        } else {
            rune::oklch(0.52, 0.18, 282.0)
        };
        kit.c.text_accent = accent;
        kit.c.icon_accent = accent;
        kit.c.border_focus = accent;
        kit
    }

    fn mode(dark: bool) -> ThemeMode {
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    #[test]
    fn classic_maps_onto_the_kit_it_replaced() {
        for dark in [true, false] {
            let new = EditorTheme::build(mode(dark)).kit;
            let old = old_kit(dark);
            assert_eq!(format!("{:?}", new.c), format!("{:?}", old.c), "colours");
            assert_eq!(new.radius, old.radius);
            assert_eq!(format!("{:?}", new.ty), format!("{:?}", old.ty), "type");
            assert_eq!(new.motion, old.motion);
            assert_eq!(
                format!("{:?}", new.elevation),
                format!("{:?}", old.elevation),
                "shadows"
            );
            assert_eq!(new.metrics.button, Some(ButtonMetrics::kit(&old)));
            assert_eq!(new.metrics.icon_button, Some(IconButtonMetrics::kit(&old)));
            assert_eq!(new.metrics.field, Some(FieldMetrics::kit(&old)));
            assert_eq!(new.metrics.dialog, Some(DialogMetrics::kit(&old)));
            assert_eq!(new.metrics.popup_row, Some(PopupRowMetrics::kit(&old)));
            assert_eq!(new.metrics.popover, Some(PopoverMetrics::kit(&old)));
            assert_eq!(new.metrics.tab_strip, Some(TabStripMetrics::kit(&old)));
        }
    }

    #[test]
    fn classic_keeps_the_app_colours_bit_for_bit() {
        let t = EditorTheme::build(ThemeMode::Dark);
        assert_eq!(t.editor_bg, Color::srgb_u8(0x16, 0x17, 0x1c));
        assert_eq!(t.accent, rune::oklch(0.72, 0.16, 282.0));
        assert_eq!(t.wikilink_missing, Color::srgba_u8(0xb4, 0x9b, 0xff, 0x99));
        assert_eq!(t.t.row.selected_fill, t.accent.alpha(0.18));
        let light = EditorTheme::build(ThemeMode::Light);
        assert_eq!(light.status_bg, Color::srgb_u8(0xf2, 0xf3, 0xf6));
        assert_eq!(
            light.find_current_bg,
            Color::srgba_u8(0xf5, 0x9e, 0x0b, 0xaa)
        );
    }

    #[test]
    fn the_tokens_travel_with_the_kit() {
        let t = EditorTheme::build(ThemeMode::Light);
        let from_kit = t.kit.ext::<KitTokens>();
        assert!(Arc::ptr_eq(&from_kit.0, &t.t));
        assert!(!from_kit.0.dark);
    }
}
