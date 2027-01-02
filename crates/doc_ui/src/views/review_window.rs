//! The Review Agent Changes window: on the left the files agents changed (with their line
//! counts and where each is in the review) and the changes waiting for the user; on the
//! right the selected one as a unified diff, with Keep and Undo for each part, Keep file,
//! Revert file and Open note, or Apply and Reject for a waiting change.
//!
//! Note and agent text is drawn as plain text (never as markup), exactly: characters that
//! hide or disguise text are shown as markers (see [`super::exact_text`]), and a long line is
//! cut around where it differs, saying so, with a way to see all of it.

use std::path::{Path, PathBuf};

use doc_agent::transcript::{clean_agent_text, reveal_hidden};
use doc_kernel::{PlannedChange, is_agent_instruction_file};
use doc_markdown::diff::{DiffRow, DisplayItem, HunkState, LineDiff, RowKind};
use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::state::AppState;
use crate::state::proposals::{Proposal, asker_label};
use crate::state::review::{
    FileStatus, MAX_DRAWN_ROWS, MAX_RENAME_LINKS_SHOWN, rename_hidden_count,
};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use crate::views::exact_text::{
    LineCut, MAX_LINE_CHARS, diff_line_text, exact_text, line_cut, revealed_text,
};
use doc_theme::Space;

/// The review window, `width` wide.
pub fn review_window_view(s: &AppState, theme: &EditorTheme, width: f32) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let showing_proposal = s.review.show_proposal
        && s.proposals
            .selected
            .is_some_and(|id| s.proposals.get(id).is_some());
    let right = if showing_proposal {
        let id = s.proposals.selected.unwrap_or_default();
        proposal_detail(s, theme, s.proposals.get(id).expect("checked above"))
    } else if let Some(done) = answered_notice(s, theme) {
        done
    } else {
        file_detail(s, theme)
    };
    let narrow = width > 0.0 && width < theme.t.review.narrow_width;
    let scroll = col()
        .key("review-list-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(file_list(s, theme, showing_proposal));
    let detail = col()
        .key("review-detail")
        .grow(1.0)
        .min_w(0.0)
        .w_full()
        .min_h(0.0)
        .child(right);
    if narrow {
        return col()
            .key("review-window")
            .w_full()
            .h_full()
            .min_h(0.0)
            .fill(theme.sidebar_bg)
            .child(
                col()
                    .key("review-list")
                    .w_full()
                    .h(theme.t.review.narrow_list_height)
                    .min_h(0.0)
                    .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
                    .child(scroll),
            )
            .child(detail.h_full());
    }
    row()
        .key("review-window")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .child(
            col()
                .key("review-list")
                .w(theme.t.review.list_width)
                .shrink()
                .min_w(150.0)
                .h_full()
                .min_h(0.0)
                .rule(edges::RIGHT, theme.hairline(), c.border_muted)
                .child(scroll)
                .child(list_footer(s, theme)),
        )
        .child(detail.h_full())
}

/// After a waiting change was answered (and no other is shown): what was done, and Next
/// for the ones still waiting. The next one isn't shown by itself, so a second click
/// doesn't land on it.
fn answered_notice(s: &AppState, theme: &EditorTheme) -> Option<El> {
    if !s.review.show_proposal {
        return None;
    }
    let (done, _) = s.proposals.last_answered.as_ref()?;
    let k = &theme.kit;
    let c = &k.c;
    let left = s.proposals.len();
    let mut out = col()
        .key("review-answered")
        .w_full()
        .pt(theme.t.review.answered_top)
        .px(theme.sp(Space::S20))
        .gap(theme.sp(Space::S5))
        .center()
        .child(
            exact_text(theme, done, true)
                .font(k.ty.body_medium)
                .color(c.text_base)
                .wrap()
                .align(rune::Align::Center)
                .max_w(480.0),
        )
        .child(
            text(match left {
                0 => "No other change is waiting.".to_owned(),
                1 => "1 more change is waiting for you.".to_owned(),
                n => format!("{n} more changes are waiting for you."),
            })
            .font(k.ty.text_small)
            .color(c.text_muted),
        );
    if left > 0 {
        out = out.child(
            Button::new("Show the next change")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.select_next_proposal())
                .build(k)
                .key("review-next-proposal"),
        );
    }
    Some(out)
}

