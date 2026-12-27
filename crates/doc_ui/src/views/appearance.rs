//! The Appearance window: the themes as cards (each a small mock-up drawn in that theme), the
//! mode, density and corners, the accent, fonts and sizes, style snippets, and what is wrong
//! with the theme files. Every change shows at once in every window.

use doc_kernel::core_commands;
use doc_storage::config::{AppearanceMode, CornerChoice, DensityChoice};
use doc_theme::{IconSize, R, Severity, Space};
use rune::{El, ScrollSpec, TextEdit, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, SegmentedControl, Switch, TextInput};

use crate::icons;
use crate::state::AppState;
use crate::state::look::ThemeChoice;
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;

/// The window's root key.
pub const APPEARANCE_KEY: &str = "appearance-window";

/// Draws the Appearance window.
pub fn appearance_view(s: &AppState, theme: &EditorTheme) -> El {
    let a = &theme.t.appearance;
    let mut body = col()
        .key("appearance-body")
        .w_full()
        .max_w(a.content_width)
        .gap(a.section_gap)
        .px(theme.sp(Space::S7))
        .py(theme.sp(Space::S6));
    if s.vault_theme_offered() {
        body = body.child(vault_theme_banner(theme));
    }
    // Problems come first while there are any, last (saying there are none) otherwise.
    let problems = s.theme_problems();
    if !problems.is_empty() {
        body = body.child(problems_section(&problems, theme));
    }
    body = body
        .child(themes_section(s, theme))
        .child(choices_section(s, theme))
        .child(accent_section(s, theme))
        .child(fonts_section(s, theme))
        .child(styles_section(s, theme));
    if problems.is_empty() {
        body = body.child(problems_section(&problems, theme));
    }
    col()
        .key(APPEARANCE_KEY)
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.editor_bg)
        .child(toolbar(theme))
        .child(
            col()
                .key("appearance-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .items_center()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
}

fn toolbar(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let action = |label: &'static str, help: &'static str, cmd: &'static str, key: &str| {
        Button::new(label)
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .help(help)
            .on_press(move |s: &mut AppState, tx: &mut Tx| s.execute_command(cmd, tx))
            .build(k)
            .key(key.to_owned())
    };
    row()
        .key("appearance-toolbar")
        .w_full()
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S4))
        .gap(theme.sp(Space::S3))
        .flex_wrap()
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(text("Appearance").font(k.ty.body_medium).color(c.text_base))
        .child(row().grow(1.0).min_w(0.0))
        .child(action(
            "Duplicate theme",
            "Make your own copy of the theme in use, to edit",
            core_commands::DUPLICATE_THEME,
            "appearance-duplicate",
        ))
        .child(action(
            "Open themes folder",
            "Show the folder your theme files are in",
            core_commands::OPEN_THEMES_FOLDER,
            "appearance-open-folder",
        ))
        .child(action(
            "Reload",
            "Read the theme files again",
            core_commands::RELOAD_THEMES,
            "appearance-reload",
        ))
}

/// "This vault has its own theme · Use it": shown in the Appearance window and at the top of
/// the main window until the user answers.
pub fn vault_theme_banner(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    row()
        .key("vault-theme-banner")
        .w_full()
        .px(t.banner.padding_x)
        .py(t.banner.slim_padding_y)
        .gap(t.banner.gap)
        .center_y()
        .justify_between()
        .fill(c.info.bg)
        .rule(edges::BOTTOM, theme.hairline(), c.info.border)
        .child(
            row()
                .gap(t.banner.icon_gap)
                .center_y()
                .shrink()
                .child(icon(&icons::SUN, t.banner.icon).color(c.info.icon))
                .child(
                    text("This vault has its own theme")
                        .font(k.ty.small_medium)
                        .color(c.info.fg)
                        .truncate(),
                ),
        )
        .child(
            row()
                .gap(t.banner.actions_gap)
                .center_y()
                .child(
                    Button::new("Not now")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .help("Keep your theme; you can pick the vault's later in Appearance")
                        .on_press(|s: &mut AppState| s.choose_vault_theme(false))
                        .build(k)
                        .key("vault-theme-no"),
                )
                .child(
                    Button::new("Use it")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .help("Draw the app in this vault's theme while it is open")
                        .on_press(|s: &mut AppState| s.choose_vault_theme(true))
                        .build(k)
                        .key("vault-theme-yes"),
                ),
        )
}

