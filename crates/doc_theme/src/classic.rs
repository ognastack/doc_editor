//! Classic: the app's original look, written as tokens. Every value here is what the views
//! used to write inline, in the same form, so Classic renders exactly as before.

use crate::Rgba;
use crate::scale::{
    Density, Elevation, Fonts, IconScale, Motion, RadiusScale, Shadow, SpaceScale, Spring,
    TextStyle, Typography,
};
use crate::tokens::*;

/// The toolkit's neutral palette in one mode, as `rune::tok::theme` writes it.
fn neutral(dark: bool) -> [Rgba; 16] {
    let ok = Rgba::oklch;
    let oka = Rgba::oklcha;
    if dark {
        [
            ok(0.185, 0.004, 265.0),
            ok(0.232, 0.005, 265.0),
            oka(1.0, 0.0, 0.0, 0.05),
            ok(0.955, 0.003, 265.0),
            ok(0.72, 0.008, 265.0),
            oka(1.0, 0.0, 0.0, 0.055),
            oka(1.0, 0.0, 0.0, 0.05),
            oka(1.0, 0.0, 0.0, 0.085),
            ok(0.43, 0.006, 265.0),
            ok(0.985, 0.0, 0.0),
            oka(1.0, 0.0, 0.0, 0.016),
            oka(1.0, 0.0, 0.0, 0.03),
            oka(0.0, 0.0, 0.0, 0.42),
            oka(0.0, 0.0, 0.0, 0.28),
            oka(0.0, 0.0, 0.0, 0.3),
            oka(0.0, 0.0, 0.0, 0.3),
        ]
    } else {
        [
            ok(0.958, 0.004, 265.0),
            ok(1.0, 0.0, 0.0),
            oka(0.0, 0.0, 0.0, 0.1),
            ok(0.225, 0.006, 265.0),
            ok(0.5, 0.01, 265.0),
            oka(0.0, 0.0, 0.0, 0.13),
            oka(0.2, 0.01, 265.0, 0.13),
            oka(0.2, 0.01, 265.0, 0.24),
            ok(1.0, 0.0, 0.0),
            ok(1.0, 0.0, 0.0),
            oka(0.2, 0.01, 265.0, 0.07),
            oka(0.2, 0.01, 265.0, 0.12),
            oka(0.2, 0.02, 265.0, 0.16),
            oka(0.2, 0.02, 265.0, 0.07),
            oka(0.2, 0.02, 265.0, 0.2),
            oka(0.2, 0.02, 265.0, 0.3),
        ]
    }
}

fn palette(dark: bool) -> Palette {
    let [
        bg,
        card,
        card_border,
        text,
        text_secondary,
        separator,
        control_track,
        control_off,
        indicator,
        knob,
        hover,
        press,
        shadow,
        shadow_soft,
        edge,
        knob_shadow,
    ] = neutral(dark);
    let srgb = Rgba::srgb_u8;
    let (editor, preview, sidebar, chrome, statusbar) = if dark {
        (
            srgb(0x16, 0x17, 0x1c),
            srgb(0x18, 0x19, 0x1f),
            srgb(0x12, 0x13, 0x17),
            srgb(0x10, 0x11, 0x15),
            srgb(0x10, 0x11, 0x15),
        )
    } else {
        (
            srgb(0xfc, 0xfc, 0xfd),
            srgb(0xff, 0xff, 0xff),
            srgb(0xf4, 0xf5, 0xf7),
            srgb(0xee, 0xf0, 0xf4),
            srgb(0xf2, 0xf3, 0xf6),
        )
    };
    Palette {
        bg,
        card,
        card_border,
        text,
        text_secondary,
        separator,
        control_track,
        control_off,
        indicator,
        knob,
        hover,
        press,
        shadow,
        shadow_soft,
        edge,
        knob_shadow,
        accent: if dark {
            Rgba::oklch(0.72, 0.16, 282.0)
        } else {
            Rgba::oklch(0.52, 0.18, 282.0)
        },
        blue: Rgba::oklch(if dark { 0.66 } else { 0.6 }, 0.17, 256.0),
        purple: srgb(0xa7, 0x8b, 0xfa),
        white: Rgba::WHITE,
        black: Rgba::BLACK,
        editor,
        preview,
        sidebar,
        chrome,
        statusbar,
    }
}

