use std::path::Path;

use doc_kernel::{CommandOwner, core_commands, rank_vault_roots};
use doc_plugin_api::PluginStatus;
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, TextInput};

use crate::icons;
use crate::state::{AppState, NewItemKind, PaletteMode, VaultChange};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use crate::views::welcome::vault_display_path;
use doc_theme::{IconSize, Space};

/// Most rows a palette list shows.
const PALETTE_ROWS: usize = 18;

/// Push the open overlays. `window` is the size of the window they are drawn in (in
/// points), so overlays fit small extra windows.
pub fn push_overlays(s: &AppState, theme: &EditorTheme, window: (f32, f32), layer: &mut Vec<El>) {
    let (window_w, window_h) = window;
    if let Some(mode) = s.palette.mode {
        layer.push(palette_overlay(s, mode, theme, window_h));
    }
    if s.plugin_manager_open {
        layer.push(plugin_manager_modal(s, theme, window_w, window_h));
    }
    if s.tree.new_item.is_some() {
        layer.push(new_item_modal(s, theme));
    }
    if s.dialogs.new_vault.is_some() {
        layer.push(crate::views::new_vault::new_vault_modal(s, theme, window_h));
    }
    if s.dialogs.clip.is_some() {
        layer.push(crate::views::clip::clip_modal(s, theme));
    }
    if s.dialogs.delete.is_some() {
        layer.push(delete_confirm_modal(s, theme));
    }
    if s.dialogs.vault_change.is_some() {
        layer.push(vault_change_confirm_modal(s, theme));
    }
}

/// The tallest an overlay part may be in a window `window_h` points tall: `preferred`, or
/// less so it keeps `margin` points free (for the backdrop's padding, and for a card's
/// header when sizing its list), never below `floor`.
pub(crate) fn fit_height(preferred: f32, window_h: f32, margin: f32, floor: f32) -> f32 {
    preferred.min(window_h - margin).max(floor)
}

/// Padding around a centred modal: less in short windows (small extra windows), so the card
/// keeps most of the height.
pub(crate) fn backdrop_padding(theme: &EditorTheme, window_h: f32) -> f32 {
    let d = &theme.t.dialog;
    if window_h < d.short_window {
        d.short_margin
    } else {
        d.margin
    }
}