/// A section: its title, an optional explanation, and its body.
fn section(theme: &EditorTheme, key: &str, title: &str, note: Option<&str>, body: El) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut head = col().gap(theme.sp(Space::S1)).child(
        text(title.to_owned())
            .font(k.ty.ui_medium)
            .color(c.text_base),
    );
    if let Some(note) = note {
        head = head.child(
            text(note.to_owned())
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap(),
        );
    }
    col()
        .key(key.to_owned())
        .w_full()
        .gap(theme.t.appearance.heading_gap)
        .child(head)
        .child(body)
}

fn themes_section(s: &AppState, theme: &EditorTheme) -> El {
    let dark = s.theme_mode().is_dark();
    let chosen = s.chosen_theme_id();
    let mut cards = row().w_full().flex_wrap().gap(theme.t.appearance.card_gap);
    for (idx, choice) in s.theme_choices().into_iter().enumerate() {
        let selected = choice.id == chosen;
        cards = cards.child(theme_card(s, theme, &choice, idx, dark, selected));
    }
    section(
        theme,
        "appearance-themes",
        "Theme",
        Some("Each card is drawn in its own theme. Click one to use it."),
        cards,
    )
}

/// A theme's card: a small mock-up of the app drawn with the theme's own colours, corners and
/// fonts, then its name and where it comes from.
fn theme_card(
    s: &AppState,
    theme: &EditorTheme,
    choice: &ThemeChoice,
    idx: usize,
    dark: bool,
    selected: bool,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let a = &theme.t.appearance;
    let own = s.theme_preview(&choice.id, dark);
    let name = row()
        .w_full()
        .px(theme.sp(Space::S1))
        .gap(theme.sp(Space::S2))
        .center_y()
        .child(
            text(choice.name.clone())
                .font(k.ty.small_medium)
                .color(c.text_base)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(text(choice.source).font(k.ty.small).color(c.text_faint));
    let id = choice.id.clone();
    let card = col()
        .key(format!("theme-card-{idx}"))
        .w(a.card_width)
        .gap(theme.sp(Space::S3))
        .padding(theme.sp(Space::S3))
        .radius(theme.radius(R::Xl))
        .border(
            if selected {
                theme.hairline() * 2.0
            } else {
                theme.hairline()
            },
            if selected {
                theme.accent
            } else {
                c.border_muted
            },
        )
        .fill(if selected {
            theme.t.card.selected_fill
        } else {
            rune::Color::TRANSPARENT
        })
        .child(mock_up(
            &own,
            a.card_width - theme.sp(Space::S3) * 2.0,
            a.mock_height,
        ))
        .child(name)
        .on_press(move |s: &mut AppState| s.select_theme(&id));
    k.interactive(card)
}

/// The app in miniature, in theme `own`: a title bar, a sidebar of rows, and a note with a
/// heading, lines of text, a link and a button.
fn mock_up(own: &EditorTheme, w: f32, h: f32) -> El {
    let k = &own.kit;
    let c = &k.c;
    let line = |width: f32, fill| {
        row()
            .w(width)
            .h(own.sp(Space::S2))
            .radius(own.radius(R::Full))
            .fill(fill)
    };
    let bar = row()
        .w_full()
        .h(own.sp(Space::S6))
        .px(own.sp(Space::S3))
        .gap(own.sp(Space::S1))
        .center_y()
        .fill(own.chrome_bg)
        .rule(edges::BOTTOM, own.hairline(), c.border_muted)
        .child(line(w * 0.18, c.text_faint));
    let mut sidebar = col()
        .w(w * 0.3)
        .h_full()
        .gap(own.sp(Space::S2))
        .px(own.sp(Space::S2))
        .py(own.sp(Space::S3))
        .fill(own.sidebar_bg)
        .rule(edges::RIGHT, own.hairline(), c.border_muted);
    for (i, frac) in [0.7, 0.5, 0.6].into_iter().enumerate() {
        let r = row()
            .w_full()
            .px(own.sp(Space::S1))
            .py(own.sp(Space::Hair))
            .radius(own.t.row.radius)
            .child(line(
                w * 0.3 * frac,
                if i == 0 { own.accent } else { c.text_faint },
            ));
        sidebar = sidebar.child(if i == 0 {
            r.fill(own.t.row.selected_fill)
        } else {
            r
        });
    }
    let note = col()
        .grow(1.0)
        .h_full()
        .gap(own.sp(Space::S2))
        .px(own.sp(Space::S4))
        .py(own.sp(Space::S3))
        .fill(own.editor_bg)
        .child(text("Aa").font(k.ty.ui_medium).color(c.text_base))
        .child(line(w * 0.5, c.text_muted))
        .child(
            row()
                .gap(own.sp(Space::S1))
                .child(line(w * 0.16, c.text_muted))
                .child(line(w * 0.14, own.wikilink_resolved)),
        )
        .child(
            row()
                .px(own.sp(Space::S3))
                .py(own.sp(Space::S1))
                .radius(own.t.chip.radius)
                .fill(own.accent)
                .child(line(w * 0.1, c.icon_contrast)),
        );
    col()
        .w(w)
        .h(h)
        .radius(own.radius(R::Lg))
        .clip_rounded(own.radius(R::Lg))
        .border(own.hairline(), c.border_muted)
        .fill(own.chrome_bg)
        .child(bar)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar)
                .child(note),
        )
}

