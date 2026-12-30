use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use doc_plugin_api::{BadgeTone, BlockRenderOutput, TextTone, UiNode};
use doc_storage::content_hash;
use rune::{Color, El, ImageCache, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Markdown};

use crate::state::AppState;
use crate::state::images::{ImageSource, RetainedImages};
use crate::style::Styled;
use crate::theme::EditorTheme;

/// Render a plugin's declarative [`UiNode`] tree into native themed Rune elements.
pub fn render_ui_node(
    node: &UiNode,
    plugin_id: &str,
    slot_id: &str,
    key_prefix: &str,
    theme: &EditorTheme,
) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    match node {
        UiNode::Col { gap, children } => {
            let mut out = col()
                .key(format!("{key_prefix}-col"))
                .w_full()
                .gap(gap.unwrap_or(theme.t.plugin_ui.gap));
            for (i, ch) in children.iter().enumerate() {
                out = out.child(render_ui_node(
                    ch,
                    plugin_id,
                    slot_id,
                    &format!("{key_prefix}-{i}"),
                    theme,
                ));
            }
            out
        }
        UiNode::Row { gap, children } => {
            let mut out = row()
                .key(format!("{key_prefix}-row"))
                .gap(gap.unwrap_or(theme.t.plugin_ui.gap))
                .center_y();
            for (i, ch) in children.iter().enumerate() {
                out = out.child(render_ui_node(
                    ch,
                    plugin_id,
                    slot_id,
                    &format!("{key_prefix}-{i}"),
                    theme,
                ));
            }
            out
        }
        UiNode::Card {
            title,
            accent,
            children,
        } => {
            let (bg, border, title_color) = match accent.unwrap_or(BadgeTone::Neutral) {
                BadgeTone::Neutral => (t.plugin_ui.card.fill, t.plugin_ui.card.border, c.text_base),
                BadgeTone::Accent => (
                    t.plugin_ui.card_accent_fill,
                    t.plugin_ui.card_accent_border,
                    theme.accent,
                ),
                BadgeTone::Success => (c.success.bg, c.success.border, c.success.fg),
                BadgeTone::Warning => (c.warning.bg, c.warning.border, c.warning.fg),
                BadgeTone::Danger => (c.danger.bg, c.danger.border, c.danger.fg),
            };
            let mut card = col()
                .key(format!("{key_prefix}-card"))
                .w_full()
                .surface(&t.plugin_ui.card)
                .fill(bg)
                .border(t.plugin_ui.card.border_width, border);
            if let Some(title) = title {
                card = card.child(text(title.clone()).font(k.ty.ui_medium).color(title_color));
            }
            for (i, ch) in children.iter().enumerate() {
                card = card.child(render_ui_node(
                    ch,
                    plugin_id,
                    slot_id,
                    &format!("{key_prefix}-c{i}"),
                    theme,
                ));
            }
            card
        }
        UiNode::Text {
            text: content,
            tone,
        } => {
            let (font, color) = match tone.unwrap_or(TextTone::Body) {
                TextTone::Heading => (k.ty.body_medium, c.text_base),
                TextTone::Subheading => (k.ty.ui_medium, c.text_base),
                TextTone::Body => (k.ty.text_small, c.text_base),
                TextTone::Muted => (k.ty.small, c.text_muted),
                TextTone::Mono => (k.ty.mono, c.text_muted),
                TextTone::Accent => (k.ty.small_medium, theme.accent),
            };
            text(content.clone())
                .key(format!("{key_prefix}-txt"))
                .font(font)
                .color(color)
                .wrap()
        }
        UiNode::Badge { label, tone } => {
            let (bg, fg, border) = badge_colors(tone.unwrap_or(BadgeTone::Neutral), theme);
            row()
                .key(format!("{key_prefix}-badge"))
                .px(t.plugin_ui.badge_padding_x)
                .py(t.plugin_ui.badge_padding_y)
                .radius(t.plugin_ui.badge_radius)
                .fill(bg)
                .border(t.border_width, border)
                .center_y()
                .child(text(label.clone()).font(k.ty.small_medium).color(fg))
        }
        UiNode::KeyValue { label, value } => row()
            .key(format!("{key_prefix}-kv"))
            .w_full()
            .justify_between()
            .center_y()
            .gap(t.plugin_ui.row_gap)
            .child(
                text(label.clone())
                    .font(k.ty.small)
                    .color(c.text_muted)
                    .truncate(),
            )
            .child(
                text(value.clone())
                    .font(k.ty.small_medium)
                    .color(c.text_base),
            ),
        UiNode::Progress { value, label } => {
            let frac = value.clamp(0.0, 1.0);
            let pct = (frac * 100.0).round() as u32;
            let mut out = col()
                .key(format!("{key_prefix}-prog"))
                .w_full()
                .gap(t.plugin_ui.progress_gap);
            if let Some(lbl) = label {
                out = out.child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(text(lbl.clone()).font(k.ty.small).color(c.text_muted))
                        .child(
                            text(format!("{pct}%"))
                                .font(k.ty.small_medium)
                                .color(theme.accent),
                        ),
                );
            }
            let mut bar = row()
                .w_full()
                .h(t.plugin_ui.progress_height)
                .radius(t.plugin_ui.progress_radius)
                .fill(c.layer_02)
                .clip_rounded(t.plugin_ui.progress_radius);
            if frac > 0.0 {
                bar = bar.child(
                    rune::el()
                        .grow(frac)
                        .h_full()
                        .radius(t.plugin_ui.progress_radius)
                        .fill(theme.accent),
                );
            }
            if frac < 1.0 {
                bar = bar.child(rune::el().grow(1.0 - frac).h_full());
            }
            out.child(bar)
        }
        UiNode::Divider => rune::el()
            .key(format!("{key_prefix}-div"))
            .w_full()
            .h(t.border_width)
            .fill(t.plugin_ui.divider),
        UiNode::Markdown { content } => {
            let style = theme.markdown_style(2.0, None);
            Markdown::new(content.clone())
                .key(format!("{key_prefix}-md"))
                .style(style)
                // As in notes: raw HTML is shown as written, never dropped.
                .html_as_text(true)
                .selectable(true)
                .build(k)
        }
        UiNode::Button {
            label,
            action_id,
            payload,
            primary,
        } => {
            let pid = plugin_id.to_string();
            let sid = slot_id.to_string();
            let aid = action_id.clone();
            let pl = payload.clone();
            Button::new(label.as_str())
                .variant(if primary.unwrap_or(false) {
                    ButtonVariant::Contrast
                } else {
                    ButtonVariant::Neutral
                })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.dispatch_plugin_ui_action(&pid, &sid, &aid, pl.clone(), tx);
                })
                .build(k)
                .key(format!("{key_prefix}-btn"))
        }
        UiNode::ListItem {
            title,
            subtitle,
            action_id,
            payload,
        } => {
            let pid = plugin_id.to_string();
            let sid = slot_id.to_string();
            let aid = action_id.clone();
            let pl = payload.clone();
            let mut inner = col()
                .key(format!("{key_prefix}-li"))
                .w_full()
                .surface(&t.plugin_ui.list_item)
                .child(
                    text(title.clone())
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate(),
                );
            if let Some(sub) = subtitle {
                inner = inner.child(
                    text(sub.clone())
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .truncate(),
                );
            }
            k.interactive(inner.on_press(move |s: &mut AppState, tx: &mut Tx| {
                s.dispatch_plugin_ui_action(&pid, &sid, &aid, pl.clone(), tx);
            }))
        }
    }
}

