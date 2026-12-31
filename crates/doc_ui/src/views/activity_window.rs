//! The Agent Activity window: what agents did in the open vault through the editor, newest
//! first and grouped by day, with filters, and refusals in a muted danger colour.

use doc_kernel::SourceFilter;
use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, SegmentedControl, TextInput};

use crate::icons;
use crate::state::AppState;
use crate::state::activity::{ActivityRow, SourceKind};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use doc_theme::{IconSize, Space};

/// Key of the window's note filter.
pub const ACTIVITY_FILTER_KEY: &str = "activity-filter";

/// What the window means by a refusal, in its help texts.
const REFUSED_WRITES: &str =
    "writes the editor refused (your Access settings, or paths outside the vault)";

pub fn activity_window_view(s: &AppState, theme: &EditorTheme) -> El {
    let (rows, matching) = s.activity_rows();
    let w = &s.activity;
    let k = &theme.kit;
    let c = &k.c;
    let mut body = col()
        .w_full()
        .gap(theme.sp(Space::S1))
        .px(theme.sp(Space::S7))
        .py(theme.sp(Space::S5));
    if let Some(error) = &w.read_error {
        body = body.child(
            text(format!("Part of the log couldn't be read: {error}"))
                .font(k.ty.small)
                .color(c.danger.fg)
                .wrap()
                .key("activity-read-error"),
        );
    }
    if rows.is_empty() {
        body = body.child(empty_state(s, theme));
    } else {
        for r in &rows {
            if let Some(day) = &r.day {
                body = body.child(day_heading(theme, day, r.key));
            }
            body = body.child(entry_row(theme, r));
        }
    }
    let mut footer = row()
        .w_full()
        .gap(theme.sp(Space::S4))
        .center_y()
        .px(theme.sp(Space::S7))
        .py(theme.sp(Space::S2));
    let mut footer_used = false;
    if matching > rows.len() {
        footer_used = true;
        footer = footer.child(
            Button::new(format!("Show more ({} not shown)", matching - rows.len()))
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.activity_show_more())
                .build(k)
                .key("activity-show-more"),
        );
    }
    if w.has_older && !w.older_loaded {
        footer_used = true;
        footer = footer.child(
            Button::new("Load older entries")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .help("Read the log's older file too")
                .on_press(|s: &mut AppState| s.activity_load_older())
                .build(k)
                .key("activity-load-older"),
        );
    }
    if w.skipped > 0 {
        footer_used = true;
        footer = footer.child(
            text(format!(
                "{} damaged {} skipped",
                w.skipped,
                if w.skipped == 1 { "line" } else { "lines" }
            ))
            .font(k.ty.small)
            .color(c.text_faint),
        );
    }
    if footer_used {
        body = body.child(footer);
    }

    let mut root = col()
        .key("activity-window")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .child(toolbar(s, theme));
    if w.confirm_clear {
        root = root.child(confirm_clear(theme));
    }
    root.child(
        col()
            .key("activity-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
    )
    .child(footer_note(theme))
}

