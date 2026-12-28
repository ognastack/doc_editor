//! The Customize window: the theme in use (or a style snippet), value by value. On the left the
//! groups to narrow the list to, the snippets, and the theme in miniature; on the right a
//! search over keys and what they are for, then every value with its editor, where it comes
//! from, a reset, and a warning when text would be hard to read.

use doc_kernel::themes::Editable;
use doc_theme::{IconSize, R, Scale, Space};
use rune::{El, GrowthSpec, ScrollSpec, TextEdit, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, SegmentedControl, Switch, TextInput};

use crate::icons;
use crate::state::AppState;
use crate::state::customize::{
    Editor, Item, SECTIONS, TokenRow, ValueFrom, group_title, section_of,
};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;

/// The window's root key.
pub const CUSTOMIZE_KEY: &str = "customize-window";

/// Draws the Customize window.
pub fn customize_view(s: &AppState, theme: &EditorTheme) -> El {
    let c = &theme.kit.c;
    let mut root = col()
        .key(CUSTOMIZE_KEY)
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.editor_bg)
        .child(toolbar(s, theme));
    if let Some(banner) = banner(s, theme) {
        root = root.child(banner);
    }
    root.child(
        row()
            .key("customize-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(nav(s, theme))
            .child(
                col()
                    .key("customize-main")
                    .grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .rule(edges::LEFT, theme.hairline(), c.border_muted)
                    .child(search_bar(s, theme))
                    .child(list(s, theme)),
            ),
    )
}

fn toolbar(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let session = s.customize.session.as_ref();
    let can_undo = session.is_some_and(|x| x.can_undo());
    let can_redo = session.is_some_and(|x| x.can_redo());
    let changed = session.is_some_and(|x| x.changed_since_opened());
    let saved = match session {
        Some(x) if x.unsaved() => "Saving…",
        Some(x) if x.changed_since_opened() => "Saved",
        Some(_) => "Edits save as you go",
        None => "",
    };
    let dark = s.customize_dark();
    let mode = SegmentedControl::new(&["Light", "Dark"], Some(usize::from(dark)))
        .key("customize-mode")
        .label("Values for the mode")
        .help(0, "Show and edit the light mode's values")
        .help(1, "Show and edit the dark mode's values")
        .fit()
        .on_pick(|s: &mut AppState, idx, _| {
            s.customize.mode = Some(idx == 1);
            s.customize.drafts.clear();
            s.customize.errors.clear();
        })
        .build(k);
    let target = s.customize_target_name();
    let what = if s.customize.snippet.is_some() {
        "Snippet"
    } else {
        "Theme"
    };
    let action = |label: &'static str, help: &'static str, enabled: bool, key: &'static str| {
        Button::new(label)
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .help(help)
            .disabled(!enabled)
            .build(k)
            .key(key)
    };
    let undo = action("Undo", "Undo the last edit", can_undo, "customize-undo")
        .on_press(|s: &mut AppState| s.customize_undo());
    let redo = action("Redo", "Redo the edit undone", can_redo, "customize-redo")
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
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(text("Customize").font(k.ty.body_medium).color(c.text_base))
        .child(
            row()
                .px(theme.sp(Space::S3))
                .py(theme.sp(Space::Hair))
                .radius(theme.radius(R::Full))
                .fill(theme.t.chip.fill)
                .gap(theme.sp(Space::S2))
                .center_y()
                .shrink()
                .child(text(what).font(k.ty.small).color(c.text_faint))
                .child(
                    text(target)
                        .font(k.ty.small_medium)
                        .color(c.text_base)
                        .truncate(),
                ),
        )
        .child(row().grow(1.0).min_w(0.0));
    if !saved.is_empty() {
        bar = bar.child(
            text(saved)
                .font(k.ty.small)
                .color(c.text_faint)
                .key("customize-saved"),
        );
    }
    bar.child(undo).child(redo).child(revert).child(mode)
}

