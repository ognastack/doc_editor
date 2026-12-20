use doc_storage::config::ThemeMode;
use rune::{Color, LinkPaint, Span, oklch};
use rune_kit::{Kit, MarkdownStyle};

pub struct EditorTheme {
    pub kit: Kit,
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
    pub fn build(mode: ThemeMode) -> Self {
        let dark = mode.is_dark();
        let mut kit = Kit::neutral(dark).with_fill_fields(true);

        let accent = if dark {
            oklch(0.72, 0.16, 282.0)
        } else {
            oklch(0.52, 0.18, 282.0)
        };
        kit.c.text_accent = accent;
        kit.c.icon_accent = accent;
        kit.c.border_focus = accent;

        let (editor_bg, preview_bg, sidebar_bg, chrome_bg, status_bg) = if dark {
            (
                Color::srgb_u8(0x16, 0x17, 0x1c),
                Color::srgb_u8(0x18, 0x19, 0x1f),
                Color::srgb_u8(0x12, 0x13, 0x17),
                Color::srgb_u8(0x10, 0x11, 0x15),
                Color::srgb_u8(0x10, 0x11, 0x15),
            )
        } else {
            (
                Color::srgb_u8(0xfc, 0xfc, 0xfd),
                Color::srgb_u8(0xff, 0xff, 0xff),
                Color::srgb_u8(0xf4, 0xf5, 0xf7),
                Color::srgb_u8(0xee, 0xf0, 0xf4),
                Color::srgb_u8(0xf2, 0xf3, 0xf6),
            )
        };

        let wikilink_resolved = accent;
        let wikilink_missing = if dark {
            Color::srgba_u8(0xb4, 0x9b, 0xff, 0x99)
        } else {
            Color::srgba_u8(0x6d, 0x4a, 0xc7, 0x99)
        };

        let find_match_bg = if dark {
            Color::srgba_u8(0xf5, 0xb8, 0x2e, 0x45)
        } else {
            Color::srgba_u8(0xff, 0xd8, 0x4d, 0x77)
        };
        let find_current_bg = if dark {
            Color::srgba_u8(0xf5, 0x9e, 0x0b, 0x88)
        } else {
            Color::srgba_u8(0xf5, 0x9e, 0x0b, 0xaa)
        };
        let find_current_ring = if dark {
            Color::srgb_u8(0xfb, 0xbf, 0x24)
        } else {
            Color::srgb_u8(0xd9, 0x77, 0x06)
        };

        Self {
            kit,
            accent,
            wikilink_resolved,
            wikilink_missing,
            find_match_bg,
            find_current_bg,
            find_current_ring,
            editor_bg,
            preview_bg,
            sidebar_bg,
            chrome_bg,
            status_bg,
        }
    }

    pub fn markdown_style(&self, scale: f32, col_width: Option<f32>) -> MarkdownStyle {
        let k = &self.kit;
        let mut s = MarkdownStyle::from_kit(k)
            .prose_width(740.0)
            .prose_center(true)
            .link(self.accent)
            .link_hover(self.accent)
            .heading_rule(1, k.c.border_muted, 8.0)
            .heading_rule(2, k.c.border_muted.alpha(0.55), 5.0)
            .shortcut_keycaps(true)
            .math_scale(scale)
            .diagram_min_scale(0.42)
            .diagram_hover(self.accent, true);
        if let Some(w) = col_width {
            s = s.text_width(w).diagram_max_width(w);
        }
        s
    }

    pub fn wikilink_link_style_fn(&self) -> impl Fn(&str) -> Option<(Span, LinkPaint)> + 'static {
        let accent = self.accent;
        let wikilink_resolved = self.wikilink_resolved;
        let wikilink_missing = self.wikilink_missing;
        move |url: &str| {
            if url.starts_with("vault://note/") {
                let mut rest = Span::new(0, 0).color(wikilink_resolved);
                rest.bg = Some(accent.alpha(0.11));
                rest.bg_pad = 3.0;
                let hover = LinkPaint::new()
                    .color(wikilink_resolved)
                    .bg(accent.alpha(0.20))
                    .underline(wikilink_resolved);
                Some((rest, hover))
            } else if url.starts_with("vault://missing/") {
                let mut rest = Span::new(0, 0).color(wikilink_missing);
                rest.bg = Some(accent.alpha(0.05));
                rest.bg_pad = 3.0;
                let hover = LinkPaint::new()
                    .color(wikilink_resolved)
                    .bg(accent.alpha(0.14))
                    .underline(wikilink_missing);
                Some((rest, hover))
            } else {
                None
            }
        }
    }
}