fn section_heading(theme: &EditorTheme, label: &str, key: &str) -> El {
    let k = &theme.kit;
    row()
        .key(key)
        .w_full()
        .px(theme.sp(Space::S6))
        .pt(theme.sp(Space::S6))
        .pb(theme.sp(Space::S2))
        .child(
            text(label.to_uppercase())
                .font(k.ty.small_medium)
                .color(k.c.text_faint),
        )
}

fn file_list(s: &AppState, theme: &EditorTheme, showing_proposal: bool) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut list = col().w_full().pb(theme.sp(Space::S4));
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
                .px(theme.sp(Space::S6))
                .py(theme.sp(Space::S2))
                .key("review-no-files"),
        );
    }
    for (i, change) in changes.iter().enumerate() {
        let status = s.review.status(change);
        let selected =
            !showing_proposal && s.review.selected.as_deref() == Some(change.rel_path.as_path());
        // Exact counts from the diff, as everywhere else.
        let stats = s.change_stats(change);
        let (added, removed) = (stats.added, stats.removed);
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
        let item = list_row(theme, col().key(format!("review-file-{i}")), selected)
            .child(
                exact_text(theme, &change.rel_path.to_string_lossy(), true)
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
                    .gap(theme.sp(Space::S3))
                    .center_y()
                    .child(text(summary).font(k.ty.mono).color(c.text_faint))
                    .child(row().grow(1.0).min_w(0.0))
                    .child(text(status_label).font(k.ty.small).color(status_color)),
            )
            .children(is_agent_instruction_file(&change.rel_path).then(|| {
                agent_instructions_label(theme).key(format!("review-file-{i}-instructions"))
            }))
            .help(reveal_hidden(&change.rel_path.to_string_lossy(), true).text)
            .on_press(move |s: &mut AppState| s.review_select_file(&rel));
        list = list.child(k.interactive(item));
    }
    list
}

/// A row of the list, `selected` or not. Under card panes a rounded row inset from the card's
/// edges, the selected one tinted; under flat panes a full-width row with the accent's bar at
/// the left of the selected one.
fn list_row(theme: &EditorTheme, item: El, selected: bool) -> El {
    let c = &theme.kit.c;
    let item = item
        .w_full()
        .px(theme.sp(Space::S6))
        .py(theme.sp(Space::S3))
        .gap(theme.sp(Space::S1));
    if theme.cards() {
        let row = &theme.t.row;
        return rune::col()
            .w_full()
            .px(theme.sp(Space::S3))
            .py(theme.sp(Space::S1) / 2.0)
            .child(
                item.px(theme.sp(Space::S4))
                    .radius(row.radius)
                    .fill(if selected {
                        row.selected_fill
                    } else {
                        rune::Color::TRANSPARENT
                    }),
            );
    }
    item.fill(if selected {
        c.layer_02
    } else {
        theme.sidebar_bg
    })
    .rule(
        edges::LEFT,
        if selected {
            theme.t.review.selected_marker
        } else {
            0.0
        },
        theme.accent,
    )
}

fn proposal_list_item(theme: &EditorTheme, p: &Proposal, selected: bool) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let id = p.id;
    let (what, lines) = proposal_summary(p);
    let item = list_row(theme, col().key(format!("review-proposal-{id}")), selected)
        .child(
            exact_text(theme, &what, true)
                .font(k.ty.text_small_medium)
                .color(c.text_base)
                .truncate()
                .min_w(0.0),
        )
        .child(
            row()
                .w_full()
                .gap(theme.sp(Space::S3))
                .center_y()
                .child(text(lines).font(k.ty.mono).color(c.text_faint))
                .children(p.because_web.then(|| {
                    text("After a web source")
                        .font(k.ty.small)
                        .color(c.warning.fg)
                        .truncate()
                        .min_w(0.0)
                        .help(crate::state::proposals::BECAUSE_WEB)
                        .key(format!("review-proposal-{id}-web"))
                }))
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
        .children(p.because_instructions.then(|| {
            agent_instructions_label(theme)
                .help(crate::state::proposals::BECAUSE_INSTRUCTIONS)
                .key(format!("review-proposal-{id}-instructions"))
        }))
        .on_press(move |s: &mut AppState| s.select_proposal(id));
    k.interactive(item)
}

