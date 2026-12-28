//! The terminal panel under the editor: a tab per shell and the active one's screen.

use std::collections::HashMap;
use std::rc::Rc;

use doc_kernel::core_commands;
use doc_terminal::{Cell, Color as TermColor, Row, Screen};
use rune::{
    Color, Drag, El, GridRow, ImePurpose, Span, TextDecoration, TextStyle, Tx, WheelEvent, col,
    grid, row, text,
};
use rune_kit::shell::{TabItem, TabOrientation, TabStrip};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, glyphs};

use crate::icons;
use crate::shortcuts::primary;
use crate::state::AppState;
use crate::state::look::ThemeKey;
use crate::state::terminal::TERMINAL_SCREEN_KEY;
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;

/// Characters in the probe that measures the font's cell width.
const PROBE_CHARS: usize = 40;

/// Grid rows built for screen rows, reused while a row is unchanged (rune re-shapes only the
/// rows it hasn't drawn before).
#[derive(Default)]
pub struct DrawnRows {
    /// The theme the rows were drawn in.
    theme: Option<ThemeKey>,
    rows: HashMap<Row, Rc<GridRow>>,
}

/// The terminal's colours in the app's theme.
struct Palette {
    fg: Color,
    bg: Color,
    ansi: [Color; 16],
    selection: Color,
    caret: Color,
    /// How far dim text moves toward the background.
    dim_mix: f32,
    /// The screen's type, its line (a cell's height) and the room around it.
    style: TextStyle,
    line_height: f32,
    padding: f32,
}

impl Palette {
    fn new(theme: &EditorTheme) -> Palette {
        let t = &theme.t.terminal;
        Palette {
            fg: t.fg,
            bg: t.bg,
            ansi: t.ansi,
            selection: t.selection,
            caret: t.caret,
            dim_mix: t.dim_mix,
            style: TextStyle::new(t.font_size, 400.0).mono().lh(t.line_height),
            line_height: t.line_height,
            padding: t.padding,
        }
    }

    fn color(&self, c: TermColor, foreground: bool) -> Color {
        match c {
            TermColor::Foreground => self.fg,
            TermColor::Background => self.bg,
            TermColor::Indexed(i) if i < 16 => self.ansi[i as usize],
            TermColor::Indexed(i) if i < 232 => {
                // The 6×6×6 cube.
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                let (r, g, b) = (level(i / 36), level((i / 6) % 6), level(i % 6));
                Color::srgb_u8(r, g, b) // style-ok: the xterm colour cube is fixed
            }
            TermColor::Indexed(i) => {
                let v = 8 + (i - 232) * 10;
                Color::srgb_u8(v, v, v) // style-ok: the xterm grey ramp is fixed
            }
            TermColor::Rgb(r, g, b) => {
                let _ = foreground;
                Color::srgb_u8(r, g, b) // style-ok: a colour the program asked for
            }
        }
    }

    /// The cell's text and background colours, after inverse, dim and hidden.
    fn cell_colors(&self, cell: &Cell) -> (Color, Option<Color>) {
        let (mut fg, mut bg) = (cell.fg, cell.bg);
        if cell.style.inverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        let back = match bg {
            TermColor::Background => None,
            c => Some(self.color(c, false)),
        };
        let mut ink = match fg {
            // An inverted default background shows as the panel's own background.
            TermColor::Background => self.bg,
            c => self.color(c, true),
        };
        if cell.style.dim {
            ink = ink.mix(back.unwrap_or(self.bg), self.dim_mix);
        }
        if cell.style.hidden {
            ink = Color::TRANSPARENT;
        }
        (ink, back)
    }
}

