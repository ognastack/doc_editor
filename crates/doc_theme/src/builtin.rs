//! The themes that come with the app, as theme files built into it.

use std::sync::OnceLock;

use crate::file::{ThemeDoc, parse};
use crate::resolve::{Prefs, resolve};
use crate::tokens::Tokens;

/// Classic's id, as `extends` names it.
pub const CLASSIC_ID: &str = "builtin:classic";

/// Classic, the app's original look, as a theme file. Every other theme builds on it.
pub const CLASSIC_TOML: &str = include_str!("../builtin/classic.toml");

/// Modern's id.
pub const MODERN_ID: &str = "builtin:modern";

/// Modern: rounded card panes on a tinted page, soft shadows, roomier spacing, Inter and
/// JetBrains Mono, and a dashboard when no note is open. Builds on Classic.
pub const MODERN_TOML: &str = include_str!("../builtin/modern.toml");

/// Prism's id.
pub const PRISM_ID: &str = "builtin:prism";

/// Prism: frosted glass panes and overlays over a vivid gradient page, with bright rims,
/// coloured glows and a violet-to-cyan accent. Builds on Modern.
pub const PRISM_TOML: &str = include_str!("../builtin/prism.toml");

/// Prism's theme file, read.
pub fn prism_doc() -> &'static ThemeDoc {
    static DOC: OnceLock<ThemeDoc> = OnceLock::new();
    DOC.get_or_init(|| parse(PRISM_TOML, "builtin/prism.toml").0)
}

/// Prism in the dark (`true`) or the light mode.
pub fn prism(dark: bool) -> Tokens {
    static BUILT: OnceLock<[Tokens; 2]> = OnceLock::new();
    let [light, dark_t] = BUILT.get_or_init(|| {
        [false, true].map(|d| {
            resolve(
                &[classic_doc(), modern_doc(), prism_doc()],
                &[],
                d,
                &Prefs::default(),
            )
            .0
        })
    });
    if dark { dark_t.clone() } else { light.clone() }
}

/// Modern's theme file, read.
pub fn modern_doc() -> &'static ThemeDoc {
    static DOC: OnceLock<ThemeDoc> = OnceLock::new();
    DOC.get_or_init(|| parse(MODERN_TOML, "builtin/modern.toml").0)
}

/// Modern in the dark (`true`) or the light mode.
pub fn modern(dark: bool) -> Tokens {
    static BUILT: OnceLock<[Tokens; 2]> = OnceLock::new();
    let [light, dark_t] = BUILT.get_or_init(|| {
        [false, true].map(|d| resolve(&[classic_doc(), modern_doc()], &[], d, &Prefs::default()).0)
    });
    if dark { dark_t.clone() } else { light.clone() }
}

/// Classic's theme file, read.
pub fn classic_doc() -> &'static ThemeDoc {
    static DOC: OnceLock<ThemeDoc> = OnceLock::new();
    DOC.get_or_init(|| parse(CLASSIC_TOML, "builtin/classic.toml").0)
}

