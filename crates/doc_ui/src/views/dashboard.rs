//! The dashboard: what a vault shows with no note open, in a theme that asks for it
//! (`welcome.dashboard`, as Modern does). Cards of the vault's numbers, the notes changed last,
//! quick actions, the last two weeks' edits and the vault's tags, all from what the kernel
//! already knows (worked out once per index change: [`AppState::dashboard_data`]).

use doc_kernel::core_commands;
use rune::{El, ScrollSpec, TextStyle, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::icons;
use crate::state::AppState;
use crate::state::dashboard::{DashboardData, short_day};
use crate::style::Styled;
use crate::theme::EditorTheme;
use doc_theme::Space;

/// The dashboard, filling the editor's place.
pub fn dashboard_view(s: &AppState, theme: &EditorTheme) -> El {
    let t = &theme.t;
    let w = &t.welcome;
    let data = s.dashboard_data();
    let gap = w.dashboard_gap;
    let mut body = col()
        .key("dashboard-body")
        .w_full()
        .max_w(w.dashboard_width)
        .gap(gap)
        .child(header(s, theme))
        .child(stats(&data, theme))
        .child(quick_actions(theme))
        .child(
            row()
                .key("dashboard-middle")
                .w_full()
                .gap(gap)
                .child(recent_notes(&data, theme).grow(3.0).w(0.0).min_w(0.0))
                .child(activity(&data, theme).grow(2.0).w(0.0).min_w(0.0)),
        );
    // With no tags there is no card of them.
    if !data.tags.is_empty() {
        body = body.child(tags(&data, theme));
    }
    let root = col()
        .key("dashboard")
        .w_full()
        .h_full()
        .min_h(0.0)
        .items_center()
        .px(theme.gutter().max(gap))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(body);
    // On the page itself under card panes, its top level with the sidebar card's; on the
    // editor's surface otherwise.
    if theme.cards() {
        root.pb(gap)
    } else {
        root.py(gap).fill(theme.editor_bg)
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

/// The vault's name, and ways to find a note and to the graph.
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
    let graph = Button::new("Open graph")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .leading(icon(&icons::GRAPH, theme.t.row.icon).color(c.icon_muted))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::OPEN_VAULT_GRAPH, tx)
        })
        .build(k)
        .key("dashboard-graph");
    row()
        .key("dashboard-header")
        .w_full()
        .gap(theme.sp(Space::S4))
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
        .child(graph)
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

/// A figure's card: an icon in a tinted square and what it counts, over `value`.
fn stat_tile(theme: &EditorTheme, key: &str, glyph: &'static rune::Icon, label: &str) -> El {
    let k = &theme.kit;
    let w = &theme.t.welcome;
    col()
        .key(format!("dashboard-stat-{key}"))
        .grow(1.0)
        .w(0.0)
        .min_w(0.0)
        .surface(&w.tile)
        .child(
            row()
                .w_full()
                .gap(theme.sp(Space::S4))
                .center_y()
                .child(icon_box(theme).child(icon(glyph, w.tile_icon).color(theme.accent)))
                .child(
                    text(label.to_owned())
                        .font(k.ty.small_medium)
                        .color(k.c.text_muted)
                        .truncate(),
                ),
        )
}

/// The tinted box behind a figure's or an action's icon: tinted with the accent's gradient
/// when the theme has one, at the box's own tint.
fn icon_box(theme: &EditorTheme) -> El {
    let b = &theme.t.welcome.stat_icon_box;
    let tinted = row().surface(b).center();
    if theme.accent_gradient(1.0).is_some() {
        theme.accent_fill(tinted, b.fill, b.fill.a)
    } else {
        tinted
    }
}

/// One number in a card.
fn stat(
    theme: &EditorTheme,
    key: &str,
    glyph: &'static rune::Icon,
    label: &str,
    value: usize,
) -> El {
    let k = &theme.kit;
    let figure = text(grouped(value))
        .font(figure_style(theme))
        .color(k.c.text_base);
    // A theme with an accent gradient sets its figures in it, across the figure itself.
    let figure = match theme.accent_gradient(1.0) {
        Some(g) => figure.text_gradient(g),
        None => figure.truncate(),
    };
    stat_tile(theme, key, glyph, label)
        .child(figure)
        .role("group")
        .label(format!("{label}: {}", grouped(value)))
}

