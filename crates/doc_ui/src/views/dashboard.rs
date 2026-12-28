//! The dashboard: what a vault shows with no note open, in a theme that asks for it
//! (`welcome.dashboard`, as Modern does). Cards of the vault's numbers, the notes changed last,
//! quick actions and the vault's tags, all from what the kernel already knows.

use doc_kernel::core_commands;
use rune::{El, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::icons;
use crate::state::AppState;
use crate::style::Styled;
use crate::theme::EditorTheme;
use doc_theme::Space;

/// How many recent notes the dashboard lists.
const RECENT_NOTES: usize = 6;
/// How many tags it shows.
const TAGS: usize = 14;

/// The dashboard, filling the editor's place.
pub fn dashboard_view(s: &AppState, theme: &EditorTheme) -> El {
    let t = &theme.t;
    let w = &t.welcome;
    let body = col()
        .key("dashboard-body")
        .w_full()
        .max_w(w.dashboard_width)
        .gap(w.dashboard_gap)
        .child(header(s, theme))
        .child(stats(s, theme))
        .child(
            row()
                .w_full()
                .gap(w.dashboard_gap)
                .child(recent_notes(s, theme).grow(3.0).min_w(0.0))
                .child(quick_actions(theme).grow(2.0).min_w(0.0)),
        )
        .child(tags(s, theme));
    let root = col()
        .key("dashboard")
        .w_full()
        .h_full()
        .min_h(0.0)
        .items_center()
        .px(theme.gutter().max(w.dashboard_gap))
        .py(w.dashboard_gap)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(body);
    // On the page itself under card panes; on the editor's surface otherwise.
    if theme.cards() {
        root
    } else {
        root.fill(theme.editor_bg)
    }
}

/// The large figures' style: the dashboard's own size and weight.
fn figure_style(theme: &EditorTheme) -> TextStyle {
    let w = &theme.t.welcome;
    TextStyle {
        size: w.stat_font_size,
        weight: w.stat_weight,
        line_height: (w.stat_font_size * 1.25).round(),
        ..theme.kit.ty.body_medium
    }
}

/// The vault's name, and a way to find a note.
fn header(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let search = Button::new("Find a note…")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Regular)
        .leading(icon(&icons::SEARCH, theme.t.row.icon).color(c.icon_muted))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::OPEN_QUICK_SWITCHER, tx)
        })
        .build(k)
        .key("dashboard-search");
    row()
        .w_full()
        .gap(theme.sp(Space::S6))
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(theme.sp(Space::S1))
                .child(
                    text(s.kernel.vault_name())
                        .font(figure_style(theme))
                        .color(c.text_base)
                        .truncate(),
                )
                .child(
                    text("Your vault at a glance")
                        .font(k.ty.text_small)
                        .color(c.text_muted),
                ),
        )
        .child(search)
}

/// `n` with its thousands grouped: 12,480.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// One figure in a card: an icon in a tinted square, what it counts, and the number.
fn stat(
    theme: &EditorTheme,
    key: &str,
    glyph: &'static rune::Icon,
    label: &str,
    value: String,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let w = &theme.t.welcome;
    col()
        .key(format!("dashboard-stat-{key}"))
        .grow(1.0)
        .min_w(0.0)
        .surface(&w.tile)
        .child(
            row()
                .w_full()
                .gap(theme.sp(Space::S4))
                .center_y()
                .child(
                    row()
                        .surface(&w.stat_icon_box)
                        .center()
                        .child(icon(glyph, w.tile_icon).color(theme.accent)),
                )
                .child(
                    text(label.to_owned())
                        .font(k.ty.small_medium)
                        .color(c.text_muted)
                        .truncate(),
                ),
        )
        .child(
            text(value)
                .font(figure_style(theme))
                .color(c.text_base)
                .truncate(),
        )
}

/// The vault's numbers: notes, words, tags, and the note edited last.
fn stats(s: &AppState, theme: &EditorTheme) -> El {
    let index = &s.kernel.index;
    let last = index
        .recent_notes(1)
        .into_iter()
        .next()
        .map(|n| n.title)
        .unwrap_or_else(|| "—".to_owned());
    row()
        .key("dashboard-stats")
        .w_full()
        .gap(theme.t.welcome.dashboard_gap)
        .child(stat(
            theme,
            "notes",
            &icons::FILE_TEXT,
            "Notes",
            grouped(index.note_count()),
        ))
        .child(stat(
            theme,
            "words",
            &icons::LIST_BULLET,
            "Words",
            grouped(index.total_words()),
        ))
        .child(stat(
            theme,
            "tags",
            &icons::HASH,
            "Tags",
            grouped(index.all_tags().len()),
        ))
        .child(stat(theme, "last", &icons::ACTIVITY, "Last edited", last))
}

