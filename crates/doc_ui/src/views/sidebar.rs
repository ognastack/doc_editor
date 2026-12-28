use std::path::PathBuf;

use doc_kernel::core_commands;
use doc_plugin_api::SlotLocation;
use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, FileNode, IconButton, IconButtonVariant, Menu, MenuItem,
    SegmentedControl, TextInput, Tree, TreeItem, context_menu, glyphs,
};

use crate::icons;
use crate::plugin_ui;
use crate::shortcuts::{primary, shift_primary};
use crate::state::{AppState, NewItemKind, NoteJump, SidebarMode};
use crate::style::Styled;
use crate::theme::EditorTheme;
use doc_theme::{IconSize, Space};

pub fn sidebar_view(s: &AppState, theme: &EditorTheme, layer: &mut Vec<El>) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let vault_name = s.kernel.vault_name();
    let plugin_tabs = s.kernel.slots.by_location(SlotLocation::SidebarTab);

    let mode_idx = match &s.layout.sidebar_mode {
        SidebarMode::Files => Some(0),
        SidebarMode::Search => Some(1),
        SidebarMode::Tags => Some(2),
        SidebarMode::PluginSlot { .. } => None,
    };

    let mode_switch = SegmentedControl::new(&["Files", "Search", "Tags"], mode_idx)
        .key("sidebar-mode-switch")
        .segment_key(0, "sidebar-mode-files")
        .segment_key(1, "sidebar-mode-search")
        .segment_key(2, "sidebar-mode-tags")
        .width(None)
        .on_pick(|s: &mut AppState, idx, tx| match idx {
            0 => s.layout.sidebar_mode = SidebarMode::Files,
            1 => {
                s.layout.sidebar_mode = SidebarMode::Search;
                s.vault_search.query.focused = true;
                tx.focus("vault-search-input", false);
            }
            _ => s.show_tags_panel(tx),
        })
        .build(k);

    let new_note_btn = IconButton::new(&icons::FILE_PLUS)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("New Note")
        .help(primary!("New Note (", "N", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::NEW_NOTE, tx))
        .build(k)
        .key("sidebar-new-note");

    let new_folder_btn = IconButton::new(&icons::FOLDER_PLUS)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("New Folder")
        .help("New Folder")
        .on_press(|s: &mut AppState, tx: &mut Tx| s.execute_command(core_commands::NEW_FOLDER, tx))
        .build(k)
        .key("sidebar-new-folder");

    let vault_switcher = vault_switcher_menu(s, theme, vault_name, layer);

    let vault_header = row()
        .key("sidebar-vault-header")
        .w_full()
        .px(t.sidebar.header_padding_x)
        .pt(t.sidebar.header_padding_top)
        .pb(t.sidebar.header_padding_bottom)
        .center_y()
        .justify_between()
        .gap(t.sidebar.header_gap)
        .child(vault_switcher)
        .child(
            row()
                .gap(t.toolbar.item_gap)
                .center_y()
                .child(new_note_btn)
                .child(new_folder_btn),
        );

    let body = match &s.layout.sidebar_mode {
        SidebarMode::Files => files_panel(s, theme, layer),
        SidebarMode::Search => search_panel(s, theme),
        SidebarMode::Tags => crate::views::tags_pane::tags_panel(s, theme),
        SidebarMode::PluginSlot { plugin_id, slot_id } => {
            if let Some(slot) = s.kernel.slots.find(plugin_id, slot_id) {
                let mut inner = col()
                    .w_full()
                    .padding(theme.t.sidebar.plugin_padding)
                    .gap(theme.t.sidebar.plugin_gap);
                if let Some(node) = &slot.rendered {
                    inner = inner.child(plugin_ui::render_ui_node(
                        node,
                        plugin_id,
                        slot_id,
                        &format!("sb-{plugin_id}-{slot_id}"),
                        theme,
                    ));
                }
                col()
                    .key(format!("sidebar-plugin-{plugin_id}-{slot_id}"))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(inner)
            } else {
                files_panel(s, theme, layer)
            }
        }
    };

    let mut root = col()
        .key("left-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .child(vault_header)
        .child(
            col()
                .w_full()
                .px(t.sidebar.inset)
                .pb(t.sidebar.inset_bottom)
                .child(mode_switch),
        );

    if !plugin_tabs.is_empty() {
        let mut p_row = row()
            .w_full()
            .px(t.sidebar.inset)
            .pb(t.sidebar.inset_bottom)
            .gap(t.panel.header_gap)
            .center_y();
        for slot in &plugin_tabs {
            let pid = slot.plugin_id.clone();
            let sid = slot.slot_id.clone();
            let active = matches!(
                &s.layout.sidebar_mode,
                SidebarMode::PluginSlot { plugin_id, slot_id }
                    if plugin_id == &pid && slot_id == &sid
            );
            let title = slot.title.clone();
            let pid_cb = pid.clone();
            let sid_cb = sid.clone();
            p_row = p_row.child(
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
                        s.layout.sidebar_mode = SidebarMode::PluginSlot {
                            plugin_id: pid_cb.clone(),
                            slot_id: sid_cb.clone(),
                        };
                    })
                    .build(k)
                    .key(format!("sidebar-plugin-tab-{pid}-{sid}")),
            );
        }
        root = root.child(p_row);
    }

    root.child(body)
}

