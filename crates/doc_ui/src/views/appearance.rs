//! The Appearance window: the themes as cards (each a small mock-up drawn in that theme), the
//! mode, density, corners and panes, the accent, fonts and sizes, style snippets, and what is wrong
//! with the theme files. Every change shows at once in every window.

use doc_kernel::core_commands;
use doc_storage::config::{AppearanceMode, CornerChoice, DensityChoice, PaneChoice};
use doc_theme::{IconSize, R, Severity, Space};
use rune::{El, ScrollSpec, TextEdit, Tx, col, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, SegmentedControl, SegmentedLook, Switch, TextInput,
};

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
    let problems: &[doc_theme::Diagnostic] = &problems;
    if !problems.is_empty() {
        body = body.child(problems_section(problems, theme));
    }
    body = body
        .child(themes_section(s, theme))
        .child(choices_section(s, theme))
        .child(accent_section(s, theme))
        .child(fonts_section(s, theme))
        .child(styles_section(s, theme));
    if problems.is_empty() {
        body = body.child(problems_section(problems, theme));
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
                    Button::new("Keep mine")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .help("Keep your theme; you can switch to the vault's in Appearance")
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
    let mut cards = row()
        .w_full()
        .flex_wrap()
        .gap(theme.t.appearance.card_gap)
        .role("radiogroup")
        .label("Theme");
    for (idx, choice) in s.theme_choices().into_iter().enumerate() {
        let selected = choice.id == chosen;
        cards = cards.child(theme_card(s, theme, &choice, idx, dark, selected));
    }
    let editable = matches!(
        s.look
            .registry
            .editability(&chosen, s.vault_theme_editable()),
        doc_kernel::themes::Editable::File(_)
    );
    let customize = Button::new("Customize…")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .help(if editable {
            "Edit every value of the theme in use"
        } else {
            "See every value of the theme in use, and make a copy to edit"
        })
        .on_press(|s: &mut AppState| s.open_customize())
        .build(&theme.kit)
        .key("appearance-customize");
    let mut body = col()
        .w_full()
        .gap(theme.sp(Space::S4))
        .child(cards)
        .child(row().child(customize));
    if s.vault_has_theme() {
        body = body.child(
            Switch::new(s.vault_theme_in_use())
                .label("Use this vault's theme while it is open")
                .control_size(ControlSize::Small)
                .on_toggle(|s: &mut AppState| {
                    let on = s.vault_theme_in_use();
                    s.choose_vault_theme(!on);
                })
                .build(&theme.kit)
                .key("vault-theme-switch"),
        );
    }
    section(
        theme,
        "appearance-themes",
        "Theme",
        Some("Each card is drawn in its own theme. Click one to use it."),
        body,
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
        .child(
            text(choice.source.as_str())
                .font(k.ty.small)
                .color(c.text_faint),
        );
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
        .role("radio")
        .label(format!("{}, {}", choice.name, choice.source))
        .checked(selected)
        .focusable(true)
        .on_press(move |s: &mut AppState| s.select_theme(&id));
    k.interactive(card)
}

/// The app in miniature, in theme `own`: a title bar, a sidebar of rows, and a note with a
/// heading, lines of text, a link and a button.
pub(crate) fn mock_up(own: &EditorTheme, w: f32, h: f32) -> El {
    let k = &own.kit;
    let c = &k.c;
    let line = |width: f32, fill| {
        row()
            .w(width)
            .h(own.sp(Space::S2))
            .radius(own.radius(R::Full))
            .fill(fill)
    };
    // A theme with card panes shows them as small cards on its page.
    let cards = own.cards();
    let gap = if cards { own.sp(Space::S2) } else { 0.0 };
    let card = |e: El| {
        if cards {
            // Glass shows its rim; the mock-up is too small to be worth a blur.
            own.glass(
                e.radius(own.radius(R::Md))
                    .clip_rounded(own.radius(R::Md))
                    .border(own.hairline(), c.border_muted),
                0.0,
            )
        } else {
            e
        }
    };
    let bar = row()
        .w_full()
        .h(own.sp(Space::S6))
        .px(own.sp(Space::S3))
        .gap(own.sp(Space::S1))
        .center_y()
        .fill(own.backdrop(own.chrome_bg))
        .rule(edges::BOTTOM, own.chrome_rule(), c.border_muted)
        .child(line(w * 0.18, c.text_faint));
    let sidebar_w = w * 0.3 - gap * 1.5;
    let mut sidebar = col()
        .w(sidebar_w)
        .h_full()
        .gap(own.sp(Space::S2))
        .px(own.sp(Space::S2))
        .py(own.sp(Space::S3))
        .fill(own.sidebar_bg)
        .rule(edges::RIGHT, own.chrome_rule(), c.border_muted);
    for (i, frac) in [0.7, 0.5, 0.6].into_iter().enumerate() {
        let r = row()
            .w_full()
            .px(own.sp(Space::S1))
            .py(own.sp(Space::Hair))
            .radius(own.t.row.radius)
            .child(line(
                sidebar_w * frac,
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
    own.page(
        col()
            .w(w)
            .h(h)
            .radius(own.radius(R::Lg))
            .clip_rounded(own.radius(R::Lg))
            .border(own.hairline(), c.border_muted)
            .fill(own.backdrop(own.chrome_bg)),
        (w, h),
    )
    .child(bar)
    .child(
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(gap)
            .px(gap)
            .pb(gap)
            .child(card(sidebar))
            .child(card(note)),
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

/// The kit the Appearance window's segmented controls are drawn with: in the light mode, a
/// darker track and edges, so the chosen segment stands out from the rest.
fn segmented_kit(theme: &EditorTheme) -> Kit {
    let mut k = theme.kit.clone();
    if theme.kit.dark {
        let fill = theme.t.appearance.segment_indicator;
        // Only a theme that lifts the chosen segment needs a look of its own.
        if fill != theme.kit.c.bg_base {
            k.metrics.segmented_look = Some(SegmentedLook {
                indicator_fill: fill,
                ..SegmentedLook::kit(&theme.kit)
            });
        }
    } else {
        let c = &theme.kit.c;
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

/// Each segmented control as wide as its labels need, or all as wide as the theme says.
trait ThemedWidth {
    fn themed_width(self, theme: &EditorTheme) -> Self;
}

impl ThemedWidth for SegmentedControl {
    fn themed_width(self, theme: &EditorTheme) -> Self {
        match theme.t.appearance.segment_width {
            w if w > 0.0 => self.width(Some(w)),
            _ => self.fit(),
        }
    }
}

fn choices_section(s: &AppState, theme: &EditorTheme) -> El {
    let k = &segmented_kit(theme);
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
    .themed_width(theme)
    .on_pick(|s: &mut AppState, idx, _| {
        s.set_appearance_mode(match idx {
            1 => AppearanceMode::Light,
            2 => AppearanceMode::Dark,
            _ => AppearanceMode::System,
        })
    })
    .build(k);
    let density = SegmentedControl::new(
        &["Theme default", "Compact", "Regular", "Comfortable"],
        Some(match ap.density {
            None => 0,
            Some(DensityChoice::Compact) => 1,
            Some(DensityChoice::Regular) => 2,
            Some(DensityChoice::Comfortable) => 3,
        }),
    )
    .key("appearance-density")
    .label("Density")
    .themed_width(theme)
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
        &["Theme default", "Sharp", "Round"],
        Some(match ap.corners {
            CornerChoice::Default => 0,
            CornerChoice::Sharp => 1,
            CornerChoice::Round => 2,
        }),
    )
    .key("appearance-corners")
    .label("Corners")
    .themed_width(theme)
    .on_pick(|s: &mut AppState, idx, _| {
        s.set_corners(match idx {
            1 => CornerChoice::Sharp,
            2 => CornerChoice::Round,
            _ => CornerChoice::Default,
        })
    })
    .build(k);
    let panes = SegmentedControl::new(
        &["Theme default", "Flat", "Cards"],
        Some(match ap.panes {
            PaneChoice::ThemeDefault => 0,
            PaneChoice::Flat => 1,
            PaneChoice::Cards => 2,
        }),
    )
    .key("appearance-panes")
    .label("Panes")
    .themed_width(theme)
    .on_pick(|s: &mut AppState, idx, _| {
        s.set_panes(match idx {
            1 => PaneChoice::Flat,
            2 => PaneChoice::Cards,
            _ => PaneChoice::ThemeDefault,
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
            .child(setting(theme, "Corners", corners))
            .child(setting(theme, "Panes", panes)),
    )
}

fn accent_section(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let current = s.kernel.config.appearance.accent.as_deref();
    let side = theme.t.appearance.swatch;
    let mut swatches = row()
        .gap(theme.sp(Space::S3))
        .center_y()
        .role("radiogroup")
        .label("Accent colour")
        .child(
            Button::new("Theme default")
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
    for (label, name, color) in s.accent_presets() {
        let picked = current == Some(name);
        swatches = swatches.child(
            k.interactive(
                row()
                    .key(format!("accent-{label}"))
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
                    .help(label.to_owned())
                    .role("radio")
                    .label(label.to_owned())
                    .checked(picked)
                    .focusable(true)
                    .on_press(move |s: &mut AppState| {
                        // A preset is shown by its swatch; the field is for colours typed in.
                        if s.set_accent(Some(name)).is_ok() {
                            s.look.drafts.accent = TextEdit::new("");
                        }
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
            .child(if theme.t.appearance.controls_aligned {
                setting(theme, "Preset", swatches)
            } else {
                swatches
            })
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
                field(s, theme, "ui_font", &d.ui_font, "Theme default", |s| {
                    &mut s.look.drafts.ui_font
                }),
            ))
            .child(setting(
                theme,
                "Code font",
                field(s, theme, "mono_font", &d.mono_font, "Theme default", |s| {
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
                    "Theme default",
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
                    "Theme default",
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
        let aligned = theme.t.appearance.controls_aligned;
        let switch = Switch::new(on.contains(&style.id)).label(style.name());
        // In the control column, the name is the setting's label; the switch still says it.
        let switch = if aligned { switch.hide_label() } else { switch };
        let mut r = row().gap(theme.sp(Space::S3)).center_y().child(
            switch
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
        list = list.child(if aligned {
            setting(theme, &style.name(), r)
        } else {
            r.w_full()
        });
    }
    let actions = row()
        .gap(theme.sp(Space::S3))
        .child(
            Button::new("New snippet")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(
                    |s: &mut AppState, tx: &mut Tx| match s.new_style_snippet() {
                        // Opened at once, to be written.
                        Ok(path) => {
                            if let Err(e) = tx.open_path(&path) {
                                s.set_status(format!("Couldn't open {}: {e}", path.display()));
                            }
                        }
                        Err(e) => s.set_status(e),
                    },
                )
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
        Some(
            "A theme file with an error keeps its last good version, if it had one, until it's fixed.",
        ),
        list,
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use doc_kernel::core_commands;
    use doc_storage::config::{AppConfig, AppearanceMode};
    use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};

    use crate::state::AppState;
    use crate::views::shell::app_view;
    use crate::views::window::secondary_window_view;
    use crate::windows::WindowContent;

    fn frames(rt: &mut Runtime<AppState>) {
        for i in 0..3 {
            rt.frame(i as f64 * 0.016);
        }
    }

    fn press(rt: &mut Runtime<AppState>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        frames(rt);
    }

    fn element(rt: &Runtime<AppState>, key: &str) -> ElementInfo {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element {key}"))
    }

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A state reading themes from `dir` and saving its config there.
    fn state(dir: &tempfile::TempDir) -> AppState {
        let path = dir.path().join("config.json");
        let mut config = crate::state::classic_config();
        config.appearance.mode = AppearanceMode::Dark;
        config.save_to(&path).unwrap();
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.use_theme_dir(Some(dir.path()));
        s.persist_enabled = true;
        s.config_path = Some(path);
        s
    }

    /// The theme picker, driven by its keys: it opens on the theme in use, Down previews the
    /// next, Escape goes back, and the config file isn't touched.
    #[test]
    fn the_picker_previews_by_key_and_escape_leaves_the_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("themes/big.toml"),
            "name = \"Big\"\n[row]\nradius = 20\n",
        );
        let s = state(&dir);
        let config = dir.path().join("config.json");
        let bytes = std::fs::read(&config).unwrap();
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        frames(&mut rt);
        let key_before = rt.state.theme_key();
        rt.update(|s, tx| s.execute_command(core_commands::SELECT_THEME, tx));
        frames(&mut rt);
        assert_eq!(
            rt.state.look.picker_highlight.as_deref(),
            Some(doc_theme::CLASSIC_ID)
        );
        press(&mut rt, Key::Down);
        assert_eq!(rt.state.active_theme_id(), doc_theme::MODERN_ID);
        press(&mut rt, Key::Down);
        assert_eq!(rt.state.active_theme_id(), doc_theme::PRISM_ID);
        press(&mut rt, Key::Down);
        assert_eq!(rt.state.active_theme_id(), "user:big");
        assert_eq!(rt.state.theme().t.row.radius, 20.0);
        assert_ne!(
            rt.state.theme_key(),
            key_before,
            "the preview is in the key"
        );
        press(&mut rt, Key::Escape);
        assert!(rt.state.palette.mode.is_none());
        assert_eq!(rt.state.theme_key(), key_before);
        assert_eq!(rt.state.theme().t.row.radius, 7.0);
        assert_eq!(std::fs::read(&config).unwrap(), bytes, "byte for byte");

        // Enter keeps the highlighted theme.
        rt.update(|s, tx| s.execute_command(core_commands::SELECT_THEME, tx));
        frames(&mut rt);
        for _ in 0..3 {
            press(&mut rt, Key::Down);
        }
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.kernel.config.appearance.theme, "user:big");
    }

    /// The Appearance window: cards and swatches are radios that say which is chosen, a
    /// swatch picks a preset, and the vault's switch shows only with a vault theme.
    #[test]
    fn appearance_cards_and_swatches_are_radios() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = state(&dir);
        let key = s.windows.registry.open(WindowContent::Appearance, None);
        s.reset_appearance_drafts();
        let mut rt = Runtime::new(s, secondary_window_view, (900.0, 1400.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt);
        let card = element(&rt, "theme-card-0");
        assert_eq!(card.role, "radio");
        assert!(card.focusable);
        assert!(
            card.accessible_name
                .as_deref()
                .is_some_and(|n| n.starts_with("Classic")),
            "{:?}",
            card.accessible_name
        );
        let swatch = element(&rt, "accent-Purple");
        assert_eq!(swatch.role, "radio");
        assert!(swatch.focusable);
        assert!(
            rt.elements()
                .iter()
                .all(|e| e.key.as_deref() != Some("vault-theme-switch"))
        );

        // A bad colour typed, then a swatch: the error goes, and the preset is saved.
        rt.update(|s, _| {
            s.look.drafts.accent = rune::TextEdit::new("nope(");
            s.commit_appearance_field("accent");
        });
        frames(&mut rt);
        element(&rt, "appearance-error-accent");
        rt.click("accent-Purple");
        frames(&mut rt);
        assert!(rt.state.look.drafts.errors.is_empty());
        assert!(
            rt.elements()
                .iter()
                .all(|e| e.exiting || e.key.as_deref() != Some("appearance-error-accent"))
        );
        let disk = AppConfig::load_from(&dir.path().join("config.json")).unwrap();
        assert_eq!(disk.appearance.accent.as_deref(), Some("violet"));
    }
}
