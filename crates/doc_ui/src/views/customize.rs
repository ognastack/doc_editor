//! The Customize window: the theme in use (or a style snippet), value by value. The toolbar
//! says what is edited (a dropdown of the theme and the snippets), which mode's values, and
//! whether the edits are saved; on the left the groups to narrow the list to and the theme in
//! miniature; on the right a search over keys and what they are for (every group), then each
//! value with its editor, where it comes from, a reset, and a warning when text would be hard
//! to read.
//!
//! The window draws itself with the theme as it was when it opened
//! ([`AppState::customize_chrome_theme`]): an edit shows in the main window and the preview,
//! never in the editor's own controls, so a bad value can't make the editor unreadable.

use doc_kernel::themes::Editable;
use doc_theme::{IconSize, R, Scale, Space};
use rune::{El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, Kit, SegmentedControl, SegmentedLook,
    SegmentedMetrics, Select, SelectOption, State, Switch, TextInput,
};

use crate::icons;
use crate::state::AppState;
use crate::state::customize::{
    Editor, Item, SECTIONS, TokenRow, ValueFrom, group_title, matches_in, section_of,
};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;

/// The window's root key.
pub const CUSTOMIZE_KEY: &str = "customize-window";

/// Draws the Customize window, with `theme` the window's own look (see the module's doc).
pub fn customize_view(s: &AppState, theme: &EditorTheme) -> El {
    let c = &theme.kit.c;
    let cards = theme.cards();
    let gutter = theme.gutter();
    let mut layer = Vec::new();
    let mut root = col()
        .key(CUSTOMIZE_KEY)
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.backdrop(theme.editor_bg))
        .child(toolbar(s, theme, &mut layer));
    for banner in banners(s, theme) {
        root = root.child(if cards {
            row().w_full().px(gutter).pb(gutter).child(
                banner
                    .radius(theme.t.panel.card_radius)
                    .clip_rounded(theme.t.panel.card_radius),
            )
        } else {
            banner
        });
    }
    let main = col()
        .key("customize-main")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(theme.editor_bg)
        .child(search_bar(s, theme))
        .child(list(s, theme));
    let main = if cards {
        theme.pane(main)
    } else {
        main.rule(edges::LEFT, theme.hairline(), c.border_muted)
    };
    let body = row()
        .key("customize-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(gutter)
        .px(gutter)
        .pb(gutter)
        .child(nav(s, theme))
        .child(main);
    let mut root = root.child(body);
    for overlay in layer {
        root = root.child(overlay);
    }
    root
}

/// The kit the window's switches and segmented controls are drawn with: in the light mode a
/// darker off track and segment track, so an off switch and the chosen segment stand out
/// (only here: Classic elsewhere is drawn as it always was).
fn window_kit(theme: &EditorTheme) -> Kit {
    let mut k = theme.kit.clone();
    if !theme.kit.dark {
        let c = &theme.kit.c;
        k.c.layer_04 = c.border_strong;
        k.metrics.segmented_look = Some(SegmentedLook {
            track_fill: c.border_base,
            track_border_color: c.border_strong,
            indicator_border_color: c.border_strong,
            inactive_ink: c.text_base,
            ..SegmentedLook::kit(&theme.kit)
        });
    }
    k
}

fn toolbar(s: &AppState, theme: &EditorTheme, layer: &mut Vec<El>) -> El {
    let k = &theme.kit;
    let wk = window_kit(theme);
    let c = &k.c;
    let session = s.customize.session.as_ref();
    let can_undo = session.is_some_and(|x| x.can_undo());
    let can_redo = session.is_some_and(|x| x.can_redo());
    let changed = session.is_some_and(|x| x.changed_since_opened());
    let dark = s.customize_dark();
    let mode = SegmentedControl::new(&["Light", "Dark"], Some(usize::from(dark)))
        .key("customize-mode")
        .label("Editing the values of the mode")
        .help(0, "Show and edit the light mode's values")
        .help(1, "Show and edit the dark mode's values")
        .fit()
        .on_pick(|s: &mut AppState, idx, _| s.customize_set_mode(idx == 1))
        .build(&wk);
    let action = |label: &'static str, help: &'static str, enabled: bool, key: &'static str| {
        Button::new(label)
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help(help)
            .disabled(!enabled)
            .build(k)
            .key(key)
    };
    let undo = action(
        "Undo",
        "Undo the last edit (⌘Z)",
        can_undo,
        "customize-undo",
    )
    .on_press(|s: &mut AppState| s.customize_undo());
    let redo = action(
        "Redo",
        "Redo the edit undone (⇧⌘Z)",
        can_redo,
        "customize-redo",
    )
    .on_press(|s: &mut AppState| s.customize_redo());
    let revert = action(
        "Revert",
        "Go back to the file as it was when you opened Customize",
        changed,
        "customize-revert",
    )
    .on_press(|s: &mut AppState| s.customize_revert_all());
    let mut bar = row()
        .key("customize-toolbar")
        .w_full()
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S4))
        .gap(theme.sp(Space::S3))
        .center_y()
        .rule(edges::BOTTOM, theme.chrome_rule(), c.border_muted)
        .child(text("Customize").font(k.ty.body_medium).color(c.text_base))
        .child(target_picker(s, theme, layer))
        .child(row().grow(1.0).min_w(0.0));
    if let Some(status) = save_status(s, theme) {
        bar = bar.child(status);
    }
    bar.child(undo)
        .child(redo)
        .child(revert)
        .child(
            row()
                .w(theme.hairline())
                .h(theme.sp(Space::S8))
                .fill(c.border_muted),
        )
        .child(
            text("Editing")
                .font(k.ty.small)
                .color(c.text_muted)
                .a11y_hidden(),
        )
        .child(mode)
}

