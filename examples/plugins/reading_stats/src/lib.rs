use doc_plugin_sdk::{
    BadgeTone, BlockRenderOutput, HostRequest, HostResponse, NoteSnapshot, PluginEffect,
    PluginRequest, PluginResponse, TextTone, ThemeTokens, UiNode, call_host, export_plugin,
    theme_tokens,
};

struct NoteMetrics {
    words: usize,
    chars: usize,
    lines: usize,
    headings: usize,
    tasks_done: usize,
    tasks_total: usize,
    reading_minutes: usize,
}

fn compute_metrics(content: &str) -> NoteMetrics {
    let words = content.split_whitespace().count();
    let chars = content.chars().count();
    let lines = content.lines().count().max(1);
    let mut headings = 0usize;
    let mut tasks_done = 0usize;
    let mut tasks_total = 0usize;

    for line in content.lines() {
        let t = line.trim_start();
        if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
            headings += 1;
        }
        if t.starts_with("- [x] ")
            || t.starts_with("- [X] ")
            || t.starts_with("* [x] ")
            || t.starts_with("* [X] ")
        {
            tasks_done += 1;
            tasks_total += 1;
        } else if t.starts_with("- [ ] ") || t.starts_with("* [ ] ") {
            tasks_total += 1;
        }
    }

    let reading_minutes = ((words + 199) / 200).max(usize::from(words > 0));
    NoteMetrics {
        words,
        chars,
        lines,
        headings,
        tasks_done,
        tasks_total,
        reading_minutes,
    }
}

fn handle(req: PluginRequest) -> PluginResponse {
    match req {
        PluginRequest::Init { .. } | PluginRequest::OnEvent { .. } => PluginResponse::Ok,

        PluginRequest::ExecuteCommand {
            command_id,
            active_note,
        } => {
            if command_id == "reading-stats.insert-summary" {
                return build_insert_summary_response(active_note.as_ref());
            }
            if command_id == "reading-stats.open-window" {
                return open_window_response();
            }
            PluginResponse::Error {
                message: format!("unknown command: {command_id}"),
            }
        }

        PluginRequest::RenderBlock {
            lang,
            info,
            body,
            active_note,
            ..
        } => match lang.as_str() {
            "callout" => render_callout_block(&info, &body),
            "doc-stats" => render_doc_stats_block(active_note.as_ref()),
            "sparkline" => render_sparkline_svg_block(&info, &body),
            _ => PluginResponse::Error {
                message: format!("unsupported block language: {lang}"),
            },
        },

        PluginRequest::RenderSlot {
            slot_id,
            active_note,
            vault_note_count,
        } => match slot_id.as_str() {
            "stats-inspector" => render_inspector_slot(active_note.as_ref(), vault_note_count),
            "reading-pill" => render_status_pill(active_note.as_ref()),
            "stats-window" => render_window_slot(active_note.as_ref(), vault_note_count),
            _ => PluginResponse::SlotContent { node: None },
        },

        PluginRequest::UiAction {
            action_id,
            active_note,
            ..
        } => match action_id.as_str() {
            "insert_summary" => build_insert_summary_response(active_note.as_ref()),
            "open_window" => open_window_response(),
            _ => PluginResponse::Ok,
        },

        PluginRequest::TransformMarkdown { content, .. } => {
            PluginResponse::TransformedMarkdown { content }
        }
    }
}

fn build_insert_summary_response(note: Option<&NoteSnapshot>) -> PluginResponse {
    let Some(note) = note else {
        return PluginResponse::CommandResult {
            message: Some("Open a note first".into()),
            effects: Vec::new(),
        };
    };
    let m = compute_metrics(&note.content);
    // Demonstrate live capability-checked HostRequest callback from inside Wasm
    let vault_count = match call_host(&HostRequest::ListNotes) {
        HostResponse::Notes { paths } => Some(paths.len()),
        _ => None,
    };
    let vault_suffix = vault_count
        .map(|n| format!(" · Vault: {n} notes"))
        .unwrap_or_default();
    let snippet = format!(
        "\n> **Reading Summary:** ~{} min read · {} words · {} headings{vault_suffix}\n",
        m.reading_minutes, m.words, m.headings
    );
    PluginResponse::CommandResult {
        message: Some("Inserted reading time summary".into()),
        effects: vec![PluginEffect::InsertText { text: snippet }],
    }
}

