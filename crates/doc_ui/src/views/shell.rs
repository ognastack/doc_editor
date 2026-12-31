use doc_kernel::core_commands;
use doc_plugin_api::{PluginStatus, SlotLocation};
use doc_storage::config::{ApiAccess, AppearanceMode, ViewMode};
use doc_storage::normalize_slash_path;
use rune::{Cx, El, Tx, col, icon, row, text};
use rune_kit::shell::{
    TabItem, TabItemStatus, TabOrientation, TabReorder, TabStrip, TabTearOut, TearOutSpec,
};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, SegmentedControl, SplitPane,
    glyphs,
};

use crate::icons;
use crate::plugin_ui;
use crate::shortcuts::{primary, shift_primary};
use crate::state::{AppState, InspectorTab};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use crate::views::backlinks_pane::backlinks_view;
use crate::views::editor_pane::editor_pane_view;
use crate::views::overlays::push_overlays;
use crate::views::preview_pane::preview_pane_view;
use crate::views::sidebar::sidebar_view;
use crate::views::welcome::welcome_view;
use doc_theme::Space;

use crate::windows::MAIN_WINDOW;

pub fn app_view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    // Under "follow the system", the mode is the system's: the main window reads it for every
    // window (a change redraws them all from `poll`).
    s.see_system_dark(cx.system_dark());
    let theme = s.theme();
    let theme: &EditorTheme = theme.for_transparency(cx.system_reduced_transparency());
    theme.apply_to_window(cx);
    let mut layer = Vec::new();

    if !s.has_vault() {
        let mut root = theme
            .page(
                col().key("app-root-welcome").w_full().h_full(),
                cx.window_size(),
            )
            .child(welcome_view(s, &theme));
        if s.shows_overlays_in(MAIN_WINDOW) {
            push_overlays(s, &theme, cx.window_size(), &mut layer);
        }
        for overlay in layer {
            root = root.child(overlay);
        }
        return root;
    }

    let top = top_bar_view(s, cx, &theme, &mut layer);
    let body = workspace_body_view(s, cx, &theme, &mut layer);
    let status = status_bar_view(s, &theme);
    if s.view_mode() != ViewMode::Preview
        && let Some(menu) =
            crate::views::slash_menu::slash_menu_view(s, &theme, None, cx.window_size())
    {
        layer.push(menu);
    }

    // Overlays are drawn in the window with keyboard focus (`AppState::shows_overlays_in`).
    if s.shows_overlays_in(MAIN_WINDOW) {
        push_overlays(s, &theme, cx.window_size(), &mut layer);
    }

    let mut root = theme
        .page(
            col()
                .key("app-root")
                .w_full()
                .h_full()
                .fill(theme.backdrop(theme.chrome_bg)),
            cx.window_size(),
        )
        .child(top)
        .child(body)
        .child(status);

    for overlay in layer {
        root = root.child(overlay);
    }
    root
}