/// The dropdown in the toolbar: the theme in use, or one of the snippets.
fn target_picker(s: &AppState, theme: &EditorTheme, layer: &mut Vec<El>) -> El {
    let k = &theme.kit;
    let theme_name = s
        .look
        .registry
        .get(&s.chosen_theme_id())
        .map(|e| e.name())
        .unwrap_or_default();
    let mut options = vec![SelectOption::new("theme", format!("Theme · {theme_name}"))];
    for st in s.look.registry.styles() {
        options.push(SelectOption::new(
            format!("snippet:{}", st.id),
            format!("Snippet · {}", st.name()),
        ));
    }
    let current = match &s.customize.snippet {
        Some(id) => format!("snippet:{id}"),
        None => "theme".to_owned(),
    };
    Select::options("customize-target", options)
        .current(Some(&current))
        .label("What to edit")
        .help("Edit the theme in use, or one of your style snippets")
        .control_size(ControlSize::Small)
        .open_state(&s.customize.target_picker, |s: &mut AppState| {
            &mut s.customize.target_picker
        })
        .on_choose(|s: &mut AppState, id, _| {
            s.customize_snippet(id.strip_prefix("snippet:"));
        })
        .build(k, layer)
}

/// Whether the edits are saved, as a status pill (not a button): saving, saved, or why not.
fn save_status(s: &AppState, theme: &EditorTheme) -> Option<El> {
    let k = &theme.kit;
    let c = &k.c;
    let session = s.customize.session.as_ref()?;
    let (label, ink, help) = if session.conflict().is_some() {
        (
            "Not saved: changed on disk",
            c.warning.fg,
            "The file changed on disk while you edited it: choose above",
        )
    } else if session.failure().is_some() {
        (
            "Not saved",
            c.danger.fg,
            "The file couldn't be written; it is tried again with your next edit",
        )
    } else if session.unsaved() {
        ("Saving…", c.text_muted, "Edits are written once you pause")
    } else if session.changed_since_opened() {
        ("Saved", c.success.fg, "Your edits are in the file")
    } else {
        (
            "Saves as you go",
            c.text_faint,
            "Edits are written to the file as you make them",
        )
    };
    Some(
        row()
            .key("customize-saved")
            .px(theme.sp(Space::S3))
            .py(theme.sp(Space::Hair))
            .gap(theme.sp(Space::S2))
            .center_y()
            .radius(theme.radius(R::Full))
            .border(theme.hairline(), c.border_muted)
            .role("status")
            .label(label)
            .help(help)
            .child(
                el().size(theme.sp(Space::S3), theme.sp(Space::S3))
                    .radius(theme.radius(R::Full))
                    .fill(ink),
            )
            .child(text(label).font(k.ty.small).color(c.text_muted)),
    )
}

/// What a banner says, its look, and its buttons.
fn banner_bar(theme: &EditorTheme, key: &str, warn: bool, message: String, buttons: Vec<El>) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let tone = if warn { &c.warning } else { &c.info };
    let mut bar = row()
        .key(key.to_owned())
        .w_full()
        .px(t.banner.padding_x)
        .py(t.banner.slim_padding_y)
        .gap(t.banner.gap)
        .center_y()
        .fill(tone.bg)
        .rule(edges::BOTTOM, theme.hairline(), tone.border)
        .child(
            icon(
                if warn {
                    &icons::CALLOUT_WARNING
                } else {
                    &icons::CALLOUT_INFO
                },
                t.banner.icon,
            )
            .color(tone.icon),
        )
        .child(
            text(message)
                .font(k.ty.small_medium)
                .color(tone.fg)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
    for b in buttons {
        bar = bar.child(b);
    }
    bar
}

/// Why the values can't be edited, and what to do (duplicate a built-in theme, allow the
/// vault's own); a conflict with the file on disk; a write that failed; a snippet that is
/// off; the vault's theme being edited.
fn banners(s: &AppState, theme: &EditorTheme) -> Vec<El> {
    let k = &theme.kit;
    let button = |label: &'static str, variant: ButtonVariant, key: &'static str| {
        Button::new(label)
            .variant(variant)
            .control_size(ControlSize::Small)
            .build(k)
            .key(key)
    };
    let mut out = Vec::new();
    match s.customize_editability() {
        Editable::File(_) => {}
        e @ (Editable::BuiltIn | Editable::Plugin) => {
            let name = s.customize_target_name();
            let plugin = match s.look.registry.get(&s.chosen_theme_id()).map(|t| &t.source) {
                Some(doc_kernel::themes::ThemeSource::Plugin { name, .. }) => Some(name.clone()),
                _ => None,
            };
            let why = match (e, plugin) {
                (Editable::BuiltIn, _) => "is built in".to_owned(),
                (_, Some(plugin)) => format!("comes from the plugin {plugin}"),
                _ => "comes from a plugin".to_owned(),
            };
            out.push(banner_bar(
                theme,
                "customize-banner",
                false,
                format!("{name} {why}, so its values are shown, not edited."),
                vec![
                    button(
                        "Duplicate to edit",
                        ButtonVariant::Submit,
                        "customize-duplicate",
                    )
                    .help("Make your own copy of this theme and edit that")
                    .on_press(|s: &mut AppState| {
                        match s.duplicate_current_theme() {
                            Ok(_) => s.ensure_customize_session(),
                            Err(e) => s.set_status(e),
                        }
                    }),
                ],
            ));
        }
        Editable::VaultLocked => out.push(banner_bar(
            theme,
            "customize-banner",
            false,
            "This theme belongs to the vault: edits are saved in the vault, for everyone who \
             opens it."
                .into(),
            vec![
                button(
                    "Edit the vault's theme",
                    ButtonVariant::Neutral,
                    "customize-allow-vault",
                )
                .on_press(|s: &mut AppState| s.allow_vault_theme_edits()),
            ],
        )),
        Editable::Missing => out.push(banner_bar(
            theme,
            "customize-banner",
            false,
            "There is nothing to edit here.".into(),
            Vec::new(),
        )),
    }
    if s.customize_edits_vault_theme() {
        out.push(banner_bar(
            theme,
            "customize-vault-banner",
            false,
            "You are editing this vault's own theme: edits are saved in the vault.".into(),
            vec![
                button(
                    "Stop editing the vault's theme",
                    ButtonVariant::Neutral,
                    "customize-stop-vault",
                )
                .on_press(|s: &mut AppState| s.stop_vault_theme_edits()),
            ],
        ));
    }
    if let Some(session) = &s.customize.session
        && session.conflict().is_some()
    {
        out.push(banner_bar(
            theme,
            "customize-conflict",
            true,
            format!(
                "{} changed on disk while you edited it. Keep your edits (written over it), or \
                 take the file's (Undo brings yours back)?",
                session.shown
            ),
            vec![
                button("Keep mine", ButtonVariant::Submit, "customize-keep-mine")
                    .on_press(|s: &mut AppState| s.customize_keep_mine()),
                button(
                    "Take theirs",
                    ButtonVariant::Neutral,
                    "customize-take-theirs",
                )
                .on_press(|s: &mut AppState| s.customize_take_theirs()),
            ],
        ));
    }
    if let Some(notice) = &s.customize.notice {
        out.push(banner_bar(
            theme,
            "customize-notice",
            true,
            notice.clone(),
            Vec::new(),
        ));
    }
    if let Some(id) = s.customize.snippet.clone()
        && !s.kernel.config.appearance.styles.contains(&id)
    {
        out.push(banner_bar(
            theme,
            "customize-snippet-off",
            false,
            "This snippet is off, so its values don't show in the app.".into(),
            vec![
                button(
                    "Use this snippet",
                    ButtonVariant::Neutral,
                    "customize-use-snippet",
                )
                .on_press(move |s: &mut AppState| s.toggle_style(&id)),
            ],
        ));
    }
    out
}