/// Classic in the dark (`true`) or the light mode.
pub fn classic(dark: bool) -> Tokens {
    static BUILT: OnceLock<[Tokens; 2]> = OnceLock::new();
    let [light, dark_t] = BUILT.get_or_init(|| {
        let doc = classic_doc();
        [false, true].map(|d| resolve(&[doc], &[], d, &Prefs::default()).0)
    });
    if dark { dark_t.clone() } else { light.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::PanelStyle;
    use crate::{Density, IconSize, R, Rgba, Source, Space, keys, write_theme};

    /// Classic written out as a theme file reads back exactly: every value, in both modes.
    #[test]
    fn classic_round_trips_through_a_theme_file() {
        let text = write_theme("Classic", "", &classic(false), &classic(true));
        let (doc, diags) = parse(&text, "classic.toml");
        assert!(diags.is_empty(), "{diags:?}");
        for dark in [false, true] {
            let (t, diags) = resolve(&[&doc], &[], dark, &Prefs::default());
            assert!(diags.is_empty(), "{diags:?}");
            assert_eq!(t, classic(dark), "dark {dark}");
        }
    }

    /// Modern written out reads back exactly too, and its card gutter and dashboard gaps are
    /// written as spacing steps, so a density chosen on the written file still scales them.
    #[test]
    fn modern_round_trips_with_its_spacing_as_steps() {
        let text = write_theme("Modern", "", &modern(false), &modern(true));
        let (doc, diags) = parse(&text, "modern.toml");
        assert!(diags.is_empty(), "{diags:?}");
        for dark in [false, true] {
            let (t, diags) = resolve(&[&doc], &[], dark, &Prefs::default());
            assert!(diags.is_empty(), "{diags:?}");
            assert_eq!(t, modern(dark), "dark {dark}");
        }
        let line = |key: &str| {
            text.lines()
                .find(|l| l.trim_start().starts_with(&format!("{key} =")))
                .unwrap_or_else(|| panic!("{key} in the file"))
                .to_owned()
        };
        assert!(line("gutter").contains("\"s"), "{}", line("gutter"));
        assert!(
            line("dashboard_gap").contains("\"s"),
            "{}",
            line("dashboard_gap")
        );
        let compact = Prefs {
            density: Some(Density::Compact),
            ..Prefs::default()
        };
        let (t, _) = resolve(&[&doc], &[], true, &compact);
        assert!(
            t.panel.gutter < modern(true).panel.gutter,
            "scaled by density"
        );
    }

    /// The built-in file is read without a problem and sets every key in both modes, so no
    /// value of Classic is a default by accident.
    #[test]
    fn classic_toml_sets_every_key() {
        let (doc, diags) = parse(CLASSIC_TOML, "classic.toml");
        assert!(diags.is_empty(), "{diags:?}");
        for dark in [false, true] {
            let set: std::collections::HashSet<&str> =
                doc.entries(dark).map(|e| e.key.as_str()).collect();
            for (key, _) in keys() {
                assert!(set.contains(key.as_str()), "{key} (dark {dark})");
            }
        }
    }

    /// Accent-coloured values are written as the accent, so a theme that changes it changes
    /// them all.
    #[test]
    fn classic_names_its_palette() {
        let (doc, _) = parse(CLASSIC_TOML, "classic.toml");
        let row = doc
            .shared
            .iter()
            .find(|e| e.key == "row.selected_fill")
            .expect("shared");
        assert_eq!(
            row.expr,
            crate::Expr::Color(crate::ColorExpr::Alpha(
                Box::new(crate::ColorExpr::Name("accent".into())),
                0.18
            ))
        );
    }

    #[test]
    fn keeps_todays_app_colours_in_their_written_form() {
        let dark = classic(true);
        assert_eq!(dark.surface.editor, Rgba::srgb_u8(0x16, 0x17, 0x1c));
        assert_eq!(dark.surface.sidebar, Rgba::srgb_u8(0x12, 0x13, 0x17));
        let light = classic(false);
        assert_eq!(light.surface.preview, Rgba::srgb_u8(0xff, 0xff, 0xff));
        assert_eq!(light.surface.statusbar, Rgba::srgb_u8(0xf2, 0xf3, 0xf6));
        assert!(matches!(dark.accent.base.source, Source::Oklch(_)));
    }

    #[test]
    fn accents_are_todays() {
        assert_eq!(classic(true).accent.base, Rgba::oklch(0.72, 0.16, 282.0));
        assert_eq!(classic(false).accent.base, Rgba::oklch(0.52, 0.18, 282.0));
    }

    #[test]
    fn scales_are_todays() {
        let t = classic(true);
        assert_eq!(t.density, Density::Regular);
        let radii: Vec<f32> = [R::None, R::Xs, R::Sm, R::Md, R::Lg, R::Xl, R::Xxl, R::Full]
            .into_iter()
            .map(|r| t.r(r))
            .collect();
        assert_eq!(radii, [0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 999.0]);
        assert_eq!(t.sp(Space::Hair), 1.0);
        assert_eq!(t.sp(Space::S3), 6.0);
        assert_eq!(t.sp(Space::S40), 80.0);
        let icons: Vec<f32> = [
            IconSize::Xs,
            IconSize::Sm,
            IconSize::Md,
            IconSize::Lg,
            IconSize::Xl,
        ]
        .into_iter()
        .map(|s| t.icon_px(s))
        .collect();
        assert_eq!(icons, [11.0, 12.0, 14.0, 16.0, 20.0]);
    }

    #[test]
    fn parts_keep_todays_sizes() {
        let t = classic(true);
        assert_eq!(
            (t.row.radius, t.row.padding_x, t.row.padding_y, t.row.gap),
            (7.0, 10.0, 8.0, 10.0)
        );
        assert_eq!(t.row.selected_fill, t.accent.base.alpha(0.18));
        assert_eq!(
            (t.chip.padding_x, t.chip.padding_y, t.chip.radius),
            (6.0, 2.0, 4.0)
        );
        assert_eq!(t.dialog.surface.radius, 12.0);
        assert_eq!(t.dialog.surface.padding_x, 20.0);
        assert_eq!(t.toolbar.top.height, 42.0);
        assert_eq!(t.statusbar.bar.height, 26.0);
        assert_eq!(t.panel.style, PanelStyle::Flat);
        assert_eq!(t.drawing.page, Rgba::srgb_u8(0xff, 0xff, 0xff));
    }

    #[test]
    fn terminal_has_sixteen_colours_per_mode() {
        let dark = classic(true).terminal;
        let light = classic(false).terminal;
        assert_eq!(dark.ansi[1], Rgba::hex(0xf0636a));
        assert_eq!(light.ansi[1], Rgba::hex(0xc4323c));
        assert_ne!(dark.ansi, light.ansi);
    }

    #[test]
    fn modes_differ_only_in_colour() {
        let (dark, light) = (classic(true), classic(false));
        assert!(dark.dark && !light.dark);
        // Sizes are the same in both modes: map every colour to one value and compare.
        let flat = |t: &Tokens| t.map_colors(|_| 0u8);
        let (d, mut l) = (flat(&dark), flat(&light));
        l.dark = d.dark;
        assert_eq!(d, l);
    }

    #[test]
    fn regular_density_changes_nothing() {
        let t = classic(true);
        assert_eq!(t.densified(), t);
    }

    #[test]
    fn density_scales_spacing_and_sizes_once() {
        let mut t = classic(true);
        t.density = Density::Compact;
        let c = t.densified();
        assert_eq!(
            c.density,
            Density::Regular,
            "applied, so it doesn't apply twice"
        );
        assert_eq!(c.densified(), c);
        // Spacing and sizes shrink, to whole points; a hairline stays one.
        assert_eq!(c.sp(Space::S5), 8.0);
        assert_eq!(c.sp(Space::Hair), 1.0);
        assert_eq!(c.row.padding_x, (t.row.padding_x * 0.8).round());
        assert_eq!(c.panel.header_height, (t.panel.header_height * 0.8).round());
        assert_eq!(
            c.dialog.surface.padding_x,
            (t.dialog.surface.padding_x * 0.8).round()
        );
        assert_eq!(
            c.button.sizes[2].height,
            (t.button.sizes[2].height * 0.8).round()
        );
        // Strokes, corners, icons, type and amounts don't.
        assert_eq!(c.border_width, t.border_width);
        assert_eq!(c.row.radius, t.row.radius);
        assert_eq!(c.row.icon, t.row.icon);
        assert_eq!(c.button.sizes[2].radius, t.button.sizes[2].radius);
        assert_eq!(c.callout.fill_alpha, t.callout.fill_alpha);
        assert_eq!(c.typography, t.typography);
        assert_eq!(c.r(R::Md), t.r(R::Md));
        assert_eq!(c.icon_px(IconSize::Md), t.icon_px(IconSize::Md));

        t.density = Density::Comfortable;
        let roomy = t.densified();
        assert!(roomy.row.padding_x > t.row.padding_x);
        assert!(roomy.sp(Space::S8) > classic(true).sp(Space::S8));
    }

    /// Modern is read and worked out without a problem in both modes.
    #[test]
    fn modern_reads_cleanly() {
        let (doc, diags) = parse(MODERN_TOML, "modern.toml");
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(doc.extends.as_deref(), Some(CLASSIC_ID));
        for dark in [false, true] {
            let (t, diags) = resolve(&[classic_doc(), &doc], &[], dark, &Prefs::default());
            assert!(diags.is_empty(), "{diags:?}");
            assert_eq!(t, modern(dark));
            assert_eq!(t.name, "Modern");
        }
    }

    /// Modern is its own look: card panes on a tinted page, larger corners, its own fonts and
    /// a dashboard; Classic keeps flat panes and no dashboard.
    #[test]
    fn modern_has_cards_rounder_corners_and_a_dashboard() {
        for dark in [false, true] {
            let (m, c) = (modern(dark), classic(dark));
            assert_eq!(m.panel.style, PanelStyle::Card);
            assert_eq!(c.panel.style, PanelStyle::Flat);
            assert!(m.welcome.dashboard && !c.welcome.dashboard);
            assert!(m.r(R::Xl) > c.r(R::Xl));
            assert_eq!(
                m.panel.card_radius,
                m.r(R::Xl),
                "a step, so Corners applies"
            );
            assert!(m.panel.gutter > 0.0);
            assert_ne!(m.surface.page, m.surface.editor, "cards stand off the page");
            assert_eq!(m.typography.fonts.ui.as_deref(), Some("Inter"));
            assert_eq!(m.typography.fonts.mono.as_deref(), Some("JetBrains Mono"));
            assert_eq!(c.typography.fonts.mono, None);
            assert_ne!(m.accent.base, c.accent.base);
        }
    }

    /// WCAG AA in both modes: body text 4.5:1 on every surface, and secondary text 4.5:1 too
    /// on the surfaces text sits on (cards, the page, menus); the focus ring 3:1.
    #[test]
    fn modern_meets_wcag_aa_in_both_modes() {
        for dark in [false, true] {
            let t = modern(dark);
            for check in crate::check_contrast(&t) {
                assert!(check.passes(), "dark {dark}: {check:?}");
                if check.fg == "text.muted" {
                    assert!(check.ratio >= 4.5, "dark {dark}: {check:?}");
                }
            }
            // Text on the accent's filled controls.
            let on = crate::contrast(t.accent.on_solid, t.accent.solid);
            assert!(on >= 4.5, "dark {dark}: on the accent {on}");
            // The accent as text (links) on the cards.
            let link = crate::contrast(t.text.accent, t.surface.preview);
            assert!(link >= 4.5, "dark {dark}: links {link}");
        }
    }

    /// An embed's header reads at AA in both built-in themes and both modes: its label,
    /// source name, status line and web-clip badge, on the card over the preview.
    #[test]
    fn embed_headers_meet_wcag_aa() {
        let flat = |top: crate::Rgba, under: crate::Rgba| {
            let [r, g, b] = top.over(under);
            crate::Rgba::linear(r, g, b, 1.0)
        };
        for (name, theme) in [
            ("classic", classic as fn(bool) -> Tokens),
            ("modern", modern),
        ] {
            for dark in [false, true] {
                let t = theme(dark);
                let e = &t.embed;
                let card = flat(e.card.fill, t.surface.preview);
                let badge = flat(e.badge.fill, card);
                for (what, fg, bg) in [
                    ("label", e.label, card),
                    ("title", e.title, card),
                    ("status", e.status, card),
                    ("badge", e.badge_text, badge),
                ] {
                    let ratio = crate::contrast(fg, bg);
                    assert!(ratio >= 4.5, "{name} dark {dark}: {what} {ratio}");
                }
            }
        }
    }

    /// Raw HTML shown as text reads at AA in both built-in themes and both modes: its text
    /// on its block over the preview, and the chip's word on the chip.
    #[test]
    fn raw_html_blocks_meet_wcag_aa() {
        let flat = |top: crate::Rgba, under: crate::Rgba| {
            let [r, g, b] = top.over(under);
            crate::Rgba::linear(r, g, b, 1.0)
        };
        for (name, theme) in [
            ("classic", classic as fn(bool) -> Tokens),
            ("modern", modern),
            ("prism", prism),
        ] {
            for dark in [false, true] {
                let t = theme(dark);
                let p = &t.preview;
                // On the preview, in an embed card, and in each kind of callout.
                let co = &t.callout;
                let mut grounds = vec![
                    ("preview", t.surface.preview),
                    ("embed", flat(t.embed.card.fill, t.surface.preview)),
                ];
                for (kind, tone) in [
                    ("note", co.colors.note),
                    ("tip", co.colors.tip),
                    ("important", co.colors.important),
                    ("warning", co.colors.warning),
                    ("danger", co.colors.danger),
                    ("quote", co.colors.quote),
                ] {
                    let tint = tone.alpha(co.fill_alpha);
                    grounds.push((kind, flat(tint, t.surface.preview)));
                }
                for (ground, under) in grounds {
                    let block = flat(p.raw_html.fill, under);
                    let chip = flat(p.raw_html_chip.fill, block);
                    for (what, fg, bg) in [
                        ("text", p.raw_html_text, block),
                        ("chip", p.raw_html_chip_text, chip),
                    ] {
                        let ratio = crate::contrast(fg, bg);
                        assert!(ratio >= 4.5, "{name} dark {dark} {ground}: {what} {ratio}");
                    }
                }
            }
        }
    }

    /// A switch that is off shows its track in the light mode: it stands off the card it is on.
    #[test]
    fn switches_show_when_off() {
        for (name, t) in [("modern", modern(false)), ("classic", classic(false))] {
            let track = t.fill.strong;
            // The off track stands off the card it sits on, not merely isn't clear.
            let ratio = crate::contrast(track, t.surface.raised);
            assert!(ratio >= 1.3, "{name}: {track:?} {ratio:.2}:1");
            assert_ne!(track, t.palette.card, "{name}: white on white");
        }
    }

    /// Prism is read and worked out without a problem in both modes, on top of Modern.
    #[test]
    fn prism_reads_cleanly() {
        let (doc, diags) = parse(PRISM_TOML, "prism.toml");
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(doc.extends.as_deref(), Some(MODERN_ID));
        for dark in [false, true] {
            let (t, diags) = resolve(
                &[classic_doc(), modern_doc(), &doc],
                &[],
                dark,
                &Prefs::default(),
            );
            assert!(diags.is_empty(), "{diags:?}");
            assert_eq!(t, prism(dark));
            assert_eq!(t.name, "Prism");
            let mut sane = t.clone();
            assert!(sane.sanitize().is_empty(), "in range");
        }
    }

    /// Prism written out reads back exactly, gradients and all.
    #[test]
    fn prism_round_trips_through_a_theme_file() {
        let text = write_theme("Prism", "", &prism(false), &prism(true));
        let (doc, diags) = parse(&text, "prism.toml");
        assert!(diags.is_empty(), "{diags:?}");
        for dark in [false, true] {
            let (t, diags) = resolve(&[&doc], &[], dark, &Prefs::default());
            assert!(diags.is_empty(), "{diags:?}");
            assert_eq!(t, prism(dark), "dark {dark}");
        }
        assert!(text.contains("radial("), "{text}");
    }

    /// Prism is glass over a gradient page: Modern's card panes and dashboard, translucent
    /// panes, a blur, a rim and an accent gradient. Classic and Modern have none of it.
    #[test]
    fn prism_is_glass_over_a_gradient() {
        for dark in [false, true] {
            let p = prism(dark);
            assert!(p.has_glass());
            assert_eq!(p.panel.style, PanelStyle::Card);
            assert!(p.welcome.dashboard);
            assert!(p.glass.page.len() >= 3, "a base and glows");
            assert!(p.glass.blur > 0.0 && p.glass.overlay_blur > 0.0);
            assert!(p.glass.edge_width > 0.0);
            assert!(!p.glass.accent.is_empty());
            assert_eq!(p.glass.solid.alpha, 1.0);
            for glass in [p.surface.sidebar, p.surface.editor, p.popover.palette.fill] {
                assert!(glass.alpha < 1.0, "translucent: {glass:?}");
            }
            assert!(
                p.surface.editor.alpha > p.surface.sidebar.alpha,
                "the editor's glass is the least clear"
            );
            assert_eq!(p.typography.fonts.ui.as_deref(), Some("Inter"));
            for t in [classic(dark), modern(dark)] {
                assert!(!t.has_glass(), "{}", t.name);
                assert!(t.glass.page.is_empty() && t.glass.accent.is_empty());
            }
        }
    }

    /// The surfaces Prism's text sits on, beyond the core ones `check_contrast` covers: the
    /// overlays (over a pane, blurred) and the dashboard's tiles and cards.
    fn prism_extra_surfaces(t: &Tokens) -> Vec<(&'static str, Rgba)> {
        vec![
            ("popover.palette.fill", t.popover.palette.fill),
            ("popover.menu.fill", t.popover.menu.fill),
            ("dialog.surface.fill", t.dialog.surface.fill),
            ("welcome.tile.fill", t.welcome.tile.fill),
            ("welcome.card.fill", t.welcome.card.fill),
            ("card.strong.fill", t.card.strong.fill),
        ]
    }

    /// WCAG AA in both modes, worst case: body and secondary text 4.5:1 on every glass surface
    /// over the brightest and darkest parts of the gradient behind it, overlays over a pane
    /// too, and the same once reduced transparency turns the glass opaque.
    #[test]
    fn prism_meets_wcag_aa_over_its_gradient() {
        for dark in [false, true] {
            let glass = prism(dark);
            for (label, t) in [("glass", glass.clone()), ("solid", glass.solidified())] {
                let mut report = String::new();
                for check in crate::check_contrast(&t) {
                    report.push_str(&format!("{check:?}\n"));
                    assert!(check.passes(), "dark {dark} {label}: {check:?}");
                    if check.fg != "border.focus" {
                        assert!(check.ratio >= 4.5, "dark {dark} {label}: {check:?}");
                    }
                }
                for (name, bg) in prism_extra_surfaces(&t) {
                    // On the page, and (overlays) over the editor's pane.
                    let mut ratio = crate::contrast_in(&t, t.text.muted, bg);
                    for under in t.reads_as(t.surface.editor) {
                        let [r, g, b] = bg.over(under);
                        ratio =
                            ratio.min(crate::contrast(t.text.muted, Rgba::linear(r, g, b, 1.0)));
                    }
                    report.push_str(&format!("text.muted on {name}: {ratio:.2}\n"));
                    assert!(ratio >= 4.5, "dark {dark} {label}: {name} {ratio}");
                }
                println!("Prism dark {dark} {label}:\n{report}");
                let on = crate::contrast(t.accent.on_solid, t.accent.solid);
                assert!(on >= 4.5, "dark {dark}: on the accent {on}");
                // A view's main button is drawn in the inverse colour, its label on it.
                for (name, fg) in [
                    ("accent.on_solid", t.accent.on_solid),
                    ("text.inverse", t.text.inverse),
                    ("icon.inverse", t.icon.inverse),
                ] {
                    let r = crate::contrast(fg, t.surface.inverse);
                    assert!(r >= 4.5, "dark {dark} {label}: {name} on inverse {r}");
                }
                let link = crate::contrast_in(&t, t.text.accent, t.surface.preview);
                assert!(link >= 4.5, "dark {dark} {label}: links {link}");
                // The dashboard's large figures, set in the accent's gradient: 3:1 for large
                // text at every stop, on the tiles.
                for g in &t.glass.accent {
                    for (_, c) in &g.stops {
                        let r = crate::contrast_in(&t, *c, t.welcome.tile.fill);
                        assert!(r >= 3.0, "dark {dark} {label}: figure stop {c:?} {r}");
                    }
                }
            }
        }
    }

    /// Reduced transparency leaves no glass: a flat page, no blur, and every pane, bar and
    /// overlay opaque.
    #[test]
    fn prism_turns_opaque_under_reduced_transparency() {
        for dark in [false, true] {
            let s = prism(dark).solidified();
            assert!(s.glass.page.is_empty());
            assert_eq!(
                s.glass.blur + s.glass.editor_blur + s.glass.overlay_blur,
                0.0
            );
            for c in [
                s.panel.page,
                s.surface.page,
                s.surface.chrome,
                s.surface.editor,
                s.surface.sidebar,
                s.surface.overlay,
                s.popover.palette.fill,
                s.dialog.surface.fill,
            ] {
                assert_eq!(c.alpha, 1.0, "{c:?}");
            }
        }
    }
}