/// Render a custom Markdown block payload inside the preview prose column.
pub fn render_block_output(
    output: &BlockRenderOutput,
    plugin_id: &str,
    block_id: &str,
    images: Option<&Arc<ImageCache>>,
    retained_images: &Rc<RefCell<RetainedImages>>,
    scale: f32,
    theme: &EditorTheme,
) -> El {
    let k = &theme.kit;
    let t = &theme.t;

    let body = match output {
        BlockRenderOutput::Ui { node } => render_ui_node(
            node,
            plugin_id,
            block_id,
            &format!("pblk-{block_id}"),
            theme,
        ),
        BlockRenderOutput::Markdown { content } => {
            let style = theme.markdown_style(2.0, None);
            Markdown::new(content.clone())
                .key(format!("pblk-md-{block_id}"))
                .style(style)
                // As in notes: raw HTML is shown as written, never dropped.
                .html_as_text(true)
                .selectable(true)
                .build(k)
        }
        BlockRenderOutput::Svg { svg, caption } => render_svg_block(
            svg,
            caption.as_deref(),
            block_id,
            images,
            retained_images,
            scale,
            theme,
        ),
    };

    col()
        .key(format!("pblk-wrap-{block_id}"))
        .w_full()
        .max_w(t.preview.prose_width)
        .self_center()
        .child(body)
}