/// The groups by section (arrow keys move among them), and the theme in miniature below.
fn nav(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let ct = &theme.t.customize;
    let model = s.customize_rows();
    let searching = !s.customize.query.text.trim().is_empty();
    let current = if searching {
        None
    } else {
        s.customize.group.as_deref()
    };
    let item = |key: String, label: String, picked: bool, on: Option<String>| {
        let e = row()
            .key(key)
            .w_full()
            .px(theme.sp(Space::S3))
            .py(theme.sp(Space::S1))
            .radius(theme.t.row.radius)
            .fill(if picked {
                theme.t.row.selected_fill
            } else {
                rune::Color::TRANSPARENT
            })
            .child(
                text(label)
                    .font(if picked {
                        k.ty.small_medium
                    } else {
                        k.ty.small
                    })
                    .color(if picked { c.text_base } else { c.text_muted })
                    .truncate(),
            )
            .role("radio")
            .checked(picked)
            .focusable(true)
            .on_press(move |s: &mut AppState| {
                s.customize.group = on.clone();
                // Picking a group leaves the search.
                s.customize.query = TextEdit::default();
            });
        k.interactive(e)
    };
    let heading = |label: &str| {
        text(label.to_owned())
            .font(k.ty.small_medium)
            .color(c.text_faint)
            .pt(theme.sp(Space::S3))
            .px(theme.sp(Space::S3))
            .a11y_hidden()
    };
    let mut groups = col()
        .key("customize-groups")
        .w_full()
        .gap(theme.sp(Space::Hair))
        .role("radiogroup")
        .label("Groups")
        .focus_group()
        .child(item(
            "customize-group-all".into(),
            "All values".into(),
            current.is_none(),
            None,
        ));
    for (si, (title, _)) in SECTIONS.iter().enumerate() {
        let in_section: Vec<&String> = model
            .groups
            .iter()
            .filter(|(g, _)| section_of(g) == si)
            .map(|(g, _)| g)
            .collect();
        // A section of one group of its own name needs no heading.
        let alone = in_section.len() == 1 && group_title(in_section[0]) == *title;
        for (n, g) in in_section.into_iter().enumerate() {
            if n == 0 && !alone {
                groups = groups.child(heading(title));
            }
            groups = groups.child(item(
                format!("customize-group-{g}"),
                group_title(g),
                current == Some(g.as_str()),
                Some(g.clone()),
            ));
        }
    }

    let dark = s.customize_dark();
    // The theme as edited, live (the window's own look stays as it was).
    let own = if dark == s.theme_mode().is_dark() {
        s.theme()
    } else {
        s.theme_preview(&s.chosen_theme_id(), dark)
    };
    let preview = col()
        .key("customize-preview")
        .w_full()
        .gap(theme.sp(Space::S2))
        .px(theme.sp(Space::S3))
        .py(theme.sp(Space::S3))
        .rule(edges::TOP, theme.hairline(), c.border_muted)
        .child(
            text("Preview, as edited")
                .font(k.ty.small_medium)
                .color(c.text_faint),
        )
        .child(crate::views::appearance::mock_up(
            &own,
            ct.preview_width,
            ct.preview_height,
        ));
    let nav = col()
        .key("customize-nav")
        .w(ct.nav_width)
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .child(
            col()
                .key("customize-nav-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(theme.sp(Space::S2))
                .py(theme.sp(Space::S3))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_edge_fade(theme.sp(Space::S12))
                .child(groups),
        )
        .child(preview);
    theme.pane(nav)
}

fn search_bar(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let wk = window_kit(theme);
    let c = &k.c;
    let items = s.customize_items();
    let count = items.iter().filter(|i| matches!(i, Item::Row(_))).count();
    let searching = !s.customize.query.text.trim().is_empty();
    let count_text = match (count, searching) {
        (1, true) => "1 match in every group".to_owned(),
        (n, true) => format!("{n} matches in every group"),
        (1, false) => "1 value".to_owned(),
        (n, false) => format!("{n} values"),
    };
    let mut bar = row()
        .key("customize-search-bar")
        .w_full()
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S3))
        .gap(theme.sp(Space::S4))
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(
            TextInput::new(&s.customize.query)
                .placeholder("Search every value by name or what it is for")
                .label("Search values")
                .leading_icon(&icons::SEARCH)
                .clear_button()
                .clear_button_label("Clear the search")
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.customize.query)
                .on_action(|s: &mut AppState, _: &mut Tx| s.customize.query = TextEdit::default())
                .build(k)
                .key("customize-search")
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            text(count_text)
                .font(k.ty.small)
                .color(c.text_faint)
                .key("customize-count"),
        );
    if let Some(id) = s.customize.snippet.clone() {
        let on = s.kernel.config.appearance.styles.contains(&id);
        bar = bar
            .child(
                Switch::new(s.customize.show_unset)
                    .label("Show all values (to add one)")
                    .control_size(ControlSize::Small)
                    .on_toggle(|s: &mut AppState| s.customize.show_unset = !s.customize.show_unset)
                    .build(&wk)
                    .key("customize-show-unset"),
            )
            .child(
                Switch::new(on)
                    .label("Use this snippet")
                    .control_size(ControlSize::Small)
                    .on_toggle(move |s: &mut AppState| s.toggle_style(&id))
                    .build(&wk)
                    .key("customize-snippet-on"),
            );
    }
    bar
}