/// Why the values can't be edited, and what to do: duplicate a built-in theme, allow the
/// vault's own. A file that couldn't be read or written says so.
fn banner(s: &AppState, theme: &EditorTheme) -> Option<El> {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let (message, button): (String, Option<El>) = match s.customize_editability() {
        Editable::File(_) => (s.customize.notice.clone()?, None),
        Editable::BuiltIn | Editable::Plugin => {
            let name = s.customize_target_name();
            let why = if s.customize_editability() == Editable::BuiltIn {
                "is built in"
            } else {
                "comes from a plugin"
            };
            (
                format!("{name} {why}, so its values are shown, not edited."),
                Some(
                    Button::new("Duplicate to edit")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .help("Make your own copy of this theme and edit that")
                        .on_press(|s: &mut AppState| match s.duplicate_current_theme() {
                            Ok(_) => s.ensure_customize_session(),
                            Err(e) => s.set_status(e),
                        })
                        .build(k)
                        .key("customize-duplicate"),
                ),
            )
        }
        Editable::VaultLocked => (
            "This theme belongs to the vault: edits are saved in the vault, for everyone who \
             opens it."
                .into(),
            Some(
                Button::new("Edit the vault's theme")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| s.allow_vault_theme_edits())
                    .build(k)
                    .key("customize-allow-vault"),
            ),
        ),
        Editable::Missing => ("There is nothing to edit here.".into(), None),
    };
    let mut bar = row()
        .key("customize-banner")
        .w_full()
        .px(t.banner.padding_x)
        .py(t.banner.slim_padding_y)
        .gap(t.banner.gap)
        .center_y()
        .fill(c.info.bg)
        .rule(edges::BOTTOM, theme.hairline(), c.info.border)
        .child(icon(&icons::CALLOUT_INFO, t.banner.icon).color(c.info.icon))
        .child(
            text(message)
                .font(k.ty.small_medium)
                .color(c.info.fg)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(button) = button {
        bar = bar.child(button);
    }
    Some(bar)
}

/// The groups by section, the snippets, and the theme in miniature.
fn nav(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let ct = &theme.t.customize;
    let model = s.customize_rows();
    let current = s.customize.group.as_deref();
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
            .on_press(move |s: &mut AppState| s.customize.group = on.clone());
        k.interactive(e)
    };
    let heading = |label: &str| {
        text(label.to_owned())
            .font(k.ty.small_medium)
            .color(c.text_faint)
            .pt(theme.sp(Space::S3))
            .px(theme.sp(Space::S3))
    };
    let mut groups = col()
        .w_full()
        .gap(theme.sp(Space::Hair))
        .role("radiogroup")
        .label("Groups")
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

    // What is edited: the theme, or one of the snippets.
    let snippet = s.customize.snippet.clone();
    let target = |key: String, label: String, picked: bool, id: Option<String>| {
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
            .on_press(move |s: &mut AppState| s.customize_snippet(id.as_deref()));
        k.interactive(e)
    };
    let theme_name = s
        .look
        .registry
        .get(&s.chosen_theme_id())
        .map(|e| e.name())
        .unwrap_or_default();
    let mut edit = col()
        .w_full()
        .gap(theme.sp(Space::Hair))
        .role("radiogroup")
        .label("Edit")
        .child(heading("Edit"))
        .child(target(
            "customize-edit-theme".into(),
            format!("Theme: {theme_name}"),
            snippet.is_none(),
            None,
        ));
    for st in s.look.registry.styles() {
        edit = edit.child(target(
            format!("customize-edit-snippet-{}", st.id),
            format!("Snippet: {}", st.name()),
            snippet.as_deref() == Some(st.id.as_str()),
            Some(st.id.clone()),
        ));
    }

    let dark = s.customize_dark();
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
        .py(theme.sp(Space::S4))
        .rule(edges::TOP, theme.hairline(), c.border_muted)
        .child(text("Preview").font(k.ty.small_medium).color(c.text_faint))
        .child(crate::views::appearance::mock_up(
            &own,
            ct.preview_width,
            ct.preview_height,
        ));
    col()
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
                .gap(theme.sp(Space::S3))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(edit)
                .child(groups),
        )
        .child(preview)
}

