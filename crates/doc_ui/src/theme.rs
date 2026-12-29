//! The app's look: design values ([`doc_theme::Tokens`]) mapped onto the UI toolkit's `Kit`
//! and the few colours the views read directly.

use std::rc::Rc;
use std::sync::Arc;

use doc_storage::config::ThemeMode;
use doc_theme::{Rgba, Source, Tokens};
use rune::{Color, LinkPaint, Shadow, Span, TextStyle, oklcha};
use rune_kit::syntax::Syntax;
use rune_kit::{
    ButtonMetrics, BySize, CheckboxMetrics, DialogMetrics, FieldMetrics, FocusRingMetrics,
    IconButtonMetrics, KeybindMetrics, Kit, MarkdownStyle, MenuMetrics, PopoverMetrics,
    PopupRowMetrics, ProgressMetrics, Radius, SegmentedMetrics, SwitchMetrics, TabStripMetrics,
    TextAreaMetrics,
};

/// A theme's tokens with toolkit colours, as the views read them.
pub type AppTokens = Tokens<Color>;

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

/// `t` as the views read it: at its density ([`Tokens::densified`]) and with toolkit colours.
pub fn resolve(t: &Tokens) -> AppTokens {
    t.densified().map_colors(color)
}

pub struct EditorTheme {
    pub kit: Kit,
    /// The note editor's text.
    pub editor_style: TextStyle,
    /// Every design value, with toolkit colours.
    pub t: Arc<AppTokens>,
    /// The same values as worked out (at their density), with their own colours: what
    /// plugins read and the Customize editor shows.
    pub tokens: Arc<Tokens>,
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
    /// The same theme with its glass made opaque, for windows where the system asks to reduce
    /// transparency ([`Tokens::solidified`]); none for a theme without glass.
    solid: Option<Rc<EditorTheme>>,
}

impl EditorTheme {
    /// Classic in `mode`.
    pub fn build(mode: ThemeMode) -> Self {
        Self::from_tokens(&doc_theme::classic(mode.is_dark()))
    }

    /// The theme `tokens` describe: mapped onto the toolkit's `Kit` (colours, radii, shadows,
    /// type, motion and control metrics) and onto the colours the views read.
    pub fn from_tokens(tokens: &Tokens) -> Self {
        let solid = tokens
            .has_glass()
            .then(|| Rc::new(Self::from_tokens(&tokens.solidified())));
        let dense = tokens.densified();
        let t = Arc::new(dense.map_colors(color));
        let kit = kit_from(&t);
        Self {
            tokens: Arc::new(dense),
            kit,
            editor_style: text_style(&t.typography.editor, &t.typography.fonts),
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
            solid,
        }
    }

    /// The theme a window draws in: this one, or its opaque form (no gradient page, no blur,
    /// every glass surface opaque) when the system asks to reduce transparency, `reduced`.
    pub fn for_transparency(&self, reduced: bool) -> &EditorTheme {
        match &self.solid {
            Some(solid) if reduced => solid,
            _ => self,
        }
    }

    /// `theme` drawn opaque: its form without glass ([`Self::for_transparency`]), or `theme`
    /// itself when it has none. For windows whose own content must stay readable whatever is
    /// behind it, like Customize.
    pub fn opaque(theme: &Rc<EditorTheme>) -> Rc<EditorTheme> {
        theme.solid.clone().unwrap_or_else(|| theme.clone())
    }

