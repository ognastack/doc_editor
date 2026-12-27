//! The Review Agent Changes window: on the left the files agents changed (with their line
//! counts and where each is in the review) and the changes waiting for the user; on the
//! right the selected one as a unified diff, with Keep and Undo for each part, Keep file,
//! Revert file and Open note, or Apply and Reject for a waiting change.
//!
//! Note and agent text is drawn as plain text (never as markup), cleaned of control and
//! direction-changing characters.

use std::path::Path;

use doc_agent::transcript::clean_agent_text;
use doc_kernel::PlannedChange;
use doc_markdown::diff::{DiffRow, DisplayItem, HunkState, LineDiff, RowKind};
use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::state::AppState;
use crate::state::activity::source_label;
use crate::state::proposals::Proposal;
use crate::state::review::{FileStatus, MAX_DRAWN_ROWS};
use crate::theme::EditorTheme;

/// Width of the file list (it shrinks in a narrow window).
const LIST_WIDTH: f32 = 250.0;
const LINE_NO_WIDTH: f32 = 34.0;
/// Most characters of one diff line drawn (the rest is cut with "…").
const MAX_LINE_CHARS: usize = 400;

pub fn review_window_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let showing_proposal = s.review.show_proposal
        && s.proposals
            .selected
            .is_some_and(|id| s.proposals.get(id).is_some());
    let right = if showing_proposal {
        let id = s.proposals.selected.unwrap_or_default();
        proposal_detail(s, theme, s.proposals.get(id).expect("checked above"))
    } else {
        file_detail(s, theme)
    };
    row()
        .key("review-window")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .child(
            col()
                .key("review-list")
                .w(LIST_WIDTH)
                .shrink()
                .min_w(150.0)
                .h_full()
                .min_h(0.0)
                .border_sides([0.0, 1.0, 0.0, 0.0], c.border_muted)
                .child(
                    col()
                        .key("review-list-scroll")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(file_list(s, theme, showing_proposal)),
                )
                .child(list_footer(s, theme)),
        )
        .child(
            col()
                .key("review-detail")
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .min_h(0.0)
                .child(right),
        )
}

fn section_heading(theme: &EditorTheme, label: &str, key: &str) -> El {
    let k = &theme.kit;
    row().key(key).w_full().px(12.0).pt(12.0).pb(4.0).child(
        text(label.to_uppercase())
            .font(k.ty.small_medium)
            .color(k.c.text_faint),
    )
}

fn file_list(s: &AppState, theme: &EditorTheme, showing_proposal: bool) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut list = col().w_full().pb(8.0);
    if !s.proposals.is_empty() {
        list = list.child(section_heading(
            theme,
            "Waiting for you",
            "review-waiting-heading",
        ));
        for p in &s.proposals.items {
            let selected = showing_proposal && s.proposals.selected == Some(p.id);
            list = list.child(proposal_list_item(theme, p, selected));
        }
    }
    let changes = s.agent.changes.changes();
    list = list.child(section_heading(
        theme,
        "Changed by agents",
        "review-files-heading",
    ));
    if changes.is_empty() {
        list = list.child(
            text("No changes to review. What agents change in this vault through the editor is listed here.")
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap()
                .px(12.0)
                .py(4.0)
                .key("review-no-files"),
        );
    }
    for (i, change) in changes.iter().enumerate() {
        let status = s.review.status(change);
        let selected =
            !showing_proposal && s.review.selected.as_deref() == Some(change.rel_path.as_path());
        // Exact counts from the diff (the change list's are a cheap upper bound).
        let (added, removed) = s
            .review
            .cache
            .get(&change.rel_path)
            .map(|c| c.diff.stats())
            .unwrap_or((change.stats.added, change.stats.removed));
        let (status_color, status_label) = match status {
            FileStatus::Pending => (c.warning.fg, status.label()),
            FileStatus::Reviewed => (c.success.fg, status.label()),
            FileStatus::Reverted => (c.text_faint, status.label()),
        };
        let summary = if change.is_new_file() {
            format!("new · +{added}")
        } else {
            format!("+{added} −{removed}")
        };
        let rel = change.rel_path.clone();
        let item = col()
            .key(format!("review-file-{i}"))
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(2.0)
            .fill(if selected {
                c.layer_02
            } else {
                theme.sidebar_bg
            })
            .border_sides(
                [0.0, 0.0, 0.0, if selected { 2.0 } else { 0.0 }],
                theme.accent,
            )
            .child(
                text(clean_agent_text(&change.rel_path.to_string_lossy()))
                    .font(k.ty.text_small_medium)
                    .color(if status == FileStatus::Reverted {
                        c.text_muted
                    } else {
                        c.text_base
                    })
                    .truncate()
                    .min_w(0.0),
            )
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(text(summary).font(k.ty.mono).color(c.text_faint))
                    .child(row().grow(1.0).min_w(0.0))
                    .child(text(status_label).font(k.ty.small).color(status_color)),
            )
            .help(change.rel_path.to_string_lossy().into_owned())
            .on_press(move |s: &mut AppState| s.review_select_file(&rel));
        list = list.child(k.interactive(item));
    }
    list
}