fn toolbar(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let w = &s.activity;
    let source_idx = match w.source {
        SourceFilter::All => 0,
        SourceFilter::Panel => 1,
        SourceFilter::Terminal => 2,
    };
    let sources = SegmentedControl::new(&["All", "Panel", "Terminal"], Some(source_idx))
        .key("activity-source")
        .label("Show entries from")
        .fit()
        .on_pick(|s: &mut AppState, idx, _| {
            s.activity.set_source(match idx {
                1 => SourceFilter::Panel,
                2 => SourceFilter::Terminal,
                _ => SourceFilter::All,
            });
        })
        .build(k);
    let refusals = Button::new("Refusals only")
        .variant(if w.refusals_only {
            ButtonVariant::Neutral
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .help(format!("Show only {REFUSED_WRITES}"))
        .on_press(|s: &mut AppState| s.activity.toggle_refusals_only())
        .build(k)
        .key("activity-refusals-only");
    let web = Button::new("Web reads")
        .variant(if w.web_only {
            ButtonVariant::Neutral
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .help("Show only reads of notes clipped from the web, and changes made after one")
        .on_press(|s: &mut AppState| s.activity.toggle_web_only())
        .build(k)
        .key("activity-web-only");
    // Terminal tools that read web content have their changes wait until the vault closes,
    // or until the user says they start afresh.
    let terminal_reads = s
        .web_reads(crate::state::web_exposure::ExposureKey::Terminal)
        .len();
    let afresh = (terminal_reads > 0).then(|| {
        Button::new("Terminal tools: start afresh")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help(format!(
                "Terminal tools read {terminal_reads} web source{} since the vault opened{}. \
                 Start afresh: what they read earlier no longer makes their changes wait (do this \
                 once you've checked what they did).",
                if terminal_reads == 1 { "" } else { "s" },
                if s.asks_because_web(crate::state::web_exposure::ExposureKey::Terminal) {
                    ", so their changes wait for you"
                } else {
                    ""
                }
            ))
            .on_press(|s: &mut AppState| {
                s.web_start_afresh(crate::state::web_exposure::ExposureKey::Terminal)
            })
            .build(k)
            .key("activity-terminal-afresh")
    });
    let filter = row().w(190.0).shrink().min_w(96.0).child(
        TextInput::new(&w.filter)
            .placeholder("Filter by note…")
            .leading_icon(k.glyph.search)
            .clear_button()
            .width(None)
            .on_edit(|s: &mut AppState| &mut s.activity.filter)
            .build(k)
            .key(ACTIVITY_FILTER_KEY),
    );
    let clear = Button::new("Clear log…")
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .disabled(!w.has_anything())
        .help("Delete every entry of this vault's log")
        .on_press(|s: &mut AppState| s.activity.confirm_clear = true)
        .build(k)
        .key("activity-clear");
    // In a narrow window the toolbar wraps onto a second line (and the filter shrinks)
    // rather than running off the edge.
    row()
        .key("activity-toolbar")
        .w_full()
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S4))
        .gap(theme.sp(Space::S3))
        .flex_wrap()
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(sources)
        .child(refusals)
        .child(web)
        .child(filter)
        .child(row().grow(1.0).min_w(0.0))
        .children(afresh)
        .child(clear)
}

fn confirm_clear(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    row()
        .key("activity-confirm-clear")
        .w_full()
        .px(theme.t.panel.toolbar_padding_x)
        .py(theme.t.panel.toolbar_padding_y)
        .gap(theme.t.panel.toolbar_gap)
        .center_y()
        .fill(c.danger.bg)
        .rule(edges::BOTTOM, theme.hairline(), c.danger.border)
        .child(
            text("Clear this vault's whole activity log? This can't be undone.")
                .font(k.ty.text_small)
                .color(c.text_base)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .wrap(),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.activity.confirm_clear = false)
                .build(k)
                .key("activity-clear-cancel"),
        )
        .child(
            Button::new("Clear log")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.activity_clear())
                .build(k)
                .key("activity-clear-confirm"),
        )
}

fn day_heading(theme: &EditorTheme, day: &str, key: u64) -> El {
    let k = &theme.kit;
    row()
        .key(format!("activity-day-{key}"))
        .w_full()
        .pt(theme.sp(Space::S5))
        .pb(theme.sp(Space::S2))
        .child(
            text(day.to_uppercase())
                .font(k.ty.small_medium)
                .color(k.c.text_faint),
        )
}

/// Who did it, in the style of its kind: the user plain, the Agent panel's agent in the
/// accent colour, a terminal tool muted behind a terminal mark (its name is its own claim).
fn source_cell(theme: &EditorTheme, r: &ActivityRow) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let label = |color| {
        text(r.source.clone())
            .font(k.ty.text_small_medium)
            .color(color)
            .shrink()
            .min_w(0.0)
            .truncate()
    };
    let cell = row()
        .w(theme.t.review.activity_source_width)
        .gap(theme.sp(Space::S2))
        .center_y()
        .help(r.source.clone());
    match r.source_kind {
        SourceKind::You => cell.child(label(c.text_base)),
        SourceKind::Panel => cell.child(label(theme.accent)),
        SourceKind::Terminal => cell
            .child(icon(&icons::TERMINAL, theme.icon(IconSize::Sm)).color(c.icon_muted))
            .child(
                text(r.source.clone())
                    .font(k.ty.text_small)
                    .color(c.text_muted)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            ),
        SourceKind::Unknown => cell.child(label(c.text_faint)),
    }
}

