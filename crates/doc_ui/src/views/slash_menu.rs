//! The slash menu's card: under the `/` that opened it, the blocks matching what's typed
//! after it, the highlighted one first in line for Enter.

use rune::{El, Tx, col, row, text};

use crate::state::AppState;
use crate::state::slash::SlashItem;
use crate::style::Styled;
use crate::theme::EditorTheme;

/// The most rows the menu shows before it scrolls.
const MAX_ROWS: usize = 9;

/// The menu for the editor of `window` (`None`: the main window), pinned in a window of
/// `window_size`, or `None` while it's closed there or the editor isn't laid out yet.
pub fn slash_menu_view(
    s: &AppState,
    theme: &EditorTheme,
    window: Option<&str>,
    window_size: (f32, f32),
) -> Option<El> {
    let (slash, items, selected) = s.slash_menu_for(window)?;
    let handle = match window {
        Some(key) => &s.windows.editors.get(key)?.view.layout_handle,
        None => &s.active_tab_view()?.layout_handle,
    };
    let [tx_, ty, _, _] = handle.text_rect()?;
    let [px, py] = handle.position_for_byte(slash)?;
    let k = &theme.kit;
    let c = &k.c;

    let po = &theme.t.popover;
    let row_h = po.menu_row_height;
    let rows = items.len().clamp(1, MAX_ROWS) as f32;
    let h = rows * row_h + 2.0 * po.menu.padding_y;
    let (ww, wh) = window_size;
    let edge = po.slash_margin;
    let x = (tx_ + px).min(ww - po.slash_width - edge).max(edge);
    let below = ty + py + po.slash_line;
    // Below the line if it fits, else above it.
    let y = if below + h <= wh - edge {
        below
    } else {
        (ty + py - h - po.slash_gap).max(edge)
    };

    let editor = match window {
        Some(key) => format!("window-editor-{key}"),
        None => "doc-editor".to_owned(),
    };
    let mut list = col().padding(theme.t.popover.menu.padding_y);
    if items.is_empty() {
        list = list.child(
            row()
                .h(row_h)
                .px(theme.t.popover.menu_row_padding_x)
                .center_y()
                .child(text("No matching blocks").font(k.ty.ui).color(c.text_faint)),
        );
    }
    for (i, it) in items.iter().enumerate() {
        list = list.child(item_row(theme, it, i == selected, i, window, &editor));
    }
    let card = col()
        .key(match window {
            Some(key) => format!("slash-menu-{key}"),
            None => "slash-menu-main".to_owned(),
        })
        .w(po.slash_width)
        .max_h(MAX_ROWS as f32 * row_h + 2.0 * po.menu.padding_y)
        .boxed(&theme.t.popover.menu)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(list);
    Some(theme.float(card).absolute(x, y))
}