/// Every value the search lets through, under sticky group headings; only the rows on screen
/// are built.
fn list(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let ct = &theme.t.customize;
    let items = s.customize_items();
    if items.is_empty() {
        let query = s.customize.query.text.trim().to_owned();
        let mut empty = col()
            .key("customize-empty")
            .w_full()
            .grow(1.0)
            .padding(theme.sp(Space::S7))
            .gap(theme.sp(Space::S4));
        if s.customize.snippet.is_some() && query.is_empty() {
            empty = empty.child(
                text(
                    "This snippet sets nothing yet. Switch on \"Show all values (to add one)\" \
                     to add one.",
                )
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap(),
            );
        } else {
            empty = empty
                .child(
                    text(format!(
                        "No value matches \u{201c}{query}\u{201d} in any group."
                    ))
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .wrap(),
                )
                .child(
                    Button::new("Clear the search")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| s.customize.query = TextEdit::default())
                        .build(k)
                        .key("customize-clear-search"),
                );
        }
        return empty;
    }
    let headings: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| matches!(i, Item::Heading(_)))
        .map(|(n, _)| n)
        .collect();
    let version = (
        s.look.generation,
        items.len(),
        s.customize.query.text.clone(),
        s.customize.drafts.len(),
    );
    col()
        .key("customize-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key("customize-rows")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    items.len(),
                    ct.row_height,
                    |s: &AppState, i| {
                        let items = s.customize_items();
                        std::borrow::Cow::Owned(match items.get(i) {
                            Some(Item::Heading(g)) => format!("customize-h-{g}"),
                            Some(Item::Row(r)) => s
                                .customize_rows()
                                .rows
                                .get(*r)
                                .map(|r| format!("customize-row-{}", r.key))
                                .unwrap_or_default(),
                            None => String::new(),
                        })
                    },
                    |s: &AppState, i| {
                        let theme = s.customize_chrome_theme();
                        let items = s.customize_items();
                        match items.get(i) {
                            Some(Item::Heading(g)) => heading_view(g, &theme),
                            Some(Item::Row(r)) => match s.customize_rows().rows.get(*r) {
                                Some(r) => row_view(s, r, &theme),
                                None => col(),
                            },
                            None => col(),
                        }
                    },
                )
                .virtual_rows_version(version)
                .virtual_sticky_headers(headings),
        )
}

fn heading_view(group: &str, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut out = row()
        .w_full()
        .h(theme.t.customize.heading_height)
        .px(theme.sp(Space::S5))
        .gap(theme.sp(Space::S3))
        .center_y()
        .fill(theme.editor_bg)
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .sticky_top(0.0)
        .role("heading")
        .child(
            text(group_title(group))
                .font(k.ty.small_medium)
                .color(c.text_base),
        );
    if let Some(doc) = doc_theme::docs().get(group) {
        out = out.child(
            text(doc.clone())
                .font(k.ty.small)
                .color(c.text_faint)
                .truncate()
                .grow(1.0)
                .min_w(0.0)
                .help(doc.clone()),
        );
    }
    out
}

/// `key` with the parts the search matched drawn in the accent.
fn key_text(s: &AppState, key: &str, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let query = s.customize.query.text.trim().to_owned();
    let words: Vec<&str> = query.split_whitespace().collect();
    let hits = matches_in(key, &words);
    if hits.is_empty() {
        return text(key.to_owned())
            .font(k.ty.small_medium)
            .color(c.text_base)
            .truncate();
    }
    let part = |t: &str, hit: bool| {
        let e = text(t.to_owned()).font(k.ty.small_medium);
        if hit {
            e.color(c.text_accent)
                .fill(theme.t.row.selected_fill)
                .radius(theme.radius(R::Xs))
        } else {
            e.color(c.text_base)
        }
    };
    let mut out = row().min_w(0.0).label(key.to_owned());
    let mut at = 0;
    for (a, b) in hits {
        if a > at {
            out = out.child(part(&key[at..a], false));
        }
        out = out.child(part(&key[a..b], true));
        at = b;
    }
    if at < key.len() {
        out = out.child(part(&key[at..], false));
    }
    out
}