fn top_bar_view(
    s: &AppState,
    cx: &mut Cx<AppState>,
    theme: &EditorTheme,
    layer: &mut Vec<El>,
) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let toggle_sidebar = IconButton::new(&icons::SIDEBAR_LEFT)
        .variant(if s.layout.sidebar_open {
            IconButtonVariant::Neutral
        } else {
            IconButtonVariant::GhostMuted
        })
        .control_size(ControlSize::Regular)
        .label("Toggle Sidebar")
        .help(primary!("Toggle Sidebar (", "\\", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::TOGGLE_SIDEBAR, tx)
        })
        .build(k)
        .key("top-toggle-sidebar");

    let active_id = s.active_buffer().map(|b| b.id.as_str());
    let tab_items: Vec<TabItem<'_, AppState>> = s
        .kernel
        .buffers
        .tabs()
        .iter()
        .map(|t| {
            let status = if t.conflict_on_disk {
                Some(TabItemStatus::Attention)
            } else if t.dirty {
                Some(TabItemStatus::Unread)
            } else {
                None
            };
            TabItem::new(t.id.as_str(), t.title.as_str())
                .icon(&icons::FILE_TEXT)
                .status(status)
        })
        .collect();

    let plus_btn = IconButton::new(&icons::PLUS)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Regular)
        .label("New Note")
        .help(primary!("New Note (", "N", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::NEW_NOTE, tx))
        .build(k)
        .key("top-new-note");

    let strip = TabStrip::new("doc-tabs", TabOrientation::Horizontal)
        .tabs(tab_items)
        .active(active_id)
        .viewport_width(cx.layout_size("doc-tabs-slot").map(|z| z[0]))
        .drag_state(&s.tab_drag, |s: &mut AppState| &mut s.tab_drag)
        .close_icon(&glyphs::CLOSE)
        .trailing_action(plus_btn)
        .on_select(|s: &mut AppState, id, _| s.select_tab(id))
        .on_close(|s: &mut AppState, id, _| s.close_tab(id))
        .on_reorder(|s: &mut AppState, r: TabReorder, _| s.reorder_tab(r.from, r.to))
        // Dragging a tab off the strip opens its note in a viewer window; the tab stays.
        .tear_out(Some(TearOutSpec {
            lone: true,
            ..TearOutSpec::default()
        }))
        .on_tear_out(|s: &mut AppState, t: TabTearOut, _| s.tear_out_tab(&t.id));
    // The strip paints its open tab in the kit's pressed colour: a theme can give it its own.
    let strip = if theme.t.toolbar.tab_active == k.c.pressed {
        strip.build_layered(k, layer)
    } else {
        let mut tab_kit = k.clone();
        tab_kit.c.pressed = theme.t.toolbar.tab_active;
        strip.build_layered(&tab_kit, layer)
    };

    let mode_idx = match s.view_mode() {
        ViewMode::Editor => 0,
        ViewMode::Split => 1,
        ViewMode::Preview => 2,
    };
    let view_switch = SegmentedControl::new(&["Editor", "Split", "Preview"], Some(mode_idx))
        .key("view-mode-switch")
        .icon(0, &icons::CODE)
        .icon(1, &icons::SPLIT)
        .icon(2, &glyphs::EYE)
        .fit()
        .on_pick(|s: &mut AppState, idx, tx| {
            let cmd = match idx {
                0 => core_commands::VIEW_EDITOR,
                1 => core_commands::VIEW_SPLIT,
                _ => core_commands::VIEW_PREVIEW,
            };
            s.execute_command(cmd, tx);
        })
        .build(k);

    let quick_btn = IconButton::new(&icons::SEARCH)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Regular)
        .label("Quick Switcher")
        .help(primary!("Quick Switcher (", "O", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::OPEN_QUICK_SWITCHER, tx)
        })
        .build(k)
        .key("top-quick-switcher");

    let cmd_btn = IconButton::new(&icons::COMMAND)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Regular)
        .label("Command Palette")
        .help(primary!("Command Palette (", "P", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::OPEN_COMMAND_PALETTE, tx)
        })
        .build(k)
        .key("top-command-palette");

    let plugins_btn = IconButton::new(&icons::PLUG)
        .variant(if s.plugin_manager_open {
            IconButtonVariant::Neutral
        } else {
            IconButtonVariant::GhostMuted
        })
        .control_size(ControlSize::Regular)
        .label("Plugins")
        .help("Manage Plugins")
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::OPEN_PLUGIN_MANAGER, tx)
        })
        .build(k)
        .key("top-plugins");

    let theme_btn = IconButton::new(match s.kernel.config.appearance.mode {
        AppearanceMode::System => &icons::SYSTEM_MODE,
        _ if s.theme_mode().is_dark() => &icons::SUN,
        _ => &icons::MOON,
    })
    .variant(IconButtonVariant::GhostMuted)
    .control_size(ControlSize::Regular)
    .label("Appearance Mode")
    .help(shift_primary!(
        "Switch appearance mode: system, light, dark (",
        "T",
        ")"
    ))
    .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::TOGGLE_THEME, tx))
    .build(k)
    .key("top-theme-toggle");

    let agent_active = s.layout.backlinks_open && s.layout.inspector_tab == InspectorTab::Agent;
    let agent_btn = IconButton::new(&icons::SPARKLE)
        .variant(if agent_active {
            IconButtonVariant::Neutral
        } else {
            IconButtonVariant::GhostMuted
        })
        .control_size(ControlSize::Regular)
        .label("Agent")
        .help(shift_primary!("Agent (", "A", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::TOGGLE_AGENT_PANEL, tx)
        })
        .build(k)
        .key("top-agent");

    let backlinks_btn = IconButton::new(&icons::SIDEBAR_RIGHT)
        .variant(if s.layout.backlinks_open {
            IconButtonVariant::Neutral
        } else {
            IconButtonVariant::GhostMuted
        })
        .control_size(ControlSize::Regular)
        .label("Toggle Backlinks")
        .help(shift_primary!("Toggle Inspector (", "B", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::TOGGLE_BACKLINKS, tx)
        })
        .build(k)
        .key("top-toggle-backlinks");

    row()
        .key("top-bar")
        .w_full()
        .h(t.toolbar.top.height)
        .px(t.toolbar.top.padding_x)
        .gap(t.toolbar.top.gap)
        .center_y()
        .fill(theme.backdrop(theme.chrome_bg))
        .rule(edges::BOTTOM, theme.chrome_rule(), c.border_muted)
        // Keep clear of the macOS window buttons drawn over this bar (0 in full screen and on
        // other platforms, where nothing is drawn there).
        .child(
            row()
                .key("top-bar-window-controls")
                .w((cx.titlebar_inset() - 10.0).max(0.0))
                .h_full(),
        )
        .child(toggle_sidebar)
        .child(
            row()
                .key("doc-tabs-slot")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .center_y()
                .child(strip),
        )
        // The dashboard has no note to show in another mode.
        .children((!dashboard_shown(s, theme)).then_some(view_switch))
        .child(
            row()
                .gap(t.toolbar.item_gap)
                .center_y()
                .child(quick_btn)
                .child(cmd_btn)
                .child(agent_btn)
                .child(plugins_btn)
                .child(theme_btn)
                .child(backlinks_btn),
        )
}