fn proposal_list_item(theme: &EditorTheme, p: &Proposal, selected: bool) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let id = p.id;
    let (what, lines) = proposal_summary(p);
    let item = col()
        .key(format!("review-proposal-{id}"))
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(2.0)
        .fill(if selected {
            c.layer_02
        } else {
            theme.sidebar_bg
        })
        .border_sides(
            [0.0, 0.0, 0.0, if selected { 2.0 } else { 0.0 }],
            theme.accent,
        )
        .child(
            text(what)
                .font(k.ty.text_small_medium)
                .color(c.text_base)
                .truncate()
                .min_w(0.0),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(text(lines).font(k.ty.mono).color(c.text_faint))
                .child(row().grow(1.0).min_w(0.0))
                .child(
                    text(if p.stale.is_some() {
                        "Can't apply"
                    } else {
                        "Waiting"
                    })
                    .font(k.ty.small)
                    .color(if p.stale.is_some() {
                        c.danger.fg
                    } else {
                        theme.accent
                    }),
                ),
        )
        .on_press(move |s: &mut AppState| s.select_proposal(id));
    k.interactive(item)
}

/// A proposal's one-line title and line counts, for lists and cards.
pub(crate) fn proposal_summary(p: &Proposal) -> (String, String) {
    let show = |p: &Path| clean_agent_text(&p.to_string_lossy());
    match &p.shown {
        PlannedChange::Write {
            rel_path, before, ..
        } => {
            let (added, removed) = p.diff.stats();
            let lines = if before.is_none() {
                format!("new · +{added}")
            } else {
                format!("+{added} −{removed}")
            };
            (show(rel_path), lines)
        }
        PlannedChange::Rename { from, to, links_in } => (
            format!("{} → {}", show(from), show(to)),
            match links_in.len() {
                0 => "no links to update".to_owned(),
                1 => "1 note's links to update".to_owned(),
                n => format!("{n} notes' links to update"),
            },
        ),
    }
}

fn list_footer(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let any = s.agent.changes.active_count() > 0;
    col()
        .key("review-list-footer")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(4.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], c.border_muted)
        .child(
            Button::new("Keep all")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(s.agent.changes.is_empty())
                .help("Clear the list, keeping every change as it is now")
                .on_press(|s: &mut AppState| s.agent_keep_changes())
                .build(k)
                .key("review-keep-all"),
        )
        .child(
            text(if any {
                "j / k: next and previous part"
            } else {
                "Nothing left to review"
            })
            .font(k.ty.small)
            .color(c.text_faint),
        )
}