fn render_svg_block(
    svg: &str,
    caption: Option<&str>,
    block_id: &str,
    images: Option<&Arc<ImageCache>>,
    retained_images: &Rc<RefCell<RetainedImages>>,
    scale: f32,
    theme: &EditorTheme,
) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let eff_scale = scale.max(1.0);
    let hash_hex: String = content_hash(svg)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let cache_key = format!("plugin-svg:{hash_hex}");

    let maybe_img = {
        let mut retained = retained_images.borrow_mut();
        if let Some(existing) = retained.get(&cache_key) {
            Some(existing)
        } else if let Some(cache) = images {
            let bytes: Arc<[u8]> = Arc::from(svg.as_bytes());
            let img = cache.load_mime(bytes, "image/svg+xml", 680.0, eff_scale);
            retained.insert(cache_key, img.clone(), ImageSource::Generated);
            Some(img)
        } else {
            None
        }
    };

    let mut box_el = col()
        .key(format!("pblk-svg-{block_id}"))
        .w_full()
        .surface(&t.plugin_ui.card);

    match maybe_img {
        Some(img) if img.is_ready() && img.error().is_none() => {
            let logical_w = img
                .intrinsic_size()
                .map(|[w, _]| w)
                .or_else(|| img.size().map(|[w, _]| w as f32 / eff_scale))
                .unwrap_or(520.0)
                .clamp(32.0, 712.0);

            box_el = box_el.child(
                rune::el()
                    .key(format!("pblk-svg-img-{block_id}"))
                    .role("image")
                    .label(caption.unwrap_or("Plugin SVG diagram"))
                    .w_full()
                    .max_w(logical_w)
                    .pixels(img.pixels())
                    .radius(t.plugin_ui.image_radius)
                    .self_center(),
            );
        }
        Some(img) if img.error().is_some() => {
            box_el = box_el.child(
                text(format!(
                    "Failed to render SVG diagram ({} bytes)",
                    svg.len()
                ))
                .font(k.ty.small)
                .color(c.danger.fg),
            );
        }
        _ => {
            box_el = box_el.child(
                text(format!("Rendering SVG diagram ({} bytes)…", svg.len()))
                    .font(k.ty.small)
                    .color(c.text_muted),
            );
        }
    }

    if let Some(cap) = caption {
        box_el = box_el.child(
            text(cap.to_string())
                .font(k.ty.small)
                .color(c.text_faint)
                .self_center(),
        );
    }

    box_el
}

fn badge_colors(tone: BadgeTone, theme: &EditorTheme) -> (Color, Color, Color) {
    let c = &theme.kit.c;
    match tone {
        BadgeTone::Neutral => (c.layer_02, c.text_muted, c.border_muted),
        BadgeTone::Accent => (
            theme.t.plugin_ui.badge_accent_fill,
            theme.accent,
            theme.t.plugin_ui.badge_accent_border,
        ),
        BadgeTone::Success => (c.success.bg, c.success.fg, c.success.border),
        BadgeTone::Warning => (c.warning.bg, c.warning.fg, c.warning.border),
        BadgeTone::Danger => (c.danger.bg, c.danger.fg, c.danger.border),
    }
}