/// A screen row as the grid draws it: one character per column in the line, wide and
/// combining cells pinned to their columns, colour and style spans, background fills.
fn grid_row(r: &Row, pal: &Palette, style: TextStyle) -> GridRow {
    let mut line = String::with_capacity(r.cells.len());
    let mut spans: Vec<Span> = Vec::new();
    let mut strikes: Vec<(usize, usize)> = Vec::new();
    let mut fills: Vec<(u16, u16, Color)> = Vec::new();
    let mut selected: Vec<(u16, u16)> = Vec::new();
    let mut pinned: Vec<(u16, u16, String, Color)> = Vec::new();

    for (col, cell) in r.cells.iter().enumerate() {
        let col = col as u16;
        let (ink, back) = pal.cell_colors(cell);
        let start = line.len();
        let simple = cell.width == 1 && cell.text.chars().count() <= 1;
        if simple && !cell.text.is_empty() {
            line.push_str(&cell.text);
        } else {
            line.push(' ');
            if cell.width > 0 && !cell.text.is_empty() {
                pinned.push((col, cell.width as u16, cell.text.clone(), ink));
            }
        }
        let end = line.len();

        let styled = ink != pal.fg || cell.style.bold || cell.style.italic || cell.style.underline;
        if styled && end > start {
            let mut span = Span::new(start, end).color(ink);
            if cell.style.bold {
                span = span.bold();
            }
            if cell.style.italic {
                span = span.italic();
            }
            if cell.style.underline {
                span.underline = Some(ink);
            }
            match spans.last_mut() {
                Some(last)
                    if last.end as usize == start
                        && last.color == span.color
                        && last.weight == span.weight
                        && last.italic == span.italic
                        && last.underline == span.underline =>
                {
                    last.end = end as u32;
                }
                _ => spans.push(span),
            }
        }
        if cell.style.strike {
            match strikes.last_mut() {
                Some(last) if last.1 == start => last.1 = end,
                _ => strikes.push((start, end)),
            }
        }
        if let Some(back) = back {
            match fills.last_mut() {
                Some(last) if last.1 == col && last.2 == back => last.1 = col + 1,
                _ => fills.push((col, col + 1, back)),
            }
        }
        if cell.selected {
            match selected.last_mut() {
                Some(last) if last.1 == col => last.1 = col + 1,
                _ => selected.push((col, col + 1)),
            }
        }
    }

    // Rune draws a colour-only span that starts the line in the line's own colour; one that
    // also sets the weight (to the normal one) draws in its colour.
    if let Some(first) = spans.first_mut()
        && first.start == 0
        && first.weight.is_none()
    {
        first.weight = Some(style.weight);
    }
    let mut g = GridRow::new(line, spans, style).wraps(r.wraps);
    for (start, end, color) in fills {
        g = g.fill(start, end, color);
    }
    for (start, end) in selected {
        g = g.fill(start, end, pal.selection);
    }
    for (col, width, text, ink) in pinned {
        g = g.cell(col, width, text, style, ink);
    }
    for (start, end) in strikes {
        g = g.text_decoration(TextDecoration::strikethrough(start..end));
    }
    g
}

/// The grid rows for `screen`, reusing rows drawn for the last screen.
fn screen_rows(
    screen: &Screen,
    drawn: &mut DrawnRows,
    pal: &Palette,
    theme: ThemeKey,
) -> Vec<Rc<GridRow>> {
    if drawn.theme != Some(theme) {
        drawn.rows.clear();
        drawn.theme = Some(theme);
    }
    let style = pal.style;
    let mut next = HashMap::with_capacity(screen.rows.len());
    let rows = screen
        .rows
        .iter()
        .map(|r| {
            let g = match drawn.rows.get(r) {
                Some(g) => g.clone(),
                None => Rc::new(grid_row(r, pal, style)),
            };
            next.insert(r.clone(), g.clone());
            g
        })
        .collect();
    drawn.rows = next;
    rows
}