/// A labelled row: the label in a fixed column, then the control.
fn setting(theme: &EditorTheme, label: &str, control: El) -> El {
    let k = &theme.kit;
    row()
        .w_full()
        .gap(theme.sp(Space::S5))
        .center_y()
        .child(
            row().w(theme.t.appearance.label_width).child(
                text(label.to_owned())
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted),
            ),
        )
        .child(control)
}

fn choices_section(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let ap = &s.kernel.config.appearance;
    let mode = SegmentedControl::new(
        &["Follow the system", "Light", "Dark"],
        Some(match ap.mode {
            AppearanceMode::System => 0,
            AppearanceMode::Light => 1,
            AppearanceMode::Dark => 2,
        }),
    )
    .key("appearance-mode")
    .label("Mode")
    .fit()
    .on_pick(|s: &mut AppState, idx, _| {
        s.set_appearance_mode(match idx {
            1 => AppearanceMode::Light,
            2 => AppearanceMode::Dark,
            _ => AppearanceMode::System,
        })
    })
    .build(k);
    let density = SegmentedControl::new(
        &["Theme's", "Compact", "Regular", "Comfortable"],
        Some(match ap.density {
            None => 0,
            Some(DensityChoice::Compact) => 1,
            Some(DensityChoice::Regular) => 2,
            Some(DensityChoice::Comfortable) => 3,
        }),
    )
    .key("appearance-density")
    .label("Density")
    .fit()
    .on_pick(|s: &mut AppState, idx, _| {
        s.set_density(match idx {
            1 => Some(DensityChoice::Compact),
            2 => Some(DensityChoice::Regular),
            3 => Some(DensityChoice::Comfortable),
            _ => None,
        })
    })
    .build(k);
    let corners = SegmentedControl::new(
        &["Sharp", "Theme's", "Round"],
        Some(match ap.corners {
            CornerChoice::Sharp => 0,
            CornerChoice::Default => 1,
            CornerChoice::Round => 2,
        }),
    )
    .key("appearance-corners")
    .label("Corners")
    .fit()
    .on_pick(|s: &mut AppState, idx, _| {
        s.set_corners(match idx {
            0 => CornerChoice::Sharp,
            2 => CornerChoice::Round,
            _ => CornerChoice::Default,
        })
    })
    .build(k);
    section(
        theme,
        "appearance-choices",
        "Mode and shape",
        None,
        col()
            .w_full()
            .gap(theme.sp(Space::S4))
            .child(setting(theme, "Mode", mode))
            .child(setting(theme, "Density", density))
            .child(setting(theme, "Corners", corners)),
    )
}

