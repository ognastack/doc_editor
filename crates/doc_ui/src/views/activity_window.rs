//! The Agent Activity window: what agents did in the open vault through the editor, newest
//! first and grouped by day, with filters, and refusals in a muted danger colour.

use doc_kernel::SourceFilter;
use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, SegmentedControl, TextInput};

use crate::state::AppState;
use crate::state::activity::ActivityRow;
use crate::theme::EditorTheme;

/// Where a refusal's reason starts: under the entry's summary.
const REASON_INDENT: f32 = TIME_WIDTH + SOURCE_WIDTH + 2.0 * ROW_GAP;
const TIME_WIDTH: f32 = 42.0;
const SOURCE_WIDTH: f32 = 110.0;
const ROW_GAP: f32 = 8.0;

/// Key of the window's note filter.
pub const ACTIVITY_FILTER_KEY: &str = "activity-filter";

pub fn activity_window_view(s: &AppState, theme: &EditorTheme) -> El {
    let (rows, matching) = s.activity_rows();
    let w = &s.activity;
    let mut body = col().w_full().gap(2.0).px(14.0).py(10.0);
    if rows.is_empty() {
        body = body.child(empty_state(s, theme));
    } else {
        for r in &rows {
            if let Some(day) = &r.day {
                body = body.child(day_heading(theme, day, r.index));
            }
            body = body.child(entry_row(theme, r));
        }
    }
    let k = &theme.kit;
    let c = &k.c;
    let mut footer = row().w_full().gap(8.0).center_y().px(14.0).py(4.0);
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
    let sources =
        SegmentedControl::new(&["All", "Agent panel", "Terminal tools"], Some(source_idx))
            .key("activity-source")
            .width(Some(340.0))
            .on_pick(|s: &mut AppState, idx, _| {
                s.activity.source = match idx {
                    1 => SourceFilter::Panel,
                    2 => SourceFilter::Terminal,
                    _ => SourceFilter::All,
                };
                s.activity.shown = crate::state::activity::ACTIVITY_PAGE;
            })
            .build(k);
    let refusals = Button::new("Refusals only")
        .variant(if w.refusals_only {
            ButtonVariant::Neutral
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .help("Show only writes your Access settings refused")
        .on_press(|s: &mut AppState| s.activity.refusals_only = !s.activity.refusals_only)
        .build(k)
        .key("activity-refusals-only");
    let filter = TextInput::new(&w.filter)
        .placeholder("Filter by note…")
        .leading_icon(k.glyph.search)
        .clear_button()
        .width(Some(190.0))
        .on_edit(|s: &mut AppState| &mut s.activity.filter)
        .build(k)
        .key(ACTIVITY_FILTER_KEY);
    let clear = Button::new("Clear log…")
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .disabled(w.entries.is_empty())
        .help("Delete every entry of this vault's log")
        .on_press(|s: &mut AppState| s.activity.confirm_clear = true)
        .build(k)
        .key("activity-clear");
    row()
        .key("activity-toolbar")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_muted)
        .child(sources)
        .child(refusals)
        .child(filter)
        .child(row().grow(1.0))
        .child(clear)
}

fn confirm_clear(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    row()
        .key("activity-confirm-clear")
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(c.danger.bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], c.danger.border)
        .child(
            text("Clear this vault's whole activity log? This can't be undone.")
                .font(k.ty.text_small)
                .color(c.text_base)
                .grow(1.0)
                .truncate(),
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

fn day_heading(theme: &EditorTheme, day: &str, index: usize) -> El {
    let k = &theme.kit;
    row()
        .key(format!("activity-day-{index}"))
        .w_full()
        .pt(10.0)
        .pb(4.0)
        .child(
            text(day.to_uppercase())
                .font(k.ty.small_medium)
                .color(k.c.text_faint),
        )
}

fn entry_row(theme: &EditorTheme, r: &ActivityRow) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let refusal = r.reason.is_some();
    let muted_danger = c.danger.fg.mix(c.text_muted, 0.35);
    let note_color = match (&r.open, refusal) {
        (Some(_), _) => theme.accent,
        (None, true) => c.text_muted,
        (None, false) => c.text_faint,
    };
    let mut note = row().shrink().min_w(0.0).gap(4.0).center_y().child(
        text(r.note.clone())
            .font(k.ty.text_small)
            .color(note_color)
            .truncate(),
    );
    if r.gone {
        note = note.child(text("(gone)").font(k.ty.small).color(c.text_faint));
    }
    let mut line = row()
        .w_full()
        .gap(ROW_GAP)
        .center_y()
        .child(
            text(r.time.clone())
                .font(k.ty.mono)
                .color(c.text_faint)
                .w(TIME_WIDTH),
        )
        .child(
            text(r.source.clone())
                .font(k.ty.text_small_medium)
                .color(c.text_muted)
                .w(SOURCE_WIDTH)
                .truncate(),
        )
        .child(
            text(r.summary.clone())
                .font(k.ty.text_small)
                .color(if refusal { muted_danger } else { c.text_base }),
        )
        .child(note)
        .child(row().grow(1.0));
    if let Some(lines) = &r.lines {
        line = line.child(text(lines.clone()).font(k.ty.mono).color(c.text_faint));
    }
    let mut entry = col()
        .key(format!("activity-entry-{}", r.index))
        .w_full()
        .px(6.0)
        .py(4.0)
        .radius(4.0)
        .gap(2.0)
        .child(line);
    if let Some(reason) = &r.reason {
        entry = entry.child(
            // Under the summary: past the time, the source and their gaps.
            row().w_full().child(row().w(REASON_INDENT)).child(
                text(reason.clone())
                    .font(k.ty.small)
                    .color(muted_danger)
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
            "Nothing matches these filters",
            "Try another source, or clear the note filter.",
        )
    } else {
        (
            "No agent activity yet",
            "When the Agent panel's agent or a terminal tool (doc, its MCP tools) changes a \
             note in this vault, or your Access settings refuse a change, it is listed here.",
        )
    };
    col()
        .key("activity-empty")
        .w_full()
        .pt(80.0)
        .px(40.0)
        .gap(8.0)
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
        .px(14.0)
        .py(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_muted)
        .child(
            text(
                "Records what agents do through the editor only. Kept outside the vault, but \
                 not tamper-proof.",
            )
            .font(k.ty.small)
            .color(c.text_faint)
            .truncate(),
        )
}