fn entry_row(theme: &EditorTheme, r: &ActivityRow) -> El {
    let rv = &theme.t.review;
    // Where a refusal's reason starts: under the entry's summary.
    let reason_indent =
        rv.activity_time_width + rv.activity_source_width + 2.0 * rv.activity_row_gap;
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let refusal = r.reason.is_some();
    let muted_danger = c.danger.fg.mix(c.text_muted, theme.t.review.reason_mix);
    let note_color = match (&r.open, refusal) {
        (Some(_), _) => theme.accent,
        (None, true) => c.text_muted,
        (None, false) => c.text_faint,
    };
    let mut note = row()
        .shrink()
        .min_w(0.0)
        .gap(theme.sp(Space::S2))
        .center_y()
        .child(
            text(r.note.clone())
                .font(k.ty.text_small)
                .color(note_color)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    if let Some(now) = &r.now_at {
        note = note.child(
            text(format!("(now {now})"))
                .font(k.ty.small)
                .color(c.text_faint)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    }
    if r.gone {
        note = note.child(text("(gone)").font(k.ty.small).color(c.text_faint));
    }
    if r.after_web {
        note = note.child(
            row()
                .key(format!("activity-entry-{}-web", r.key))
                .chip(&t.chip)
                .fill(c.warning.bg)
                .child(
                    text("after reading a web source")
                        .font(k.ty.small)
                        .color(c.warning.fg),
                )
                .help("The agent made this change after reading a note clipped from the web"),
        );
    }
    if r.agent_instructions {
        note = note.child(
            row()
                .key(format!("activity-entry-{}-instructions", r.key))
                .chip(&t.chip)
                .fill(c.warning.bg)
                .child(
                    text("agent instructions")
                        .font(k.ty.small)
                        .color(c.warning.fg),
                )
                .help(
                    "This file gives instructions to agents, so changes to it always waited \
                     for you",
                ),
        );
    }
    let mut line = row()
        .w_full()
        .gap(rv.activity_row_gap)
        .center_y()
        .child(
            text(r.time.clone())
                .font(k.ty.mono)
                .color(c.text_faint)
                .w(rv.activity_time_width),
        )
        .child(source_cell(theme, r))
        .child(
            text(r.summary.clone())
                .font(k.ty.text_small)
                .color(if refusal { muted_danger } else { c.text_base }),
        )
        .child(note)
        .child(row().grow(1.0).min_w(0.0));
    if let Some(lines) = &r.lines {
        line = line.child(text(lines.clone()).font(k.ty.mono).color(c.text_faint));
    }
    let mut entry = col()
        .key(format!("activity-entry-{}", r.key))
        .w_full()
        .px(t.review.entry_padding_x)
        .py(t.review.entry_padding_y)
        .radius(t.review.entry_radius)
        .gap(t.review.entry_gap)
        .child(line);
    if let Some(reason) = &r.reason {
        entry = entry.child(
            // Under the summary: past the time, the source and their gaps.
            row().w_full().child(row().w(reason_indent)).child(
                text(reason.clone())
                    .font(k.ty.small)
                    .color(muted_danger)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            ),
        );
    }
    match &r.open {
        Some(rel) => {
            let rel = rel.clone();
            k.interactive(
                entry
                    .help("Open this note")
                    .on_press(move |s: &mut AppState, tx: &mut Tx| s.activity_open_note(&rel, tx)),
            )
        }
        None => entry,
    }
}

fn empty_state(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let filtered = s.activity.filter().is_active() && !s.activity.entries.is_empty();
    let (title, detail) = if filtered {
        (
            "Nothing matches these filters".to_owned(),
            "Try another source, or clear the note filter.".to_owned(),
        )
    } else {
        (
            "No agent activity yet".to_owned(),
            format!(
                "When the Agent panel's agent or a terminal tool (doc, its MCP tools) changes a \
                 note in this vault, it is listed here, and so are {REFUSED_WRITES}."
            ),
        )
    };
    col()
        .key("activity-empty")
        .w_full()
        .pt(theme.sp(Space::S40))
        .px(theme.sp(Space::S20))
        .gap(theme.sp(Space::S4))
        .center()
        .child(text(title).font(k.ty.body_medium).color(c.text_base))
        .child(
            text(detail)
                .font(k.ty.text_small)
                .color(c.text_muted)
                .wrap()
                .align(rune::Align::Center)
                .max_w(420.0),
        )
}

/// The log's honest limits, always in view.
fn footer_note(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    row()
        .key("activity-footer")
        .w_full()
        .px(theme.sp(Space::S7))
        .py(theme.sp(Space::S3))
        .rule(edges::TOP, theme.hairline(), c.border_muted)
        .child(
            text(
                "Records what agents do through the editor only, not changes plugins make in \
                 response. Kept outside the vault, but not tamper-proof.",
            )
            .font(k.ty.small)
            .color(c.text_faint)
            .w_full()
            .wrap(),
        )
}