fn search_bar(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let items = s.customize_items();
    let count = items.iter().filter(|i| matches!(i, Item::Row(_))).count();
    let mut bar = row()
        .key("customize-search-bar")
        .w_full()
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S3))
        .gap(theme.sp(Space::S4))
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(theme.sp(Space::S2))
                .center_y()
                .child(icon(&icons::SEARCH, theme.icon(IconSize::Sm)).color(c.text_faint))
                .child(
                    TextInput::new(&s.customize.query)
                        .placeholder("Search values by name or what they are for")
                        .on_edit(|s: &mut AppState| &mut s.customize.query)
                        .build(k)
                        .key("customize-search")
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
        .child(
            text(if count == 1 {
                "1 value".to_owned()
            } else {
                format!("{count} values")
            })
            .font(k.ty.small)
            .color(c.text_faint)
            .key("customize-count"),
        );
    if let Some(id) = s.customize.snippet.clone() {
        let on = s.kernel.config.appearance.styles.contains(&id);
        bar = bar
            .child(
                Switch::new(s.customize.show_unset)
                    .label("Values it doesn't set")
                    .control_size(ControlSize::Small)
                    .on_toggle(|s: &mut AppState| s.customize.show_unset = !s.customize.show_unset)
                    .build(k)
                    .key("customize-show-unset"),
            )
            .child(
                Switch::new(on)
                    .label("On in the app")
                    .control_size(ControlSize::Small)
                    .on_toggle(move |s: &mut AppState| s.toggle_style(&id))
                    .build(k)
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
        let why = if s.customize.snippet.is_some() && s.customize.query.text.trim().is_empty() {
            "This snippet sets nothing yet. Switch on \"Values it doesn't set\" to add one."
        } else {
            "No value matches."
        };
        return col()
            .key("customize-empty")
            .w_full()
            .grow(1.0)
            .padding(theme.sp(Space::S7))
            .child(text(why).font(k.ty.small).color(c.text_faint).wrap());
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
                        let theme = s.theme();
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
                .min_w(0.0),
        );
    }
    out
}