fn accent_section(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let current = s.kernel.config.appearance.accent.as_deref();
    let side = theme.t.appearance.swatch;
    let mut swatches = row().gap(theme.sp(Space::S3)).center_y().child(
        Button::new("Theme's")
            .variant(if current.is_none() {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .control_size(ControlSize::Small)
            .help("Use the theme's own accent")
            .on_press(|s: &mut AppState| {
                let _ = s.set_accent(None);
                s.look.drafts.accent = TextEdit::new("");
            })
            .build(k)
            .key("accent-theme"),
    );
    for (name, literal, color) in s.accent_presets() {
        let picked = current == Some(literal.as_str());
        let set = literal.clone();
        swatches = swatches.child(
            k.interactive(
                row()
                    .key(format!("accent-{name}"))
                    .w(side)
                    .h(side)
                    .radius(theme.radius(R::Full))
                    .fill(color)
                    .border(
                        if picked {
                            theme.hairline() * 2.0
                        } else {
                            theme.hairline()
                        },
                        if picked { c.text_base } else { c.border_muted },
                    )
                    .help(name.to_owned())
                    .on_press(move |s: &mut AppState| {
                        let _ = s.set_accent(Some(&set));
                        s.look.drafts.accent = TextEdit::new(&set);
                    }),
            ),
        );
    }
    let custom = field(
        s,
        theme,
        "accent",
        &s.look.drafts.accent,
        "#rrggbb or oklch(L C H)",
        |s| &mut s.look.drafts.accent,
    );
    section(
        theme,
        "appearance-accent",
        "Accent",
        Some("The colour of selections, links and the main buttons."),
        col()
            .w_full()
            .gap(theme.sp(Space::S4))
            .child(swatches)
            .child(setting(theme, "Your own", custom)),
    )
}

/// A text field that is used on Return or when it loses focus, with why it couldn't be under
/// it.
fn field(
    s: &AppState,
    theme: &EditorTheme,
    name: &'static str,
    edit: &TextEdit,
    placeholder: &str,
    on_edit: fn(&mut AppState) -> &mut TextEdit,
) -> El {
    let k = &theme.kit;
    let mut out = col().gap(theme.sp(Space::S1)).child(
        TextInput::new(edit)
            .placeholder(placeholder.to_owned())
            .width(Some(theme.t.appearance.field_width))
            .on_edit(on_edit)
            .on_submit(move |s: &mut AppState, _| s.commit_appearance_field(name))
            .on_blur(move |s: &mut AppState, _| s.commit_appearance_field(name))
            .build(k)
            .key(format!("appearance-field-{name}")),
    );
    if let Some(error) = s.look.drafts.errors.get(name) {
        out = out.child(
            text(error.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .key(format!("appearance-error-{name}")),
        );
    }
    out
}

fn fonts_section(s: &AppState, theme: &EditorTheme) -> El {
    let d = &s.look.drafts;
    section(
        theme,
        "appearance-fonts",
        "Text",
        Some("Leave a field empty to use the theme's. Fonts must be installed."),
        col()
            .w_full()
            .gap(theme.sp(Space::S4))
            .child(setting(
                theme,
                "Interface font",
                field(s, theme, "ui_font", &d.ui_font, "Theme's font", |s| {
                    &mut s.look.drafts.ui_font
                }),
            ))
            .child(setting(
                theme,
                "Code font",
                field(s, theme, "mono_font", &d.mono_font, "Theme's font", |s| {
                    &mut s.look.drafts.mono_font
                }),
            ))
            .child(setting(
                theme,
                "Editor text size",
                field(
                    s,
                    theme,
                    "editor_size",
                    &d.editor_size,
                    "Theme's size",
                    |s| &mut s.look.drafts.editor_size,
                ),
            ))
            .child(setting(
                theme,
                "Note width",
                field(
                    s,
                    theme,
                    "prose_width",
                    &d.prose_width,
                    "Theme's width",
                    |s| &mut s.look.drafts.prose_width,
                ),
            )),
    )
}

fn styles_section(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let on = &s.kernel.config.appearance.styles;
    let mut list = col().w_full().gap(theme.sp(Space::S2));
    let styles = s.look.registry.styles();
    if styles.is_empty() {
        list = list.child(
            text("No snippets yet. A snippet changes a few values over any theme.")
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap(),
        );
    }
    for (idx, style) in styles.iter().enumerate() {
        let id = style.id.clone();
        let mut r = row().w_full().gap(theme.sp(Space::S3)).center_y().child(
            Switch::new(on.contains(&style.id))
                .label(style.name())
                .control_size(ControlSize::Small)
                .on_toggle(move |s: &mut AppState| s.toggle_style(&id))
                .build(k)
                .key(format!("style-toggle-{idx}")),
        );
        if !style.problems.is_empty() {
            r = r.child(
                text(format!("{} problems", style.problems.len()))
                    .font(k.ty.small)
                    .color(c.warning.fg),
            );
        }
        list = list.child(r);
    }
    let actions = row()
        .gap(theme.sp(Space::S3))
        .child(
            Button::new("New snippet")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    if let Err(e) = s.new_style_snippet() {
                        s.set_status(e);
                    }
                })
                .build(k)
                .key("style-new"),
        )
        .child(
            Button::new("Open folder")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState, tx: &mut Tx| s.open_theme_folder(true, tx))
                .build(k)
                .key("style-open-folder"),
        );
    section(
        theme,
        "appearance-styles",
        "Style snippets",
        Some("Switched-on snippets apply over the theme, in order."),
        col()
            .w_full()
            .gap(theme.sp(Space::S4))
            .child(list)
            .child(actions),
    )
}