fn node_label(n: &FileNode<()>) -> &str {
    &n.name
}

fn files_panel(s: &AppState, theme: &EditorTheme, layer: &mut Vec<El>) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let row_query = s.tree.filter.text.trim().to_lowercase();

    let filter = TextInput::new(&s.tree.filter)
        .placeholder("Filter files…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .on_edit(|s: &mut AppState| &mut s.tree.filter)
        .on_change(|s: &mut AppState, _| {
            let q = s.tree.filter.text.trim().to_lowercase();
            if q.is_empty() {
                s.tree.model.clear_filter();
            } else {
                s.tree
                    .model
                    .filter(move |n| n.name.to_lowercase().contains(&q));
            }
        })
        .build(k)
        .key("tree-filter-input");

    let tree = Tree::new(
        |s: &AppState| &s.tree.model,
        |s: &mut AppState| &mut s.tree.model,
        node_label,
    )
    .name("Vault Files")
    .open_on_click(true)
    .row(move |n, r| TreeItem::file(n, r).highlight(row_query.clone()))
    .scroll_bar(true)
    .on_open(|s: &mut AppState, id, _| {
        let is_dir = s.tree.model.get(id).map(|n| n.dir).unwrap_or(false);
        if !is_dir {
            // Notes open in the editor; other files show in its place.
            s.open_file(&PathBuf::from(id));
        }
    })
    .on_rename(|s: &mut AppState, id, new_name, _| {
        s.commit_tree_rename(id, new_name);
    })
    .on_menu(|s: &mut AppState, id, point, _| {
        s.tree.background_menu = None;
        s.tree.menu = Some((id.to_owned(), point));
    })
    .on_background_menu(|s: &mut AppState, point, _| {
        s.tree.menu = None;
        s.tree.background_menu = Some(point);
    });
    // The dashboard has no note open: the file last opened isn't shown as the current one.
    let tree = if crate::views::shell::dashboard_shown(s, theme) {
        let mut style = rune_kit::TreeStyle::from_kit(k);
        style.selected = rune::Color::TRANSPARENT;
        tree.style(style)
    } else {
        tree
    };
    let tree = tree.build(s, k).grow(1.0).min_h(0.0);

    let panel = col()
        .key("files-panel")
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .px(t.sidebar.body_padding)
        .pb(t.sidebar.body_padding)
        .gap(t.sidebar.body_gap)
        .child(filter)
        .child(tree);

    let target_id = s
        .tree
        .menu
        .as_ref()
        .map(|(id, _)| id.clone())
        .unwrap_or_default();
    let is_dir = s.tree.model.get(&target_id).map(|n| n.dir).unwrap_or(false);
    let parent_for_new = if is_dir {
        Some(PathBuf::from(&target_id))
    } else {
        PathBuf::from(&target_id)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
    };

    let new_note_parent = parent_for_new.clone();
    let template_parent = parent_for_new.clone();
    let new_folder_parent = parent_for_new;
    let rename_id = target_id.clone();
    let copy_id = target_id.clone();
    let window_id = target_id.clone();
    let trash_id = target_id;

    let mut item_menu = context_menu(
        "vault-tree-item-menu",
        panel,
        s.tree.menu.as_ref().map(|(_, p)| *p),
    );
    if !is_dir {
        item_menu = item_menu
            .item(MenuItem::new("Open in New Window").on_select_tx(
                move |s: &mut AppState, _: &mut Tx| {
                    s.tree.menu = None;
                    s.open_file_window(&PathBuf::from(&window_id));
                },
            ))
            .separator();
    }
    let panel = item_menu
        .item(
            MenuItem::new("New Note Here").on_select_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.tree.menu = None;
                s.open_new_item_dialog(NewItemKind::Note, new_note_parent.clone());
                tx.focus("new-item-input", false);
            }),
        )
        .item(MenuItem::new("New Note from Template…").on_select_tx(
            move |s: &mut AppState, tx: &mut Tx| {
                s.tree.menu = None;
                s.open_template_picker(template_parent.clone(), tx);
            },
        ))
        .item(MenuItem::new("New Folder Here").on_select_tx(
            move |s: &mut AppState, tx: &mut Tx| {
                s.tree.menu = None;
                s.open_new_item_dialog(NewItemKind::Folder, new_folder_parent.clone());
                tx.focus("new-item-input", false);
            },
        ))
        .item(
            MenuItem::new("Rename").on_select_tx(move |s: &mut AppState, _| {
                s.tree.menu = None;
                if let Some(node) = s.tree.model.get(&rename_id) {
                    let name = node.name.clone();
                    if node.dir {
                        s.tree.model.begin_edit(&rename_id, name);
                    } else {
                        s.tree.model.begin_edit_stem(&rename_id, name);
                    }
                }
            }),
        )
        .item(MenuItem::new("Copy Relative Path").on_select_tx(
            move |s: &mut AppState, tx: &mut Tx| {
                tx.copy(&copy_id);
                s.tree.menu = None;
                s.set_status(format!("Copied {copy_id}"));
            },
        ))
        .item(
            MenuItem::new("Move to Trash").on_select_tx(move |s: &mut AppState, _| {
                s.tree.menu = None;
                s.dialogs.delete = Some(PathBuf::from(&trash_id));
            }),
        )
        .on_close(|s: &mut AppState| s.tree.menu = None)
        .build(k, layer)
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0);

    context_menu("vault-tree-bg-menu", panel, s.tree.background_menu)
        .item(
            MenuItem::new("New Note").on_select_tx(|s: &mut AppState, tx: &mut Tx| {
                s.tree.background_menu = None;
                s.open_new_item_dialog(NewItemKind::Note, None);
                tx.focus("new-item-input", false);
            }),
        )
        .item(MenuItem::new("New Note from Template…").on_select_tx(
            |s: &mut AppState, tx: &mut Tx| {
                s.tree.background_menu = None;
                s.open_template_picker(None, tx);
            },
        ))
        .item(
            MenuItem::new("New Folder").on_select_tx(|s: &mut AppState, tx: &mut Tx| {
                s.tree.background_menu = None;
                s.open_new_item_dialog(NewItemKind::Folder, None);
                tx.focus("new-item-input", false);
            }),
        )
        .on_close(|s: &mut AppState| s.tree.background_menu = None)
        .build(k, layer)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
}