fn palette_overlay(s: &AppState, mode: PaletteMode, theme: &EditorTheme, window_h: f32) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    // Room above the palette: generous in the main window, little in a small extra one.
    let palette_top = (window_h * 0.12).clamp(8.0, 76.0);

    let placeholder = match mode {
        PaletteMode::QuickSwitcher => "Jump to note or type a new note name…",
        PaletteMode::CommandPalette => "Run a command…",
        PaletteMode::VaultSwitcher => "Switch to a recent vault…",
        PaletteMode::TemplatePicker => "New note from template…",
        PaletteMode::SourcePicker => "Cite a source…",
        PaletteMode::ThemePicker => "Choose a theme (Escape keeps the current one)…",
        PaletteMode::EmbedPicker => "Embed a note (Tab for its headings, Note#^ for blocks)…",
    };

    let input = TextInput::new(&s.palette.query)
        .placeholder(placeholder)
        .leading_icon(match mode {
            PaletteMode::QuickSwitcher => &icons::SEARCH,
            PaletteMode::CommandPalette => &icons::COMMAND,
            PaletteMode::VaultSwitcher => &icons::FOLDER_OPEN,
            PaletteMode::TemplatePicker => &icons::FILE_PLUS,
            PaletteMode::SourcePicker => &icons::LINK,
            PaletteMode::ThemePicker => &icons::SUN,
            PaletteMode::EmbedPicker => &icons::FILE_TEXT,
        })
        .clear_button()
        .on_edit(|s: &mut AppState| &mut s.palette.query)
        .on_change(move |s: &mut AppState, _| {
            if mode == PaletteMode::ThemePicker {
                s.theme_picker_query_changed();
            } else {
                s.palette.selected = 0;
            }
        })
        .on_key_preview(move |s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| {
            handle_palette_key(s, mode, ev, tx)
        })
        .build(k)
        .key("palette-input");

    let mut items_col = col()
        .w_full()
        .gap(t.row.spacing)
        .padding(t.popover.list_padding);

    match mode {
        PaletteMode::QuickSwitcher => {
            let matches = s.quick_switcher_items();
            let query_trim = s.palette.query.text.trim().to_string();
            let exact_exists = matches.iter().any(|m| {
                m.title.eq_ignore_ascii_case(&query_trim)
                    || m.display_path.eq_ignore_ascii_case(&query_trim)
            });

            for (idx, item) in matches.iter().take(18).enumerate() {
                let selected = idx == s.palette.selected;
                let open_path = item.rel_path.clone();
                let row_el = k.interactive(
                    row()
                        .key(format!("qs-item-{idx}"))
                        .w_full()
                        .list_row(t, selected)
                        .justify_between()
                        .center_y()
                        .gap(t.row.gap)
                        .child(
                            row()
                                .gap(t.row.inner_gap)
                                .center_y()
                                .shrink()
                                .child(icon(&icons::FILE_TEXT, t.row.icon).color(if selected {
                                    theme.accent
                                } else {
                                    c.icon_muted
                                }))
                                .child(
                                    text(item.title.clone())
                                        .font(k.ty.ui_medium)
                                        .color(c.text_base)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(item.display_path.clone())
                                .font(k.ty.small)
                                .color(c.text_faint)
                                .truncate(),
                        )
                        .on_press(move |s: &mut AppState| {
                            s.close_palette();
                            s.open_note(&open_path, None);
                        }),
                );
                items_col = items_col.child(row_el);
            }

            if !query_trim.is_empty() && !exact_exists {
                let create_idx = matches.len().min(18);
                let selected = create_idx == s.palette.selected;
                let target = query_trim.clone();
                let create_row = k.interactive(
                    row()
                        .key("qs-create-new")
                        .w_full()
                        .list_row(t, selected)
                        .gap(t.row.inner_gap)
                        .center_y()
                        .child(icon(&icons::FILE_PLUS, t.row.icon).color(theme.accent))
                        .child(
                            text(format!("Create note \"{query_trim}.md\""))
                                .font(k.ty.ui_medium)
                                .color(theme.accent)
                                .truncate(),
                        )
                        .on_press(move |s: &mut AppState, tx: &mut Tx| {
                            s.close_palette();
                            let url = format!("vault://missing/{}", urlencoding::encode(&target));
                            s.handle_preview_link(&url, tx);
                        }),
                );
                items_col = items_col.child(create_row);
            }
        }
        PaletteMode::CommandPalette => {
            let cmds = s.kernel.commands.filter(&s.palette.query.text);
            for (idx, cmd) in cmds.iter().take(18).enumerate() {
                let selected = idx == s.palette.selected;
                let cmd_id = cmd.id.clone();
                let is_plugin = matches!(cmd.owner, CommandOwner::Plugin(_));
                let mut r = row()
                    .key(format!("cmd-item-{idx}"))
                    .w_full()
                    .list_row(t, selected)
                    .justify_between()
                    .center_y()
                    .gap(t.row.gap)
                    .child(
                        row()
                            .gap(t.row.inner_gap)
                            .center_y()
                            .shrink()
                            .child(
                                row()
                                    .chip(&t.chip)
                                    .fill(if is_plugin {
                                        t.chip.accent_fill
                                    } else {
                                        t.chip.fill
                                    })
                                    .child(text(cmd.category.clone()).font(k.ty.small).color(
                                        if is_plugin {
                                            theme.accent
                                        } else {
                                            c.text_muted
                                        },
                                    )),
                            )
                            .child(
                                text(cmd.title.clone())
                                    .font(k.ty.ui)
                                    .color(c.text_base)
                                    .truncate(),
                            ),
                    );

                if !cmd.shortcut.is_empty() {
                    r = r.child(
                        row()
                            .chip(&t.chip)
                            .fill(t.chip.fill)
                            .border(t.chip.border_width, t.chip.border)
                            .child(
                                text(cmd.shortcut.clone())
                                    .font(k.ty.small)
                                    .color(c.text_muted),
                            ),
                    );
                }

                items_col = items_col.child(k.interactive(r.on_press(
                    move |s: &mut AppState, tx: &mut Tx| {
                        s.close_palette();
                        s.execute_command(&cmd_id, tx);
                    },
                )));
            }
        }
        PaletteMode::TemplatePicker => {
            items_col = template_picker_rows(s, theme, items_col);
        }
        PaletteMode::SourcePicker => {
            items_col = source_picker_rows(s, theme, items_col);
        }
        PaletteMode::EmbedPicker => {
            items_col = embed_picker_rows(s, theme, items_col);
        }
        PaletteMode::ThemePicker => {
            items_col = theme_picker_rows(s, theme, items_col);
        }
        PaletteMode::VaultSwitcher => {
            let vaults = rank_vault_roots(&s.recent_vaults, &s.palette.query.text);
            for (idx, root) in vaults.iter().take(PALETTE_ROWS).enumerate() {
                let selected = idx == s.palette.selected;
                let is_open = s.is_current_vault(root);
                let name = root
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| root.display().to_string());
                let open_path = root.clone();
                let mut r = row()
                    .key(format!("vs-item-{idx}"))
                    .w_full()
                    .list_row(t, selected)
                    .center_y()
                    .gap(t.row.gap)
                    .child(icon(&icons::FOLDER_OPEN, t.row.icon).color(if selected {
                        theme.accent
                    } else {
                        c.icon_muted
                    }))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(t.row.line_gap)
                            .child(
                                text(name)
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base)
                                    .truncate(),
                            )
                            .child(
                                text(vault_display_path(root))
                                    .font(k.ty.small)
                                    .color(c.text_faint)
                                    .truncate(),
                            ),
                    );
                if is_open {
                    r = r.child(
                        row()
                            .chip(&t.chip)
                            .fill(t.chip.fill)
                            .child(text("Open").font(k.ty.small).color(c.text_muted)),
                    );
                }
                items_col = items_col.child(k.interactive(r.on_press(move |s: &mut AppState| {
                    s.close_palette();
                    s.request_open_vault(open_path.clone());
                })));
            }

            let new_idx = vaults.len().min(PALETTE_ROWS);
            let selected = new_idx == s.palette.selected;
            let new_row = k.interactive(
                row()
                    .key("vs-new-vault")
                    .w_full()
                    .list_row(t, selected)
                    .gap(t.row.gap)
                    .center_y()
                    .child(icon(&icons::FOLDER_PLUS, t.row.icon).color(theme.accent))
                    .child(
                        text("New vault…")
                            .font(k.ty.ui_medium)
                            .color(theme.accent)
                            .truncate(),
                    )
                    .on_press(|s: &mut AppState, tx: &mut Tx| {
                        s.close_palette();
                        s.execute_command(core_commands::NEW_VAULT, tx);
                    }),
            );
            items_col = items_col.child(new_row);

            let pick_idx = vaults.len().min(PALETTE_ROWS) + 1;
            let selected = pick_idx == s.palette.selected;
            let pick_row = k.interactive(
                row()
                    .key("vs-open-folder")
                    .w_full()
                    .list_row(t, selected)
                    .gap(t.row.gap)
                    .center_y()
                    .child(icon(&icons::FOLDER_OPEN, t.row.icon).color(theme.accent))
                    .child(
                        text("Open folder as vault…")
                            .font(k.ty.ui_medium)
                            .color(theme.accent)
                            .truncate(),
                    )
                    .on_press(|s: &mut AppState, tx: &mut Tx| {
                        s.close_palette();
                        s.execute_command(core_commands::OPEN_VAULT, tx);
                    }),
            );
            items_col = items_col.child(pick_row);
        }
    }

    let modal_card = theme.float(
        col()
            .key("palette-card")
            .w(t.popover.palette_width)
            .max_w_full()
            .max_h(fit_height(
                t.popover.palette_max_height,
                window_h,
                t.dialog.fit_margin,
                t.dialog.min_height,
            ))
            .radius(t.popover.palette.radius)
            .fill(t.popover.palette.fill)
            .border(t.popover.palette.border_width, t.popover.palette.border)
            .child(
                col()
                    .w_full()
                    .padding(t.popover.palette.padding_x)
                    .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
                    .child(input),
            )
            .child(
                col()
                    .key("palette-list-scroll")
                    .w_full()
                    .max_h(fit_height(
                        t.popover.palette_list_max_height,
                        window_h,
                        palette_top + t.popover.palette_list_room,
                        t.dialog.list_min_height,
                    ))
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(items_col),
            )
            .on_press(|_: &mut AppState| {}),
    );

    col()
        .key("palette-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .pt(palette_top)
        .px(t.popover.margin_x)
        .fill(c.scrim)
        .modal_trap()
        .on_press(|s: &mut AppState| s.close_palette())
        .child(modal_card)
}