fn item_row(
    theme: &EditorTheme,
    it: &'static SlashItem,
    on: bool,
    i: usize,
    window: Option<&str>,
    editor: &str,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let window = window.map(str::to_owned);
    let editor = editor.to_owned();
    let key = match &window {
        Some(w) => format!("slash-item-{w}-{i}"),
        None => format!("slash-item-main-{i}"),
    };
    let mut r = row()
        .key(key)
        .h(theme.t.popover.menu_row_height)
        .px(theme.t.popover.menu_row_padding_x)
        .gap(theme.t.popover.menu_row_gap)
        .center_y()
        .radius(theme.t.popover.menu_row_radius)
        .child(text(it.name).font(k.ty.ui).color(c.text_base))
        .child(col().grow(1.0))
        .child(
            text(it.hint)
                .font(k.ty.small)
                .color(c.text_faint)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .on_press(move |s: &mut AppState, tx: &mut Tx| {
            match &window {
                Some(w) => {
                    let w = w.clone();
                    s.in_window_editor(&w, |s| s.pick_slash_item(it.command));
                }
                None => s.pick_slash_item(it.command),
            }
            // A pick that opens a picker (Embed) hands it the keyboard.
            if s.palette.mode.is_some() {
                tx.focus("palette-input", false);
            } else {
                tx.focus(&editor, false);
            }
        });
    if on {
        r = r.fill(theme.t.row.selected_fill);
    }
    k.interactive(r)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::state::AppState;
    use crate::views::shell::app_view;
    use crate::views::window::secondary_window_view;

    fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
        for _ in 0..2 {
            *t += 0.016;
            rt.frame(*t);
        }
    }

    fn press(rt: &mut Runtime<AppState>, key: Key, t: &mut f64) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        frames(rt, t);
    }

    fn type_keys(rt: &mut Runtime<AppState>, text: &str, t: &mut f64) {
        for ch in text.chars() {
            press(rt, Key::Text(ch.to_string()), t);
        }
    }

    fn texts(rt: &Runtime<AppState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    fn menu_open(rt: &Runtime<AppState>, key: &str) -> bool {
        rt.elements().iter().any(|e| e.key.as_deref() == Some(key))
    }

    fn note(rt: &Runtime<AppState>) -> String {
        rt.state.active_buffer().unwrap().content.clone()
    }

    fn state_with(text: &str) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Plan.md"), text).unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Editor;
        s.open_note(Path::new("Plan.md"), None);
        (dir, s)
    }

    /// Put the main editor's cursor at the end and give it the keyboard.
    fn main_runtime(s: AppState, t: &mut f64) -> Runtime<AppState> {
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        frames(&mut rt, t);
        rt.click("doc-editor");
        rt.update(|s, _| {
            let edit = s.active_edit_mut().unwrap();
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
        });
        frames(&mut rt, t);
        rt
    }

    /// Typing `/`, a query and Enter inserts the block, through the real views.
    #[test]
    fn a_slash_query_and_enter_insert_a_block() {
        let (_dir, s) = state_with("# Plan\n\n");
        let mut t = 0.0;
        let mut rt = main_runtime(s, &mut t);

        type_keys(&mut rt, "/", &mut t);
        assert!(menu_open(&rt, "slash-menu-main"));
        assert!(texts(&rt).iter().any(|x| x == "Heading 1"));
        type_keys(&mut rt, "tod", &mut t);
        assert!(texts(&rt).iter().any(|x| x == "Checklist"));
        assert!(!texts(&rt).iter().any(|x| x == "Heading 1"), "filtered");
        press(&mut rt, Key::Enter, &mut t);
        assert!(!menu_open(&rt, "slash-menu-main"));
        type_keys(&mut rt, "Buy milk", &mut t);
        assert_eq!(note(&rt), "# Plan\n\n- [ ] Buy milk");

        // Arrows choose: Down twice is Heading 3.
        press(&mut rt, Key::Enter, &mut t);
        rt.update(|s, _| {
            // A fresh paragraph line: leave the checklist.
            let edit = s.active_edit_mut().unwrap();
            let text = edit.text.trim_end_matches("- [ ] ").to_owned() + "\n";
            edit.replace_text_recorded(&text);
            edit.focus = text.len();
            edit.anchor = edit.focus;
            s.on_active_buffer_changed();
        });
        frames(&mut rt, &mut t);
        type_keys(&mut rt, "/", &mut t);
        press(&mut rt, Key::Down, &mut t);
        press(&mut rt, Key::Down, &mut t);
        press(&mut rt, Key::Enter, &mut t);
        type_keys(&mut rt, "Next", &mut t);
        assert!(note(&rt).ends_with("\n### Next"), "{:?}", note(&rt));
    }

    /// Clicking an item inserts it; a slash inside text, a space, Esc and a query with no
    /// match all leave the text alone.
    #[test]
    fn clicks_and_the_ways_the_menu_stays_out_of_the_way() {
        let (_dir, s) = state_with("intro\n");
        let mut t = 0.0;
        let mut rt = main_runtime(s, &mut t);

        type_keys(&mut rt, "a/b", &mut t);
        assert!(!menu_open(&rt, "slash-menu-main"), "a path, not a menu");
        press(&mut rt, Key::Enter, &mut t);
        type_keys(&mut rt, "/ ", &mut t);
        assert!(!menu_open(&rt, "slash-menu-main"), "a space closes it");
        press(&mut rt, Key::Enter, &mut t);
        type_keys(&mut rt, "/x", &mut t);
        press(&mut rt, Key::Escape, &mut t);
        assert!(!menu_open(&rt, "slash-menu-main"));
        press(&mut rt, Key::Enter, &mut t);
        type_keys(&mut rt, "/zzz", &mut t);
        assert!(texts(&rt).iter().any(|x| x == "No matching blocks"));
        press(&mut rt, Key::Enter, &mut t);
        assert_eq!(
            note(&rt),
            "intro\na/b\n/ \n/x\n/zzz\n",
            "Enter with no match: a new line"
        );

        type_keys(&mut rt, "/tab", &mut t);
        rt.click("slash-item-main-0");
        frames(&mut rt, &mut t);
        let text = note(&rt);
        assert!(!text.contains("/tab"), "{text}");
        assert!(text.contains("| "), "a table: {text}");
        assert!(!menu_open(&rt, "slash-menu-main"));
    }

    /// Note windows have the menu too, acting on the window's editor.
    #[test]
    fn a_note_window_has_the_slash_menu() {
        let (_dir, mut s) = state_with("intro\n");
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        s.sync_window_editors();
        let mut t = 0.0;
        let mut rt = Runtime::new(s, secondary_window_view, (900.0, 700.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt, &mut t);
        rt.click(&format!("window-editor-{key}"));
        let k = key.clone();
        rt.update(move |s, _| {
            let edit = s.window_edit_mut(&k).unwrap();
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
        });
        frames(&mut rt, &mut t);
        type_keys(&mut rt, "/h2", &mut t);
        assert!(menu_open(&rt, &format!("slash-menu-{key}")));
        press(&mut rt, Key::Enter, &mut t);
        type_keys(&mut rt, "Goals", &mut t);
        assert_eq!(
            rt.state.window_edit_mut(&key).unwrap().text,
            "intro\n## Goals"
        );
    }

    fn press_mods(rt: &mut Runtime<AppState>, key: Key, mods: Mods, t: &mut f64) {
        rt.key(KeyEvent { key, mods });
        frames(rt, t);
    }

    /// The review's cases: no menu in code, none from editing near a line-start slash, one
    /// undo per pick, and Shift+arrows left to the editor.
    #[test]
    fn the_menu_stays_out_of_code_edits_and_undo() {
        let (_dir, s) = state_with("```sh\n");
        let mut t = 0.0;
        let mut rt = main_runtime(s, &mut t);
        type_keys(&mut rt, "/list", &mut t);
        assert!(!menu_open(&rt, "slash-menu-main"), "in code, /list is text");
        press(&mut rt, Key::Enter, &mut t);
        assert!(note(&rt).starts_with("```sh\n/list\n"), "{:?}", note(&rt));

        // Backspace inside `/note`: no menu, Enter splits the line.
        let (_dir, s) = state_with("intro\n/note about x");
        let mut rt = main_runtime(s, &mut t);
        rt.update(|s, _| {
            let edit = s.active_edit_mut().unwrap();
            let p = edit.text.find("/n").unwrap() + 2;
            edit.focus = p;
            edit.anchor = p;
        });
        frames(&mut rt, &mut t);
        press(&mut rt, Key::Backspace, &mut t);
        assert!(!menu_open(&rt, "slash-menu-main"));
        press(&mut rt, Key::Enter, &mut t);
        assert_eq!(note(&rt), "intro\n/\note about x");

        // One undo brings the `/query` back.
        let (_dir, s) = state_with("intro\n");
        let mut rt = main_runtime(s, &mut t);
        type_keys(&mut rt, "/h1", &mut t);
        press(&mut rt, Key::Enter, &mut t);
        assert_eq!(note(&rt), "intro\n# ");
        press_mods(
            &mut rt,
            Key::Command('z'),
            Mods {
                cmd: true,
                ..Mods::default()
            },
            &mut t,
        );
        assert_eq!(note(&rt), "intro\n/h1");

        // Shift+Up selects text as usual, with the menu open.
        let (_dir, s) = state_with("intro\nmore\n");
        let mut rt = main_runtime(s, &mut t);
        type_keys(&mut rt, "/", &mut t);
        assert!(menu_open(&rt, "slash-menu-main"));
        press_mods(
            &mut rt,
            Key::Up,
            Mods {
                shift: true,
                ..Mods::default()
            },
            &mut t,
        );
        let edit = rt.state.active_edit().unwrap();
        assert_ne!(edit.anchor, edit.focus, "a selection");
    }

    /// A note window switched to Preview hides the menu, and the text is left alone.
    #[test]
    fn no_menu_in_a_preview_window() {
        let (_dir, mut s) = state_with("intro\n");
        let key = s.open_note_window(Path::new("Plan.md")).unwrap();
        s.sync_window_editors();
        let mut t = 0.0;
        let mut rt = Runtime::new(s, secondary_window_view, (900.0, 700.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt, &mut t);
        rt.click(&format!("window-editor-{key}"));
        let k = key.clone();
        rt.update(move |s, _| {
            let edit = s.window_edit_mut(&k).unwrap();
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
        });
        frames(&mut rt, &mut t);
        type_keys(&mut rt, "/h2", &mut t);
        assert!(menu_open(&rt, &format!("slash-menu-{key}")));
        let k = key.clone();
        rt.update(move |s, _| s.set_window_mode(&k, doc_storage::config::ViewMode::Preview));
        frames(&mut rt, &mut t);
        assert!(!menu_open(&rt, &format!("slash-menu-{key}")));
        let k = key.clone();
        rt.update(move |s, _| {
            s.in_window_editor(&k, |s| {
                s.pick_slash_item(doc_kernel::core_commands::FORMAT_HEADING_2)
            })
        });
        assert_eq!(rt.state.window_edit_mut(&key).unwrap().text, "intro\n/h2");
    }
}