/// One value: its key and what it is for, its editor, where it comes from, and a reset, in
/// columns that line up from row to row.
fn row_view(s: &AppState, r: &TokenRow, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let ct = &theme.t.customize;
    let editable = s.customize.session.is_some();
    let mut name = col()
        .w(ct.key_width)
        .gap(theme.sp(Space::Hair))
        .child(key_text(s, &r.key, theme));
    if !r.doc.is_empty() {
        name = name.child(
            text(r.doc)
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap()
                .max_lines(2)
                .help(r.doc),
        );
    }
    let here = r.from == ValueFrom::Here;
    // Shown read-only, a built-in or plugin theme's own values are named after it.
    let file = (!editable).then(|| s.customize_target_name());
    let mut chip_text = r.from.label(file.as_deref());
    if r.per_mode {
        chip_text.push_str(if s.customize_dark() {
            " · dark only"
        } else {
            " · light only"
        });
    }
    let chip = row()
        .key(format!("customize-from-{}", r.key))
        .px(theme.sp(Space::S2))
        .py(theme.sp(Space::Hair))
        .radius(theme.t.chip.radius)
        .fill(if here && editable {
            theme.t.row.selected_fill
        } else {
            theme.t.chip.fill
        })
        .help(if r.per_mode {
            "Where this value is set. It differs between the modes: edits change only the mode \
             shown"
        } else {
            "Where this value is set"
        })
        .child(text(chip_text).font(k.ty.small).color(if here && editable {
            c.text_accent
        } else {
            c.text_muted
        }));
    let key = r.key.clone();
    let action = if editable && r.set_here {
        Some(
            Button::new(if s.customize.snippet.is_some() {
                "Remove"
            } else {
                "Reset"
            })
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .help("Take this value out of the file, so the one it builds on shows")
            .on_press(move |s: &mut AppState| s.customize_reset(&key))
            .build(k)
            .key(format!("customize-reset-{}", r.key)),
        )
    } else if editable && s.customize.snippet.is_some() {
        let key = r.key.clone();
        let text = r.text.clone();
        Some(
            Button::new("Add")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .help("Set this value in the snippet, starting from the one in use")
                .on_press(move |s: &mut AppState| {
                    let _ = s.customize_set(&key, &text);
                })
                .build(k)
                .key(format!("customize-add-{}", r.key)),
        )
    } else {
        None
    };
    let mut trailing = row().gap(theme.sp(Space::S2)).center_y().child(chip);
    if let Some(action) = action {
        trailing = trailing.child(action);
    }
    let mut main = row()
        .w_full()
        .gap(theme.sp(Space::S4))
        .center_y()
        .child(name)
        .child(
            row()
                .w(ct.value_width)
                .center_y()
                .child(value_editor(s, r, theme, editable)),
        )
        .child(trailing)
        .child(row().grow(1.0).min_w(0.0));
    if !editable {
        // A press anywhere on a read-only value points to the way to change it.
        main = main.on_press(|s: &mut AppState| s.customize_point_to_duplicate());
    }
    let mut out = col()
        .w_full()
        .min_h(ct.row_height)
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S2))
        .gap(theme.sp(Space::S1))
        .justify_center()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(main);
    if let Some(err) = s.customize.errors.get(&r.key) {
        out = out.child(
            text(err.clone())
                .font(k.ty.small)
                .color(c.danger.fg)
                .key(format!("customize-error-{}", r.key)),
        );
    }
    if let Some(w) = &r.warning {
        out = out.child(
            row()
                .gap(theme.sp(Space::S1))
                .center_y()
                .key(format!("customize-warning-{}", r.key))
                .child(icon(&icons::CALLOUT_WARNING, theme.icon(IconSize::Sm)).color(c.warning.fg))
                .child(text(w.clone()).font(k.ty.small).color(c.warning.fg)),
        );
    }
    out
}

/// The field a value is typed in: what is being typed (kept, with its focus, until the field
/// is left), else how the value is written. Return uses it; Up and Down step a number.
fn value_field(s: &AppState, r: &TokenRow, theme: &EditorTheme, width: f32, editable: bool) -> El {
    let k = &theme.kit;
    let shown;
    let typed = s
        .customize
        .drafts
        .get(&r.key)
        .filter(|d| d.focused || s.customize.errors.contains_key(&r.key));
    let edit = match typed {
        Some(d) => d,
        None => {
            shown = TextEdit::new(&r.text);
            &shown
        }
    };
    let key = r.key.clone();
    let start = r.text.clone();
    let (submit, blur, step) = (r.key.clone(), r.key.clone(), r.key.clone());
    let range = match r.editor {
        Editor::Number { lo, hi, .. } => Some(format!("From {} to {}", trim(lo), trim(hi))),
        _ => None,
    };
    let mut field = TextInput::new(edit)
        .width(Some(width))
        .label(format!("{} value", r.key))
        .disabled(!editable)
        .on_edit(move |s: &mut AppState| {
            s.customize
                .drafts
                .entry(key.clone())
                .or_insert_with(|| TextEdit::new(&start))
        })
        .on_submit(move |s: &mut AppState, _: &mut Tx| s.customize_commit(&submit))
        .on_blur(move |s: &mut AppState, _: &mut Tx| s.customize_blur(&blur));
    let description = match &range {
        Some(range) if r.doc.is_empty() => format!("{range}."),
        Some(range) => format!("{} {range}.", r.doc),
        None => r.doc.to_owned(),
    };
    if !description.is_empty() {
        field = field.description(description);
    }
    if range.is_some() && editable {
        field = field.on_key_preview(move |s: &mut AppState, ev: &KeyEvent, _: &mut Tx| {
            let dir = match ev.key {
                Key::Up => 1,
                Key::Down => -1,
                _ => return false,
            };
            s.customize_step(&step, dir);
            true
        });
    }
    let out = field.build(k).key(format!("customize-field-{}", r.key));
    match range {
        Some(range) if editable => out.help(format!("{range}; ↑ and ↓ step it")),
        Some(range) => out.help(range),
        None => out,
    }
}