/// The vault has no templates yet: the picker offers to add the examples.
fn show_example_templates_row(s: &AppState) -> bool {
    s.kernel.list_templates().is_empty()
}

fn template_picker_row_count(s: &AppState) -> usize {
    if show_example_templates_row(s) {
        1
    } else {
        s.template_picker_items().len()
    }
}

fn template_picker_rows(s: &AppState, theme: &EditorTheme, mut items_col: El) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    if show_example_templates_row(s) {
        let folder = s.kernel.config.notes.templates_folder.display().to_string();
        let r = row()
            .key("tp-examples")
            .w_full()
            .list_row(t, s.palette.selected == 0)
            .center_y()
            .gap(t.row.gap)
            .child(icon(&icons::PLUS, t.row.icon).color(theme.accent))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(t.row.line_gap)
                    .child(
                        text("Add example templates")
                            .font(k.ty.ui_medium)
                            .color(theme.accent)
                            .truncate(),
                    )
                    .child(
                        text(format!(
                            "Meeting, Competitor, Research Question and Daily, in {folder}/"
                        ))
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .truncate(),
                    ),
            )
            .on_press(|s: &mut AppState, tx: &mut Tx| s.create_example_templates(tx));
        return items_col.child(k.interactive(r));
    }
    let templates = s.template_picker_items();
    if templates.is_empty() {
        return items_col.child(
            row().px(t.row.padding_x).py(t.row.padding_y).child(
                text("No template matches")
                    .font(k.ty.small)
                    .color(c.text_faint),
            ),
        );
    }
    for (idx, template) in templates.iter().enumerate() {
        let selected = idx == s.palette.selected;
        let destination = s
            .kernel
            .template_folder(template)
            .map(|f| format!("into {f}/"))
            .unwrap_or_default();
        let picked = template.clone();
        let r = row()
            .key(format!("tp-item-{idx}"))
            .w_full()
            .list_row(t, selected)
            .justify_between()
            .center_y()
            .gap(t.row.gap)
            .child(
                row()
                    .gap(t.row.inner_gap)
                    .center_y()
                    .shrink()
                    .min_w(0.0)
                    .child(icon(&icons::FILE_TEXT, t.row.icon).color(if selected {
                        theme.accent
                    } else {
                        c.icon_muted
                    }))
                    .child(
                        text(doc_storage::note_title(template))
                            .font(k.ty.ui_medium)
                            .color(c.text_base)
                            .truncate(),
                    ),
            )
            .child(
                text(destination)
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .truncate(),
            )
            .on_press(move |s: &mut AppState, tx: &mut Tx| s.pick_template(&picked, tx));
        items_col = items_col.child(k.interactive(r));
    }
    items_col
}