fn workspace_body_view(
    s: &AppState,
    cx: &mut Cx<AppState>,
    theme: &EditorTheme,
    layer: &mut Vec<El>,
) -> El {
    let k = &theme.kit;

    let center = center_document_area(s, cx, theme);
    // The terminal panel sits under the editor; the sidebars keep the full height.
    let center = if s.terminal.open {
        theme
            .split(SplitPane::vertical(
                s.terminal.ratio,
                center,
                theme.pane(crate::views::terminal_pane::terminal_panel_view(s, theme)),
            ))
            .key("terminal-split")
            .min_sizes(160.0, 96.0)
            .label("Resize terminal")
            .on_change(|s: &mut AppState, r| {
                s.terminal.ratio = r;
            })
            .on_double_press(|s: &mut AppState| {
                s.terminal.ratio = crate::state::terminal::DEFAULT_TERMINAL_RATIO;
                s.save_current_session();
            })
            .build(k)
    } else {
        center
    };

    let center_with_backlinks = if s.layout.backlinks_open {
        theme
            .split(SplitPane::horizontal(
                s.layout.backlinks_ratio,
                center,
                theme.pane(backlinks_view(s, theme)),
            ))
            .key("backlinks-split")
            .min_sizes(360.0, 220.0)
            .label("Resize inspector")
            .on_change(|s: &mut AppState, r| {
                s.layout.backlinks_ratio = r;
            })
            .on_double_press(|s: &mut AppState| {
                s.layout.backlinks_ratio = 0.78;
                s.save_current_session();
            })
            .build(k)
    } else {
        center
    };

    let body_panes = if s.layout.sidebar_open {
        let sidebar = theme.pane(sidebar_view(s, theme, layer));
        theme
            .split(SplitPane::horizontal(
                s.layout.sidebar_ratio,
                sidebar,
                center_with_backlinks,
            ))
            .key("sidebar-split")
            .min_sizes(180.0, 420.0)
            .label("Resize vault sidebar")
            .on_change(|s: &mut AppState, r| {
                s.layout.sidebar_ratio = r;
            })
            .on_double_press(|s: &mut AppState| {
                s.layout.sidebar_ratio = 0.21;
                s.save_current_session();
            })
            .build(k)
    } else {
        center_with_backlinks
    };

    let body = col().key("workspace-body").w_full().grow(1.0).min_h(0.0);
    // Card panes keep a gutter from the window's sides; flat ones run edge to edge.
    let body = if theme.cards() {
        body.px(theme.gutter()).pb(theme.gutter())
    } else {
        body
    };
    body.child(body_panes)
}