fn agent_instructions_badge(theme: &EditorTheme, truncate: bool) -> El {
    let label = text(crate::state::proposals::AGENT_INSTRUCTIONS)
        .font(theme.kit.ty.small)
        .color(theme.kit.c.warning.fg)
        .min_w(0.0)
        .help("This file gives instructions to agents");
    if truncate {
        label.truncate()
    } else {
        label.wrap()
    }
}

/// "Agent instructions", on a line of its own in a list row or beside a path: the file gives
/// instructions to agents.
fn agent_instructions_label(theme: &EditorTheme) -> El {
    agent_instructions_badge(theme, true)
}

/// Wrapped variant for `flex_wrap` rows so the badge wraps intact instead of clipping.
fn agent_instructions_label_wrapped(theme: &EditorTheme) -> El {
    agent_instructions_badge(theme, false)
}

/// A proposal's one-line title (as it is: draw it with [`exact_text`], which shows its
/// hidden characters) and line counts, for lists and cards.
pub(crate) fn proposal_summary(p: &Proposal) -> (String, String) {
    let show = |p: &Path| p.to_string_lossy().into_owned();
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
        .px(theme.sp(Space::S5))
        .py(theme.sp(Space::S4))
        .gap(theme.sp(Space::S2))
        .rule(edges::TOP, theme.hairline(), c.border_muted)
        .child({
            let keep = Button::new("Keep all")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(s.agent.changes.is_empty())
                .help("Clear the list, keeping every change as it is now")
                .on_press(|s: &mut AppState| s.agent_keep_changes())
                .build(k)
                .key("review-keep-all");
            // A button of its own width in a card, not a bar across it.
            if theme.cards() {
                keep.self_start()
            } else {
                keep
            }
        })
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
    let mut actions = row().gap(theme.sp(Space::S2)).center_y().flex_wrap();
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
        .px(theme.t.panel.toolbar_padding_x)
        .py(theme.t.panel.toolbar_padding_y)
        .gap(theme.t.panel.toolbar_gap)
        .flex_wrap()
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(120.0)
                .gap(theme.sp(Space::Hair))
                .child(
                    exact_text(theme, &rel.to_string_lossy(), true)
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
    let mut body = col().w_full().pb(theme.sp(Space::S8));
    // A refused Undo is said next to its part (when the part is drawn), a refused revert at
    // the top.
    let refused = s.review.refused.as_ref().filter(|(path, ..)| path == &rel);
    let refused_part = refused.and_then(|(_, hunk, why)| hunk.map(|h| (h, why.clone())));
    let part_drawn = refused_part.as_ref().is_some_and(|(h, _)| {
        cached.items[s.review.first_row.min(cached.items.len())..]
            .iter()
            .take(MAX_DRAWN_ROWS)
            .any(|item| matches!(item, DisplayItem::HunkStart(i) if cached.diff.hunks[*i].id == *h))
    });
    if let Some((_, hunk, why)) = refused
        && (hunk.is_none() || !part_drawn)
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
    let lines = DiffLines {
        id: format!("file:{}", rel.display()),
        full: &s.review.full_lines,
    };
    body = body.child(diff_rows_noted(
        theme,
        &lines,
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
        &|i: usize| {
            refused_part
                .as_ref()
                .filter(|(h, _)| *h == cached.diff.hunks[i].id)
                .map(|(_, why)| refused_notice(theme, true, why))
        },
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
                .px(theme.sp(Space::S7))
                .py(theme.sp(Space::S6)),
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
        .pt(theme.sp(Space::S40))
        .px(theme.sp(Space::S20))
        .gap(theme.sp(Space::S4))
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
    let t = &theme.t;
    let c = &k.c;
    let lead = if part { "Not undone" } else { "Not reverted" };
    let why = why.strip_prefix("Not reverted: ").unwrap_or(why).to_owned();
    let notice = row()
        .w_full()
        .px(t.review.notice_padding_x)
        .py(t.review.notice_padding_y)
        .gap(t.review.notice_gap)
        .radius(t.review.notice_radius)
        .fill(c.danger.bg)
        .border(t.border_width, c.danger.border)
        .child(
            text(format!(
                "{lead}: {}. Nothing was changed.",
                clean_agent_text(&why)
            ))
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
        .px(theme.sp(Space::S7))
        .pt(theme.sp(Space::S5))
        .child(notice)
}

fn page_button(theme: &EditorTheme, forward: bool, hidden: usize) -> El {
    let k = &theme.kit;
    let label = if forward {
        format!("Show later lines ({hidden} not drawn)")
    } else {
        format!("Show earlier lines ({hidden} not drawn)")
    };
    row()
        .w_full()
        .px(theme.sp(Space::S7))
        .py(theme.sp(Space::S2))
        .child(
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
    let mut actions = row().gap(theme.sp(Space::S2)).center_y();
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
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut AppState| s.review_keep_hunk(&keep_rel, id))
                        .build(k)
                        .key(format!("review-keep-{i}")),
                )
                .child(
                    Button::new("Undo")
                        .variant(ButtonVariant::Neutral)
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
/// given), then its lines, numbered, added in muted green and removed in muted red. A part
/// `undone` says is drawn as its header alone.
/// `lines` names the diff for the long lines shown in full ([`DiffLines`]).
pub(crate) fn diff_rows(
    theme: &EditorTheme,
    lines: &DiffLines,
    diff: &LineDiff,
    items: &[DisplayItem],
    actions: Option<&dyn Fn(usize) -> El>,
    undone: &dyn Fn(usize) -> bool,
    key: &str,
) -> El {
    diff_rows_noted(theme, lines, diff, items, actions, undone, &|_| None, key)
}

/// [`diff_rows`], with `note(i)` drawn under part `i`'s header when it gives one.
#[allow(clippy::too_many_arguments)]
fn diff_rows_noted(
    theme: &EditorTheme,
    lines: &DiffLines,
    diff: &LineDiff,
    items: &[DisplayItem],
    actions: Option<&dyn Fn(usize) -> El>,
    undone: &dyn Fn(usize) -> bool,
    note: &dyn Fn(usize) -> Option<El>,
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
                    .mt(if *i == 0 {
                        theme.t.review.hunk_first_top
                    } else {
                        theme.t.review.hunk_top
                    })
                    .px(theme.sp(Space::S7))
                    .py(theme.sp(Space::S2))
                    .gap(theme.sp(Space::S4))
                    .center_y()
                    .fill(c.layer_01)
                    .rule(edges::TOP_BOTTOM, theme.hairline(), c.border_muted)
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
                if let Some(note) = note(*i) {
                    out = out.child(note);
                }
            }
            DisplayItem::Gap(n) => {
                part = None;
                out = out.child(
                    row()
                        .w_full()
                        .px(theme.sp(Space::S7))
                        .py(theme.sp(Space::S1))
                        .child(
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
                // An undone part is its header alone: its lines are back as they were.
                if part.is_some_and(undone) {
                    continue;
                }
                out = out.child(diff_line(theme, lines, r));
            }
        }
    }
    out
}

fn lines_word(n: usize) -> &'static str {
    if n == 1 { "line" } else { "lines" }
}

/// Which diff the rows are of, and its long lines the user asked to see in full.
pub(crate) struct DiffLines<'a> {
    /// Names the diff (a file, a waiting change), so a line's key is its own.
    pub id: String,
    pub full: &'a std::collections::HashSet<String>,
}

impl DiffLines<'_> {
    fn key(&self, r: &DiffRow) -> String {
        crate::state::review::diff_line_key(&self.id, r.old_no, r.new_no)
    }
}

/// One diff row. A line too long to draw whole is cut around where it differs, and says so.
fn diff_line(theme: &EditorTheme, lines: &DiffLines, r: &DiffRow) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let (sign, fill, sign_color) = match r.kind {
        RowKind::Context => (" ", None, c.text_faint),
        RowKind::Added => (
            "+",
            Some(
                c.success
                    .bg
                    .mix(theme.sidebar_bg, theme.t.review.diff_tint_mix),
            ),
            c.success.fg,
        ),
        RowKind::Removed => (
            "−",
            Some(
                c.danger
                    .bg
                    .mix(theme.sidebar_bg, theme.t.review.diff_tint_mix),
            ),
            c.danger.fg,
        ),
    };
    let number = |n: Option<usize>| {
        text(n.map(|n| n.to_string()).unwrap_or_default())
            .font(k.ty.mono)
            .color(c.text_faint)
            .w(theme.t.review.line_number_width)
            .align(rune::Align::End)
    };
    let key = lines.key(r);
    let full = lines.full.contains(&key);
    let max = if full { usize::MAX } else { MAX_LINE_CHARS };
    let cut = line_cut(&r.text, r.differs_at, max);
    let shown = diff_line_text(&r.text, r.differs_at, cut);
    let mut body = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(theme.sp(Space::S1))
        .child(
            revealed_text(theme, shown)
                .font(k.ty.mono)
                .color(if r.kind == RowKind::Context {
                    c.text_muted
                } else {
                    c.text_base
                })
                // Break inside long words too: an address or a token with no spaces must
                // never run past the edge, where part of it would be hidden (#101).
                .wrap_anywhere()
                .w_full()
                .min_w(0.0),
        );
    if r.no_newline {
        // A row of its own, so it never covers the line's text (#101).
        body = body.child(
            text("no newline at end")
                .font(k.ty.small)
                .color(c.text_faint),
        );
    }
    if cut.is_cut() || full {
        body = body.child(line_cut_toggle(theme, key, cut, full));
    }
    let line = row()
        .w_full()
        .px(theme.sp(Space::S4))
        .gap(theme.sp(Space::S3))
        .child(number(r.old_no))
        .child(number(r.new_no))
        .child(text(sign).font(k.ty.mono).color(sign_color).w(10.0))
        .child(body);
    match fill {
        Some(f) => line.fill(f),
        None => line,
    }
}