/// The embed picker's rows: notes, or a note's headings or blocks.
fn embed_picker_rows(s: &AppState, theme: &EditorTheme, mut items_col: El) -> El {
    use crate::state::embed_picker::EmbedPickKind;
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let picks = s.embed_picker_items();
    if picks.is_empty() {
        let hint = s.embed_picker_empty_text();
        return items_col.child(
            row()
                .px(t.row.padding_x)
                .py(t.row.padding_y)
                .child(text(hint).font(k.ty.small).color(c.text_faint)),
        );
    }
    for (idx, pick) in picks.into_iter().enumerate() {
        let selected = idx == s.palette.selected;
        let glyph = match pick.kind {
            EmbedPickKind::Note => &icons::FILE_TEXT,
            EmbedPickKind::Heading => &icons::HASH,
            EmbedPickKind::Block => &icons::LINK,
        };
        let r = row()
            .key(format!("embed-pick-{idx}"))
            .w_full()
            .list_row(t, selected)
            .center_y()
            .gap(t.row.gap)
            .child(icon(glyph, t.row.icon).color(if selected {
                theme.accent
            } else {
                c.icon_muted
            }))
            .child({
                // The label (a note, #heading or ^id) gives way last: the detail first. A
                // short one stays whole; a long one keeps a few words and an ellipsis.
                let label = text(pick.label.clone())
                    .font(k.ty.ui_medium)
                    .color(c.text_base);
                if pick.label.chars().count() > 28 {
                    label.truncate().shrink().min_w(t.row.icon * 8.0)
                } else {
                    label
                }
            })
            .child(col().grow(1.0))
            .child(
                text(pick.detail.clone())
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
        items_col = items_col.child(
            k.interactive(r.on_press(move |s: &mut AppState, _tx: &mut Tx| s.pick_embed(&pick))),
        );
    }
    items_col
}

/// "Cite Source…" rows: each source's title, with its site and clipped date.
fn source_picker_rows(s: &AppState, theme: &EditorTheme, mut items_col: El) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let sources = s.source_picker_items();
    if sources.is_empty() {
        let hint = if s.palette.query.text.trim().is_empty() {
            "No sources yet. Clip a web page (Clip Web Page…) to add one."
        } else {
            "No source matches"
        };
        return items_col.child(
            row()
                .px(t.row.padding_x)
                .py(t.row.padding_y)
                .child(text(hint).font(k.ty.small).color(c.text_faint)),
        );
    }
    for (idx, source) in sources.into_iter().enumerate() {
        let selected = idx == s.palette.selected;
        let host = source
            .url
            .as_deref()
            .and_then(|u| u.split_once("://"))
            .map(|(_, rest)| rest.split('/').next().unwrap_or(rest).to_owned());
        let detail = [host, source.clipped.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let r = row()
            .key(format!("src-item-{idx}"))
            .w_full()
            .list_row(t, selected)
            .center_y()
            .gap(t.row.gap)
            .child(icon(&icons::FILE_TEXT, t.row.icon).color(if selected {
                theme.accent
            } else {
                c.icon_muted
            }))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(t.row.line_gap)
                    .child(
                        text(source.title.clone())
                            .font(k.ty.ui_medium)
                            .color(c.text_base)
                            .truncate(),
                    )
                    .child(
                        text(if detail.is_empty() {
                            source.path.display().to_string()
                        } else {
                            detail
                        })
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .truncate(),
                    ),
            )
            .on_press(move |s: &mut AppState| s.cite_source(&source));
        items_col = items_col.child(k.interactive(r));
    }
    items_col
}

/// The themes, each with its name, where it comes from and a strip of its own colours; the
/// highlighted one is what the app is drawn in while the picker is open.
fn theme_picker_rows(s: &AppState, theme: &EditorTheme, mut items_col: El) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let choices = s.theme_picker_items();
    if choices.is_empty() {
        return items_col.child(
            row().px(t.row.padding_x).py(t.row.padding_y).child(
                text("No theme matches")
                    .font(k.ty.small)
                    .color(c.text_faint),
            ),
        );
    }
    let dark = s.theme_mode().is_dark();
    let chosen = s.chosen_theme_id();
    for (idx, choice) in choices.into_iter().enumerate() {
        let selected = s.look.picker_highlight.as_deref() == Some(choice.id.as_str());
        let own = s.theme_preview(&choice.id, dark);
        let swatch = |fill| {
            row()
                .w(theme.icon(IconSize::Md))
                .h(theme.icon(IconSize::Md))
                .radius(theme.radius(doc_theme::R::Sm))
                .fill(fill)
                .border(theme.hairline(), c.border_muted)
        };
        let swatches = row()
            .gap(theme.sp(Space::S1))
            .child(swatch(own.chrome_bg))
            .child(swatch(own.editor_bg))
            .child(swatch(own.kit.c.text_base))
            .child(swatch(own.accent));
        let mut r = row()
            .key(format!("theme-item-{idx}"))
            .w_full()
            .list_row(t, selected)
            .center_y()
            .gap(t.row.gap)
            .child(swatches)
            .child(
                text(choice.name.clone())
                    .font(k.ty.ui_medium)
                    .color(c.text_base)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            );
        if choice.id == chosen {
            r = r.child(
                row()
                    .chip(&t.chip)
                    .fill(t.chip.fill)
                    .child(text("In use").font(k.ty.small).color(c.text_muted)),
            );
        }
        r = r.child(text(choice.source).font(k.ty.small).color(c.text_faint));
        let id = choice.id;
        items_col = items_col.child(k.interactive(r.on_press(move |s: &mut AppState| {
            s.close_palette();
            s.select_theme(&id);
        })));
    }
    items_col
}