/// The selected file: its header with Keep file, Revert file and Open note, then its diff.
fn file_detail(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let Some((change, cached)) = s.review_selected() else {
        return empty_detail(theme);
    };
    let rel = change.rel_path.clone();
    let status = s.review.status(change);
    let reverted = status == FileStatus::Reverted;
    let (rel_keep, rel_revert, rel_open) = (rel.clone(), rel.clone(), rel.clone());
    let mut actions = row().gap(4.0).center_y().flex_wrap();
    if !reverted {
        actions = actions
            .child(
                Button::new("Keep file")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .disabled(status == FileStatus::Reviewed)
                    .help("Keep every part not yet reviewed")
                    .on_press(move |s: &mut AppState| s.review_keep_file(&rel_keep))
                    .build(k)
                    .key("review-keep-file"),
            )
            .child(
                Button::new("Revert file")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .help(if change.is_new_file() {
                        "Move this new file to the Trash"
                    } else {
                        "Undo every part not yet undone, keeping what others typed since"
                    })
                    .on_press(move |s: &mut AppState| s.review_revert_file(&rel_revert))
                    .build(k)
                    .key("review-revert-file"),
            );
    }
    actions = actions.child(
        Button::new("Open note")
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .disabled(change.is_new_file() && reverted)
            .on_press(move |s: &mut AppState, tx: &mut Tx| s.review_open_note(&rel_open, tx))
            .build(k)
            .key("review-open-note"),
    );
    let (added, removed) = cached.diff.stats();
    let header = row()
        .key("review-detail-header")
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_muted)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(120.0)
                .gap(1.0)
                .child(
                    text(clean_agent_text(&rel.to_string_lossy()))
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate()
                        .min_w(0.0),
                )
                .child(
                    text(format!(
                        "{} · +{added} −{removed} · {}",
                        if change.is_new_file() {
                            "New file"
                        } else {
                            "Since the agent's first change"
                        },
                        status.label()
                    ))
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .truncate()
                    .min_w(0.0),
                ),
        )
        .child(actions);
    let mut body = col().w_full().pb(16.0);
    if let Some((path, hunk, why)) = &s.review.refused
        && path == &rel
    {
        body = body.child(refused_notice(theme, hunk.is_some(), why));
    }
    let items = &cached.items;
    let total = items.len();
    let first = s.review.first_row.min(total);
    let last = (first + MAX_DRAWN_ROWS).min(total);
    if first > 0 {
        body = body.child(page_button(theme, false, first));
    }
    let selected_hunk = s.review.hunk;
    let marks = |id| s.review.hunk_state(change, id);
    body = body.child(diff_rows(
        theme,
        &cached.diff,
        &items[first..last],
        Some(&|i: usize| {
            let h = &cached.diff.hunks[i];
            hunk_actions(
                theme,
                &rel,
                i,
                h.id,
                marks(h.id),
                reverted,
                i == selected_hunk,
            )
        }),
        &|i: usize| reverted || marks(cached.diff.hunks[i].id) == HunkState::Undone,
        "review",
    ));
    if last < total {
        body = body.child(page_button(theme, true, total - last));
    }
    if cached.diff.hunks.is_empty() {
        body = body.child(
            text("No line differs from before the agent's first change.")
                .font(k.ty.text_small)
                .color(c.text_muted)
                .px(14.0)
                .py(12.0),
        );
    }
    col().w_full().h_full().min_h(0.0).child(header).child(
        col()
            .key("review-diff-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
    )
}