/// Under a cut line: how much of it is drawn, and Show full line (or Show less).
fn line_cut_toggle(theme: &EditorTheme, key: String, cut: LineCut, full: bool) -> El {
    let k = &theme.kit;
    let label = if full {
        "Show less".to_owned()
    } else {
        format!(
            "Line cut: {} of {} characters shown · Show full line",
            cut.end - cut.start,
            cut.total
        )
    };
    let toggle = key.clone();
    let button = text(label)
        .font(k.ty.small_medium)
        .color(if full { k.c.text_muted } else { k.c.warning.fg })
        .key(format!("line-cut-{key}"))
        .on_press(move |s: &mut AppState| s.review_toggle_full_line(&toggle));
    row().child(k.interactive(button))
}

/// A waiting change: who asked for it, the diff (or the rename), and Apply and Reject.
fn proposal_detail(s: &AppState, theme: &EditorTheme, p: &Proposal) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let (_, lines) = proposal_summary(p);
    let header = row()
        .key("review-proposal-header")
        .w_full()
        .px(theme.t.panel.toolbar_padding_x)
        .py(theme.t.panel.toolbar_padding_y)
        .gap(theme.t.panel.toolbar_gap)
        .flex_wrap()
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(120.0)
                .gap(theme.sp(Space::Hair))
                .child(
                    proposal_title(theme, p)
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .wrap_anywhere()
                        .min_w(0.0),
                )
                .child(
                    text(format!(
                        "{} asks to {} · {lines} · {}",
                        asker_label(&p.source),
                        request_words(&p.request),
                        expiry_words(p),
                    ))
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .truncate()
                    .min_w(0.0),
                )
                .children(p.because_instructions.then(|| {
                    text(crate::state::proposals::BECAUSE_INSTRUCTIONS)
                        .font(k.ty.small)
                        .color(c.warning.fg)
                        .wrap()
                        .key("review-proposal-instructions")
                }))
                .children(p.because_web.then(|| {
                    text(crate::state::proposals::BECAUSE_WEB)
                        .font(k.ty.small)
                        .color(c.warning.fg)
                        .wrap()
                        .key("review-proposal-web")
                })),
        )
        .child(proposal_buttons(s, theme, p, "review", ApplyFrom::Window));
    let mut body = col().w_full().pb(theme.sp(Space::S8));
    if let Some(why) = &p.stale {
        body = body.child(stale_notice(theme, why));
    } else if p.changed_at.is_some() {
        body = body.child(changed_notice(theme));
    }
    let total = p.items.len();
    let drawn = s.proposal_drawn_rows(p);
    let (first, last) = (drawn.start, drawn.end);
    if first > 0 {
        body = body.child(page_button(theme, false, first));
    }
    body = body.child(proposal_body(s, theme, p, first..last, "review-proposal"));
    if last < total {
        body = body.child(page_button(theme, true, total - last));
    }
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