fn center_document_area(s: &AppState, cx: &mut Cx<AppState>, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    // A vault file that isn't a note shows in place of the editor (and its toolbar).
    let shown_file = s
        .files
        .main
        .as_ref()
        .filter(|p| s.files.views.contains_key(*p));

    // A theme with a dashboard shows it while no note is open: as cards on the page itself
    // under card panes.
    let dashboard = dashboard_shown(s, theme);

    let panes = if dashboard {
        crate::views::dashboard::dashboard_view(s, theme)
    } else if let Some(path) = shown_file {
        crate::views::file_view::file_view(
            s,
            path,
            crate::views::file_view::FileViewPlace::Main,
            theme,
        )
    } else {
        match s.view_mode() {
            ViewMode::Editor => editor_pane_view(s, theme),
            ViewMode::Preview => preview_pane_view(s, cx, theme),
            ViewMode::Split => theme
                .inner_split(SplitPane::horizontal(
                    s.layout.split_ratio,
                    editor_pane_view(s, theme),
                    preview_pane_view(s, cx, theme),
                ))
                .key("editor-preview-split")
                .min_sizes(240.0, 240.0)
                .label("Resize editor and preview")
                .on_change(|s: &mut AppState, r| {
                    s.layout.split_ratio = r;
                })
                .on_double_press(|s: &mut AppState| {
                    s.layout.split_ratio = 0.50;
                    s.save_current_session();
                })
                .build(k),
        }
    };

    let mut area = col()
        .key("center-doc-area")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(if dashboard && theme.cards() {
            rune::Color::TRANSPARENT
        } else {
            c.bg_base
        });
    if shown_file.is_none() && !dashboard {
        area = area.child(note_toolbar_view(s, theme));
    }

    let mut banners: Vec<El> = Vec::new();
    let pending_trust_count = s
        .plugins
        .list_plugins()
        .iter()
        .filter(|p| p.status == PluginStatus::PendingTrust)
        .count();
    if pending_trust_count > 0 {
        let trust_banner = row()
            .key("vault-trust-banner")
            .w_full()
            .px(t.banner.padding_x)
            .py(t.banner.slim_padding_y)
            .gap(t.banner.gap)
            .center_y()
            .justify_between()
            .fill(c.warning.bg)
            .rule(edges::BOTTOM, theme.hairline(), c.warning.border)
            .child(
                row()
                    .gap(t.banner.icon_gap)
                    .center_y()
                    .shrink()
                    .child(icon(&icons::PLUG, t.banner.icon).color(c.warning.icon))
                    .child(
                        text(format!(
                            "Restricted Mode: {pending_trust_count} vault plugin(s) awaiting trust approval."
                        ))
                        .font(k.ty.small_medium)
                        .color(c.warning.fg)
                        .truncate(),
                    ),
            )
            .child(
                row()
                    .gap(t.banner.actions_gap)
                    .center_y()
                    .child(
                        Button::new("Review")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState, tx: &mut Tx| {
                                s.execute_command(core_commands::OPEN_PLUGIN_MANAGER, tx)
                            })
                            .build(k)
                            .key("trust-banner-review"),
                    )
                    .child(
                        Button::new("Trust Vault Plugins")
                            .variant(ButtonVariant::Contrast)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState, tx: &mut Tx| {
                                s.execute_command(core_commands::TRUST_VAULT_PLUGINS, tx)
                            })
                            .build(k)
                            .key("trust-banner-approve"),
                    ),
            );
        banners.push(trust_banner);
    }

    if s.vault_theme_offered() {
        banners.push(crate::views::appearance::vault_theme_banner(theme));
    }

    // Over the dashboard's cards, the banners are cards of their own on the page.
    if dashboard && theme.cards() && !banners.is_empty() {
        area = area.child(
            col()
                .key("dashboard-banners")
                .w_full()
                .gap(theme.gutter())
                .pb(theme.gutter())
                .children(banners.into_iter().map(|b| theme.pane(b))),
        );
    } else {
        area = area.children(banners);
    }

    let area = area.child(
        col()
            .key("center-panes-host")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(panes),
    );
    if dashboard {
        area
    } else {
        theme.editor_pane(area)
    }
}