fn handle_palette_key(s: &mut AppState, mode: PaletteMode, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let total = match mode {
        PaletteMode::QuickSwitcher => {
            let matches = s.quick_switcher_items();
            let q = s.palette.query.text.trim();
            let exact = matches
                .iter()
                .any(|m| m.title.eq_ignore_ascii_case(q) || m.display_path.eq_ignore_ascii_case(q));
            matches.len().min(18) + usize::from(!q.is_empty() && !exact)
        }
        PaletteMode::CommandPalette => s
            .kernel
            .commands
            .filter(&s.palette.query.text)
            .len()
            .min(18),
        PaletteMode::TemplatePicker => template_picker_row_count(s),
        PaletteMode::SourcePicker => s.source_picker_items().len(),
        PaletteMode::EmbedPicker => s.embed_picker_items().len(),
        PaletteMode::ThemePicker => s.theme_picker_items().len(),
        // Recent vaults, then "New vault…" and "Open folder as vault…".
        PaletteMode::VaultSwitcher => {
            rank_vault_roots(&s.recent_vaults, &s.palette.query.text)
                .len()
                .min(PALETTE_ROWS)
                + 2
        }
    };

    match ev.key {
        Key::Escape => {
            s.close_palette();
            true
        }
        // A note's row: on to its headings.
        Key::Tab if mode == PaletteMode::EmbedPicker => s.complete_embed_pick(),
        Key::Down => {
            if total > 0 {
                s.palette.selected = (s.palette.selected + 1) % total;
                if mode == PaletteMode::ThemePicker {
                    s.theme_picker_moved();
                }
            }
            true
        }
        Key::Up => {
            if total > 0 {
                s.palette.selected = (s.palette.selected + total - 1) % total;
                if mode == PaletteMode::ThemePicker {
                    s.theme_picker_moved();
                }
            }
            true
        }
        Key::Enter => {
            match mode {
                PaletteMode::QuickSwitcher => {
                    let matches = s.quick_switcher_items();
                    let shown = matches.len().min(18);
                    if s.palette.selected < shown {
                        let path = matches[s.palette.selected].rel_path.clone();
                        s.close_palette();
                        s.open_note(&path, None);
                    } else {
                        let target = s.palette.query.text.trim().to_string();
                        if !target.is_empty() {
                            s.close_palette();
                            let url = format!("vault://missing/{}", urlencoding::encode(&target));
                            s.handle_preview_link(&url, tx);
                        }
                    }
                }
                PaletteMode::CommandPalette => {
                    let cmd_id = s
                        .kernel
                        .commands
                        .filter(&s.palette.query.text)
                        .get(s.palette.selected)
                        .map(|c| c.id.clone());
                    if let Some(id) = cmd_id {
                        s.close_palette();
                        s.execute_command(&id, tx);
                    }
                }
                PaletteMode::TemplatePicker => {
                    let templates = s.template_picker_items();
                    match templates.get(s.palette.selected) {
                        Some(template) => {
                            let template = template.clone();
                            s.pick_template(&template, tx);
                        }
                        None if show_example_templates_row(s) => s.create_example_templates(tx),
                        None => {}
                    }
                }
                PaletteMode::ThemePicker => {
                    if let Some(id) = s.look.picker_highlight.clone() {
                        s.close_palette();
                        s.select_theme(&id);
                    }
                }
                PaletteMode::SourcePicker => {
                    if let Some(source) = s.source_picker_items().get(s.palette.selected) {
                        let source = source.clone();
                        s.cite_source(&source);
                    }
                }
                PaletteMode::EmbedPicker => {
                    if let Some(pick) = s.embed_picker_items().get(s.palette.selected) {
                        let pick = pick.clone();
                        s.pick_embed(&pick);
                    }
                }
                PaletteMode::VaultSwitcher => {
                    let vaults: Vec<_> = rank_vault_roots(&s.recent_vaults, &s.palette.query.text)
                        .into_iter()
                        .take(PALETTE_ROWS)
                        .collect();
                    let selected = s.palette.selected;
                    s.close_palette();
                    match vaults.get(selected) {
                        Some(root) => s.request_open_vault(root.clone()),
                        None if selected == vaults.len() => {
                            s.execute_command(core_commands::NEW_VAULT, tx)
                        }
                        None => s.execute_command(core_commands::OPEN_VAULT, tx),
                    }
                }
            }
            true
        }
        _ => false,
    }
}