/// How long a waiting change has left: "expires in 7 min".
pub(crate) fn expiry_words(p: &Proposal) -> String {
    let left = p
        .deadline
        .saturating_duration_since(std::time::Instant::now());
    match left.as_secs().div_ceil(60) {
        0 | 1 => "expires within a minute".to_owned(),
        n => format!("expires in {n} min"),
    }
}

/// A waiting change's title (its note, or from → to), its hidden characters shown.
pub(crate) fn proposal_title(theme: &EditorTheme, p: &Proposal) -> El {
    let (what, _) = proposal_summary(p);
    exact_text(theme, &what, true)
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

/// Whether every row (or linking note, for a rename) of `p` is drawn whole when rows `range`
/// are: Apply is offered only where the whole change can be seen.
fn shown_whole(s: &AppState, p: &Proposal, range: std::ops::Range<usize>) -> bool {
    s.proposal_rows_whole(p, range)
}

/// Whether a card drawing at most `max_rows` rows of `p` shows all of it (every row, and
/// every line whole).
pub(crate) fn card_shows_whole(s: &AppState, p: &Proposal, max_rows: usize) -> bool {
    p.items.len() <= max_rows && shown_whole(s, p, 0..p.items.len())
}

fn proposal_lines<'a>(s: &'a AppState, p: &Proposal) -> DiffLines<'a> {
    DiffLines {
        id: format!("proposal:{}", p.id),
        full: &s.review.full_lines,
    }
}