/// Whether the main area shows the dashboard: the theme has one, a vault is open, and neither a
/// note nor another vault file is open in it (nor on its way, as a file still loading).
pub(crate) fn dashboard_shown(s: &AppState, theme: &EditorTheme) -> bool {
    theme.t.welcome.dashboard
        && s.has_vault()
        && s.files.main.is_none()
        && s.active_buffer().is_none()
}

fn note_toolbar_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let breadcrumb = match s.active_buffer() {
        Some(buf) => normalize_slash_path(&buf.rel_path),
        None => "No note selected".to_string(),
    };
    let instructions = s
        .active_buffer()
        .is_some_and(|buf| doc_kernel::is_agent_instruction_file(&buf.rel_path));

    let mut right_tools = row()
        .gap(t.toolbar.tools_gap)
        .center_y()
        .shrink()
        .min_w(0.0);
    let edit = s
        .active_buffer()
        .and_then(|b| s.tab_views.get(&b.id))
        .map(|v| &v.edit);
    if let Some(edit) = edit
        && s.view_mode() != ViewMode::Preview
    {
        right_tools = right_tools
            .child(crate::views::format_toolbar::format_toolbar(
                theme,
                &edit.text,
                edit.focus,
                "main",
                "doc-editor",
            ))
            .child(
                col()
                    .w(t.toolbar.separator_width)
                    .h(t.toolbar.separator_height)
                    .mx(t.toolbar.separator_margin)
                    .fill(t.toolbar.separator),
            )
            .child(
                IconButton::new(&icons::SEARCH)
                    .variant(if s.find.open {
                        IconButtonVariant::Neutral
                    } else {
                        IconButtonVariant::GhostMuted
                    })
                    .control_size(ControlSize::Small)
                    .label("Find in Note")
                    .help(primary!("Find in Note (", "F", ")"))
                    .on_press(|s: &mut AppState, tx: &mut Tx| {
                        s.execute_command(core_commands::OPEN_FIND, tx)
                    })
                    .build(k)
                    .key("toolbar-find"),
            );
    }

    row()
        .key("note-toolbar")
        .w_full()
        .h(t.toolbar.header.height)
        .px(t.toolbar.header.padding_x)
        .center_y()
        .justify_between()
        .gap(t.toolbar.header.gap)
        .fill(theme.editor_bg)
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(
            row()
                .gap(t.toolbar.header_icon_gap)
                .center_y()
                .shrink()
                .min_w(0.0)
                .child(icon(&icons::FILE_TEXT, t.toolbar.header_icon).color(c.icon_faint))
                .child(
                    text(breadcrumb)
                        .font(k.ty.small_medium)
                        .color(c.text_muted)
                        .truncate(),
                )
                .children(instructions.then(|| agent_instructions_badge(theme))),
        )
        .child(right_tools)
}

/// "Agent instructions" next to the open note's path, when the note gives instructions to
/// agents (`CLAUDE.md`, `AGENTS.md`, a skill's `SKILL.md`, …): agents' changes to it always
/// wait for the user.
fn agent_instructions_badge(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    // In a narrow editor the words are cut short before the path is; the shield stays.
    row()
        .key("note-agent-instructions")
        .chip(&theme.t.chip)
        .gap(theme.t.statusbar.chip.gap)
        .center_y()
        .shrink()
        .min_w(0.0)
        .fill(c.warning.bg)
        .child(icon(&icons::SHIELD, theme.t.statusbar.chip.icon).color(c.warning.fg))
        .child(
            text(crate::state::proposals::AGENT_INSTRUCTIONS)
                .font(k.ty.small)
                .color(c.warning.fg)
                .truncate()
                .min_w(0.0),
        )
        .help(
            "This note gives instructions to agents: their changes to it always wait for you \
             to apply them",
        )
}

