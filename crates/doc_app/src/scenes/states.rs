//! States no other scene draws, so the render parity test covers them: the agent's
//! thinking, a terminal whose program exited, every terminal colour with a selection, each
//! plugin UI tone, and the drawing tools when chosen.

use super::*;
use doc_plugin_api::{BadgeTone, PluginSlotContribution, SlotLocation, TextTone, UiNode};

/// The agent panel with the agent's thinking between messages.
pub fn scene_agent_thought(s: &mut AppState) {
    use doc_agent::acp;
    super::agent::agent_scene_base(s);
    s.agent.agent_name = Some("Gemini CLI".into());
    let tr = &mut s.agent.transcript;
    tr.push_user("Tidy the headings in this note", vec!["Welcome.md".into()]);
    tr.apply_update(acp::SessionUpdate::AgentThoughtChunk(
        acp::ContentChunk::new(acp::ContentBlock::Text(acp::TextContent::new(
            "The note mixes title case and sentence case. I'll use sentence case throughout \
             and keep the first heading as the title.",
        ))),
    ));
    tr.apply_update(acp::SessionUpdate::AgentMessageChunk(
        acp::ContentChunk::new(acp::ContentBlock::Text(acp::TextContent::new(
            "Done: four headings changed.",
        ))),
    ));
}

/// A terminal whose program printed a line and exited with code 2.
pub fn scene_terminal_exited(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    let spawned = doc_terminal::TerminalSession::spawn(doc_terminal::SpawnSpec {
        program: Some((
            "sh".into(),
            vec!["-c".into(), "printf 'build failed\\n'; exit 2".into()],
        )),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        cols: 100,
        rows: 11,
        cell_px: (8, 17),
        wake: None,
    });
    if let Ok(session) = spawned {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while session.exit_code().is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        s.terminal.push(session);
    }
    s.terminal.open = true;
    s.terminal.focused = true;
}

/// Every colour a terminal draws: the 16 named colours as text and as backgrounds, bold
/// and dim text, the 256-colour cube and grey ramp, a colour given as RGB, and a selection.
fn terminal_colours(s: &mut AppState, theme: ThemeMode) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = theme.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    let mut out = String::new();
    for i in 0..8 {
        out.push_str(&format!("\x1b[3{i}m fg{i} \x1b[9{i}m br{i} \x1b[0m"));
    }
    out.push_str("\r\n");
    for i in 0..8 {
        out.push_str(&format!("\x1b[4{i}m bg{i} \x1b[10{i}m bb{i} \x1b[0m"));
    }
    out.push_str("\r\n\x1b[1mbold\x1b[0m \x1b[2mdim\x1b[0m \x1b[7minverse\x1b[0m \x1b[38;2;200;120;40mrgb\x1b[0m\r\n");
    for i in 16..232 {
        out.push_str(&format!("\x1b[48;5;{i}m \x1b[0m"));
        if (i - 16) % 72 == 71 {
            out.push_str("\r\n");
        }
    }
    for i in 232..256 {
        out.push_str(&format!("\x1b[48;5;{i}m  \x1b[0m"));
    }
    out.push_str("\r\nselected text here\r\n");
    let session = doc_terminal::TerminalSession::replay(out.as_bytes(), 100, 11, None);
    session.start_selection(0, 7, false, false);
    session.extend_selection(12, 7);
    s.terminal.push(session);
    s.terminal.open = true;
    s.terminal.focused = true;
}

pub fn scene_terminal_colours(s: &mut AppState) {
    terminal_colours(s, ThemeMode::Dark);
}

pub fn scene_terminal_colours_light(s: &mut AppState) {
    terminal_colours(s, ThemeMode::Light);
}

/// A plugin's inspector tab using every part of the plugin UI: cards and badges in each
/// tone, text tones, a progress bar, dividers, rows and list items.
pub fn scene_plugin_ui_tones(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.backlinks_open = true;
    s.layout.backlinks_ratio = 0.6;
    s.open_note(Path::new("Welcome.md"), None);
    let tones = [
        BadgeTone::Neutral,
        BadgeTone::Accent,
        BadgeTone::Success,
        BadgeTone::Warning,
        BadgeTone::Danger,
    ];
    let badges = UiNode::Row {
        gap: None,
        children: tones
            .iter()
            .map(|t| UiNode::Badge {
                label: format!("{t:?}"),
                tone: Some(*t),
            })
            .collect(),
    };
    let text = |text: &str, tone| UiNode::Text {
        text: text.into(),
        tone: Some(tone),
    };
    let mut children = vec![
        text("Heading", TextTone::Heading),
        text("Subheading", TextTone::Subheading),
        text("Body text", TextTone::Body),
        text("Muted text", TextTone::Muted),
        text("mono_text()", TextTone::Mono),
        text("Accent text", TextTone::Accent),
        badges,
        UiNode::Divider,
        UiNode::Progress {
            value: 0.35,
            label: Some("Reading".into()),
        },
        UiNode::Progress {
            value: 1.0,
            label: None,
        },
        UiNode::KeyValue {
            label: "Words".into(),
            value: "220".into(),
        },
        UiNode::ListItem {
            title: "A list item".into(),
            subtitle: Some("with a subtitle".into()),
            action_id: "none".into(),
            payload: None,
        },
    ];
    for t in tones {
        children.push(UiNode::Card {
            title: Some(format!("{t:?} card")),
            accent: Some(t),
            children: vec![text("Inside a card", TextTone::Body)],
        });
    }
    let slot = PluginSlotContribution {
        id: "tones".into(),
        location: SlotLocation::InspectorTab,
        title: "Tones".into(),
    };
    s.kernel.slots.register("scene-ui", &slot);
    s.kernel.slots.set_rendered(
        "scene-ui",
        "tones",
        Some(UiNode::Col {
            gap: None,
            children,
        }),
    );
    s.layout.inspector_tab = InspectorTab::PluginSlot {
        plugin_id: "scene-ui".into(),
        slot_id: "tones".into(),
    };
}

/// The drawing window with a pen, a colour, the thickest line and fill chosen.
pub fn scene_drawing_tools_on(s: &mut AppState) {
    use doc_ui::state::drawing::{Drawing, PALETTE, PadTool, Tool, WIDTHS};
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    let key = s.show_drawing_unsaved(Path::new("Drawings/Tools.svg"), Drawing::default());
    s.set_drawing_tool(&key, PadTool::Draw(Tool::Pen));
    s.set_drawing_color(&key, PALETTE[2].1);
    s.set_drawing_width(&key, WIDTHS[WIDTHS.len() - 1].1);
    s.toggle_drawing_fill(&key);
}

pub(super) const SCENES: &[Scene] = &[
    ("agent-thought", scene_agent_thought),
    ("terminal-exited", scene_terminal_exited),
    ("terminal-colours", scene_terminal_colours),
    ("terminal-colours-light", scene_terminal_colours_light),
    ("plugin-ui-tones", scene_plugin_ui_tones),
    ("drawing-tools-on", scene_drawing_tools_on),
];