/// Where Apply and Reject are drawn: in the review window, or on a card that says whether
/// it shows all of its change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ApplyFrom {
    Window,
    Card(bool),
}

/// Apply and Reject (only Reject when the change no longer fits the note). Where the change
/// isn't all on screen (`whole` is false: a card, a long diff, a cut line, hidden rename
/// links), Apply is replaced by a word saying where to see all of it. Apply waits a moment
/// after the change was worked out anew, and its press names the change it was pressed on.
pub(crate) fn proposal_buttons(
    s: &AppState,
    theme: &EditorTheme,
    p: &Proposal,
    key: &str,
    shown: ApplyFrom,
) -> El {
    let k = &theme.kit;
    let id = p.id;
    let mut buttons = row().gap(theme.sp(Space::S2)).center_y();
    // In the window, every page drawn of this revision counts: a change longer than
    // `MAX_DRAWN_ROWS` is applied only once the user has paged through all of it. A card
    // says itself whether it shows all of its change (`shown == ApplyFrom::Card(true)`).
    let seen = s.proposal_rows_seen(p, shown == ApplyFrom::Window);
    let whole = match shown {
        ApplyFrom::Window => shown_whole(s, p, seen.clone()),
        ApplyFrom::Card(whole) => whole,
    };
    let in_window = shown == ApplyFrom::Window;
    if p.stale.is_none() {
        if whole {
            let revision = p.revision;
            let settling = p.settling(std::time::Instant::now());
            buttons = buttons.child(
                Button::new("Apply")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .disabled(settling)
                    .help(if settling {
                        "The change was just worked out again: read it first"
                    } else {
                        "Make this change"
                    })
                    .on_press(move |s: &mut AppState| s.press_apply(id, revision))
                    .build(k)
                    .key(format!("{key}-apply-{id}")),
            );
        } else if in_window {
            let label = match &p.shown {
                PlannedChange::Rename { .. } => "Show all notes to apply",
                PlannedChange::Write { .. } if seen.start > 0 || seen.end < p.items.len() => {
                    "Page through all of it to apply"
                }
                PlannedChange::Write { .. } => "Show every line to apply",
            };
            buttons = buttons.child(
                text(label)
                    .font(k.ty.small)
                    .color(k.c.warning.fg)
                    .key(format!("{key}-apply-hidden-{id}")),
            );
        }
    }
    buttons.child(
        Button::new("Reject")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help("Change nothing, and tell the agent you rejected it")
            .on_press(move |s: &mut AppState| s.press_reject(id))
            .build(k)
            .key(format!("{key}-reject-{id}")),
    )
}