/// The vault's numbers: notes, words, tags (links, with no tags), and the note edited last
/// with how long ago.
fn stats(data: &DashboardData, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let third = if data.tag_count > 0 {
        stat(theme, "tags", &icons::HASH, "Tags", data.tag_count)
    } else {
        stat(theme, "links", &icons::LINK, "Links", data.links)
    };
    let (title, ago) = match data.recent.first() {
        Some(note) => (
            note.title.clone(),
            data.last_edited_ago.clone().unwrap_or_default(),
        ),
        None => ("No notes yet".to_owned(), String::new()),
    };
    let last = stat_tile(theme, "last", &icons::ACTIVITY, "Last edited")
        .child(
            col()
                .w_full()
                .gap(theme.t.row.line_gap)
                .child(
                    text(title.clone())
                        .font(k.ty.body_medium)
                        .color(c.text_base)
                        .truncate(),
                )
                .child(
                    text(ago.clone())
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .truncate(),
                ),
        )
        .role("group")
        .label(format!("Last edited: {title}, {ago}"));
    row()
        .key("dashboard-stats")
        .w_full()
        .gap(theme.t.welcome.dashboard_gap)
        .child(stat(theme, "notes", &icons::FILE_TEXT, "Notes", data.notes))
        .child(stat(
            theme,
            "words",
            &icons::LIST_BULLET,
            "Words",
            data.words,
        ))
        .child(third)
        .child(last)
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

/// `el` as a button the keyboard reaches too: focusable, named `label`, and run by Enter or
/// Space as by a click.
pub(crate) fn button_like(el: El, label: String) -> El {
    el.role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
}

/// The notes changed last; each opens on a click.
fn recent_notes(data: &DashboardData, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let w = &theme.t.welcome;
    let mut list = col().w_full().gap(theme.t.row.spacing);
    if data.recent.is_empty() {
        list = list.child(
            text("No notes yet. Make one with New note.")
                .font(k.ty.text_small)
                .color(c.text_faint),
        );
    }
    for (idx, note) in data.recent.iter().enumerate() {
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
        let row_el = row()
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
                        text(note.title.clone())
                            .font(k.ty.ui_medium)
                            .color(c.text_base)
                            .truncate(),
                    )
                    .child(text(detail).font(k.ty.small).color(c.text_faint).truncate()),
            )
            .on_press(move |s: &mut AppState| {
                s.open_note(&path, None);
            });
        list = list.child(k.interactive(button_like(row_el, format!("Open {}", note.title))));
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
    let tile = row()
        .key(format!("dashboard-action-{command}"))
        .grow(1.0)
        .w(0.0)
        .min_w(0.0)
        .surface(&w.action)
        .center_y()
        .child(icon_box(theme).child(icon(glyph, w.tile_icon).color(theme.accent)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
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
        .on_press(move |s: &mut AppState, tx: &mut Tx| s.execute_command(command, tx));
    k.interactive(button_like(tile, format!("{name}: {hint}")))
}

/// New note, quick capture, open a vault, and a note from a template, side by side.
fn quick_actions(theme: &EditorTheme) -> El {
    let gap = theme.sp(Space::S4);
    col()
        .key("dashboard-actions")
        .w_full()
        .surface(&theme.t.welcome.tile)
        .child(tile_header(theme, "Quick actions", None))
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
                ))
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
        )
}

/// The last two weeks: a bar for each day, as tall as how many notes were last changed then,
/// today's in the accent.
fn activity(data: &DashboardData, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let w = &theme.t.welcome;
    let total: usize = data.activity.iter().sum();
    // A day with one edit isn't a full bar in a quiet vault.
    let scale = data.activity.iter().copied().max().unwrap_or(0).max(4) as f32;
    let last = data.activity.len().saturating_sub(1);
    let mut bars = row()
        .key("dashboard-activity-bars")
        .w_full()
        .grow(1.0)
        .min_h(w.chart_height)
        .gap(w.chart_gap);
    for (idx, &n) in data.activity.iter().enumerate() {
        let today = idx == last;
        let day = data
            .first_day
            .and_then(|d| d.checked_add_days(chrono::Days::new(idx as u64)))
            .map(short_day)
            .unwrap_or_default();
        let label = if n == 1 {
            format!("{day}: 1 note")
        } else {
            format!("{day}: {n} notes")
        };
        let bar = if n == 0 {
            rune::el()
                .w_full()
                .h(theme.sp(Space::S1))
                .fill(w.chart_track)
        } else {
            let flat = if today {
                w.chart_bar_today
            } else {
                w.chart_bar
            };
            theme.accent_fill(
                rune::el()
                    .w_full()
                    .h_frac(n as f32 / scale)
                    .min_h(theme.sp(Space::S2)),
                flat,
                flat.a,
            )
        };
        bars = bars.child(
            col()
                .key(format!("dashboard-activity-day-{idx}"))
                .grow(1.0)
                .w(0.0)
                .h_full()
                .justify_end()
                .child(bar.radius(w.chart_bar_radius))
                .role("img")
                .label(label),
        );
    }
    let first = data.first_day.map(short_day).unwrap_or_default();
    let summary = match total {
        0 => "No notes edited in the last two weeks".to_owned(),
        1 => "1 note edited in the last two weeks".to_owned(),
        n => format!("{n} notes edited in the last two weeks"),
    };
    col()
        .key("dashboard-activity")
        .surface(&w.tile)
        .child(
            col()
                .w_full()
                .gap(theme.t.row.line_gap)
                .child(tile_header(theme, "Activity", None))
                .child(text(summary).font(k.ty.small).color(c.text_muted)),
        )
        .child(bars)
        .child(
            row()
                .w_full()
                .justify_between()
                .child(text(first).font(k.ty.small).color(c.text_faint))
                .child(text("Today").font(k.ty.small).color(c.text_faint)),
        )
}