pub fn terminal_panel_view(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let pal = Palette::new(theme);
    let theme_key = s.theme_key();
    let panel = &s.terminal;

    let tabs: Vec<TabItem<'_, AppState>> = panel
        .tabs
        .iter()
        .map(|t| TabItem::new(t.id.to_string(), t.title()).icon(&icons::TERMINAL))
        .collect();
    let new_btn = IconButton::new(&icons::PLUS)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("New Terminal")
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::NEW_TERMINAL, tx)
        })
        .build(k)
        .key("terminal-new");
    let active_id = panel.active_tab().map(|t| t.id.to_string());
    let strip = TabStrip::new("terminal-tabs", TabOrientation::Horizontal)
        .tabs(tabs)
        .active(active_id.as_deref())
        .close_icon(&glyphs::CLOSE)
        .trailing_action(new_btn)
        .on_select(|s: &mut AppState, id, tx| {
            if let Some(i) = s.terminal.tabs.iter().position(|t| t.id.to_string() == id) {
                s.select_terminal(i, tx);
            }
        })
        .on_close(|s: &mut AppState, id, _| {
            if let Some(i) = s.terminal.tabs.iter().position(|t| t.id.to_string() == id) {
                s.close_terminal(i);
            }
        })
        .build(k);
    let hide_btn = IconButton::new(&icons::CHEVRON_DOWN)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("Hide Terminal")
        .help(primary!("Hide Terminal (", "`", ")"))
        .on_press(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::TOGGLE_TERMINAL, tx)
        })
        .build(k)
        .key("terminal-hide");
    let header = row()
        .key("terminal-header")
        .w_full()
        .bar(&theme.t.terminal.header)
        .center_y()
        // A card's own border is its top edge.
        .rule(
            if theme.cards() {
                edges::BOTTOM
            } else {
                edges::TOP_BOTTOM
            },
            theme.hairline(),
            c.border_muted,
        )
        .child(row().grow(1.0).min_w(0.0).h_full().center_y().child(strip))
        .child(hide_btn);

    let mut host = col()
        .key(TERMINAL_SCREEN_KEY)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(pal.padding)
        .clip_y()
        .clip_x()
        .fill(pal.bg)
        .focusable(true)
        .label("Terminal")
        .on_key(|s: &mut AppState, ev, tx: &mut Tx| s.terminal_key(ev, tx))
        .on_focus_change(|s: &mut AppState, focused, _| s.terminal.focused = focused)
        .on_wheel(|s: &mut AppState, ev: WheelEvent, _| s.terminal_wheel(ev))
        .on_drag(|s: &mut AppState, d: &mut Drag, tx: &mut Tx| s.terminal_drag(d, tx))
        .on_layout(|s: &mut AppState, rect| s.terminal_layout(rect))
        .child(
            // Measures the font's cell width: as wide as PROBE_CHARS cells.
            text("M".repeat(PROBE_CHARS))
                .key("terminal-probe")
                .font(pal.style)
                .absolute(0.0, 0.0)
                .opacity(0.0)
                .a11y_hidden()
                .on_layout(|s: &mut AppState, r| {
                    s.terminal_cell_measured(r[2] / PROBE_CHARS as f32)
                }),
        );

    match panel.active_tab() {
        Some(tab) => {
            let screen = tab.screen();
            let rows = screen_rows(&screen, &mut tab.drawn.borrow_mut(), &pal, theme_key);
            let mut screen_el = grid(screen.cols, panel.cell_w, pal.line_height, rows)
                .key("terminal-grid")
                .color(pal.fg);
            let exited = tab.exited();
            let caret = screen
                .cursor
                .filter(|_| exited.is_none() && screen.scrolled_back == 0);
            if let Some((cx, cy)) = caret {
                screen_el = screen_el.grid_caret(cx, cy);
            }
            // The input method (and Option as Meta) stays on while the screen has focus, even
            // when the program hides the cursor to draw its own: a caret with no colour draws
            // nothing but places the input method's window.
            if panel.focused && exited.is_none() {
                let (cx, cy) = caret.unwrap_or(screen.input_at);
                screen_el = screen_el
                    .grid_caret(cx, cy)
                    .ime_cursor()
                    .ime_purpose(ImePurpose::Terminal)
                    .ime_option_as_alt(true);
                if caret.is_some() {
                    screen_el = screen_el.grid_caret_color(pal.caret);
                }
            }
            host = host.child(screen_el);
            if let Some(code) = exited
                && tab.session.has_program()
            {
                host = host.child(
                    row()
                        .key("terminal-exited")
                        .absolute(pal.padding, 0.0)
                        .pin(None, None, Some(pal.padding), Some(pal.padding))
                        .surface(&theme.t.popover.tip)
                        .child(
                            text(format!(
                                "Process exited (code {code}). Press Enter to restart."
                            ))
                            .font(k.ty.text_small)
                            .color(c.text_muted),
                        ),
                );
            }
        }
        None => {
            host = host.child(
                text("No terminal is running. Press + to start one.")
                    .font(k.ty.text_small)
                    .color(c.text_muted),
            );
        }
    }

    col()
        .key("terminal-panel")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(pal.bg)
        .child(header)
        .child(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::ThemeMode;
    use doc_terminal::TerminalSession;

    const DARK: ThemeKey = ThemeKey {
        mode: ThemeMode::Dark,
        generation: 0,
        drawn: 0,
    };

    fn rows_of(output: &[u8]) -> (Rc<Screen>, Vec<Rc<GridRow>>) {
        let session = TerminalSession::replay(output, 20, 3, None);
        let screen = Rc::new(session.snapshot());
        let theme = EditorTheme::build(ThemeMode::Dark);
        let pal = Palette::new(&theme);
        let mut drawn = DrawnRows::default();
        let rows = screen_rows(&screen, &mut drawn, &pal, DARK);
        (screen, rows)
    }

    #[test]
    fn rows_keep_one_character_per_column_and_pin_wide_ones() {
        let (_, rows) = rows_of("a日b\r\n\x1b[31mred\x1b[0m".as_bytes());
        // The wide character takes two columns of spaces in the line and is pinned.
        assert!(rows[0].text().starts_with("a  b"), "{:?}", rows[0].text());
        assert_eq!(rows[0].cell_count(), 1);
        assert_eq!(rows[1].spans().len(), 1, "one colour span over `red`");
        assert_eq!(rows[1].spans()[0].start, 0);
        assert_eq!(rows[1].spans()[0].end, 3);
    }

    #[test]
    fn a_colour_that_starts_the_line_keeps_its_colour() {
        let (_, rows) = rows_of(b"\x1b[32mdemo\x1b[0m $ ls");
        let first = &rows[0].spans()[0];
        assert_eq!((first.start, first.end), (0, 4));
        assert!(
            first.weight.is_some(),
            "drawn in its colour, not the line's"
        );
    }

    #[test]
    fn backgrounds_and_the_selection_are_fills() {
        let session = TerminalSession::replay(b"\x1b[44mblue\x1b[0m plain", 20, 2, None);
        session.start_selection(0, 0, false, true);
        let screen = session.snapshot();
        let theme = EditorTheme::build(ThemeMode::Light);
        let pal = Palette::new(&theme);
        let r = grid_row(&screen.rows[0], &pal, pal.style);
        // The blue run, then the selected line.
        assert_eq!(r.fill_count(), 2);
    }

    #[test]
    fn unchanged_rows_are_reused() {
        let session = TerminalSession::replay(b"one\r\ntwo", 20, 3, None);
        let theme = EditorTheme::build(ThemeMode::Dark);
        let pal = Palette::new(&theme);
        let mut drawn = DrawnRows::default();
        let first = screen_rows(&session.snapshot(), &mut drawn, &pal, DARK);
        // A new line scrolls nothing here, but changes the last row only.
        let session2 = TerminalSession::replay(b"one\r\ntwo\r\nthree", 20, 3, None);
        let second = screen_rows(&session2.snapshot(), &mut drawn, &pal, DARK);
        assert!(Rc::ptr_eq(&first[0], &second[0]));
        assert!(Rc::ptr_eq(&first[1], &second[1]));
        assert!(!Rc::ptr_eq(&first[2], &second[2]));
    }

    /// The theme picker previewing another theme changes the key (not the generation): the
    /// rows are drawn again, and again when Escape goes back.
    #[test]
    fn rows_are_drawn_again_for_a_preview_and_after_it() {
        let session = TerminalSession::replay(b"one\r\ntwo", 20, 3, None);
        let theme = EditorTheme::build(ThemeMode::Dark);
        let pal = Palette::new(&theme);
        let mut drawn = DrawnRows::default();
        let first = screen_rows(&session.snapshot(), &mut drawn, &pal, DARK);
        let preview = ThemeKey { drawn: 1, ..DARK };
        let previewed = screen_rows(&session.snapshot(), &mut drawn, &pal, preview);
        assert!(!Rc::ptr_eq(&first[0], &previewed[0]));
        let back = screen_rows(&session.snapshot(), &mut drawn, &pal, DARK);
        assert!(!Rc::ptr_eq(&previewed[0], &back[0]));
    }

    fn rect(rt: &rune::Runtime<AppState>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element {key}"))
            .rect
    }

    fn vault_state(dir: &tempfile::TempDir) -> AppState {
        std::fs::write(dir.path().join("Note.md"), "# Note\n").unwrap();
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s
    }

    #[test]
    fn the_panel_sits_under_the_editor_and_fits_the_terminal_to_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut s = vault_state(&dir);
        s.terminal.push(TerminalSession::replay(
            b"$ echo hi\r\nhi\r\n$ ",
            80,
            24,
            None,
        ));
        s.terminal.open = true;
        let (w, h) = (1100.0, 760.0);
        let mut rt = rune::Runtime::new(
            s,
            crate::views::shell::app_view,
            (w, h),
            rune::Env::default(),
        );
        for i in 0..3 {
            rt.frame(i as f64 * 0.016);
        }
        let editor = rect(&rt, "center-doc-area");
        let panel = rect(&rt, "terminal-panel");
        assert!(
            panel[1] >= editor[1] + editor[3] - 0.5,
            "{panel:?} under {editor:?}"
        );
        assert!(panel[1] + panel[3] <= h + 0.5, "{panel:?}");
        // The screen holds as many cells as fit, and the session took that size.
        let screen = rect(&rt, TERMINAL_SCREEN_KEY);
        let (cols, rows) = rt.state.terminal.size;
        let cell_w = rt.state.terminal.cell_w;
        let (pad, line) = rt.state.terminal_metrics();
        assert!(cell_w > 4.0 && cell_w < 12.0, "measured cell {cell_w}");
        assert!((cols as f32) * cell_w <= screen[2] - 2.0 * pad + 0.5);
        assert!((cols as f32 + 1.0) * cell_w > screen[2] - 2.0 * pad);
        assert!((rows as f32) * line <= screen[3] - 2.0 * pad + 0.5);
        let shown = rt.state.terminal.tabs[0].screen();
        assert_eq!((shown.cols, shown.rows.len() as u16), (cols, rows));
        assert!(shown.text().contains("echo hi"));
    }

    #[cfg(unix)]
    #[test]
    fn keys_reach_the_program_through_the_focused_screen() {
        use rune::{Key, KeyEvent, Mods};
        use std::time::{Duration, Instant};
        let dir = tempfile::TempDir::new().unwrap();
        let mut s = vault_state(&dir);
        s.terminal.program = Some(("/bin/cat".into(), vec![]));
        let mut rt = rune::Runtime::new(
            s,
            crate::views::shell::app_view,
            (1000.0, 700.0),
            rune::Env::default(),
        );
        rt.frame(0.0);
        rt.update(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::TOGGLE_TERMINAL, tx)
        });
        rt.frame(0.016);
        rt.frame(0.032);
        assert!(rt.state.terminal.open);
        assert!(rt.state.terminal.focused, "the screen took focus");
        for key in [Key::Text("h".into()), Key::Text("i".into()), Key::Enter] {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.frame(0.05);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = rt.state.terminal.tabs[0].screen().text();
            if text.matches("hi").count() >= 2 {
                break;
            }
            assert!(Instant::now() < deadline, "cat did not echo:\n{text}");
            std::thread::sleep(Duration::from_millis(30));
        }
        // Toggling hides the panel; the shell keeps running.
        rt.update(|s: &mut AppState, tx: &mut Tx| {
            s.execute_command(core_commands::TOGGLE_TERMINAL, tx)
        });
        rt.frame(0.1);
        assert!(!rt.state.terminal.open);
        assert!(rt.state.terminal.running());
    }

    #[test]
    fn indexed_colours_cover_the_cube_and_greys() {
        let theme = EditorTheme::build(ThemeMode::Dark);
        let pal = Palette::new(&theme);
        assert_eq!(
            pal.color(TermColor::Indexed(196), true),
            Color::srgb_u8(255, 0, 0)
        );
        assert_eq!(
            pal.color(TermColor::Indexed(232), true),
            Color::srgb_u8(8, 8, 8)
        );
        assert_eq!(pal.color(TermColor::Foreground, true), pal.fg);
    }
}