fn state(dark: bool, hue: f32) -> StateColors {
    StateColors {
        bg: Rgba::oklcha(if dark { 0.3 } else { 0.95 }, 0.04, hue, 1.0),
        fg: Rgba::oklch(if dark { 0.75 } else { 0.5 }, 0.15, hue),
        border: Rgba::oklch(if dark { 0.4 } else { 0.85 }, 0.08, hue),
        icon: Rgba::oklch(if dark { 0.75 } else { 0.5 }, 0.15, hue),
    }
}

fn boxed(
    fill: Rgba,
    border: Rgba,
    radius: f32,
    padding_x: f32,
    padding_y: f32,
    gap: f32,
) -> BoxStyle {
    BoxStyle {
        fill,
        border,
        border_width: 1.0,
        radius,
        padding_x,
        padding_y,
        gap,
    }
}

fn switch(
    track_width: f32,
    track_height: f32,
    knob_width: f32,
    knob_height: f32,
    inset: f32,
) -> SwitchBox {
    SwitchBox {
        track_width,
        track_height,
        knob_width,
        knob_height,
        inset,
    }
}

fn bar(height: f32, padding_x: f32, padding_y: f32, gap: f32, fill: Rgba) -> BarTokens {
    BarTokens {
        height,
        padding_x,
        padding_y,
        gap,
        fill,
    }
}