/// The vault's most used tags (each opens the Tags panel on it), across the dashboard.
fn tags(data: &DashboardData, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let p = &theme.t.pill;
    let mut pills = row().w_full().flex_wrap().gap(theme.t.chip.spacing);
    for (idx, (tag, count)) in data.tags.iter().enumerate() {
        let open = tag.clone();
        let pill = row()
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
            .on_press(move |s: &mut AppState, tx: &mut Tx| {
                s.show_tags_panel(tx);
                s.tags_panel.open.insert(open.clone());
            });
        let notes = if *count == 1 { "note" } else { "notes" };
        pills =
            pills.child(k.interactive(button_like(pill, format!("Tag {tag}, {count} {notes}"))));
    }
    col()
        .key("dashboard-tags")
        .w_full()
        .surface(&theme.t.welcome.tile)
        .child(tile_header(theme, "Tags", None))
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
    fn the_keyboard_reaches_and_runs_the_dashboard() {
        let (_dir, mut rt) = app(doc_theme::MODERN_ID);
        rt.frame(0.0);
        // Every tile is a named button a Tab reaches.
        for key in ["dashboard-recent-0", "dashboard-tag-0"] {
            let e = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap();
            assert_eq!(e.role, "button", "{key}");
            assert!(e.focusable, "{key}");
            assert!(e.label.is_some(), "{key}");
        }
        let action = format!("dashboard-action-{}", core_commands::NEW_NOTE);
        let e = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(action.as_str()))
            .unwrap();
        assert!(e.focusable && e.role == "button");
        // Return on a recent note opens it.
        let name = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("dashboard-recent-0"))
            .and_then(|e| e.label)
            .unwrap();
        rt.focus_by_role("button", &name);
        rt.frame(0.1);
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        rt.frame(0.2);
        rt.frame(0.3);
        assert!(rt.state.active_buffer().is_some(), "{name} opened");
    }

    /// With no note open there is no note to switch views of, nothing in the tree is the
    /// open note, and the status bar keeps only the vault's side.
    #[test]
    fn the_dashboard_is_a_state_of_its_own() {
        let (_dir, mut rt) = app(doc_theme::MODERN_ID);
        rt.frame(0.0);
        let k = keys(&rt);
        assert!(k.iter().any(|k| k == "dashboard"));
        assert!(!k.iter().any(|k| k == "view-mode-switch"));
        assert!(!k.iter().any(|k| k == "status-backlinks-btn"));
        assert!(k.iter().any(|k| k == "status-bar"));
        rt.update(|s, _| {
            s.open_note(Path::new("One.md"), None);
        });
        rt.frame(0.1);
        rt.frame(0.2);
        assert!(keys(&rt).iter().any(|k| k == "view-mode-switch"));
        // Classic with no note open keeps its view switch, as it always had.
        let (_dir, mut rt) = app(doc_theme::CLASSIC_ID);
        rt.frame(0.0);
        assert!(keys(&rt).iter().any(|k| k == "view-mode-switch"));
    }

    /// A banner over the dashboard is a card of its own, above the dashboard's.
    #[test]
    fn a_banner_over_the_dashboard_is_a_card() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("One.md"), "# One\nwords").unwrap();
        std::fs::create_dir_all(dir.path().join(".doc-editor")).unwrap();
        std::fs::write(
            dir.path().join(".doc-editor/theme.toml"),
            "name = \"Work\"\n[row]\nradius = 14\n",
        )
        .unwrap();
        let mut config = AppConfig::default();
        config.appearance.theme = doc_theme::MODERN_ID.to_owned();
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.persist_enabled = false;
        s.use_theme_dir(None);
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
        assert!(s.vault_theme_offered());
        let mut rt = Runtime::new(
            s,
            crate::views::shell::app_view,
            (1200.0, 800.0),
            Env::default(),
        );
        rt.frame(0.0);
        let find = |rt: &Runtime<AppState>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("no {key}"))
        };
        let banners = find(&rt, "dashboard-banners");
        let banner = find(&rt, "vault-theme-banner");
        let dashboard = find(&rt, "dashboard");
        assert!(banner.radius > 0.0, "a card: {}", banner.radius);
        // Inside the page's gutters, over the dashboard.
        let gutter = rt.state.theme().gutter();
        assert!(banners.rect[1] + banners.rect[3] <= dashboard.rect[1] + gutter + 0.5);
        assert!(banner.rect[0] >= banners.rect[0] - 0.5);
    }

    #[test]
    fn numbers_are_grouped_by_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(1234567), "1,234,567");
    }
}