fn search_panel(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let search_input = TextInput::new(&s.vault_search.query)
        .placeholder("Search across vault…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .on_edit(|s: &mut AppState| &mut s.vault_search.query)
        .on_change(|s: &mut AppState, _| s.trigger_vault_search())
        .build(k)
        .key("vault-search-input");

    let case_btn = Button::new("Aa")
        .variant(if s.vault_search.case_sensitive {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .help("Match Case")
        .on_press(|s: &mut AppState| {
            s.vault_search.case_sensitive = !s.vault_search.case_sensitive;
            s.trigger_vault_search();
        })
        .build(k)
        .key("vault-search-case");

    let total_hits: usize = s.vault_search.results.iter().map(|f| f.matches.len()).sum();
    let summary = if s.vault_search.in_flight {
        "Searching…".to_string()
    } else if s.vault_search.query.text.trim().is_empty() {
        "Type to search all .md notes".to_string()
    } else {
        format!(
            "{} matches in {} notes",
            total_hits,
            s.vault_search.results.len()
        )
    };

    let mut list = col()
        .w_full()
        .gap(t.sidebar.result_spacing)
        .pb(t.panel.padding);
    for (fi, file_res) in s.vault_search.results.iter().enumerate() {
        let mut group = col()
            .key(format!("search-file-{fi}"))
            .w_full()
            .gap(t.sidebar.result_gap)
            .child(
                row()
                    .w_full()
                    .gap(t.sidebar.result_title_gap)
                    .center_y()
                    .child(icon(&icons::FILE_TEXT, t.sidebar.result_icon).color(theme.accent))
                    .child(
                        text(file_res.title.clone())
                            .font(k.ty.ui_medium)
                            .color(c.text_base)
                            .truncate(),
                    )
                    .child(
                        text(format!("({})", file_res.matches.len()))
                            .font(k.ty.small)
                            .color(c.text_faint),
                    ),
            );

        for (mi, m) in file_res.matches.iter().take(12).enumerate() {
            let path = file_res.rel_path.clone();
            let line_no = m.line;
            let row_el = k.interactive(
                row()
                    .key(format!("search-hit-{fi}-{mi}"))
                    .w_full()
                    .surface(&t.sidebar.hit)
                    .center_y()
                    .child(
                        text(format!("{line_no}"))
                            .font(k.ty.small)
                            .color(c.text_faint)
                            .min_w(t.sidebar.hit_line_width),
                    )
                    .child(
                        text(m.text.trim().to_string())
                            .font(k.ty.small)
                            .color(c.text_muted)
                            .truncate(),
                    )
                    .on_press(move |s: &mut AppState, tx: &mut Tx| {
                        s.open_note_and_scroll(&path, Some(NoteJump::Line(line_no)), tx);
                    }),
            );
            group = group.child(row_el);
        }

        list = list.child(group);
    }

    col()
        .key("search-panel")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(t.sidebar.body_padding)
        .pb(t.sidebar.body_padding)
        .gap(t.sidebar.body_gap)
        .child(
            row()
                .w_full()
                .gap(t.sidebar.header_gap)
                .center_y()
                .child(col().grow(1.0).min_w(0.0).child(search_input))
                .child(case_btn),
        )
        .child(
            text(summary)
                .font(k.ty.small)
                .color(c.text_faint)
                .px(theme.sp(Space::S1)),
        )
        .child(
            col()
                .key("vault-search-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

/// Most recent vaults listed in the sidebar switcher menu.
const MENU_RECENT_VAULTS: usize = 8;

/// The vault name in the sidebar header: pressing it opens a menu of recent vaults, "Open
/// Folder as Vault…" and "Close Vault".
fn vault_switcher_menu(
    s: &AppState,
    theme: &EditorTheme,
    vault_name: String,
    layer: &mut Vec<El>,
) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;

    let trigger = k.interactive(
        row()
            .key("sidebar-vault-switcher")
            .shrink()
            .min_w(0.0)
            .px(t.sidebar.switcher.padding_x)
            .py(t.sidebar.switcher.padding_y)
            .ml(-t.sidebar.switcher.padding_x)
            .radius(t.sidebar.switcher.radius)
            .gap(t.sidebar.switcher.gap)
            .center_y()
            .fill(if s.vault_menu_open {
                t.sidebar.switcher.fill
            } else {
                rune::Color::TRANSPARENT
            })
            .help(shift_primary!("Switch Vault (", "O", ")"))
            .child(
                text(vault_name)
                    .font(k.ty.ui_medium)
                    .color(c.text_base)
                    .truncate(),
            )
            .child(icon(&glyphs::CHEVRON_DOWN, t.sidebar.switcher_icon).color(c.icon_muted))
            .on_press(|s: &mut AppState| {
                s.vault_menu_open = !s.vault_menu_open;
                if s.vault_menu_open {
                    s.refresh_recent_vaults();
                }
            }),
    );

    let mut menu = Menu::new("vault-switcher")
        .label("Switch vault")
        .trigger(trigger)
        .open(s.vault_menu_open)
        .min_width(240.0)
        .max_width(360.0)
        .on_close(|s: &mut AppState| s.vault_menu_open = false);
    if !s.vault_menu_open {
        // Closed: only the trigger is built, so the sidebar never walks the recent list.
        return menu.build(k, layer);
    }

    let recent = &s.recent_vaults[..s.recent_vaults.len().min(MENU_RECENT_VAULTS)];
    if !recent.is_empty() {
        menu = menu.group_label("Recent Vaults");
        for (idx, root) in recent.iter().enumerate() {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| root.display().to_string());
            let target = root.clone();
            let mut item = MenuItem::new(name)
                .key(format!("vault-switcher-recent-{idx}"))
                .description(crate::views::welcome::vault_display_path(root))
                .on_select(move |s: &mut AppState| s.request_open_vault(target.clone()));
            if s.is_current_vault(root) {
                item = item.checked(true);
            }
            menu = menu.item(item);
        }
        menu = menu.separator();
    }

    menu.item(
        MenuItem::new("New Vault…")
            .key("vault-switcher-new")
            .icon(&icons::FOLDER_PLUS)
            .on_select_tx(|s: &mut AppState, tx: &mut Tx| {
                s.execute_command(core_commands::NEW_VAULT, tx)
            }),
    )
    .item(
        MenuItem::new("Open Folder as Vault…")
            .key("vault-switcher-open-folder")
            .icon(&icons::FOLDER_OPEN)
            .on_select_tx(|s: &mut AppState, tx: &mut Tx| {
                s.execute_command(core_commands::OPEN_VAULT, tx)
            }),
    )
    .item(
        MenuItem::new("Switch Vault…")
            .key("vault-switcher-palette")
            .icon(&icons::SEARCH)
            .shortcut(shift_primary!("O"))
            .on_select_tx(|s: &mut AppState, tx: &mut Tx| {
                s.execute_command(core_commands::SWITCH_VAULT, tx)
            }),
    )
    .separator()
    .item(
        MenuItem::new("Close Vault")
            .key("vault-switcher-close")
            .on_select(|s: &mut AppState| s.request_close_vault()),
    )
    .build(k, layer)
}