/// Classic, today's look, in the dark (`true`) or the light mode.
pub fn classic(dark: bool) -> Tokens {
    let p = palette(dark);
    let srgba = Rgba::srgba_u8;
    let accent = p.accent;
    let radius = RadiusScale {
        none: 0.0,
        xs: 2.0,
        sm: 4.0,
        md: 6.0,
        lg: 8.0,
        xl: 10.0,
        xxl: 12.0,
        full: 999.0,
    };

    let surface = Surfaces {
        page: p.bg,
        sunken: p.bg,
        base: p.card,
        raised: p.card,
        overlay: p.card,
        inverse: p.text,
        chrome: p.chrome,
        sidebar: p.sidebar,
        statusbar: p.statusbar,
        editor: p.editor,
        preview: p.preview,
    };
    let fill = Fills {
        subtle: p.control_track,
        muted: p.control_off,
        strong: p.indicator,
    };
    let text = TextColors {
        base: p.text,
        muted: p.text_secondary,
        faint: p.text_secondary.alpha(0.8),
        inverse: p.card,
        accent,
    };
    let icon = IconColors {
        base: p.text,
        muted: p.text_secondary,
        faint: p.text_secondary.alpha(0.7),
        inverse: p.card,
        accent,
    };
    let border = Borders {
        muted: p.separator,
        base: p.card_border,
        strong: p.separator,
        focus: accent,
    };
    let states = States {
        success: state(dark, 150.0),
        warning: state(dark, 80.0),
        danger: state(dark, 25.0),
        info: state(dark, 256.0),
    };

    let control = |height, padding_x, radius, icon| ControlBox {
        height,
        padding_x,
        radius,
        icon,
    };
    let row_selected = accent.alpha(0.18);

    Tokens {
        name: "Classic".into(),
        dark,
        surface,
        fill,
        text,
        icon,
        border,
        accent: Accent {
            base: accent,
            solid: p.blue,
            on_solid: p.card,
        },
        interaction: Interaction {
            hover: p.hover,
            pressed: p.press,
            scrim: p.black.alpha(0.3),
        },
        states: states.clone(),
        selection: Selection {
            bg: accent.alpha(0.3),
            caret: None,
        },
        find: Find {
            match_bg: if dark {
                srgba(0xf5, 0xb8, 0x2e, 0x45)
            } else {
                srgba(0xff, 0xd8, 0x4d, 0x77)
            },
            current_bg: if dark {
                srgba(0xf5, 0x9e, 0x0b, 0x88)
            } else {
                srgba(0xf5, 0x9e, 0x0b, 0xaa)
            },
            current_ring: if dark {
                Rgba::srgb_u8(0xfb, 0xbf, 0x24)
            } else {
                Rgba::srgb_u8(0xd9, 0x77, 0x06)
            },
        },
        wikilinks: Wikilinks {
            resolved: accent,
            resolved_bg: accent.alpha(0.11),
            resolved_hover_bg: accent.alpha(0.20),
            missing: if dark {
                srgba(0xb4, 0x9b, 0xff, 0x99)
            } else {
                srgba(0x6d, 0x4a, 0xc7, 0x99)
            },
            missing_bg: accent.alpha(0.05),
            missing_hover_bg: accent.alpha(0.14),
            pad: 3.0,
        },

        radius,
        space: SpaceScale::CLASSIC,
        density: Density::Regular,
        border_width: 1.0,
        icon_size: IconScale {
            xs: 11.0,
            sm: 12.0,
            md: 14.0,
            lg: 16.0,
            xl: 20.0,
        },
        elevation: Elevation {
            raised: vec![
                Shadow::drop(1.0, 2.0, p.shadow),
                Shadow::ring(p.card_border),
            ],
            floating: vec![
                Shadow::drop(4.0, 8.0, p.shadow),
                Shadow::ring(p.card_border),
            ],
            overlay: vec![
                Shadow::drop(8.0, 16.0, p.shadow),
                Shadow::ring(p.card_border),
            ],
            button: vec![
                Shadow::drop(1.0, 1.5, p.shadow),
                Shadow::ring(p.card_border),
            ],
            button_contrast: vec![Shadow::drop(1.0, 1.5, p.shadow)],
            elements: vec![Shadow::drop(0.5, 0.5, p.edge)],
            md: vec![Shadow::drop(4.0, 8.0, p.shadow_soft)],
            knob: vec![Shadow::drop(1.0, 3.0, p.knob_shadow)],
        },
        typography: Typography {
            fonts: Fonts::default(),
            ui: TextStyle::new(13.0, 400.0, 20.0),
            ui_medium: TextStyle::new(13.0, 500.0, 20.0),
            ui_compact: TextStyle::new(13.0, 400.0, 16.0),
            small: TextStyle::new(11.0, 400.0, 12.0),
            small_medium: TextStyle::new(11.0, 500.0, 12.0),
            body: TextStyle::new(14.0, 400.0, 21.0),
            body_medium: TextStyle::new(14.0, 500.0, 21.0),
            text_small: TextStyle::new(13.0, 400.0, 19.5),
            text_small_medium: TextStyle::new(13.0, 500.0, 19.5),
            text_xsmall: TextStyle::new(12.0, 400.0, 18.0),
            text_xsmall_medium: TextStyle::new(12.0, 500.0, 18.0),
            mono: TextStyle {
                mono: true,
                ..TextStyle::new(12.0, 400.0, 18.0)
            },
            ui_scale: 1.0,
        },
        motion: Motion {
            control: Spring {
                duration: 0.25,
                bounce: 0.0,
            },
            overlay: Spring {
                duration: 0.25,
                bounce: 0.0,
            },
            disclosure: Spring {
                duration: 0.3,
                bounce: 0.0,
            },
            reduced: false,
        },

        button: ButtonTokens {
            sizes: [
                control(16.0, 8.0, radius.sm, 12.0),
                control(20.0, 10.0, radius.sm, 14.0),
                control(24.0, 12.0, radius.md, 16.0),
                control(28.0, 14.0, radius.lg, 16.0),
                control(36.0, 18.0, radius.xl, 16.0),
            ],
            icon_sizes: [
                control(16.0, 0.0, radius.sm, 12.0),
                control(20.0, 0.0, radius.sm, 16.0),
                control(24.0, 0.0, radius.md, 16.0),
                control(28.0, 0.0, radius.md, 16.0),
                control(36.0, 0.0, radius.lg, 18.0),
            ],
        },
        field: FieldTokens {
            height: 28.0,
            large_height: 32.0,
            padding_x: 8.0,
            radius: radius.md,
            focus_width: 1.0,
            focus_offset: -1.0,
        },
        card: CardTokens {
            strong: boxed(p.bg, p.separator.alpha(0.75), radius.xl, 12.0, 12.0, 8.0),
            empty: boxed(p.bg, p.separator.alpha(0.6), radius.xl, 20.0, 20.0, 6.0),
            accent_border: accent.alpha(0.6),
            selected_fill: accent.alpha(0.10),
            selected_border: accent.alpha(0.7),
            header_gap: 10.0,
            title_gap: 8.0,
        },
        row: RowTokens {
            radius: 7.0,
            padding_x: 10.0,
            padding_y: 8.0,
            gap: 10.0,
            inner_gap: 8.0,
            spacing: 2.0,
            line_gap: 1.0,
            selected_fill: row_selected,
            icon: 14.0,
        },
        tree_row: TreeRowTokens {
            radius: radius.md,
            padding_left: 8.0,
            padding_right: 8.0,
            padding_y: 5.0,
            child_padding_y: 4.0,
            gap: 6.0,
            indent: 14.0,
            child_indent: 18.0,
            spacing: 1.0,
            open_fill: accent.alpha(0.12),
            current_fill: row_selected,
            rest_fill: p.bg.alpha(0.0),
            icon: 12.0,
        },
        chip: ChipTokens {
            radius: radius.sm,
            padding_x: 6.0,
            padding_y: 2.0,
            gap: 5.0,
            icon: 11.0,
            fill: p.control_track,
            accent_fill: row_selected,
            border: p.separator,
            soft_border: p.separator.alpha(0.6),
            border_width: 1.0,
            spacing: 5.0,
        },
        pill: PillTokens {
            radius: radius.full,
            padding_x: 6.0,
            padding_y: 2.0,
            gap: 4.0,
            fill: p.control_track,
            accent_fill: accent.alpha(0.14),
            accent_border: accent.alpha(0.32),
            border_width: 1.0,
        },
        panel: PanelTokens {
            style: PanelStyle::Flat,
            header_height: 36.0,
            header_padding_x: 8.0,
            header_gap: 4.0,
            padding: 12.0,
            gap: 12.0,
            section_gap: 16.0,
            empty_padding: 16.0,
            toolbar_padding_x: 14.0,
            toolbar_padding_y: 8.0,
            toolbar_gap: 8.0,
            window_padding: 16.0,
            window_gap: 12.0,
            capture_gap: 10.0,
        },
        popover: PopoverTokens {
            min_width: 200.0,
            max_width: 320.0,
            border_width: 1.0,
            palette: boxed(p.card, p.card_border, radius.xxl, 10.0, 10.0, 0.0),
            palette_width: 560.0,
            list_padding: 6.0,
            margin_x: 24.0,
            menu: boxed(p.card, p.card_border, radius.xl, 6.0, 6.0, 0.0),
            menu_row_radius: radius.md,
            menu_row_padding_x: 8.0,
            menu_row_gap: 10.0,
            tip: boxed(p.card, p.card_border, radius.md, 10.0, 6.0, 0.0),
            palette_max_height: 440.0,
            palette_list_max_height: 340.0,
            palette_list_room: 80.0,
            slash_width: 280.0,
            menu_row_height: 30.0,
            slash_line: 22.0,
            slash_margin: 8.0,
            slash_gap: 4.0,
        },
        dialog: DialogTokens {
            surface: boxed(p.card, p.card_border, radius.xxl, 20.0, 20.0, 14.0),
            width: 420.0,
            confirm_width: 400.0,
            sheet_width: 640.0,
            form_gap: 12.0,
            form_width: 460.0,
            clip_width: 480.0,
            fields_gap: 16.0,
            label_gap: 6.0,
            location: boxed(p.bg, p.separator, 7.0, 10.0, 7.0, 8.0),
            icon: 16.0,
            header_gap: 8.0,
            title_gap: 2.0,
            sheet_header_padding_x: 18.0,
            sheet_header_padding_y: 14.0,
            sheet_header_gap: 10.0,
            sheet_list_padding: 14.0,
            sheet_list_gap: 10.0,
            actions_gap: 8.0,
            margin: 24.0,
            short_margin: 8.0,
            short_window: 420.0,
            fit_margin: 48.0,
            min_height: 120.0,
            list_min_height: 48.0,
            body_padding: 20.0,
            sheet_max_height: 520.0,
            sheet_list_max_height: 420.0,
            sheet_header_room: 100.0,
            sheet_header_room_narrow: 140.0,
            narrow_window: 480.0,
        },
        toolbar: ToolbarTokens {
            top: bar(42.0, 10.0, 0.0, 8.0, p.chrome),
            header: bar(34.0, 14.0, 0.0, 10.0, p.editor),
            format: bar(34.0, 10.0, 0.0, 0.0, p.editor),
            table: bar(32.0, 10.0, 0.0, 2.0, p.chrome),
            window_header: bar(0.0, 12.0, 6.0, 8.0, p.chrome),
            separator_width: 1.0,
            separator_height: 16.0,
            separator_margin: 4.0,
            separator: p.separator,
            item_gap: 2.0,
            tools_gap: 4.0,
            header_icon: 13.0,
            header_icon_gap: 6.0,
        },
        statusbar: StatusbarTokens {
            bar: bar(26.0, 12.0, 0.0, 12.0, p.statusbar),
            group_gap: 10.0,
            chip: ChipTokens {
                radius: radius.sm,
                padding_x: 6.0,
                padding_y: 2.0,
                gap: 5.0,
                icon: 11.0,
                fill: p.control_track,
                accent_fill: accent.alpha(0.14),
                border: p.separator,
                soft_border: p.separator,
                border_width: 0.0,
                spacing: 10.0,
            },
            dot: 6.0,
            agent_fill: accent.alpha(0.14),
        },
        banner: BannerTokens {
            padding_x: 14.0,
            padding_y: 8.0,
            gap: 10.0,
            icon_gap: 8.0,
            icon: 14.0,
            slim_padding_y: 7.0,
            actions_gap: 6.0,
        },
        editor: EditorTokens {
            bg: p.editor,
            find_padding_x: 10.0,
            find_padding_y: 8.0,
            find_gap: 6.0,
            find_count_width: 58.0,
            find_input_width: 220.0,
            replace_indent: 30.0,
        },
        preview: PreviewTokens {
            bg: p.preview,
            padding_x: 32.0,
            padding_y: 28.0,
            gap: 12.0,
            prose_width: 740.0,
            h1_rule: p.separator,
            h1_rule_width: 8.0,
            h2_rule: p.separator.alpha(0.55),
            h2_rule_width: 5.0,
            diagram_min_scale: 0.42,
            properties: boxed(
                p.bg.alpha(0.75),
                p.separator.alpha(0.65),
                radius.lg,
                12.0,
                9.0,
                7.0,
            ),
            property: BoxStyle {
                border_width: 0.0,
                ..boxed(p.control_track, Rgba::TRANSPARENT, 5.0, 7.0, 2.0, 4.0)
            },
            tag: boxed(
                accent.alpha(0.14),
                accent.alpha(0.32),
                radius.full,
                7.0,
                2.0,
                0.0,
            ),
            chip_spacing: 6.0,
            plugin_block: boxed(p.bg, accent.alpha(0.35), radius.xl, 14.0, 14.0, 6.0),
            footnote_gap: 6.0,
            footnote_number_width: 24.0,
            footnote_padding_top: 14.0,
            footnote_spacing: 2.0,
            footnote_number_padding_top: 2.0,
            min_text_width: 160.0,
        },
        syntax: SyntaxTokens {
            keyword: None,
            string: None,
            number: None,
            comment: None,
            type_name: None,
            function: None,
            property: None,
            punctuation: None,
            heading: None,
            link: None,
        },
        terminal: TerminalTokens {
            fg: p.text,
            bg: p.editor,
            ansi: if dark {
                [
                    0x2a2c33, 0xf0636a, 0x5fcb8a, 0xe8c46a, 0x6ea8ff, 0xc792ea, 0x4fc4d6, 0xc9ccd4,
                    0x6b6f7a, 0xff7b82, 0x7ee0a4, 0xf5d68a, 0x8cbcff, 0xd9a8f5, 0x72d8e8, 0xf2f3f5,
                ]
                .map(Rgba::hex)
            } else {
                [
                    0x24262c, 0xc4323c, 0x1f8a4c, 0x946c00, 0x2559c4, 0x8f3fb5, 0x0d7f94, 0x8a8f99,
                    0x5c606b, 0xdb3d47, 0x24a05a, 0xb08300, 0x3a6fe0, 0xa851cf, 0x1593ab, 0xb4b8c0,
                ]
                .map(Rgba::hex)
            },
            selection: accent.alpha(if dark { 0.38 } else { 0.24 }),
            caret: accent.alpha(0.75),
            dim_mix: 0.4,
            font_size: 13.0,
            line_height: 17.0,
            padding: 8.0,
            header: bar(32.0, 6.0, 0.0, 4.0, p.chrome),
        },
        graph: GraphTokens {
            note: accent,
            source: states.success.icon,
            missing: if dark {
                srgba(0xb4, 0x9b, 0xff, 0x99)
            } else {
                srgba(0x6d, 0x4a, 0xc7, 0x99)
            },
            site: states.warning.icon,
            tag: p.text_secondary,
            edge: p.card_border,
            bg: p.sidebar,
            tag_edge_fade: 0.55,
            focus_edge_fade: 0.8,
            dim_edge_fade: 0.3,
            dim_node_fade: 0.25,
            center_ring_fade: 0.35,
            missing_fade: 0.8,
            edge_width: 1.0,
            focus_edge_width: 1.6,
            label_fade: 0.85,
            dim_label_fade: 0.5,
            label_padding_x: 3.0,
            label_radius: 3.0,
            toolbar_padding_x: 8.0,
            toolbar_padding_y: 6.0,
            toolbar_gap: 4.0,
            vault_toolbar_padding_x: 10.0,
            vault_toolbar_padding_y: 8.0,
            footer_height: 58.0,
        },
        diagram: DiagramTokens {
            hover: accent,
            template_bar: bar(34.0, 10.0, 0.0, 0.0, p.editor),
            item_bar: bar(36.0, 10.0, 0.0, 0.0, p.editor),
            padding: 20.0,
            fit_margin: 4.0,
            message_padding: 24.0,
        },
        callout: CalloutTokens {
            colors: CalloutColors {
                note: accent,
                tip: states.success.fg,
                important: p.purple,
                warning: states.warning.fg,
                danger: states.danger.fg,
                quote: p.text_secondary,
            },
            radius: radius.lg,
            padding_x: 14.0,
            padding_y: 10.0,
            gap: 6.0,
            header_gap: 8.0,
            icon: 15.0,
            chevron: 14.0,
            fill_alpha: 0.09,
            border_alpha: 0.32,
            chevron_alpha: 0.8,
        },
        drawing: DrawingTokens {
            page: Rgba::srgb_u8(0xff, 0xff, 0xff),
            fill_alpha: 0.25,
            tool_on: p.text.alpha(0.12),
            tool_radius: radius.md,
            swatch: 18.0,
            swatch_border: 1.0,
            swatch_chosen_border: 2.0,
            cell: 26.0,
            width_cell: 28.0,
            sample_length: 16.0,
            sample_max: 7.0,
            sample_radius: radius.sm,
            separator_height: 18.0,
            separator_margin: 6.0,
            bar: bar(0.0, 12.0, 8.0, 4.0, p.sidebar),
            canvas_min_height: 120.0,
            footer_padding_y: 5.0,
        },
        plugin_ui: PluginUiTokens {
            card: boxed(p.bg, p.separator.alpha(0.75), 9.0, 12.0, 12.0, 8.0),
            card_accent_fill: accent.alpha(0.10),
            card_accent_border: accent.alpha(0.42),
            badge_padding_x: 7.0,
            badge_padding_y: 2.0,
            badge_radius: radius.full,
            badge_accent_fill: accent.alpha(0.16),
            badge_accent_border: accent.alpha(0.38),
            row_gap: 8.0,
            progress_gap: 4.0,
            progress_height: 6.0,
            progress_radius: 3.0,
            divider: p.separator.alpha(0.65),
            list_item: boxed(p.bg, p.separator.alpha(0.55), 7.0, 10.0, 7.0, 2.0),
            image_radius: radius.md,
            gap: 8.0,
        },
        controls: ControlTokens {
            focus_ring: None,
            switches: [
                switch(36.0, 16.0, 21.0, 14.0, 1.0),
                switch(44.0, 20.0, 26.0, 16.0, 2.0),
                switch(54.0, 24.0, 32.0, 20.0, 2.0),
                switch(64.0, 28.0, 38.0, 24.0, 2.0),
                switch(80.0, 36.0, 48.0, 30.0, 3.0),
            ],
            checkbox_gap: 12.0,
            checkbox_text_gap: 0.0,
            checkbox_label_line: 24.0,
            checkbox_description_line: 15.6,
            segmented_height: 28.0,
            segmented_padding_x: 12.0,
            segmented_radius: radius.md,
            segmented_inset: 0.0,
            segmented_gap: 0.0,
            menu_padding: 2.0,
            menu_standard_padding: 4.0,
            menu_separator: 2.0,
            menu_standard_separator: 4.0,
            menu_border_width: 0.0,
            menu_standard_border_width: 1.0,
            popup_row_height: 28.0,
            popup_row_radius: radius.sm,
            dialog_radius: radius.md,
            dialog_padding: 16.0,
            keybind_height: 14.0,
            keybind_padding_x: 4.0,
            keybind_radius: radius.xs,
            keybind_border_width: 0.0,
            keybind_line: 11.0,
            text_area_padding: 8.0,
            text_area_line: 17.5,
            text_area_min_height: 80.0,
            progress_height: 8.0,
            progress_border_width: 1.0,
            progress_track_radius: 999.0,
            progress_fill_radius: 999.0,
            divider: 1.0,
        },
        agent: AgentTokens {
            note: BoxStyle {
                border_width: 0.0,
                ..boxed(p.bg, Rgba::TRANSPARENT, radius.md, 10.0, 7.0, 0.0)
            },
            folder_row: boxed(p.bg, p.separator.alpha(0.6), radius.md, 10.0, 3.0, 8.0),
            folder_row_padding_right: 4.0,
            suggestion: BoxStyle {
                border_width: 0.0,
                ..boxed(
                    p.control_track,
                    Rgba::TRANSPARENT,
                    radius.full,
                    8.0,
                    3.0,
                    4.0,
                )
            },
            status_dot: 7.0,
            status_dot_radius: radius.sm,
            status_gap: 7.0,
            thought_rule: 2.0,
            choices_gap: 3.0,
            choice: boxed(p.bg, p.separator.alpha(0.6), radius.lg, 10.0, 8.0, 8.0),
            card: boxed(p.bg, accent.alpha(0.6), radius.lg, 10.0, 10.0, 6.0),
            card_border_alpha: 0.6,
            bubble: BoxStyle {
                border_width: 0.0,
                ..boxed(
                    p.control_track,
                    Rgba::TRANSPARENT,
                    radius.xl,
                    10.0,
                    10.0,
                    4.0,
                )
            },
            kind_tag_padding_x: 5.0,
            kind_tag_radius: radius.sm,
            raw: BoxStyle {
                border_width: 0.0,
                ..boxed(p.control_track, Rgba::TRANSPARENT, radius.md, 8.0, 8.0, 0.0)
            },
            raw_max_height: 220.0,
            diff: boxed(p.sidebar, p.separator, radius.md, 0.0, 4.0, 0.0),
            body_padding: 14.0,
            body_gap: 12.0,
            transcript_padding: 12.0,
            transcript_gap: 10.0,
            composer_padding: 10.0,
            changes_max_height: 170.0,
        },
        welcome: WelcomeTokens {
            card: boxed(p.card, p.separator, 14.0, 32.0, 32.0, 20.0),
            width: 520.0,
            header_gap: 12.0,
            logo: 40.0,
            logo_radius: radius.xl,
            logo_fill: accent.alpha(0.16),
            logo_border: accent.alpha(0.35),
            logo_icon: 20.0,
            title_gap: 2.0,
            recent_gap: 6.0,
            recent_row: boxed(p.bg, p.separator.alpha(0.6), radius.lg, 12.0, 9.0, 10.0),
            recent_icon: 15.0,
            actions_gap: 10.0,
            action_icon: 15.0,
            padding: 24.0,
        },
        links: LinkTokens {
            list_gap: 6.0,
            backlink: boxed(p.bg, p.separator.alpha(0.6), radius.lg, 10.0, 8.0, 4.0),
            title_gap: 6.0,
            outgoing: boxed(p.bg, p.separator.alpha(0.5), 7.0, 10.0, 7.0, 8.0),
        },
        review: ReviewTokens {
            notice_padding_x: 10.0,
            notice_padding_y: 7.0,
            notice_gap: 6.0,
            notice_radius: radius.sm,
            entry_padding_x: 6.0,
            entry_padding_y: 4.0,
            entry_gap: 2.0,
            entry_radius: radius.sm,
            selected_marker: 2.0,
            answered_top: 60.0,
            reason_mix: 0.35,
            diff_tint_mix: 0.35,
            list_width: 250.0,
            line_number_width: 34.0,
            narrow_width: 700.0,
            narrow_list_height: 150.0,
            activity_time_width: 42.0,
            activity_source_width: 172.0,
            activity_row_gap: 8.0,
            hunk_first_top: 8.0,
            hunk_top: 12.0,
        },
        file_view: FileViewTokens {
            table_stripe: p.bg.alpha(0.4),
            page_max_width: 820.0,
            page_radius: radius.xs,
            details: boxed(p.bg, p.separator, radius.xl, 20.0, 20.0, 8.0),
            details_width: 420.0,
            details_icon: 28.0,
        },
        sidebar: SidebarTokens {
            header_padding_x: 10.0,
            header_padding_top: 8.0,
            header_padding_bottom: 4.0,
            header_gap: 6.0,
            switcher: BoxStyle {
                border_width: 0.0,
                ..boxed(p.control_track, Rgba::TRANSPARENT, radius.md, 6.0, 4.0, 4.0)
            },
            switcher_icon: 12.0,
            inset: 10.0,
            inset_bottom: 6.0,
            body_padding: 8.0,
            body_gap: 8.0,
            result_spacing: 10.0,
            result_gap: 4.0,
            result_title_gap: 6.0,
            result_icon: 13.0,
            hit: BoxStyle {
                border_width: 0.0,
                ..boxed(p.bg, Rgba::TRANSPARENT, radius.md, 8.0, 5.0, 8.0)
            },
            hit_line_width: 22.0,
            plugin_padding: 10.0,
            plugin_gap: 10.0,
        },
        palette: p,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Density, IconSize, R, Source, Space};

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
}