/// A colour's swatch, over a checkerboard where it is see-through.
fn swatch(r: &TokenRow, theme: &EditorTheme) -> El {
    let ct = &theme.t.customize;
    let c = &theme.kit.c;
    let side = ct.swatch;
    let help = r.color.map(|c| c.to_hex()).unwrap_or_else(|| "none".into());
    let base = row()
        .w(side)
        .h(side)
        .radius(theme.radius(R::Sm))
        .clip_rounded(theme.radius(R::Sm))
        .border(theme.hairline(), c.border_strong)
        .help(help)
        .a11y_hidden();
    match r.color {
        Some(color) if color.alpha >= 0.999 => base.fill(crate::theme::color(color)),
        color => checker(base, side, color, theme),
    }
}

/// `base` as a 2×2 checkerboard of light and dark squares with `color` laid over it (none:
/// the checkerboard alone, nothing set).
fn checker(base: El, side: f32, color: Option<doc_theme::Rgba>, theme: &EditorTheme) -> El {
    let half = side / 2.0;
    let c = &theme.kit.c;
    let (light, dark) = (c.surface_base, c.text_faint);
    let cell = |fill| el().size(half, half).fill(fill);
    let mut out = base.child(
        col()
            .child(row().child(cell(light)).child(cell(dark)))
            .child(row().child(cell(dark)).child(cell(light))),
    );
    if let Some(color) = color {
        out = out.child(
            el().size(side, side)
                .absolute(0.0, 0.0)
                .fill(crate::theme::color(color)),
        );
    }
    out
}

fn value_editor(s: &AppState, r: &TokenRow, theme: &EditorTheme, editable: bool) -> El {
    let k = &theme.kit;
    let wk = window_kit(theme);
    let ct = &theme.t.customize;
    let gap = theme.sp(Space::S2);
    let segmented = |labels: &[&str], picked: Option<usize>, values: &'static [&'static str]| {
        let key = r.key.clone();
        let mut sc = SegmentedControl::new(labels, picked)
            .key(format!("customize-pick-{}", r.key))
            .label(r.key.clone())
            .fit();
        if editable {
            sc = sc.on_pick(move |s: &mut AppState, idx, _| {
                if let Some(v) = values.get(idx) {
                    let _ = s.customize_set(&key, v);
                }
            });
        } else {
            sc = sc.aria_disabled(true);
            for i in 0..labels.len() {
                sc = sc.segment_state(i, State::Disabled);
            }
        }
        sc.build(&wk)
    };
    match r.editor {
        Editor::Color { .. } => row()
            .gap(gap)
            .center_y()
            .child(swatch(r, theme))
            .child(value_field(s, r, theme, ct.field_width, editable)),
        Editor::Number { scale, .. } => {
            let mut out = row().gap(gap).center_y().child(value_field(
                s,
                r,
                theme,
                ct.number_width,
                editable,
            ));
            match scale {
                Some(Scale::Radius) => out = out.child(radius_steps(s, r, theme, editable)),
                Some(Scale::Space) => out = out.child(space_stepper(s, r, theme, editable)),
                None => {}
            }
            out
        }
        Editor::Bool => {
            let key = r.key.clone();
            let on = r.flag.unwrap_or(false);
            let mut sw = Switch::new(on)
                .label(r.key.clone())
                .hide_label()
                .control_size(ControlSize::Small)
                .disabled(!editable);
            if editable {
                sw = sw.on_toggle(move |s: &mut AppState| {
                    let _ = s.customize_set(&key, if on { "false" } else { "true" });
                });
            }
            sw.build(&wk).key(format!("customize-switch-{}", r.key))
        }
        Editor::Density => {
            const VALUES: &[&str] = &["compact", "regular", "comfortable"];
            let picked = VALUES.iter().position(|v| *v == r.text);
            segmented(&["Compact", "Regular", "Comfortable"], picked, VALUES)
        }
        Editor::PanelStyle => {
            const VALUES: &[&str] = &["flat", "card"];
            let picked = VALUES.iter().position(|v| *v == r.text);
            segmented(&["Flat", "Card"], picked, VALUES)
        }
        Editor::Font => {
            let name = r.text.trim_matches('"');
            let installed = name == "default" || crate::theme::font_exists(name);
            let c = &k.c;
            row()
                .gap(gap)
                .center_y()
                .child(value_field(s, r, theme, ct.field_width, editable))
                .child(
                    text(if installed {
                        "Installed"
                    } else {
                        "Not installed"
                    })
                    .font(k.ty.small)
                    .color(if installed {
                        c.text_faint
                    } else {
                        c.warning.fg
                    }),
                )
        }
        Editor::Text => value_field(s, r, theme, ct.field_width, editable),
    }
}

/// The radius steps, compact: the step the value names or equals is marked; any other number
/// marks none and says "Custom".
fn radius_steps(s: &AppState, r: &TokenRow, theme: &EditorTheme, editable: bool) -> El {
    let k = &theme.kit;
    // Segments with little side room, so the eight steps take little room.
    let mut wk = window_kit(theme);
    let m = wk
        .metrics
        .segmented
        .unwrap_or_else(|| SegmentedMetrics::kit(&wk));
    wk.metrics.segmented = Some(SegmentedMetrics {
        padding_x: theme.sp(Space::S3),
        ..m
    });
    let steps = Scale::Radius.steps();
    let picked = s.customize_step_index(r, Scale::Radius);
    let key = r.key.clone();
    let side = theme.t.customize.swatch;
    let mut sc = SegmentedControl::new(steps, picked)
        .key(format!("customize-pick-{}", r.key))
        .label(format!("{} step", r.key))
        // As wide as the widest step needs (no step name is ever cut), and low.
        .segment_size(side, side + theme.sp(Space::S2))
        .fit();
    for (i, st) in steps.iter().enumerate() {
        if let Some(v) = s.customize_scale_value(Scale::Radius, st) {
            sc = sc.help(i, format!("{st}: {} pt", trim(v)));
        }
    }
    if editable {
        sc = sc.on_pick(move |s: &mut AppState, idx, _| {
            if let Some(v) = Scale::Radius.steps().get(idx) {
                let _ = s.customize_set(&key, v);
            }
        });
    } else {
        sc = sc.aria_disabled(true);
        for i in 0..steps.len() {
            sc = sc.segment_state(i, State::Disabled);
        }
    }
    let mut out = row()
        .gap(theme.sp(Space::S2))
        .center_y()
        .child(sc.build(&wk));
    if picked.is_none() {
        out = out.child(
            text("Custom")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .help("A number of its own, not one of the steps")
                .key(format!("customize-custom-{}", r.key)),
        );
    }
    out
}