fn empty_detail(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    col()
        .key("review-empty")
        .w_full()
        .pt(80.0)
        .px(40.0)
        .gap(8.0)
        .center()
        .child(
            text("Nothing to review")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(
            text("When an agent changes a note through the editor, its changes show here, part by part, to keep or undo.")
                .font(k.ty.text_small)
                .color(k.c.text_muted)
                .wrap()
                .align(rune::Align::Center)
                .max_w(420.0),
        )
}

fn refused_notice(theme: &EditorTheme, part: bool, why: &str) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let lead = if part { "Not undone" } else { "Not reverted" };
    let why = why.strip_prefix("Not reverted: ").unwrap_or(why).to_owned();
    let notice = row()
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(6.0)
        .radius(4.0)
        .fill(c.danger.bg)
        .border(1.0, c.danger.border)
        .child(
            text(format!("{lead}: {why}. Nothing was changed."))
                .font(k.ty.text_small)
                .color(c.text_base)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    row()
        .key("review-refused")
        .w_full()
        .px(14.0)
        .pt(10.0)
        .child(notice)
}

fn page_button(theme: &EditorTheme, forward: bool, hidden: usize) -> El {
    let k = &theme.kit;
    let label = if forward {
        format!("Show later lines ({hidden} not drawn)")
    } else {
        format!("Show earlier lines ({hidden} not drawn)")
    };
    row().w_full().px(14.0).py(4.0).child(
        Button::new(label)
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut AppState| s.review_page(forward))
            .build(k)
            .key(if forward {
                "review-show-later"
            } else {
                "review-show-earlier"
            }),
    )
}

/// A part's header actions: Keep and Undo, or what was done with it.
fn hunk_actions(
    theme: &EditorTheme,
    rel: &Path,
    i: usize,
    id: doc_markdown::diff::HunkId,
    state: HunkState,
    reverted: bool,
    selected: bool,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut actions = row().gap(4.0).center_y();
    if selected {
        actions = actions.child(text("●").font(k.ty.small).color(theme.accent));
    }
    match (state, reverted) {
        (HunkState::Undone, _) | (_, true) => {
            actions = actions.child(text("Undone").font(k.ty.small).color(c.text_faint));
        }
        (HunkState::Kept, _) => {
            actions = actions.child(text("Kept").font(k.ty.small).color(c.success.fg));
        }
        (HunkState::Pending, false) => {
            let (keep_rel, undo_rel) = (rel.to_path_buf(), rel.to_path_buf());
            actions = actions
                .child(
                    Button::new("Keep")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut AppState| s.review_keep_hunk(&keep_rel, id))
                        .build(k)
                        .key(format!("review-keep-{i}")),
                )
                .child(
                    Button::new("Undo")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .help("Put these lines back as they were (keeps what you typed elsewhere)")
                        .on_press(move |s: &mut AppState| s.review_undo_hunk(&undo_rel, id))
                        .build(k)
                        .key(format!("review-undo-{i}")),
                );
        }
    }
    actions
}

/// Diff rows as the window and the cards draw them: a header per part (with `actions`, if
/// given), then its lines, numbered, added in muted green and removed in muted red.
pub(crate) fn diff_rows(
    theme: &EditorTheme,
    diff: &LineDiff,
    items: &[DisplayItem],
    actions: Option<&dyn Fn(usize) -> El>,
    undone: &dyn Fn(usize) -> bool,
    key: &str,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut out = col().w_full();
    // The part the rows being drawn belong to (context rows belong to none).
    let mut part = None;
    for item in items {
        match item {
            DisplayItem::HunkStart(i) => {
                part = Some(*i);
                let h = &diff.hunks[*i];
                let label = match (h.removed(), h.added()) {
                    (0, n) => format!("Adds {n} {}", lines_word(n)),
                    (n, 0) => format!("Removes {n} {}", lines_word(n)),
                    (r, a) => format!("Changes {r} {} to {a}", lines_word(r)),
                };
                let at = format!("line {}", h.new.start + 1);
                let mut header = row()
                    .key(format!("{key}-hunk-{i}"))
                    .w_full()
                    .mt(if *i == 0 { 8.0 } else { 12.0 })
                    .px(14.0)
                    .py(4.0)
                    .gap(8.0)
                    .center_y()
                    .fill(c.layer_01)
                    .border_sides([1.0, 0.0, 1.0, 0.0], c.border_muted)
                    .child(
                        text(label)
                            .font(k.ty.small_medium)
                            .color(c.text_muted)
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(text(at).font(k.ty.small).color(c.text_faint))
                    .child(row().grow(1.0).min_w(0.0));
                if let Some(actions) = actions {
                    header = header.child(actions(*i));
                }
                out = out.child(header);
            }
            DisplayItem::Gap(n) => {
                part = None;
                out = out.child(
                    row().w_full().px(14.0).py(2.0).child(
                        text(format!("⋯ {n} unchanged {}", lines_word(*n)))
                            .font(k.ty.small)
                            .color(c.text_faint),
                    ),
                );
            }
            DisplayItem::Line(r) => {
                if r.kind == RowKind::Context {
                    part = None;
                }
                out = out.child(diff_line(theme, r, part.is_some_and(undone)));
            }
        }
    }
    out
}

fn lines_word(n: usize) -> &'static str {
    if n == 1 { "line" } else { "lines" }
}