/// Ask the editor to open (or focus) this plugin's `stats-window` slot in its own window.
fn open_window_response() -> PluginResponse {
    PluginResponse::CommandResult {
        message: None,
        effects: vec![PluginEffect::OpenWindow {
            slot_id: "stats-window".into(),
        }],
    }
}

/// The `stats-window` slot: the active note's numbers, laid out for a window of its own.
/// It follows whichever note is active in the main window.
fn render_window_slot(note: Option<&NoteSnapshot>, vault_note_count: usize) -> PluginResponse {
    let vault_card = UiNode::Card {
        title: Some("Vault".into()),
        accent: Some(BadgeTone::Neutral),
        children: vec![UiNode::kv("Notes", vault_note_count.to_string())],
    };
    let Some(note) = note else {
        return PluginResponse::SlotContent {
            node: Some(UiNode::Col {
                gap: Some(12.0),
                children: vec![
                    UiNode::text("Open a note to see its reading stats.", TextTone::Muted),
                    vault_card,
                ],
            }),
        };
    };
    let m = compute_metrics(&note.content);
    let mut note_children = vec![
        UiNode::row(vec![
            UiNode::badge(
                format!("~{} min read", m.reading_minutes),
                BadgeTone::Accent,
            ),
            UiNode::badge(format!("{} words", m.words), BadgeTone::Neutral),
        ]),
        UiNode::Divider,
        UiNode::kv("Characters", m.chars.to_string()),
        UiNode::kv("Lines", m.lines.to_string()),
        UiNode::kv("Headings", m.headings.to_string()),
        UiNode::kv("Backlinks", note.backlink_count.to_string()),
        UiNode::kv("Outgoing links", note.outgoing_link_count.to_string()),
    ];
    if m.tasks_total > 0 {
        note_children.push(UiNode::Progress {
            value: m.tasks_done as f32 / m.tasks_total as f32,
            label: Some(format!("Checklist ({}/{})", m.tasks_done, m.tasks_total)),
        });
    }
    PluginResponse::SlotContent {
        node: Some(UiNode::Col {
            gap: Some(12.0),
            children: vec![
                UiNode::Card {
                    title: Some(note.title.clone()),
                    accent: Some(BadgeTone::Accent),
                    children: note_children,
                },
                vault_card,
                UiNode::Button {
                    label: "Insert Reading Summary".into(),
                    action_id: "insert_summary".into(),
                    payload: None,
                    primary: Some(true),
                },
            ],
        }),
    }
}

fn render_callout_block(info: &str, body: &str) -> PluginResponse {
    let mut tone_name = info
        .split_whitespace()
        .nth(1)
        .unwrap_or("info")
        .to_ascii_lowercase();
    let mut title = String::new();
    let mut content_lines = Vec::new();

    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("type:") {
            tone_name = rest.trim().to_ascii_lowercase();
        } else if let Some(rest) = trimmed.strip_prefix("title:") {
            title = rest.trim().to_string();
        } else {
            content_lines.push(line);
        }
    }

    let (accent, default_title) = match tone_name.as_str() {
        "tip" | "success" => (BadgeTone::Success, "Tip"),
        "warn" | "warning" => (BadgeTone::Warning, "Warning"),
        "danger" | "error" | "caution" => (BadgeTone::Danger, "Caution"),
        _ => (BadgeTone::Accent, "Note"),
    };

    if title.is_empty() {
        title = default_title.to_string();
    }
    let body_text = content_lines.join("\n").trim().to_string();

    PluginResponse::BlockOutput {
        output: BlockRenderOutput::Ui {
            node: UiNode::Card {
                title: Some(title),
                accent: Some(accent),
                children: vec![UiNode::text(body_text, TextTone::Body)],
            },
        },
    }
}