/// `‹ s5 · 16 pt ›`: the spacing step before and after the value, with the size it works out
/// to (and its step, when it names or equals one).
fn space_stepper(s: &AppState, r: &TokenRow, theme: &EditorTheme, editable: bool) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let steps = Scale::Space.steps();
    let at = s.customize_step_index(r, Scale::Space);
    let (down, up) = s.customize_neighbour_steps(r, Scale::Space);
    let button = |glyph: &'static str, label: &'static str, to: Option<usize>, dir: i32| {
        let key = r.key.clone();
        let font = k.ty.body_medium;
        IconButton::from_el_with(move |ink| text(glyph).font(font).color(ink))
            .label(label)
            .help(match to {
                Some(i) => format!("{label}: {}", steps[i]),
                None => format!("{label}: none that way"),
            })
            .control_size(ControlSize::Regular)
            .disabled(!editable || to.is_none())
            .on_press(move |s: &mut AppState| s.customize_step(&key, dir))
            .build(k)
            .key(format!(
                "customize-step-{}-{}",
                if dir < 0 { "down" } else { "up" },
                r.key
            ))
    };
    let size = r.number.map(trim).unwrap_or_default();
    let label = match at {
        Some(i) => format!("{} · {size} pt", steps[i]),
        None => format!("{size} pt"),
    };
    row()
        .gap(theme.sp(Space::Hair))
        .center_y()
        .child(button("\u{2212}", "Smaller step", down, -1))
        .child(
            text(label)
                .font(k.ty.small)
                .color(c.text_muted)
                .min_w(theme.sp(Space::S20) + theme.sp(Space::S12))
                .align(rune::Align::Center)
                .key(format!("customize-size-{}", r.key)),
        )
        .child(button("+", "Larger step", up, 1))
}