/// One value: its key and what it is for, its editor, where it comes from, and a reset.
fn row_view(s: &AppState, r: &TokenRow, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let ct = &theme.t.customize;
    let editable = s.customize.session.is_some();
    let mut name = col().w(ct.key_width).gap(theme.sp(Space::Hair)).child(
        text(r.key.clone())
            .font(k.ty.small_medium)
            .color(c.text_base)
            .truncate(),
    );
    if !r.doc.is_empty() {
        name = name.child(
            text(r.doc)
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap()
                .max_lines(2),
        );
    }
    let mut from = row().gap(theme.sp(Space::S1)).center_y().shrink().child(
        row()
            .px(theme.sp(Space::S2))
            .py(theme.sp(Space::Hair))
            .radius(theme.t.chip.radius)
            .fill(if r.from == ValueFrom::Here {
                theme.t.row.selected_fill
            } else {
                theme.t.chip.fill
            })
            .child(
                text(r.from.label())
                    .font(k.ty.small)
                    .color(if r.from == ValueFrom::Here {
                        c.text_accent
                    } else {
                        c.text_muted
                    })
                    .truncate(),
            ),
    );
    if r.per_mode {
        let dark = s.customize_dark();
        from = from.child(
            row()
                .key(format!("customize-mode-mark-{}", r.key))
                .child(
                    icon(
                        if dark { &icons::MOON } else { &icons::SUN },
                        theme.icon(IconSize::Sm),
                    )
                    .color(c.icon_faint),
                )
                .help(if dark {
                    "This value differs between the modes: edits change the dark mode's"
                } else {
                    "This value differs between the modes: edits change the light mode's"
                }),
        );
    }
    let key = r.key.clone();
    let reset = if editable && r.set_here {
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
        .key(format!("customize-reset-{}", r.key))
    } else if editable && s.customize.snippet.is_some() {
        let key = r.key.clone();
        let text = r.text.clone();
        Button::new("Add")
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .help("Set this value in the snippet, starting from the one in use")
            .on_press(move |s: &mut AppState| {
                let _ = s.customize_set(&key, &text);
            })
            .build(k)
            .key(format!("customize-add-{}", r.key))
    } else {
        row()
    };
    let main = row()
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
        .child(from.grow(1.0).min_w(0.0))
        .child(reset);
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

/// The field a value is typed in: what is being typed, else how the value is written.
fn value_field(s: &AppState, r: &TokenRow, theme: &EditorTheme, width: f32, editable: bool) -> El {
    let k = &theme.kit;
    let shown;
    let edit = match s.customize.drafts.get(&r.key) {
        Some(d) => d,
        None => {
            shown = TextEdit::new(&r.text);
            &shown
        }
    };
    let key = r.key.clone();
    let start = r.text.clone();
    let (submit, blur) = (r.key.clone(), r.key.clone());
    TextInput::new(edit)
        .width(Some(width))
        .read_only(!editable)
        .on_edit(move |s: &mut AppState| {
            s.customize
                .drafts
                .entry(key.clone())
                .or_insert_with(|| TextEdit::new(&start))
        })
        .on_submit(move |s: &mut AppState, _: &mut Tx| s.customize_commit(&submit))
        .on_blur(move |s: &mut AppState, _: &mut Tx| s.customize_commit(&blur))
        .build(k)
        .key(format!("customize-field-{}", r.key))
}

fn value_editor(s: &AppState, r: &TokenRow, theme: &EditorTheme, editable: bool) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let ct = &theme.t.customize;
    let gap = theme.sp(Space::S2);
    let segmented = |labels: &[&str], picked: Option<usize>, values: &'static [&'static str]| {
        let key = r.key.clone();
        let mut sc = SegmentedControl::new(labels, picked)
            .key(format!("customize-pick-{}", r.key))
            .label(r.key.clone())
            .fit();
        if values.len() > 3 {
            sc = sc.width(Some(ct.steps_width));
        }
        if editable {
            sc = sc.on_pick(move |s: &mut AppState, idx, _| {
                if let Some(v) = values.get(idx) {
                    let _ = s.customize_set(&key, v);
                }
            });
        } else {
            sc = sc.aria_disabled(true);
        }
        sc.build(k)
    };
    match r.editor {
        Editor::Color { .. } => {
            let swatch = row()
                .w(ct.swatch)
                .h(ct.swatch)
                .radius(theme.radius(R::Sm))
                .border(theme.hairline(), c.border_strong)
                .fill(
                    r.color
                        .map(crate::theme::color)
                        .unwrap_or(rune::Color::TRANSPARENT),
                )
                .help(r.color.map(|c| c.to_hex()).unwrap_or_else(|| "none".into()));
            row().gap(gap).center_y().child(swatch).child(value_field(
                s,
                r,
                theme,
                ct.field_width,
                editable,
            ))
        }
        Editor::Number { lo, hi, scale } => {
            let mut out = row().gap(gap).center_y().child(value_field(
                s,
                r,
                theme,
                ct.number_width,
                editable,
            ));
            match scale {
                Some(Scale::Radius) if editable => {
                    let steps = Scale::Radius.steps();
                    let picked = steps.iter().position(|st| *st == r.text);
                    out = out.child(segmented(steps, picked, Scale::Radius.steps()));
                }
                Some(Scale::Space) if editable => {
                    out = out.child(space_stepper(r, theme));
                }
                _ => {
                    out = out.child(
                        text(format!("{} to {}", trim(lo), trim(hi)))
                            .font(k.ty.small)
                            .color(c.text_faint)
                            .help("The values this can take"),
                    );
                }
            }
            out
        }
        Editor::Bool => {
            let key = r.key.clone();
            let on = r.flag.unwrap_or(false);
            let mut sw = Switch::new(on)
                .label(r.key.clone())
                .hide_label()
                .control_size(ControlSize::Small);
            if editable {
                sw = sw.on_toggle(move |s: &mut AppState| {
                    let _ = s.customize_set(&key, if on { "false" } else { "true" });
                });
            }
            sw.build(k).key(format!("customize-switch-{}", r.key))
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
        Editor::Text => value_field(s, r, theme, ct.value_width, editable),
    }
}