pub(crate) fn stale_notice(theme: &EditorTheme, why: &str) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    row()
        .key("proposal-stale")
        .w_full()
        .px(t.review.notice_padding_x)
        .py(t.review.notice_padding_y)
        .radius(t.review.notice_radius)
        .fill(c.danger.bg)
        .border(t.border_width, c.danger.border)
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

/// Shown on a waiting change worked out again since it was first shown.
pub(crate) fn changed_notice(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    row()
        .key("proposal-changed")
        .w_full()
        .px(t.review.notice_padding_x)
        .py(t.review.notice_padding_y)
        .radius(t.review.notice_radius)
        .fill(c.warning.bg)
        .border(t.border_width, c.warning.border)
        .child(
            text(
                "Changed since first shown: the note changed while this waited, so this is \
                 the change as it would be made now.",
            )
            .font(k.ty.text_small)
            .color(c.text_base)
            .wrap()
            .grow(1.0)
            .shrink()
            .min_w(0.0),
        )
}

/// A waiting change's diff rows `range`, or for a rename its from → to and the notes whose
/// links would change.
pub(crate) fn proposal_body(
    s: &AppState,
    theme: &EditorTheme,
    p: &Proposal,
    range: std::ops::Range<usize>,
    key: &str,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    match &p.shown {
        PlannedChange::Write { .. } => {
            let end = range.end.min(p.items.len());
            let start = range.start.min(end);
            col().w_full().child(diff_rows(
                theme,
                &proposal_lines(s, p),
                &p.diff,
                &p.items[start..end],
                None,
                &|_| false,
                key,
            ))
        }
        PlannedChange::Rename { from, to, links_in } => {
            // Both paths in full, broken inside long names if need be: Apply is offered (#101).
            let show = |p: &Path| {
                exact_text(theme, &p.to_string_lossy(), true)
                    .wrap_anywhere()
                    .shrink()
                    .min_w(0.0)
            };
            let mut out = col()
                .w_full()
                .px(theme.sp(Space::S7))
                .py(theme.sp(Space::S5))
                .gap(theme.sp(Space::S2))
                .child(
                    row()
                        .w_full()
                        .gap(theme.sp(Space::S3))
                        .flex_wrap()
                        .child(show(from).font(k.ty.mono).color(c.text_base))
                        .child(text("→").font(k.ty.mono).color(c.text_faint))
                        .child(show(to).font(k.ty.mono).color(c.text_base)),
                )
                .child(
                    text(match links_in.len() {
                        0 => "No other note links to it.".to_owned(),
                        1 => "1 note's links to it would be updated:".to_owned(),
                        n => format!("{n} notes' links to it would be updated:"),
                    })
                    .font(k.ty.text_small)
                    .color(c.text_muted)
                    .pt(theme.sp(Space::S2)),
                );
            // A rename has no diff rows; `shown_whole` checks `MAX_RENAME_LINKS_SHOWN`.
            debug_assert!(range.is_empty(), "rename proposals have no diff rows");
            let expanded = s.review.rename_links_expanded.contains(&p.id);
            let limit = if expanded {
                links_in.len()
            } else {
                MAX_RENAME_LINKS_SHOWN
            };
            // Agent instruction files come first, marked, and are never cut off.
            let (instructions, others): (Vec<&PathBuf>, Vec<&PathBuf>) =
                links_in.iter().partition(|n| is_agent_instruction_file(n));
            for note in &instructions {
                out = out.child(
                    row()
                        .w_full()
                        .gap(theme.sp(Space::S3))
                        .flex_wrap()
                        .center_y()
                        .child(show(note).font(k.ty.text_small).color(c.text_base))
                        .child(agent_instructions_label_wrapped(theme)),
                );
            }
            let most = limit.saturating_sub(instructions.len());
            for note in others.iter().take(most) {
                out = out.child(show(note).font(k.ty.text_small).color(c.text_muted));
            }
            let id = p.id;
            if others.len() > most {
                let remaining = others.len() - most;
                let total = links_in.len();
                out = out.child(
                    row()
                        .w_full()
                        .gap(theme.sp(Space::S3))
                        .flex_wrap()
                        .center_y()
                        .child(
                            text(format!("… and {remaining} more"))
                                .font(k.ty.small)
                                .color(c.text_faint),
                        )
                        .child(
                            Button::new(format!("Show all {total} notes"))
                                .variant(ButtonVariant::GhostMuted)
                                .control_size(ControlSize::Small)
                                .help("List every note whose links would be updated")
                                .on_press(move |s: &mut AppState| s.review_toggle_rename_links(id))
                                .build(k)
                                .key(format!("{key}-links-toggle")),
                        ),
                );
            } else if expanded && rename_hidden_count(links_in, MAX_RENAME_LINKS_SHOWN) > 0 {
                out = out.child(
                    row().w_full().child(
                        Button::new("Show fewer notes")
                            .variant(ButtonVariant::GhostMuted)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut AppState| s.review_toggle_rename_links(id))
                            .build(k)
                            .key(format!("{key}-links-toggle")),
                    ),
                );
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::{ApiAccess, AppConfig};

    fn state_with_rename(link_count: usize) -> (tempfile::TempDir, AppState, u64) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Old.md"), "# Old\n").unwrap();
        for i in 1..=link_count {
            std::fs::write(dir.path().join(format!("N{i}.md")), "See [[Old]].\n").unwrap();
        }
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.set_api_access(ApiAccess::ReadWrite);
        s.set_asks_before_changes(true);
        assert!(s.propose_api_change_for_scene("note.rename", r#"{"note": "Old", "to": "New"}"#));
        let id = s.proposals.items[0].id;
        match &s.proposals.items[0].shown {
            PlannedChange::Rename { links_in, .. } => assert_eq!(links_in.len(), link_count),
            other => panic!("expected rename proposal, got {other:?}"),
        }
        (dir, s, id)
    }

    #[test]
    fn rename_hidden_count_respects_instruction_files() {
        let regular = |n: usize| -> Vec<PathBuf> {
            (1..=n)
                .map(|i| PathBuf::from(format!("Note-{i}.md")))
                .collect()
        };
        assert_eq!(rename_hidden_count(&[], 50), 0);
        assert_eq!(rename_hidden_count(&regular(50), 50), 0);
        assert_eq!(rename_hidden_count(&regular(60), 50), 10);

        let mut mixed = vec![
            PathBuf::from("AGENTS.md"),
            PathBuf::from("CLAUDE.md"),
            PathBuf::from("GEMINI.md"),
        ];
        mixed.extend(regular(57));
        assert_eq!(rename_hidden_count(&mixed, 50), 10);

        let mut many_instructions: Vec<PathBuf> = (1..=55)
            .map(|i| PathBuf::from(format!("dir-{i}/AGENTS.md")))
            .collect();
        assert_eq!(rename_hidden_count(&many_instructions, 50), 0);
        many_instructions.extend(regular(5));
        assert_eq!(rename_hidden_count(&many_instructions, 50), 5);
    }

    #[test]
    fn rename_over_50_links_is_not_whole_until_expanded() {
        let (_dir50, s50, id50) = state_with_rename(50);
        assert!(shown_whole(&s50, s50.proposals.get(id50).unwrap(), 0..0));

        let (_dir60, mut s60, id60) = state_with_rename(60);
        assert!(!shown_whole(&s60, s60.proposals.get(id60).unwrap(), 0..0));
        // Direct apply_proposal must also refuse while hidden.
        s60.apply_proposal(id60);
        assert!(s60.proposals.get(id60).is_some());
        s60.review_toggle_rename_links(id60);
        assert!(shown_whole(&s60, s60.proposals.get(id60).unwrap(), 0..0));
        s60.review_toggle_rename_links(id60);
        assert!(!shown_whole(&s60, s60.proposals.get(id60).unwrap(), 0..0));
    }
}