/// A number as short as it can be written: `4`, `0.5`.
fn trim(v: f32) -> String {
    let s = format!("{v}");
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use doc_storage::config::AppearanceMode;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::state::AppState;
    use crate::views::window::secondary_window_view;
    use crate::windows::WindowContent;

    /// A few frames, with the app's poll between them (it syncs the windows).
    fn frames(rt: &mut Runtime<AppState>) {
        for i in 0..3 {
            rt.update(|s, _| {
                s.sync_window_kinds();
            });
            rt.frame(i as f64 * 0.016);
        }
    }

    fn has(rt: &Runtime<AppState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(key))
    }

    /// The keys of the focused element and the elements around it.
    fn focus_keys(rt: &Runtime<AppState>) -> Option<String> {
        let els = rt.elements();
        let at = els.iter().position(|e| e.focused && !e.exiting)?;
        let keys: Vec<String> = els[..=at]
            .iter()
            .rev()
            .take(4)
            .filter_map(|e| e.key.clone())
            .collect();
        Some(keys.join(" "))
    }

    fn press(rt: &mut Runtime<AppState>, key: Key, shift: bool) {
        rt.key(KeyEvent {
            key,
            mods: Mods {
                shift,
                ..Mods::default()
            },
        });
        frames(rt);
    }

    fn type_text(rt: &mut Runtime<AppState>, text: &str) {
        for ch in text.chars() {
            press(rt, Key::Text(ch.to_string()), false);
        }
    }

    fn window_key(s: &AppState) -> String {
        s.windows
            .registry
            .entries()
            .iter()
            .find(|e| e.content == WindowContent::Customize)
            .unwrap()
            .key
            .clone()
    }

    fn window(s: AppState) -> Runtime<AppState> {
        let key = window_key(&s);
        let mut rt = Runtime::new(s, secondary_window_view, (1180.0, 820.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt);
        rt
    }

    fn state(dir: &tempfile::TempDir) -> AppState {
        let mut config = crate::state::classic_config();
        config.appearance.mode = AppearanceMode::Dark;
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.persist_enabled = false;
        s.use_theme_dir(Some(dir.path()));
        s
    }

    fn mine(dir: &tempfile::TempDir) -> AppState {
        std::fs::create_dir_all(dir.path().join("themes")).unwrap();
        std::fs::write(
            dir.path().join("themes/mine.toml"),
            "name = \"Mine\"\n[row]\nradius = 9\n",
        )
        .unwrap();
        let mut s = state(dir);
        s.select_theme("user:mine");
        s.open_customize();
        s
    }

    #[test]
    fn a_built_in_theme_offers_a_copy_and_the_copy_is_edited_in_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state(&dir);
        s.open_customize();
        s.customize.query = rune::TextEdit::new("row.radius");
        let mut rt = window(s);
        assert!(has(&rt, "customize-duplicate"));
        assert!(!has(&rt, "customize-reset-row.radius"));
        // The same editors, shown disabled, so nothing moves once they can be edited.
        assert!(has(&rt, "customize-pick-row.radius"));
        assert!(has(&rt, "customize-field-row.radius"));
        rt.click("customize-duplicate");
        frames(&mut rt);
        assert!(!has(&rt, "customize-duplicate"));
        assert!(rt.state.customize.session.is_some());
        // The search looks in every group, whatever group is picked.
        rt.update(|s, _| {
            s.customize.group = Some("surface".into());
            s.customize.query = rune::TextEdit::new("row.radius");
        });
        frames(&mut rt);
        assert!(has(&rt, "customize-row-row.radius"));
        assert!(!has(&rt, "customize-row-surface.page"));
        rt.update(|s, _| {
            s.customize_set("row.radius", "lg").unwrap();
        });
        frames(&mut rt);
        assert!(has(&rt, "customize-reset-row.radius"));
    }

    #[test]
    fn a_field_keeps_its_focus_and_text_after_return_undo_and_redo() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        s.customize.query = rune::TextEdit::new("row.radius");
        let mut rt = window(s);
        rt.click("customize-field-row.radius");
        frames(&mut rt);
        press(&mut rt, Key::End, false);
        press(&mut rt, Key::Backspace, false);
        type_text(&mut rt, "2");
        press(&mut rt, Key::Enter, false);
        assert_eq!(rt.state.theme().t.row.radius, 2.0, "used");
        let focused = focus_keys(&rt).unwrap_or_default();
        assert!(focused.contains("customize-field-row.radius"), "{focused}");
        let draft = rt
            .state
            .customize
            .drafts
            .get("row.radius")
            .cloned()
            .unwrap();
        assert_eq!(draft.text, "2");
        assert!(draft.focused);

        // Undo: the value goes back, and the field keeps its focus, showing it.
        rt.update(|s, _| s.customize_undo());
        frames(&mut rt);
        assert_eq!(rt.state.theme().t.row.radius, 9.0);
        let focused = focus_keys(&rt).unwrap_or_default();
        assert!(focused.contains("customize-field-row.radius"), "{focused}");
        assert_eq!(rt.state.customize.drafts["row.radius"].text, "9");
        rt.update(|s, _| s.customize_redo());
        frames(&mut rt);
        assert_eq!(rt.state.customize.drafts["row.radius"].text, "2");

        // Up steps the number to the next radius step.
        press(&mut rt, Key::Up, false);
        let r = rt.state.theme().t.row.radius;
        assert!(r > 2.0, "{r}");
        assert_eq!(
            rt.state.customize.drafts["row.radius"].text,
            rt.state
                .customize_rows()
                .rows
                .iter()
                .find(|r| r.key == "row.radius")
                .unwrap()
                .text
        );

        // Leaving the field: back to showing the value.
        press(&mut rt, Key::Tab, false);
        assert!(!rt.state.customize.drafts.contains_key("row.radius"));
    }

    #[test]
    fn tab_reaches_rows_the_list_hasnt_built_yet() {
        let dir = tempfile::tempdir().unwrap();
        let s = mine(&dir);
        let mut rt = window(s);
        // The list has hundreds of values; only those on screen are built.
        let model = rt.state.customize_rows();
        let built = |rt: &Runtime<AppState>, i: usize| {
            has(rt, &format!("customize-field-{}", model.rows[i].key))
        };
        let first_unbuilt = (0..model.rows.len()).find(|&i| !built(&rt, i)).unwrap();
        let target = format!("customize-field-{}", model.rows[first_unbuilt + 2].key);
        rt.click(&format!("customize-field-{}", model.rows[0].key));
        frames(&mut rt);
        let mut reached = false;
        for _ in 0..(first_unbuilt + 4) * 8 {
            press(&mut rt, Key::Tab, false);
            if focus_keys(&rt).is_some_and(|f| f.contains(&target)) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab reached {target}");
        assert!(has(&rt, &target), "and the list built it");
    }

    #[test]
    fn undo_and_redo_keys_work_outside_the_fields() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = mine(&dir);
        s.customize_set("row.radius", "3").unwrap();
        let key = window_key(&s);
        let undo = KeyEvent {
            key: Key::Command('z'),
            mods: Mods::default(),
        };
        assert!(s.window_kind_key(&key, &undo));
        assert_eq!(s.theme().t.row.radius, 9.0);
        let redo = KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        };
        assert!(s.window_kind_key(&key, &redo));
        assert_eq!(s.theme().t.row.radius, 3.0);
        // While a field is typed in, the field has them.
        s.customize.query.focused = true;
        assert!(!s.window_kind_key(&key, &undo));
    }

    #[test]
    fn under_prism_the_window_draws_opaque_and_lists_the_glass_group() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state(&dir);
        s.select_theme(doc_theme::PRISM_ID);
        s.open_customize();
        s.customize.group = Some("glass".into());
        let mut rt = window(s);
        // The target chooser names the theme in use.
        let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
        assert!(
            texts.iter().any(|t| t.contains("Theme · Prism")),
            "{texts:?}"
        );
        assert!(has(&rt, "customize-h-glass"));
        for key in ["glass.page", "glass.blur", "glass.edge", "glass.accent"] {
            assert!(has(&rt, &format!("customize-row-{key}")), "{key}");
        }
        assert!(has(&rt, "customize-field-glass.page"));
        // The app keeps its glass; the editor's own look is the opaque form of it.
        let chrome = rt.state.customize_chrome_theme();
        assert!(rt.state.theme().tokens.has_glass());
        assert!(!chrome.tokens.has_glass());
        assert_eq!(chrome.tokens.surface.base.alpha, 1.0);
        rt.update(|s, _| s.set_appearance_mode(AppearanceMode::Light));
        frames(&mut rt);
        assert!(!rt.state.customize_chrome_theme().tokens.has_glass());
    }

    #[test]
    fn the_window_keeps_its_look_while_the_theme_is_edited() {
        let dir = tempfile::tempdir().unwrap();
        let s = mine(&dir);
        let mut rt = window(s);
        let before = rt.state.customize_chrome_theme();
        rt.update(|s, _| {
            s.customize_set("text.base", "#ff0000").unwrap();
        });
        frames(&mut rt);
        let after = rt.state.customize_chrome_theme();
        assert!(std::rc::Rc::ptr_eq(&before, &after));
        assert_ne!(rt.state.theme().kit.c.text_base, after.kit.c.text_base);
    }
}