fn new_item_modal(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let Some(prompt) = &s.tree.new_item else {
        return col();
    };

    let (title, placeholder) = match (prompt.kind, &prompt.template) {
        (NewItemKind::Note, Some(template)) => (
            format!("New {}", doc_storage::note_title(template)),
            "Name of the new note",
        ),
        (NewItemKind::Note, None) => (
            "New Markdown Note".to_owned(),
            "e.g. Meeting Notes or Projects/Roadmap",
        ),
        (NewItemKind::Folder, _) => ("New Folder".to_owned(), "e.g. Design/Specs"),
    };

    let destination = if prompt.template.is_some() {
        s.template_destination(prompt)
    } else {
        prompt.parent_dir.clone()
    };
    let subtitle = match &destination {
        Some(dir) if !dir.as_os_str().is_empty() => format!("Inside {}/", dir.display()),
        _ => "At vault root".to_string(),
    };

    let input = TextInput::new(&prompt.input)
        .placeholder(placeholder)
        .on_edit_opt(|s: &mut AppState| s.tree.new_item.as_mut().map(|p| &mut p.input))
        .on_key_preview(|s: &mut AppState, ev: &KeyEvent, _| match ev.key {
            Key::Enter => {
                s.submit_new_item_dialog();
                true
            }
            Key::Escape => {
                s.tree.new_item = None;
                true
            }
            _ => false,
        })
        .build(k)
        .key("new-item-input");

    let mut card = col()
        .key("new-item-card")
        .w(t.dialog.width)
        .max_w_full()
        .surface(&t.dialog.surface)
        .gap(t.dialog.form_gap)
        .child(
            col()
                .gap(t.dialog.title_gap)
                .child(text(title).font(k.ty.body_medium).color(c.text_base))
                .child(text(subtitle).font(k.ty.small).color(c.text_muted)),
        )
        .child(input);

    if let Some(err) = &prompt.error {
        card = card.child(text(err.clone()).font(k.ty.small).color(c.danger.fg));
    }

    card = card
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(t.dialog.actions_gap)
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut AppState| s.tree.new_item = None)
                        .build(k)
                        .key("new-item-cancel"),
                )
                .child(
                    Button::new("Create")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Regular)
                        .on_press(|s: &mut AppState| s.submit_new_item_dialog())
                        .build(k)
                        .key("new-item-submit"),
                ),
        )
        .on_press(|_: &mut AppState| {});

    let card = theme.float(card);

    col()
        .key("new-item-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(c.scrim)
        .modal_trap()
        .on_press(|s: &mut AppState| s.tree.new_item = None)
        .child(card)
}

fn delete_confirm_modal(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let Some(target) = &s.dialogs.delete else {
        return col();
    };
    let name = Path::new(target).display().to_string();

    let card = theme.float(
        col()
            .key("delete-confirm-card")
            .w(t.dialog.confirm_width)
            .max_w_full()
            .surface(&t.dialog.surface)
            .child(
                row()
                    .gap(t.dialog.header_gap)
                    .center_y()
                    .child(icon(&icons::TRASH, t.dialog.icon).color(c.danger.icon))
                    .child(
                        text("Move to Trash?")
                            .font(k.ty.body_medium)
                            .color(c.text_base),
                    ),
            )
            .child(
                text(format!(
                    "\"{name}\" will be moved to your system Trash and can be restored from there."
                ))
                .font(k.ty.text_small)
                .color(c.text_muted)
                .wrap(),
            )
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .gap(t.dialog.actions_gap)
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.dialogs.delete = None)
                            .build(k)
                            .key("delete-cancel"),
                    )
                    .child(
                        Button::new("Move to Trash")
                            .variant(ButtonVariant::Danger)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.confirm_trash_entry())
                            .build(k)
                            .key("delete-confirm"),
                    ),
            )
            .on_press(|_: &mut AppState| {}),
    );

    col()
        .key("delete-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(c.scrim)
        .modal_trap()
        .on_press(|s: &mut AppState| s.dialogs.delete = None)
        .child(card)
}

/// "Stop the agent?" prompt shown before a vault switch or close while an agent is running.
fn vault_change_confirm_modal(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let Some(change) = &s.dialogs.vault_change else {
        return col();
    };
    // What leaving would stop: the agent, the terminal's programs, or both.
    let agent = s.agent_process_running();
    let terminal = s.terminal.running();
    let (stop, body) = match (agent, terminal) {
        (true, true) => (
            "Stop and",
            "The coding agent and a terminal are running in this vault. Leaving the vault stops them and clears the agent's conversation. Your notes are saved first.",
        ),
        (false, true) => (
            "Stop Terminal and",
            "A terminal is running in this vault. Leaving the vault stops its programs. Your notes are saved first.",
        ),
        _ => (
            "Stop Agent and",
            "The coding agent is running in this vault. Leaving the vault stops it and clears its conversation. Your notes are saved first.",
        ),
    };
    let (title, action) = match change {
        VaultChange::Open { root, .. } => {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| root.display().to_string());
            (format!("Switch to {name}?"), format!("{stop} Switch"))
        }
        VaultChange::Close => (
            format!("Close {}?", s.kernel.vault_name()),
            format!("{stop} Close"),
        ),
    };

    let card = theme.float(
        col()
            .key("vault-change-card")
            .w(t.dialog.width)
            .max_w_full()
            .surface(&t.dialog.surface)
            .child(
                row()
                    .gap(t.dialog.header_gap)
                    .center_y()
                    .child(icon(&icons::SPARKLE, t.dialog.icon).color(theme.accent))
                    .child(text(title).font(k.ty.body_medium).color(c.text_base)),
            )
            .child(text(body).font(k.ty.text_small).color(c.text_muted).wrap())
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .gap(t.dialog.actions_gap)
                    .child(
                        Button::new("Cancel")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.dialogs.vault_change = None)
                            .build(k)
                            .key("vault-change-cancel"),
                    )
                    .child(
                        Button::new(action)
                            .variant(ButtonVariant::Contrast)
                            .control_size(ControlSize::Regular)
                            .on_press(|s: &mut AppState| s.confirm_vault_change())
                            .build(k)
                            .key("vault-change-confirm"),
                    ),
            )
            .on_press(|_: &mut AppState| {}),
    );

    col()
        .key("vault-change-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(c.scrim)
        .modal_trap()
        .on_press(|s: &mut AppState| s.dialogs.vault_change = None)
        .child(card)
}