/// One diff row; an undone part's rows are drawn faint, without their colour.
fn diff_line(theme: &EditorTheme, r: &DiffRow, undone: bool) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let (sign, fill, sign_color) = match r.kind {
        RowKind::Context => (" ", None, c.text_faint),
        RowKind::Added if undone => ("+", None, c.text_faint),
        RowKind::Removed if undone => ("−", None, c.text_faint),
        RowKind::Added => (
            "+",
            Some(c.success.bg.mix(theme.sidebar_bg, 0.35)),
            c.success.fg,
        ),
        RowKind::Removed => (
            "−",
            Some(c.danger.bg.mix(theme.sidebar_bg, 0.35)),
            c.danger.fg,
        ),
    };
    let number = |n: Option<usize>| {
        text(n.map(|n| n.to_string()).unwrap_or_default())
            .font(k.ty.mono)
            .color(c.text_faint)
            .w(LINE_NO_WIDTH)
            .align(rune::Align::End)
    };
    let mut body = clean_agent_text(&r.text);
    if body.chars().count() > MAX_LINE_CHARS {
        body = body.chars().take(MAX_LINE_CHARS).collect();
        body.push('…');
    }
    let mut line = row()
        .w_full()
        .px(8.0)
        .gap(6.0)
        .child(number(r.old_no))
        .child(number(r.new_no))
        .child(text(sign).font(k.ty.mono).color(sign_color).w(10.0))
        .child(
            text(body)
                .font(k.ty.mono)
                .color(if undone {
                    c.text_faint
                } else if r.kind == RowKind::Context {
                    c.text_muted
                } else {
                    c.text_base
                })
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if r.no_newline {
        line = line.child(
            text("no newline at end")
                .font(k.ty.small)
                .color(c.text_faint),
        );
    }
    match fill {
        Some(f) => line.fill(f),
        None => line,
    }
}

/// A waiting change: who asked for it, the diff (or the rename), and Apply and Reject.
fn proposal_detail(s: &AppState, theme: &EditorTheme, p: &Proposal) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let (what, lines) = proposal_summary(p);
    let left = p
        .deadline
        .saturating_duration_since(std::time::Instant::now());
    let minutes = left.as_secs().div_ceil(60).max(1);
    let header = row()
        .key("review-proposal-header")
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], c.border_muted)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(120.0)
                .gap(1.0)
                .child(
                    text(what)
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate()
                        .min_w(0.0),
                )
                .child(
                    text(format!(
                        "{} asks to {} · {lines} · waits {minutes} more min",
                        clean_agent_text(&source_label(&p.source)),
                        request_words(&p.request),
                    ))
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .truncate()
                    .min_w(0.0),
                ),
        )
        .child(proposal_buttons(theme, p, "review"));
    let mut body = col().w_full().pb(16.0);
    if let Some(why) = &p.stale {
        body = body.child(stale_notice(theme, why));
    }
    body = body.child(proposal_body(theme, p, usize::MAX, "review-proposal"));
    let _ = s;
    col().w_full().h_full().min_h(0.0).child(header).child(
        col()
            .key("review-proposal-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(body),
    )
}