fn render_doc_stats_block(note: Option<&NoteSnapshot>) -> PluginResponse {
    let Some(note) = note else {
        return PluginResponse::BlockOutput {
            output: BlockRenderOutput::Ui {
                node: UiNode::text("No active note.", TextTone::Muted),
            },
        };
    };
    let m = compute_metrics(&note.content);
    let mut children = vec![
        UiNode::row(vec![
            UiNode::badge(
                format!("~{} min read", m.reading_minutes),
                BadgeTone::Accent,
            ),
            UiNode::badge(format!("{} words", m.words), BadgeTone::Neutral),
            UiNode::badge(format!("{} headings", m.headings), BadgeTone::Neutral),
        ]),
        UiNode::kv("Lines", m.lines.to_string()),
        UiNode::kv("Backlinks", note.backlink_count.to_string()),
        UiNode::kv("Tags", note.tags.len().to_string()),
    ];
    if !note.tags.is_empty() {
        let preview_tags: Vec<String> = note.tags.iter().take(5).map(|t| format!("#{t}")).collect();
        children.push(UiNode::kv("Active tags", preview_tags.join("  ")));
    }
    if m.tasks_total > 0 {
        children.push(UiNode::Progress {
            value: m.tasks_done as f32 / m.tasks_total as f32,
            label: Some(format!("Tasks ({}/{})", m.tasks_done, m.tasks_total)),
        });
    }

    PluginResponse::BlockOutput {
        output: BlockRenderOutput::Ui {
            node: UiNode::Card {
                title: Some(format!("Live Metrics · {}", note.title)),
                accent: Some(BadgeTone::Accent),
                children,
            },
        },
    }
}

fn render_inspector_slot(note: Option<&NoteSnapshot>, vault_note_count: usize) -> PluginResponse {
    let Some(note) = note else {
        return PluginResponse::SlotContent {
            node: Some(UiNode::text(
                "Open a note to see reading stats.",
                TextTone::Muted,
            )),
        };
    };
    let m = compute_metrics(&note.content);

    let mut summary_children = vec![
        UiNode::row(vec![
            UiNode::badge(
                format!("~{} min read", m.reading_minutes),
                BadgeTone::Accent,
            ),
            UiNode::badge(
                if note.dirty { "Unsaved" } else { "Synced" },
                if note.dirty {
                    BadgeTone::Warning
                } else {
                    BadgeTone::Success
                },
            ),
        ]),
        UiNode::Divider,
        UiNode::kv("Words", m.words.to_string()),
        UiNode::kv("Characters", m.chars.to_string()),
        UiNode::kv("Lines", m.lines.to_string()),
        UiNode::kv("Headings", m.headings.to_string()),
        UiNode::kv("Backlinks", note.backlink_count.to_string()),
        UiNode::kv("Outgoing links", note.outgoing_link_count.to_string()),
        UiNode::kv("Tags", note.tags.len().to_string()),
        UiNode::kv("Frontmatter keys", note.frontmatter.len().to_string()),
        UiNode::kv("Vault notes", vault_note_count.to_string()),
    ];

    if m.tasks_total > 0 {
        summary_children.push(UiNode::Divider);
        summary_children.push(UiNode::Progress {
            value: m.tasks_done as f32 / m.tasks_total as f32,
            label: Some(format!("Checklist ({}/{})", m.tasks_done, m.tasks_total)),
        });
    }

    let root = UiNode::Col {
        gap: Some(12.0),
        children: vec![
            UiNode::Card {
                title: Some(note.title.clone()),
                accent: Some(BadgeTone::Neutral),
                children: summary_children,
            },
            UiNode::Button {
                label: "Insert Reading Summary".into(),
                action_id: "insert_summary".into(),
                payload: None,
                primary: Some(true),
            },
            UiNode::Button {
                label: "Open in Window".into(),
                action_id: "open_window".into(),
                payload: None,
                primary: Some(false),
            },
            UiNode::text(
                "Powered by reading-stats.wasm (wasmi sandbox)",
                TextTone::Muted,
            ),
        ],
    };

    PluginResponse::SlotContent { node: Some(root) }
}

fn render_status_pill(note: Option<&NoteSnapshot>) -> PluginResponse {
    let Some(note) = note else {
        return PluginResponse::SlotContent { node: None };
    };
    let m = compute_metrics(&note.content);
    PluginResponse::SlotContent {
        node: Some(UiNode::badge(
            format!("~{} min read", m.reading_minutes),
            BadgeTone::Accent,
        )),
    }
}