fn problems_section(problems: &[doc_theme::Diagnostic], theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut list = col().w_full().gap(theme.sp(Space::S2));
    if problems.is_empty() {
        list = list.child(
            text("No problems with your theme files.")
                .font(k.ty.small)
                .color(c.text_faint),
        );
    }
    for (idx, p) in problems.iter().enumerate() {
        let (glyph, colour) = match p.severity {
            Severity::Error => (&icons::CALLOUT_DANGER, c.danger.fg),
            _ => (&icons::CALLOUT_WARNING, c.warning.fg),
        };
        list = list.child(
            row()
                .key(format!("theme-problem-{idx}"))
                .w_full()
                .gap(theme.sp(Space::S3))
                .child(icon(glyph, theme.icon(IconSize::Sm)).color(colour))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(theme.sp(Space::Hair))
                        .child(
                            text(if p.line == 0 {
                                p.file.clone()
                            } else {
                                format!("{}:{}:{}", p.file, p.line, p.col)
                            })
                            .font(k.ty.mono)
                            .color(c.text_muted)
                            .truncate(),
                        )
                        .child(
                            text(p.message.clone())
                                .font(k.ty.small)
                                .color(c.text_base)
                                .wrap(),
                        ),
                ),
        );
    }
    section(
        theme,
        "appearance-problems",
        "Problems",
        Some("A theme file with an error keeps its last good version until it's fixed."),
        list,
    )
}