/// What a request does, in plain words.
pub(crate) fn request_words(request: &str) -> &'static str {
    match request {
        "note.create" => "create a note",
        "note.append" => "add to a note",
        "note.edit" => "edit a note",
        "note.write" | "write" => "write a note",
        "note.rename" => "rename a note",
        "capture" => "capture into the inbox",
        _ => "change a note",
    }
}

/// Apply and Reject (only Reject when the change no longer fits the note).
pub(crate) fn proposal_buttons(theme: &EditorTheme, p: &Proposal, key: &str) -> El {
    let k = &theme.kit;
    let id = p.id;
    let mut buttons = row().gap(4.0).center_y();
    if p.stale.is_none() {
        buttons = buttons.child(
            Button::new("Apply")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| s.apply_proposal(id))
                .build(k)
                .key(format!("{key}-apply-{id}")),
        );
    }
    buttons.child(
        Button::new("Reject")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help("Change nothing, and tell the agent you rejected it")
            .on_press(move |s: &mut AppState| s.reject_proposal(id))
            .build(k)
            .key(format!("{key}-reject-{id}")),
    )
}

pub(crate) fn stale_notice(theme: &EditorTheme, why: &str) -> El {
    let k = &theme.kit;
    let c = &k.c;
    row()
        .key("proposal-stale")
        .w_full()
        .px(10.0)
        .py(7.0)
        .radius(4.0)
        .fill(c.danger.bg)
        .border(1.0, c.danger.border)
        .child(
            text(format!(
                "This change can't be applied any more ({}). You can only reject it.",
                clean_agent_text(why)
            ))
            .font(k.ty.text_small)
            .color(c.text_base)
            .wrap()
            .grow(1.0)
            .shrink()
            .min_w(0.0),
        )
}

/// A waiting change's diff, or for a rename its from → to and the notes whose links would
/// change. At most `max_rows` diff rows.
pub(crate) fn proposal_body(theme: &EditorTheme, p: &Proposal, max_rows: usize, key: &str) -> El {
    let k = &theme.kit;
    let c = &k.c;
    match &p.shown {
        PlannedChange::Write { .. } => {
            let shown = p.items.len().min(max_rows);
            let mut out = col().w_full().child(diff_rows(
                theme,
                &p.diff,
                &p.items[..shown],
                None,
                &|_| false,
                key,
            ));
            if shown < p.items.len() {
                out = out.child(
                    text(format!(
                        "… {} more rows: see the whole change in Review Agent Changes",
                        p.items.len() - shown
                    ))
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .px(14.0)
                    .py(4.0),
                );
            }
            out
        }
        PlannedChange::Rename { from, to, links_in } => {
            let show = |p: &Path| clean_agent_text(&p.to_string_lossy());
            let mut out = col()
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(4.0)
                .child(
                    row()
                        .gap(6.0)
                        .flex_wrap()
                        .child(text(show(from)).font(k.ty.mono).color(c.text_base))
                        .child(text("→").font(k.ty.mono).color(c.text_faint))
                        .child(text(show(to)).font(k.ty.mono).color(c.text_base)),
                )
                .child(
                    text(match links_in.len() {
                        0 => "No other note links to it.".to_owned(),
                        1 => "1 note's links to it would be updated:".to_owned(),
                        n => format!("{n} notes' links to it would be updated:"),
                    })
                    .font(k.ty.text_small)
                    .color(c.text_muted)
                    .pt(4.0),
                );
            for note in links_in.iter().take(max_rows.min(50)) {
                out = out.child(
                    text(format!("· {}", show(note)))
                        .font(k.ty.text_small)
                        .color(c.text_muted)
                        .truncate()
                        .min_w(0.0),
                );
            }
            if links_in.len() > max_rows.min(50) {
                out = out.child(
                    text(format!("… and {} more", links_in.len() - max_rows.min(50)))
                        .font(k.ty.small)
                        .color(c.text_faint),
                );
            }
            out
        }
    }
}