/// The sparkline's colours: the app's theme when the host gives it (`get_theme_tokens`), else
/// a fixed dark violet set.
struct SparkColors {
    line: String,
    bar: String,
    dot: String,
    card: String,
    grid: String,
    axis: String,
    radius: f32,
}

impl SparkColors {
    fn from_theme() -> Self {
        match theme_tokens() {
            Some(t) => Self::from_tokens(&t),
            None => Self::fallback(),
        }
    }

    fn from_tokens(t: &ThemeTokens) -> Self {
        let c = &t.colors;
        SparkColors {
            line: c.accent.clone(),
            bar: c.accent_solid.clone(),
            dot: c.raised.clone(),
            card: c.raised.clone(),
            grid: c.border_muted.clone(),
            axis: c.border.clone(),
            radius: t.radius.get("lg").copied().unwrap_or(10.0).min(24.0),
        }
    }

    fn fallback() -> Self {
        SparkColors {
            line: "#a78bfa".into(),
            bar: "#7c5cff".into(),
            dot: "#c4b5fd".into(),
            card: "#18181f".into(),
            grid: "#2e2e3d".into(),
            axis: "#3b3b4f".into(),
            radius: 10.0,
        }
    }
}

/// Only `#rgb`, `#rrggbb` or `#rrggbbaa` goes into the SVG: a colour is text from outside.
fn svg_color(c: &str, fallback: &str) -> String {
    let hex = c.strip_prefix('#').unwrap_or("");
    if matches!(hex.len(), 3 | 6 | 8) && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        c.to_owned()
    } else {
        fallback.to_owned()
    }
}