/// Files agents changed and haven't been kept or reverted, from the coding agent or the `doc`
/// command: a chip that opens the Changes list. Hidden when there are none.
fn agent_changes_chip(s: &AppState, theme: &EditorTheme) -> Option<El> {
    let files = s.agent.changes.active_count();
    if files == 0 {
        return None;
    }
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let totals = s.change_totals();
    // Files still to review; once all were reviewed, the files left listed.
    let label = match (s.review_pending_count(), files) {
        (0, 1) => "1 agent change reviewed".to_owned(),
        (0, n) => format!("{n} agent changes reviewed"),
        (1, _) => "1 agent change to review".to_owned(),
        (n, _) => format!("{n} agent changes to review"),
    };
    Some(
        k.interactive(
            row()
                .key("status-agent-changes")
                .chip(&t.statusbar.chip)
                .gap(t.statusbar.chip.gap)
                .center_y()
                .child(icon(&icons::SPARKLE, t.statusbar.chip.icon).color(theme.accent))
                .child(text(label).font(k.ty.small_medium).color(c.text_muted))
                .child(
                    text(format!("+{} −{}", totals.added, totals.removed))
                        .font(k.ty.small)
                        .color(c.text_faint),
                )
                .help("Files agents changed: review, open or revert them")
                .on_press(|s: &mut AppState| s.review_agent_changes()),
        ),
    )
}

/// Changes waiting for the user (the vault asks before each change): "1 change waiting for
/// you", which opens the review window on them.
fn proposals_chip(s: &AppState, theme: &EditorTheme) -> Option<El> {
    let n = s.proposals.len();
    if n == 0 {
        return None;
    }
    let k = &theme.kit;
    let t = &theme.t;
    Some(
        k.interactive(
            row()
                .key("status-agent-waiting")
                .chip(&t.statusbar.chip)
                .gap(t.statusbar.chip.gap)
                .center_y()
                .fill(t.statusbar.agent_fill)
                .child(icon(&icons::SPARKLE, t.statusbar.chip.icon).color(theme.accent))
                .child(
                    text(crate::state::proposals::waiting_label(n))
                        .font(k.ty.small_medium)
                        .color(theme.accent),
                )
                .help("An agent asked to change notes: apply or reject each change")
                .on_press(|s: &mut AppState| s.review_waiting_changes()),
        ),
    )
}

/// What agents and terminal tools may do in this vault, always shown while a vault is open:
/// a chip that opens the agent panel's access settings.
fn agent_access_chip(s: &AppState, theme: &EditorTheme) -> Option<El> {
    if !s.has_vault() {
        return None;
    }
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let access = s.api_access();
    let mut label = crate::state::agent_access::access_status_label(access);
    // Wherever agents could write, say when folders limit it.
    if s.agent_folders_limit_writes() {
        label.push_str(if s.agent_write_folders().is_empty() {
            " (no folders)"
        } else {
            " (some folders)"
        });
    }
    // Where they could write, say when each change waits for the user.
    if access == ApiAccess::ReadWrite && s.asks_before_changes() {
        label.push_str(" · Ask first");
    }
    let icon_color = match access {
        ApiAccess::Off => c.icon_faint,
        ApiAccess::ReadOnly => c.icon_muted,
        ApiAccess::ReadWrite => c.warning.icon,
    };
    Some(
        k.interactive(
            row()
                .key("status-agent-access")
                .chip(&t.statusbar.chip)
                .gap(t.statusbar.chip.gap)
                .center_y()
                .child(icon(&icons::SHIELD, t.statusbar.chip.icon).color(icon_color))
                .child(text(label).font(k.ty.small).color(c.text_muted))
                .help("Access: what agents can do in this vault")
                .on_press(|s: &mut AppState| s.open_agent_settings()),
        ),
    )
}