/// A card's title row, with an optional action at its end.
fn tile_header(theme: &EditorTheme, title: &str, action: Option<El>) -> El {
    let k = &theme.kit;
    let mut header = row()
        .w_full()
        .gap(theme.sp(Space::S4))
        .center_y()
        .justify_between()
        .child(
            text(title.to_owned())
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        );
    if let Some(action) = action {
        header = header.child(action);
    }
    header
}

/// The notes changed last; each opens on a click.
fn recent_notes(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let w = &theme.t.welcome;
    let mut list = col().w_full().gap(theme.t.row.spacing);
    let notes = s.kernel.index.recent_notes(RECENT_NOTES);
    if notes.is_empty() {
        list = list.child(
            text("No notes yet. Make one with New note.")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    }
    for (idx, note) in notes.into_iter().enumerate() {
        let folder = note
            .rel_path
            .parent()
            .map(doc_storage::normalize_slash_path)
            .filter(|p| !p.is_empty());
        let words = match note.words {
            1 => "1 word".to_owned(),
            n => format!("{} words", grouped(n)),
        };
        let detail = match folder {
            Some(folder) => format!("{folder} · {words}"),
            None => words,
        };
        let path = note.rel_path.clone();
        list = list.child(
            k.interactive(
                row()
                    .key(format!("dashboard-recent-{idx}"))
                    .w_full()
                    .surface(&w.note_row)
                    .center_y()
                    .child(icon(&icons::FILE_TEXT, w.tile_icon).color(c.icon_muted))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(theme.t.row.line_gap)
                            .child(
                                text(note.title)
                                    .font(k.ty.ui_medium)
                                    .color(c.text_base)
                                    .truncate(),
                            )
                            .child(text(detail).font(k.ty.small).color(c.text_faint).truncate()),
                    )
                    .role("button")
                    .on_press(move |s: &mut AppState| {
                        s.open_note(&path, None);
                    }),
            ),
        );
    }
    col()
        .key("dashboard-recent")
        .surface(&w.tile)
        .child(tile_header(theme, "Recent notes", None))
        .child(list)
}

/// A quick action's tile: its icon, name and what it does, running `command` on a click.
fn action(
    theme: &EditorTheme,
    command: &'static str,
    glyph: &'static rune::Icon,
    name: &str,
    hint: &str,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let w = &theme.t.welcome;
    k.interactive(
        col()
            .key(format!("dashboard-action-{command}"))
            .grow(1.0)
            .min_w(0.0)
            .surface(&w.action)
            .child(
                row().child(
                    row()
                        .surface(&w.stat_icon_box)
                        .center()
                        .child(icon(glyph, w.tile_icon).color(theme.accent)),
                ),
            )
            .child(
                col()
                    .w_full()
                    .gap(theme.t.row.line_gap)
                    .child(
                        text(name.to_owned())
                            .font(k.ty.ui_medium)
                            .color(c.text_base)
                            .truncate(),
                    )
                    .child(
                        text(hint.to_owned())
                            .font(k.ty.small)
                            .color(c.text_faint)
                            .truncate(),
                    ),
            )
            .role("button")
            .label(name.to_owned())
            .on_press(move |s: &mut AppState, tx: &mut Tx| s.execute_command(command, tx)),
    )
}

/// New note, quick capture, open a vault, and a note from a template.
fn quick_actions(theme: &EditorTheme) -> El {
    let gap = theme.sp(Space::S4);
    col()
        .key("dashboard-actions")
        .surface(&theme.t.welcome.tile)
        .child(tile_header(theme, "Quick actions", None))
        .child(
            col()
                .w_full()
                .gap(gap)
                .child(
                    row()
                        .w_full()
                        .gap(gap)
                        .child(action(
                            theme,
                            core_commands::NEW_NOTE,
                            &icons::FILE_PLUS,
                            "New note",
                            "A blank page",
                        ))
                        .child(action(
                            theme,
                            core_commands::QUICK_CAPTURE,
                            &icons::SPARKLE,
                            "Quick capture",
                            "Jot it down",
                        )),
                )
                .child(
                    row()
                        .w_full()
                        .gap(gap)
                        .child(action(
                            theme,
                            core_commands::OPEN_VAULT,
                            &icons::FOLDER_OPEN,
                            "Open vault",
                            "Another folder",
                        ))
                        .child(action(
                            theme,
                            core_commands::NEW_NOTE_FROM_TEMPLATE,
                            &icons::TABLE,
                            "Templates",
                            "Start from one",
                        )),
                ),
        )
}