fn render_sparkline_svg_block(info: &str, body: &str) -> PluginResponse {
    let fixed = SparkColors::fallback();
    let theme = SparkColors::from_theme();
    let line = svg_color(&theme.line, &fixed.line);
    let bar = svg_color(&theme.bar, &fixed.bar);
    let dot = svg_color(&theme.dot, &fixed.dot);
    let card = svg_color(&theme.card, &fixed.card);
    let grid = svg_color(&theme.grid, &fixed.grid);
    let axis = svg_color(&theme.axis, &fixed.axis);
    let card_rx = if theme.radius.is_finite() {
        theme.radius.max(0.0)
    } else {
        fixed.radius
    };

    let mut title = info
        .split_whitespace()
        .skip(1)
        .collect::<Vec<_>>()
        .join(" ");
    let mut values: Vec<f32> = Vec::new();

    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("title:") {
            title = rest.trim().to_string();
            continue;
        }
        for tok in trimmed.split(|c: char| c == ',' || c.is_whitespace()) {
            if let Ok(v) = tok.trim().parse::<f32>()
                && v.is_finite()
            {
                values.push(v);
            }
        }
    }

    if values.len() < 2 {
        values = vec![12.0, 28.0, 24.0, 46.0, 41.0, 68.0, 74.0, 92.0];
    }

    let w = 560.0_f32;
    let h = 132.0_f32;
    let pad_x = 24.0_f32;
    let pad_top = 18.0_f32;
    let pad_bottom = 20.0_f32;
    let plot_w = w - pad_x * 2.0;
    let plot_h = h - pad_top - pad_bottom;

    let min_v = values
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min)
        .min(0.0);
    let max_v = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    // In f64: the span of two large f32 values of opposite sign overflows f32 to infinity,
    // and infinity over infinity is NaN in the SVG.
    let span = (f64::from(max_v) - f64::from(min_v)).max(1.0);

    let step = plot_w / (values.len() - 1) as f32;
    let bar_w = (step * 0.42).clamp(6.0, 26.0);
    let base_y = pad_top + plot_h;

    let mut points = Vec::with_capacity(values.len());
    for (idx, &v) in values.iter().enumerate() {
        let x = pad_x + idx as f32 * step;
        let norm = ((f64::from(v) - f64::from(min_v)) / span).clamp(0.0, 1.0) as f32;
        let y = base_y - norm * plot_h;
        points.push((x, y));
    }

    let mut polyline_pts = String::new();
    let mut area_pts = format!("{pad_x:.1},{base_y:.1}");
    let mut bars_svg = String::new();
    let mut dots_svg = String::new();

    for &(x, y) in &points {
        if !polyline_pts.is_empty() {
            polyline_pts.push(' ');
        }
        polyline_pts.push_str(&format!("{x:.1},{y:.1}"));
        area_pts.push_str(&format!(" {x:.1},{y:.1}"));

        let bh = (base_y - y).max(2.0);
        bars_svg.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"3\" fill=\"{bar}\" fill-opacity=\"0.22\"/>",
            x - bar_w * 0.5,
            y,
            bar_w,
            bh
        ));
        dots_svg.push_str(&format!(
            "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"4.0\" fill=\"{dot}\" stroke=\"{bar}\" stroke-width=\"2\"/>"
        ));
    }
    if let Some(&(last_x, _)) = points.last() {
        area_pts.push_str(&format!(" {last_x:.1},{base_y:.1}"));
    }

    let mid_y = pad_top + plot_h * 0.5;
    let svg = format!(
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"560\" height=\"132\" viewBox=\"0 0 560 132\">",
            "<defs>",
            "<linearGradient id=\"sp-grad\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\">",
            "<stop offset=\"0%\" stop-color=\"{bar}\" stop-opacity=\"0.38\"/>",
            "<stop offset=\"100%\" stop-color=\"{bar}\" stop-opacity=\"0.02\"/>",
            "</linearGradient>",
            "</defs>",
            "<rect x=\"1\" y=\"1\" width=\"558\" height=\"130\" rx=\"{card_rx:.1}\" fill=\"{card}\" stroke=\"{grid}\" stroke-width=\"1\"/>",
            "<line x1=\"{pad_x:.1}\" y1=\"{pad_top:.1}\" x2=\"{rx:.1}\" y2=\"{pad_top:.1}\" stroke=\"{grid}\" stroke-dasharray=\"4 4\" stroke-width=\"1\"/>",
            "<line x1=\"{pad_x:.1}\" y1=\"{mid_y:.1}\" x2=\"{rx:.1}\" y2=\"{mid_y:.1}\" stroke=\"{grid}\" stroke-dasharray=\"4 4\" stroke-width=\"1\"/>",
            "<line x1=\"{pad_x:.1}\" y1=\"{base_y:.1}\" x2=\"{rx:.1}\" y2=\"{base_y:.1}\" stroke=\"{axis}\" stroke-width=\"1\"/>",
            "{bars_svg}",
            "<polygon points=\"{area_pts}\" fill=\"url(#sp-grad)\"/>",
            "<polyline points=\"{polyline_pts}\" fill=\"none\" stroke=\"{line}\" stroke-width=\"2.5\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
            "{dots_svg}",
            "</svg>"
        ),
        pad_x = pad_x,
        pad_top = pad_top,
        mid_y = mid_y,
        base_y = base_y,
        rx = w - pad_x,
        bars_svg = bars_svg,
        area_pts = area_pts,
        polyline_pts = polyline_pts,
        dots_svg = dots_svg,
        bar = bar,
        card = card,
        card_rx = card_rx,
        grid = grid,
        axis = axis,
        line = line,
    );

    let caption = if title.is_empty() {
        Some(format!(
            "Wasm SVG Sparkline · {} points (min {:.0}, max {:.0})",
            values.len(),
            min_v,
            max_v
        ))
    } else {
        Some(format!("{title} · min {:.0}, max {:.0}", min_v, max_v))
    };

    PluginResponse::BlockOutput {
        output: BlockRenderOutput::Svg { svg, caption },
    }
}

export_plugin!(handle);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparkline_of_huge_values_has_no_nan_coordinates() {
        for body in ["1e38, -1e38", "3e38, -3e38, 0", "3.4e38 -3.4e38"] {
            let svg = format!("{:?}", render_sparkline_svg_block("sparkline", body));
            assert!(
                !svg.contains("NaN") && !svg.contains("inf"),
                "{body}: {svg}"
            );
        }
    }
}