/// Writes the editor refused since the user last looked at the Agent Activity window,
/// beside the access chip: a small count that opens the window.
fn agent_refusals_chip(s: &AppState, theme: &EditorTheme) -> Option<El> {
    let refused = s.unseen_agent_refusals();
    if refused == 0 || !s.has_vault() {
        return None;
    }
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    Some(
        k.interactive(
            row()
                .key("status-agent-refusals")
                .chip(&t.statusbar.chip)
                .fill(c.danger.bg)
                .child(
                    text(format!(
                        "{refused} {} refused",
                        if refused == 1 { "write" } else { "writes" }
                    ))
                    .font(k.ty.small)
                    .color(c.danger.fg),
                )
                .help(
                    "Agent writes the editor refused (your Access settings, or paths outside \
                     the vault): show the activity log",
                )
                .on_press(|s: &mut AppState| s.open_agent_activity()),
        ),
    )
}

/// "Agents read N web sources": agent sessions read notes clipped from the web (the panel's
/// agent's and terminal tools'). Shown for terminal tools' reads, or the panel's while the
/// Agent panel isn't showing (its strip says so there); pressing it shows the activity log's
/// web reads.
fn agent_web_chip(s: &AppState, theme: &EditorTheme) -> Option<El> {
    use crate::state::web_exposure::ExposureKey;
    if !s.has_vault() {
        return None;
    }
    let terminal = s.web_reads(ExposureKey::Terminal);
    let panel_shown = s.agent_pane_showing();
    let mut reads: Vec<crate::state::web_exposure::WebRead> = if panel_shown {
        Vec::new()
    } else {
        s.web_reads(ExposureKey::Panel).to_vec()
    };
    for r in terminal {
        if !reads.iter().any(|x| x.path == r.path) {
            reads.push(r.clone());
        }
    }
    if reads.is_empty() {
        return None;
    }
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let n = reads.len();
    let resets = if terminal.is_empty() {
        "Since the agent started; it starts afresh with a new conversation."
    } else {
        "Since the vault opened, for terminal tools: they start afresh when you close the vault \
         or press Start afresh in the activity log."
    };
    Some(
        k.interactive(
            row()
                .key("status-agent-web")
                .chip(&t.statusbar.chip)
                .fill(c.warning.bg)
                .shrink()
                .min_w(0.0)
                .child(
                    text(format!(
                        "Agents read {n} web source{}",
                        if n == 1 { "" } else { "s" }
                    ))
                    .font(k.ty.small)
                    .color(c.warning.fg)
                    .truncate(),
                )
                .role("button")
                .label(format!(
                    "Agents read {n} web source{}: show activity",
                    if n == 1 { "" } else { "s" }
                ))
                .help(crate::views::agent_pane::web_reads_help(
                    "Agents read notes clipped from the web",
                    &reads,
                    resets,
                ))
                .on_press(|s: &mut AppState| s.open_agent_activity_web()),
        ),
    )
}