fn plugin_manager_modal(s: &AppState, theme: &EditorTheme, window_w: f32, window_h: f32) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let pad = backdrop_padding(theme, window_h);
    let plugins = s.plugins.list_plugins();
    let active_count = plugins
        .iter()
        .filter(|p| p.status == PluginStatus::Active)
        .count();

    let pending_trust = plugins
        .iter()
        .filter(|p| p.status == PluginStatus::PendingTrust)
        .count();
    let has_vault_plugins = plugins.iter().any(|p| p.source_label == "Vault");
    let vault_trusted = s.is_current_vault_trusted();

    let mut header_actions = row().gap(t.sp(Space::S3)).center_y();
    if pending_trust > 0 {
        header_actions = header_actions.child(
            Button::new("Trust Vault")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState, tx: &mut Tx| {
                    s.execute_command(core_commands::TRUST_VAULT_PLUGINS, tx)
                })
                .build(k)
                .key("pm-trust-vault"),
        );
    } else if has_vault_plugins && vault_trusted {
        header_actions = header_actions.child(
            Button::new("Restrict Vault")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState, tx: &mut Tx| {
                    s.execute_command(core_commands::REVOKE_VAULT_TRUST, tx)
                })
                .build(k)
                .key("pm-revoke-trust"),
        );
    }
    header_actions = header_actions
        .child(
            Button::new("Reload")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .leading(icon(&icons::REFRESH, theme.icon(IconSize::Sm)).color(c.icon_base))
                .on_press(|s: &mut AppState, tx: &mut Tx| {
                    s.execute_command(core_commands::RELOAD_PLUGINS, tx)
                })
                .build(k)
                .key("pm-reload"),
        )
        .child(
            Button::new("Close")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.plugin_manager_open = false)
                .build(k)
                .key("pm-close"),
        );

    // In a narrow window the buttons go below the title, which would otherwise shrink to
    // nothing; wider, the title gives way (and truncates) so the buttons stay on screen.
    let header = if window_w < 480.0 {
        col()
    } else {
        row().justify_between().center_y()
    };
    let header = header
        .w_full()
        .px(t.dialog.sheet_header_padding_x)
        .py(t.dialog.sheet_header_padding_y)
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .gap(t.dialog.sheet_header_gap)
        .child(
            row()
                .gap(t.dialog.header_gap)
                .center_y()
                .shrink()
                .min_w(0.0)
                .child(icon(&icons::PLUG, t.dialog.icon).color(theme.accent))
                .child(
                    col()
                        .gap(t.row.line_gap)
                        .shrink()
                        .min_w(0.0)
                        .child(
                            text("Installed Plugins (Wasm Sandbox)")
                                .font(k.ty.body_medium)
                                .color(c.text_base)
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} active of {} discovered · drop plugins into .doc-editor/plugins/",
                                active_count,
                                plugins.len()
                            ))
                            .font(k.ty.small)
                            .color(c.text_muted)
                            .truncate(),
                        ),
                ),
        )
        .child(header_actions);

    let mut list = col()
        .w_full()
        .padding(t.dialog.sheet_list_padding)
        .gap(t.dialog.sheet_list_gap);

    if plugins.is_empty() {
        list = list.child(
            col()
                .w_full()
                .surface(&t.card.empty)
                .child(
                    text("No plugins installed yet")
                        .font(k.ty.ui_medium)
                        .color(c.text_base),
                )
                .child(
                    text("Place any plugin folder containing plugin.json + plugin.wasm in <vault>/.doc-editor/plugins/ or your user config plugins folder, then click Reload.")
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap(),
                ),
        );
    } else {
        for (idx, info) in plugins.into_iter().enumerate() {
            let pid = info.manifest.id.clone();
            let is_active = info.status == PluginStatus::Active;
            let is_pending_trust = info.status == PluginStatus::PendingTrust;
            let (status_label, status_bg, status_fg) = match &info.status {
                PluginStatus::Active => ("Active", c.success.bg, c.success.fg),
                PluginStatus::Disabled => ("Disabled", c.layer_02, c.text_muted),
                PluginStatus::PendingTrust => ("Untrusted", c.warning.bg, c.warning.fg),
                PluginStatus::Faulted(_) => ("Faulted", c.danger.bg, c.danger.fg),
            };

            let mut caps_row = row().w_full().gap(t.chip.spacing).flex_wrap();
            for cap in &info.manifest.capabilities {
                caps_row = caps_row.child(
                    row()
                        .chip(&t.chip)
                        .fill(t.chip.fill)
                        .border(t.chip.border_width, t.chip.soft_border)
                        .child(text(cap.as_str()).font(k.ty.mono).color(c.text_muted)),
                );
            }

            let pid_toggle = pid.clone();
            let toggle_btn = if is_pending_trust {
                Button::new("Trust & Enable")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState, tx: &mut Tx| {
                        s.execute_command(core_commands::TRUST_VAULT_PLUGINS, tx)
                    })
                    .build(k)
                    .key(format!("pm-trust-{idx}"))
            } else {
                Button::new(if is_active { "Disable" } else { "Enable" })
                    .variant(if is_active {
                        ButtonVariant::Ghost
                    } else {
                        ButtonVariant::Contrast
                    })
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState| {
                        s.toggle_plugin_enabled(&pid_toggle, !is_active);
                    })
                    .build(k)
                    .key(format!("pm-toggle-{idx}"))
            };

            let mut card = col()
                .key(format!("pm-card-{idx}"))
                .w_full()
                .surface(&t.card.strong)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .gap(t.card.header_gap)
                        .child(
                            row()
                                .gap(t.card.title_gap)
                                .center_y()
                                .shrink()
                                .child(
                                    text(info.manifest.name.clone())
                                        .font(k.ty.ui_medium)
                                        .color(c.text_base)
                                        .truncate(),
                                )
                                .child(
                                    text(format!("v{}", info.manifest.version))
                                        .font(k.ty.small)
                                        .color(c.text_faint),
                                )
                                .child(
                                    row().pill_box(&t.pill).fill(t.pill.accent_fill).child(
                                        text(info.source_label.clone())
                                            .font(k.ty.small_medium)
                                            .color(theme.accent),
                                    ),
                                )
                                .child(row().pill_box(&t.pill).fill(status_bg).child(
                                    text(status_label).font(k.ty.small_medium).color(status_fg),
                                )),
                        )
                        .child(toggle_btn),
                );

            if !info.manifest.description.is_empty() {
                card = card.child(
                    text(info.manifest.description.clone())
                        .font(k.ty.text_small)
                        .color(c.text_muted)
                        .wrap(),
                );
            }

            if let PluginStatus::Faulted(err) = &info.status {
                card = card.child(
                    text(format!("Error: {err}"))
                        .font(k.ty.small)
                        .color(c.danger.fg)
                        .wrap(),
                );
            }

            if !info.manifest.capabilities.is_empty() {
                card = card.child(caps_row);
            }

            list = list.child(card);
        }
    }

    let modal_card = theme.float(
        col()
            .key("plugin-manager-card")
            .w(t.dialog.sheet_width)
            .max_w_full()
            .max_h(fit_height(
                t.dialog.sheet_max_height,
                window_h,
                t.dialog.fit_margin,
                t.dialog.min_height,
            ))
            .boxed(&t.dialog.surface)
            .child(header)
            .child(
                col()
                    .key("plugin-manager-scroll")
                    .w_full()
                    .max_h(fit_height(
                        t.dialog.sheet_list_max_height,
                        window_h,
                        2.0 * pad
                            + if window_w < t.dialog.narrow_window {
                                t.dialog.sheet_header_room_narrow
                            } else {
                                t.dialog.sheet_header_room
                            },
                        t.dialog.list_min_height,
                    ))
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(list),
            )
            .on_press(|_: &mut AppState| {}),
    );

    col()
        .key("plugin-manager-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .padding(pad)
        .fill(c.scrim)
        .modal_trap()
        .on_press(|s: &mut AppState| s.plugin_manager_open = false)
        .child(modal_card)
}

