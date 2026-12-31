use doc_plugin_api::SlotLocation;
use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant};

use crate::icons;
use crate::plugin_ui;
use crate::state::{AppState, InspectorTab, NoteJump};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use crate::views::agent_pane::agent_view;
use crate::views::graph_pane::graph_view;
use doc_theme::IconSize;

pub fn backlinks_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let plugin_tabs = s.kernel.slots.by_location(SlotLocation::InspectorTab);

    let header = {
        let mut tab_row = row()
            .key("inspector-tabs-header")
            .w_full()
            .h(t.panel.header_height)
            // More tabs than room (plugin tabs): scroll sideways rather than cut them off.
            .scroll_x()
            .scroll_x_wheel(true)
            .px(t.panel.header_padding_x)
            .gap(t.panel.header_gap)
            .center_y()
            .rule(edges::BOTTOM, theme.hairline(), c.border_muted);

        let count = s
            .active_buffer()
            .map(|b| s.kernel.index.backlink_count(&b.rel_path))
            .unwrap_or(0);
        let backlinks_label = format!("Backlinks {count}");
        // The open tab shows its name; the others only their icon, so all four fit.
        let tabs: [(bool, &'static rune::Icon, &str, &str, fn(&mut AppState)); 4] = [
            (
                matches!(s.layout.inspector_tab, InspectorTab::Backlinks),
                &icons::LINK,
                backlinks_label.as_str(),
                "inspector-tab-backlinks",
                |s| s.layout.inspector_tab = InspectorTab::Backlinks,
            ),
            (
                matches!(s.layout.inspector_tab, InspectorTab::Outline),
                &icons::OUTLINE,
                "Outline",
                "inspector-tab-outline",
                |s| s.layout.inspector_tab = InspectorTab::Outline,
            ),
            (
                matches!(s.layout.inspector_tab, InspectorTab::Graph),
                &icons::GRAPH,
                "Graph",
                "inspector-tab-graph",
                |s| s.open_graph_tab(),
            ),
            (
                matches!(s.layout.inspector_tab, InspectorTab::Agent),
                &icons::SPARKLE,
                "Agent",
                "inspector-tab-agent",
                |s| s.open_agent_panel(),
            ),
        ];
        for (active, glyph, label, key, press) in tabs {
            let tab = if active {
                Button::new(label)
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .leading(icon(glyph, theme.icon(IconSize::Sm)).color(theme.accent))
                    .on_press(move |s: &mut AppState| press(s))
                    .build(k)
            } else {
                IconButton::new(glyph)
                    .variant(IconButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .label(label)
                    .help(label)
                    .on_press(move |s: &mut AppState, _tx: &mut Tx| press(s))
                    .build(k)
            };
            tab_row = tab_row.child(tab.key(key));
        }

        for slot in &plugin_tabs {
            let pid = slot.plugin_id.clone();
            let sid = slot.slot_id.clone();
            let active = matches!(
                &s.layout.inspector_tab,
                InspectorTab::PluginSlot { plugin_id, slot_id }
                    if plugin_id == &pid && slot_id == &sid
            );
            let title = slot.title.clone();
            let pid_cb = pid.clone();
            let sid_cb = sid.clone();
            tab_row = tab_row.child(
                Button::new(title.as_str())
                    .variant(if active {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::Ghost
                    })
                    .control_size(ControlSize::Small)
                    .leading(
                        icon(&icons::PLUG, theme.icon(IconSize::Sm)).color(if active {
                            theme.accent
                        } else {
                            c.icon_muted
                        }),
                    )
                    .on_press(move |s: &mut AppState| {
                        s.layout.inspector_tab = InspectorTab::PluginSlot {
                            plugin_id: pid_cb.clone(),
                            slot_id: sid_cb.clone(),
                        };
                    })
                    .build(k)
                    .key(format!("inspector-tab-{pid}-{sid}")),
            );
        }
        tab_row
    };

    if matches!(s.layout.inspector_tab, InspectorTab::Graph) {
        return col()
            .key("backlinks-pane")
            .w_full()
            .h_full()
            .min_h(0.0)
            .fill(theme.sidebar_bg)
            .child(header)
            .child(graph_view(s, theme));
    }

    if matches!(s.layout.inspector_tab, InspectorTab::Agent) {
        return col()
            .key("backlinks-pane")
            .w_full()
            .h_full()
            .min_h(0.0)
            .fill(theme.sidebar_bg)
            .child(header)
            .child(agent_view(s, theme));
    }

    let body_content = match &s.layout.inspector_tab {
        InspectorTab::PluginSlot { plugin_id, slot_id } => {
            if let Some(slot) = s.kernel.slots.find(plugin_id, slot_id) {
                let mut panel = col().w_full().padding(t.panel.padding).gap(t.panel.gap);
                if let Some(node) = &slot.rendered {
                    panel = panel.child(plugin_ui::render_ui_node(
                        node,
                        plugin_id,
                        slot_id,
                        &format!("insp-{plugin_id}-{slot_id}"),
                        theme,
                    ));
                } else {
                    panel = panel.child(
                        text("No content from plugin for this note.")
                            .font(k.ty.text_small)
                            .color(c.text_faint),
                    );
                }
                panel
            } else {
                backlinks_content(s, theme)
            }
        }
        InspectorTab::Outline => crate::views::tags_pane::outline_content(s, theme),
        InspectorTab::Backlinks | InspectorTab::Agent | InspectorTab::Graph => {
            backlinks_content(s, theme)
        }
    };

    col()
        .key("backlinks-pane")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .child(header)
        .child(
            col()
                .key("backlinks-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body_content),
        )
}

fn backlinks_content(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let Some(active_buf) = s.active_buffer() else {
        return col().w_full().padding(theme.t.panel.empty_padding).child(
            text("Open a note to view backlinks")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    };

    let rel_path = active_buf.rel_path.clone();
    let backlinks = s.kernel.index.backlinks_for(&rel_path);
    let outgoing = s.kernel.index.outgoing_for(&rel_path);

    let mut content = col()
        .w_full()
        .padding(t.panel.padding)
        .gap(t.panel.section_gap);

    let mut backlinks_section = col().w_full().gap(t.links.list_gap).child(
        text(format!("LINKED MENTIONS ({})", backlinks.len()))
            .font(k.ty.small_medium)
            .color(c.text_faint),
    );

    if backlinks.is_empty() {
        backlinks_section = backlinks_section.child(
            text("No other notes link here yet.")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    } else {
        for (idx, bl) in backlinks.into_iter().enumerate() {
            let source_path = bl.source_path.clone();
            let target_line = bl.line;
            let card = k.interactive(
                col()
                    .key(format!("backlink-item-{idx}"))
                    .w_full()
                    .surface(&t.links.backlink)
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .center_y()
                            .gap(t.links.title_gap)
                            .child(
                                text(bl.source_title)
                                    .font(k.ty.ui_medium)
                                    .color(theme.accent)
                                    .truncate(),
                            )
                            .child(
                                text(format!("Ln {}", bl.line))
                                    .font(k.ty.small)
                                    .color(c.text_faint),
                            ),
                    )
                    .child(text(bl.snippet).font(k.ty.small).color(c.text_muted).wrap())
                    .on_press(move |s: &mut AppState, tx: &mut Tx| {
                        s.open_note_and_scroll(&source_path, Some(NoteJump::Line(target_line)), tx);
                    }),
            );
            backlinks_section = backlinks_section.child(card);
        }
    }

    content = content.child(backlinks_section);

    let mut outgoing_section = col().w_full().gap(t.links.list_gap).child(
        text(format!("OUTGOING LINKS ({})", outgoing.len()))
            .font(k.ty.small_medium)
            .color(c.text_faint),
    );

    if outgoing.is_empty() {
        outgoing_section = outgoing_section.child(
            text("Use [[Note Name]] to link notes.")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    } else {
        for (idx, out) in outgoing.into_iter().enumerate() {
            let display = out.alias.clone().unwrap_or_else(|| out.raw_target.clone());
            let resolved = out.resolved_path.clone();
            let heading = out.heading.clone();
            // A Markdown link's missing note is created where clicking it would look first.
            let raw_target = match out.kind {
                doc_kernel::LinkKind::Wiki => out.raw_target.clone(),
                doc_kernel::LinkKind::Markdown => {
                    doc_markdown::note_link_candidates(&rel_path, &out.raw_target)
                        .into_iter()
                        .next()
                        .map(|(p, _)| doc_storage::normalize_slash_path(&p))
                        .unwrap_or_else(|| out.raw_target.clone())
                }
            };
            let is_resolved = resolved.is_some();

            let badge = if is_resolved {
                text(format!("Ln {}", out.line))
                    .font(k.ty.small)
                    .color(c.text_faint)
            } else {
                text("+ Create")
                    .font(k.ty.small_medium)
                    .color(theme.wikilink_missing)
            };

            let item = k.interactive(
                row()
                    .key(format!("outgoing-item-{idx}"))
                    .w_full()
                    .surface(&t.links.outgoing)
                    .justify_between()
                    .center_y()
                    .child(
                        text(display)
                            .font(k.ty.text_small)
                            .color(if is_resolved {
                                c.text_base
                            } else {
                                theme.wikilink_missing
                            })
                            .truncate(),
                    )
                    .child(badge)
                    .on_press(move |s: &mut AppState, tx: &mut Tx| {
                        if let Some(rel) = &resolved {
                            s.open_note_and_scroll(rel, heading.clone().map(NoteJump::Heading), tx);
                        } else {
                            let url =
                                format!("vault://missing/{}", urlencoding::encode(&raw_target));
                            s.handle_preview_link(&url, tx);
                        }
                    }),
            );
            outgoing_section = outgoing_section.child(item);
        }
    }

    content.child(outgoing_section)
}