/// The vault's most used tags (each opens the Tags panel on it), and a way to the graph.
fn tags(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let p = &theme.t.pill;
    let graph = Button::new("Open graph")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .leading(icon(&icons::GRAPH, theme.t.row.icon).color(c.icon_muted))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::OPEN_VAULT_GRAPH, tx)
        })
        .build(k)
        .key("dashboard-graph");
    let all = s.kernel.index.all_tags();
    let mut pills = row().w_full().flex_wrap().gap(theme.t.chip.spacing);
    if all.is_empty() {
        pills = pills.child(
            text("No tags yet. Write #tags in your notes to group them.")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    }
    for (idx, (tag, count)) in all.into_iter().take(TAGS).enumerate() {
        let open = tag.clone();
        pills = pills.child(
            k.interactive(
                row()
                    .key(format!("dashboard-tag-{idx}"))
                    .pill_box(p)
                    .gap(p.gap)
                    .fill(p.accent_fill)
                    .center_y()
                    .child(
                        text(format!("#{tag}"))
                            .font(k.ty.small_medium)
                            .color(c.text_accent),
                    )
                    .child(text(count.to_string()).font(k.ty.small).color(c.text_muted))
                    .role("button")
                    .label(format!("Tag {tag}, {count} notes"))
                    .on_press(move |s: &mut AppState, tx: &mut Tx| {
                        s.show_tags_panel(tx);
                        s.tags_panel.open.insert(open.clone());
                    }),
            ),
        );
    }
    col()
        .key("dashboard-tags")
        .w_full()
        .surface(&theme.t.welcome.tile)
        .child(tile_header(theme, "Tags", Some(graph)))
        .child(pills)
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::{AppConfig, PaneChoice};
    use rune::{Env, Runtime};
    use std::path::Path;

    /// The app on a small vault with no note open, in `theme`.
    fn app(theme: &str) -> (tempfile::TempDir, Runtime<AppState>) {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("One.md"), "# One\nfirst words #idea").unwrap();
        std::fs::write(dir.path().join("Two.md"), "# Two\nmore words here").unwrap();
        let mut config = AppConfig::default();
        config.appearance.theme = theme.to_owned();
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        let tabs: Vec<String> = s
            .kernel
            .buffers
            .tabs()
            .iter()
            .map(|t| t.id.clone())
            .collect();
        for id in tabs {
            s.close_tab(&id);
        }
        let rt = Runtime::new(
            s,
            crate::views::shell::app_view,
            (1200.0, 800.0),
            Env::default(),
        );
        (dir, rt)
    }

    fn keys(rt: &Runtime<AppState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.key).collect()
    }

    #[test]
    fn modern_shows_the_dashboard_with_no_note_open_and_classic_does_not() {
        let (_dir, mut rt) = app(doc_theme::MODERN_ID);
        rt.frame(0.0);
        let k = keys(&rt);
        for key in [
            "dashboard",
            "dashboard-stat-notes",
            "dashboard-stat-words",
            "dashboard-recent-0",
            "dashboard-recent-1",
            "dashboard-tag-0",
        ] {
            assert!(k.iter().any(|k| k == key), "{key}");
        }
        for command in [
            core_commands::NEW_NOTE,
            core_commands::QUICK_CAPTURE,
            core_commands::OPEN_VAULT,
            core_commands::NEW_NOTE_FROM_TEMPLATE,
        ] {
            let key = format!("dashboard-action-{command}");
            assert!(k.contains(&key), "{key}");
        }
        // A note open: the editor takes its place.
        rt.update(|s, _| {
            s.open_note(Path::new("One.md"), None);
        });
        rt.frame(0.1);
        rt.frame(0.2);
        assert!(rt.state.active_buffer().is_some());
        assert!(!keys(&rt).iter().any(|k| k == "dashboard"));

        let (_dir, mut rt) = app(doc_theme::CLASSIC_ID);
        rt.frame(0.0);
        assert!(!keys(&rt).iter().any(|k| k.starts_with("dashboard")));
        // The Panes choice gives Classic cards, but not Modern's dashboard.
        rt.update(|s, _| s.set_panes(PaneChoice::Cards));
        rt.frame(0.1);
        assert!(rt.state.theme().cards());
        assert!(!keys(&rt).iter().any(|k| k.starts_with("dashboard")));
    }

    #[test]
    fn a_recent_note_opens_on_a_click() {
        let (_dir, mut rt) = app(doc_theme::MODERN_ID);
        rt.frame(0.0);
        rt.click("dashboard-recent-0");
        rt.frame(0.1);
        assert!(rt.state.active_buffer().is_some(), "the note is open");
    }

    #[test]
    fn numbers_are_grouped_by_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(1234567), "1,234,567");
    }
}