    /// Applies what the theme sets for a whole window to `cx`: its UI zoom
    /// (`typography.ui_scale`) and reduced motion (`motion.reduced`). Call it on every run of a
    /// window's view; a theme at zoom 1 that doesn't ask for reduced motion leaves the window
    /// as the system has it.
    pub fn apply_to_window<S>(&self, cx: &mut rune::Cx<S>) {
        let zoom = self.t.typography.ui_scale;
        if zoom != 1.0 {
            cx.zoom(zoom);
        }
        if self.t.motion.reduced {
            cx.reduced_motion(true);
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

/// A family the user named, if the platform has it (or the app registered it). Named families
/// are interned in the toolkit's bounded pool, so only a handful of names ever chosen are kept.
pub fn font_family(name: Option<&str>) -> Option<rune::Family> {
    let name = name?.trim();
    if name.is_empty() || !font_exists(name) {
        return None;
    }
    rune::Family::try_intern(name)
}

/// Whether a font family called `name` is installed (case doesn't matter).
pub fn font_exists(name: &str) -> bool {
    if crate::fonts::is_bundled(name) {
        // Registered when first named (the toolkit's Inter needs nothing).
        if crate::fonts::is_registered_here(name) {
            crate::fonts::register_bundled();
        }
        return true;
    }
    rune::text::installed_families()
        .iter()
        .any(|f| f.name().eq_ignore_ascii_case(name))
}

/// A theme's text style as the toolkit's, in the theme's fonts when they are set and exist.
pub fn text_style(s: &doc_theme::TextStyle, fonts: &doc_theme::Fonts) -> TextStyle {
    let st = TextStyle::new(s.size, s.weight).lh(s.line_height);
    let st = if s.mono { st.mono() } else { st };
    let family = if s.mono {
        fonts.mono.as_deref()
    } else {
        fonts.ui.as_deref()
    };
    match font_family(family) {
        Some(f) => TextStyle { family: f, ..st },
        None => st,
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
    // A view's main button: the inverse colour in Classic, the accent in Modern.
    c.bg_contrast = t.accent.primary;
    c.bg_button_neutral = s.base;
    c.bg_icon_button_contrast = s.inverse;
    c.bg_accent = t.accent.solid;
    c.submit_fg = t.accent.on_solid;
    c.submit_icon = t.accent.on_solid;

    c.text_base = tx.base;
    c.text_muted = tx.muted;
    c.text_faint = tx.faint;
    c.text_inverse = tx.inverse;
    c.text_contrast = t.accent.on_primary;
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
    let style = |s: &doc_theme::TextStyle| text_style(s, &ty.fonts);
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
    let ct = &t.controls;
    kit.metrics.dialog = Some(DialogMetrics {
        radius: ct.dialog_radius,
        padding: ct.dialog_padding,
        ..DialogMetrics::kit(&kit)
    });
    kit.metrics.popup_row = Some(PopupRowMetrics {
        height: ct.popup_row_height,
        radius: ct.popup_row_radius,
        ..PopupRowMetrics::kit(&kit)
    });
    controls(&mut kit, ct);
    kit.metrics.popover = Some(PopoverMetrics {
        min_width: t.popover.min_width,
        max_width: t.popover.max_width,
        border_width: t.popover.border_width,
        ..PopoverMetrics::kit(&kit)
    });
    kit.metrics.tab_strip = Some(TabStripMetrics {
        radius: t.toolbar.tab_radius,
    });
    kit
}

/// The toolkit controls' metrics the tokens set: focus ring, switches, checkboxes, segmented
/// controls, menus, keycaps, text areas, progress bars and dividers.
fn controls(kit: &mut Kit, ct: &doc_theme::ControlTokens) {
    kit.metrics.focus_ring = ct
        .focus_ring
        .map(|[width, offset]| FocusRingMetrics { width, offset });
    let sw = |b: &doc_theme::SwitchBox| SwitchMetrics {
        track_width: b.track_width,
        track_height: b.track_height,
        knob_width: b.knob_width,
        knob_height: b.knob_height,
        inset: b.inset,
    };
    let s = &ct.switches;
    kit.metrics.switch = Some(BySize {
        mini: sw(&s[0]),
        small: sw(&s[1]),
        regular: sw(&s[2]),
        large: sw(&s[3]),
        extra_large: sw(&s[4]),
    });
    kit.metrics.checkbox_metrics = Some(CheckboxMetrics {
        gap: ct.checkbox_gap,
        text_gap: ct.checkbox_text_gap,
        label_line_height: ct.checkbox_label_line,
        description_line_height: ct.checkbox_description_line,
    });
    kit.metrics.segmented = Some(SegmentedMetrics {
        height: ct.segmented_height,
        padding_x: ct.segmented_padding_x,
        radius: ct.segmented_radius,
        inset: ct.segmented_inset,
        gap: ct.segmented_gap,
    });
    kit.metrics.menu = Some(MenuMetrics {
        padding: ct.menu_padding,
        standard_padding: ct.menu_standard_padding,
        separator_above: ct.menu_separator,
        separator_below: ct.menu_separator,
        standard_separator_above: ct.menu_standard_separator,
        standard_separator_below: ct.menu_standard_separator,
        border_width: ct.menu_border_width,
        standard_inner_border: ct.menu_standard_border_width,
        ..MenuMetrics::kit(kit)
    });
    kit.metrics.keybind = Some(KeybindMetrics {
        height: ct.keybind_height,
        padding_x: ct.keybind_padding_x,
        radius: ct.keybind_radius,
        border_width: ct.keybind_border_width,
        label: TextStyle {
            line_height: ct.keybind_line,
            ..kit.ty.small_medium
        },
        ..KeybindMetrics::kit(kit)
    });
    kit.metrics.text_area = Some(TextAreaMetrics {
        style: TextStyle {
            line_height: ct.text_area_line,
            ..kit.ty.ui
        },
        padding: ct.text_area_padding,
    });
    kit.metrics.text_area_min_height = Some(ct.text_area_min_height);
    kit.metrics.progress = Some(ProgressMetrics {
        height: ct.progress_height,
        border_width: ct.progress_border_width,
        track_radius: ct.progress_track_radius,
        fill_radius: ct.progress_fill_radius,
    });
    kit.metrics.divider_thickness = Some(ct.divider);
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
        if !dark {
            // The one change on purpose: an off switch's track is grey, not white on white.
            kit.c.layer_04 = kit.c.layer_03;
        }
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
            // Each control the tokens set, as the toolkit drew it unset.
            assert_eq!(
                new.metrics.focus_ring, None,
                "each control keeps its own ring"
            );
            assert_eq!(new.metrics.switch, Some(SwitchMetrics::NS_SWITCH));
            assert_eq!(
                new.metrics.checkbox_metrics,
                Some(CheckboxMetrics::kit(&old))
            );
            assert_eq!(new.metrics.segmented, Some(SegmentedMetrics::kit(&old)));
            assert_eq!(new.metrics.menu, Some(MenuMetrics::kit(&old)));
            assert_eq!(new.metrics.keybind, Some(KeybindMetrics::kit(&old)));
            assert_eq!(new.metrics.text_area, Some(TextAreaMetrics::kit(&old)));
            assert_eq!(new.metrics.text_area_min_height, Some(80.0));
            assert_eq!(new.metrics.progress, Some(ProgressMetrics::kit(&old)));
            assert_eq!(new.metrics.divider_thickness, Some(1.0));
            assert_eq!(
                EditorTheme::build(mode(dark)).t.selection.bg,
                old.selection()
            );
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
    fn density_reaches_the_views() {
        let mut tokens = doc_theme::classic(true);
        tokens.density = doc_theme::Density::Compact;
        let compact = EditorTheme::from_tokens(&tokens);
        let regular = EditorTheme::build(ThemeMode::Dark);
        assert!(compact.t.row.padding_x < regular.t.row.padding_x);
        assert!(compact.sp(doc_theme::Space::S8) < regular.sp(doc_theme::Space::S8));
        assert!(
            compact.kit.metrics.button.unwrap().regular.height
                < regular.kit.metrics.button.unwrap().regular.height
        );
    }

    #[test]
    fn glass_turns_opaque_when_the_system_reduces_transparency() {
        for dark in [false, true] {
            let prism = EditorTheme::from_tokens(&doc_theme::prism(dark));
            assert!(std::ptr::eq(prism.for_transparency(false), &prism));
            let solid = prism.for_transparency(true);
            assert!(solid.t.glass.page.is_empty(), "no gradient page");
            assert_eq!(solid.t.glass.overlay_blur, 0.0);
            assert_eq!(solid.editor_bg.a, 1.0);
            assert_eq!(solid.t.popover.palette.fill.a, 1.0);
            assert_eq!(solid.t.panel.page.a, 1.0);
            let classic = EditorTheme::build(mode(dark));
            assert!(std::ptr::eq(classic.for_transparency(true), &classic));
        }
    }
}