#[cfg(test)]
mod tests {
    use doc_storage::config::AppConfig;
    use rune::{Env, Mods, Runtime, el};

    use super::*;

    fn state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn press(s: AppState, key: Key) -> AppState {
        let mut rt = Runtime::new(s, |_, _| el(), (200.0, 100.0), Env::default());
        rt.update(|s, tx| {
            let ev = KeyEvent {
                key,
                mods: Mods::default(),
            };
            handle_palette_key(s, PaletteMode::VaultSwitcher, &ev, tx);
        });
        rt.state
    }

    #[test]
    fn the_vault_switcher_offers_a_new_vault_after_the_recent_ones() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut s = state();
        s.recent_vaults = vec![dir.path().to_path_buf()];
        s.palette.mode = Some(PaletteMode::VaultSwitcher);
        // Down from the one recent vault lands on "New vault…".
        s = press(s, Key::Down);
        assert_eq!(s.palette.selected, 1);
        s = press(s, Key::Enter);
        assert!(s.palette.mode.is_none());
        assert!(s.dialogs.new_vault.is_some());
        // Then "Open folder as vault…", then back to the top.
        s.dialogs.new_vault = None;
        s.palette.mode = Some(PaletteMode::VaultSwitcher);
        s.palette.selected = 1;
        s = press(s, Key::Down);
        assert_eq!(s.palette.selected, 2);
        s = press(s, Key::Down);
        assert_eq!(s.palette.selected, 0);
    }
}