/// `‹ s4 ›`: the spacing step before and after the one in use.
fn space_stepper(r: &TokenRow, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let steps = Scale::Space.steps();
    let at = steps.iter().position(|st| *st == r.text);
    // A value that isn't a step moves to the nearest step below or above it.
    let (down, up) = match at {
        Some(i) => (i.checked_sub(1), (i + 1 < steps.len()).then_some(i + 1)),
        None => {
            let v = r.number.unwrap_or(0.0);
            let below = steps.iter().rposition(|st| step_value(theme, st) < v);
            let above = steps.iter().position(|st| step_value(theme, st) > v);
            (below, above)
        }
    };
    let button = |label: &'static str, to: Option<usize>, key: String| {
        let k2 = r.key.clone();
        Button::new(label)
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .disabled(to.is_none())
            .help(match to {
                Some(i) => format!("Use {}", steps[i]),
                None => "No step that way".into(),
            })
            .on_press(move |s: &mut AppState| {
                if let Some(i) = to {
                    let _ = s.customize_set(&k2, steps[i]);
                }
            })
            .build(k)
            .key(key)
    };
    row()
        .gap(theme.sp(Space::Hair))
        .center_y()
        .child(button("‹", down, format!("customize-step-down-{}", r.key)))
        .child(
            text(at.map(|i| steps[i]).unwrap_or("·"))
                .font(k.ty.small)
                .color(c.text_muted),
        )
        .child(button("›", up, format!("customize-step-up-{}", r.key)))
}

fn step_value(theme: &EditorTheme, step: &str) -> f32 {
    doc_theme::visit::SPACE_NAMES
        .iter()
        .position(|n| *n == step)
        .and_then(|i| theme.tokens.space.steps.get(i).copied())
        .unwrap_or(0.0)
}

/// A number as short as it can be written: `4`, `0.5`.
fn trim(v: f32) -> String {
    let s = format!("{v}");
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use doc_storage::config::AppearanceMode;
    use rune::{Env, Runtime};

    use crate::state::AppState;
    use crate::views::window::secondary_window_view;
    use crate::windows::WindowContent;

    fn frames(rt: &mut Runtime<AppState>) {
        for i in 0..3 {
            rt.frame(i as f64 * 0.016);
        }
    }

    fn has(rt: &Runtime<AppState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(key))
    }

    #[test]
    fn a_built_in_theme_offers_a_copy_and_the_copy_is_edited_in_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = crate::state::classic_config();
        config.appearance.mode = AppearanceMode::Dark;
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.persist_enabled = false;
        s.use_theme_dir(Some(dir.path()));
        s.open_customize();
        let key = s
            .windows
            .registry
            .entries()
            .iter()
            .find(|e| e.content == WindowContent::Customize)
            .unwrap()
            .key
            .clone();
        let mut rt = Runtime::new(s, secondary_window_view, (1180.0, 820.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt);
        assert!(has(&rt, "customize-duplicate"));
        assert!(!has(&rt, "customize-reset-row.radius"));
        rt.click("customize-duplicate");
        frames(&mut rt);
        assert!(!has(&rt, "customize-duplicate"));
        assert!(rt.state.customize.session.is_some());
        // The search narrows the list.
        rt.update(|s, _| s.customize.query = rune::TextEdit::new("row.radius"));
        frames(&mut rt);
        assert!(has(&rt, "customize-row-row.radius"));
        assert!(!has(&rt, "customize-row-surface.page"));
        rt.update(|s, _| {
            s.customize_set("row.radius", "lg").unwrap();
        });
        frames(&mut rt);
        assert!(has(&rt, "customize-reset-row.radius"));
    }
}