fn status_bar_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let (sync_label, sync_color, cursor_label, counts_label, backlinks_count) =
        match s.active_buffer() {
            Some(buf) => {
                let (sync_text, color) = if buf.conflict_on_disk {
                    ("Disk conflict", c.warning.icon)
                } else if buf.dirty {
                    ("Saving…", theme.accent)
                } else {
                    ("Saved", c.success.icon)
                };
                let (line, col_no) = buf.cursor_line_col();
                let (words, chars) = buf.word_and_char_counts();
                let bl = s.kernel.index.backlink_count(&buf.rel_path);
                (
                    sync_text,
                    color,
                    format!("Ln {line}, Col {col_no}"),
                    format!("{words} words · {chars} chars"),
                    bl,
                )
            }
            None => ("Ready", c.text_faint, String::new(), String::new(), 0),
        };

    let note_total = s.kernel.index.note_count();
    let transient = s
        .status_message
        .as_ref()
        .map(|(m, _)| m.clone())
        .unwrap_or_default();

    let backlinks_pill = k.interactive(
        row()
            .key("status-backlinks-btn")
            .chip(&t.statusbar.chip)
            .gap(theme.sp(Space::S2))
            .center_y()
            .child(icon(&icons::LINK, t.statusbar.chip.icon).color(theme.accent))
            .child(
                text(format!("{backlinks_count} backlinks"))
                    .font(k.ty.small)
                    .color(c.text_muted),
            )
            .on_press(|s: &mut AppState, tx: &mut Tx| {
                s.execute_command(core_commands::TOGGLE_BACKLINKS, tx)
            }),
    );

    let mut left_group = row()
        .gap(t.statusbar.group_gap)
        .center_y()
        .shrink()
        .min_w(0.0)
        .child(
            row()
                .gap(t.statusbar.chip.gap)
                .center_y()
                .child(
                    rune::el()
                        .size(t.statusbar.dot, t.statusbar.dot)
                        .radius(t.statusbar.dot / 2.0)
                        .fill(sync_color),
                )
                .child(text(sync_label).font(k.ty.small_medium).color(c.text_muted)),
        )
        .child(
            text(format!("{note_total} notes"))
                .font(k.ty.small)
                .color(c.text_faint),
        );

    for slot in s.kernel.slots.by_location(SlotLocation::StatusBarLeft) {
        if let Some(node) = &slot.rendered {
            left_group = left_group.child(plugin_ui::render_ui_node(
                node,
                &slot.plugin_id,
                &slot.slot_id,
                &format!("sbl-{}-{}", slot.plugin_id, slot.slot_id),
                theme,
            ));
        }
    }

    if let Some(chip) = agent_access_chip(s, theme) {
        left_group = left_group.child(chip);
    }
    if let Some(chip) = agent_refusals_chip(s, theme) {
        left_group = left_group.child(chip);
    }
    if let Some(chip) = agent_web_chip(s, theme) {
        left_group = left_group.child(chip);
    }
    if let Some(chip) = agent_changes_chip(s, theme) {
        left_group = left_group.child(chip);
    }
    if let Some(chip) = proposals_chip(s, theme) {
        left_group = left_group.child(chip);
    }

    if !transient.is_empty() {
        left_group = left_group.child(
            text(transient)
                .font(k.ty.small)
                .color(theme.accent)
                .truncate(),
        );
    }

    // A shown file stands in for the editor: the note's counts and plugins' note figures
    // would describe something not on screen.
    if let Some(view) = s.main_file_view() {
        let mut about = view.kind.label().to_owned();
        if let Some(info) = view.info {
            about = format!("{about} · {}", doc_kernel::files::human_size(info.size));
        }
        return row()
            .key("status-bar")
            .w_full()
            .h(t.statusbar.bar.height)
            .px(t.statusbar.bar.padding_x)
            .center_y()
            .justify_between()
            .gap(t.statusbar.bar.gap)
            .fill(theme.backdrop(theme.status_bg))
            .rule(edges::TOP, theme.chrome_rule(), c.border_muted)
            .child(left_group)
            .child(text(about).font(k.ty.small).color(c.text_faint));
    }

    // The dashboard has no note: its counts, cursor, backlinks and plugins' note figures
    // would describe nothing on screen.
    if dashboard_shown(s, theme) {
        return row()
            .key("status-bar")
            .w_full()
            .h(t.statusbar.bar.height)
            .px(t.statusbar.bar.padding_x)
            .center_y()
            .justify_between()
            .gap(t.statusbar.bar.gap)
            .fill(theme.backdrop(theme.status_bg))
            .rule(edges::TOP, theme.chrome_rule(), c.border_muted)
            .child(left_group);
    }

    let mut right_group = row().gap(t.statusbar.group_gap).center_y();
    for slot in s.kernel.slots.by_location(SlotLocation::StatusBarRight) {
        if let Some(node) = &slot.rendered {
            right_group = right_group.child(plugin_ui::render_ui_node(
                node,
                &slot.plugin_id,
                &slot.slot_id,
                &format!("sbr-{}-{}", slot.plugin_id, slot.slot_id),
                theme,
            ));
        }
    }
    right_group = right_group
        .child(text(counts_label).font(k.ty.small).color(c.text_faint))
        .child(text(cursor_label).font(k.ty.small).color(c.text_faint))
        .child(backlinks_pill);

    row()
        .key("status-bar")
        .w_full()
        .h(t.statusbar.bar.height)
        .px(t.statusbar.bar.padding_x)
        .center_y()
        .justify_between()
        .gap(t.statusbar.bar.gap)
        .fill(theme.backdrop(theme.status_bg))
        .rule(edges::TOP, theme.chrome_rule(), c.border_muted)
        .child(left_group)
        .child(right_group)
}
