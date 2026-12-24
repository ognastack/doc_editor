//! What a terminal shows: rows of cells with colours and styles, the cursor, and the modes a
//! program turned on. A [`Screen`] is a copy, so the app can draw it without holding the
//! terminal's lock.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor};

/// A colour as the program asked for it. The app maps it to its palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// The default text colour.
    Foreground,
    /// The default background.
    Background,
    /// One of the 256 indexed colours: 0–7 normal, 8–15 bright, then the 6×6×6 cube and the
    /// grey ramp.
    Indexed(u8),
    /// A true colour.
    Rgb(u8, u8, u8),
}

/// How a cell's text is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Foreground and background swapped (`SGR 7`).
    pub inverse: bool,
    /// Drawn as blank (`SGR 8`).
    pub hidden: bool,
}

/// One cell of the screen.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    /// The cell's text: one character, plus any combining marks. Empty for the second
    /// column of a wide character.
    pub text: String,
    /// Columns it covers: 1, or 2 for a wide character (CJK, most emoji), 0 for the column a
    /// wide character's right half takes.
    pub width: u8,
    pub fg: Color,
    pub bg: Color,
    pub style: Style,
    /// Inside the current selection.
    pub selected: bool,
}

/// One row of the screen.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The line goes on in the next row (it was wrapped, not ended).
    pub wraps: bool,
}

impl Row {
    /// The row's text, a character per column (a space for blank cells).
    pub fn text(&self) -> String {
        self.cells
            .iter()
            .filter(|c| c.width > 0)
            .map(|c| {
                if c.text.is_empty() {
                    " "
                } else {
                    c.text.as_str()
                }
            })
            .collect()
    }
}

/// The modes a program can turn on, which change what keys, paste and the wheel send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modes {
    /// Arrow keys send `ESC O A` instead of `ESC [ A` (DECCKM).
    pub app_cursor: bool,
    /// Pasted text is wrapped in `ESC [200~` … `ESC [201~`.
    pub bracketed_paste: bool,
    /// The program wants mouse reports (clicks, and the wheel as buttons 4 and 5).
    pub mouse: bool,
    /// Mouse reports use the SGR encoding (`ESC [ < b ; x ; y M`).
    pub sgr_mouse: bool,
    /// A full-screen program (an editor, a pager) is using the alternate screen.
    pub alt_screen: bool,
    /// The wheel should send arrow keys on the alternate screen (alternate scroll mode).
    pub alternate_scroll: bool,
    /// The cursor is shown (DECTCEM).
    pub show_cursor: bool,
}

/// The terminal as it is now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Screen {
    pub cols: u16,
    /// Top to bottom, as many as the terminal has lines.
    pub rows: Vec<Row>,
    /// The cursor's (column, row) on screen, when it's shown and not scrolled out of view.
    pub cursor: Option<(u16, u16)>,
    /// Where typing goes on screen, shown or not (clamped to the screen when scrolled back):
    /// where an input method puts its window.
    pub input_at: (u16, u16),
    pub modes: Modes,
    /// How many lines the view is scrolled back into the history (0 at the bottom).
    pub scrolled_back: usize,
    /// Lines of history above the screen.
    pub history: usize,
}

impl Screen {
    /// Every row's text, one line each, trailing spaces trimmed.
    pub fn text(&self) -> String {
        self.rows
            .iter()
            .map(|r| r.text().trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(crate) fn modes_of(mode: &TermMode) -> Modes {
    Modes {
        app_cursor: mode.contains(TermMode::APP_CURSOR),
        bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        mouse: mode.intersects(TermMode::MOUSE_MODE),
        sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
        alt_screen: mode.contains(TermMode::ALT_SCREEN),
        alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
        show_cursor: mode.contains(TermMode::SHOW_CURSOR),
    }
}

/// Copy what `term` shows now.
pub(crate) fn snapshot<T>(term: &Term<T>) -> Screen {
    let grid = term.grid();
    let cols = grid.columns();
    let lines = grid.screen_lines();
    let offset = grid.display_offset();
    let selection = term.selection.as_ref().and_then(|s| s.to_range(term));

    let mut rows = Vec::with_capacity(lines);
    for screen_line in 0..lines {
        // Lines above 0 are history; the view shows `offset` lines of it at the top.
        let line = Line(screen_line as i32 - offset as i32);
        let row = &grid[line];
        let mut cells = Vec::with_capacity(cols);
        for col in 0..cols {
            let cell = &row[Column(col)];
            let flags = cell.flags;
            let width = if flags.contains(Flags::WIDE_CHAR_SPACER) {
                0
            } else if flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let mut text = String::new();
            if width > 0 && !flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                text.push(cell.c);
                for c in cell.zerowidth().into_iter().flatten() {
                    text.push(*c);
                }
            }
            if text == " " || text == "\t" {
                text.clear();
            }
            let (fg, fg_dim) = color_of(cell.fg);
            let (bg, _) = color_of(cell.bg);
            let point = Point::new(line, Column(col));
            cells.push(Cell {
                text,
                width,
                fg,
                bg,
                style: Style {
                    bold: flags.contains(Flags::BOLD),
                    dim: flags.contains(Flags::DIM) || fg_dim,
                    italic: flags.contains(Flags::ITALIC),
                    underline: flags.intersects(Flags::ALL_UNDERLINES),
                    strike: flags.contains(Flags::STRIKEOUT),
                    inverse: flags.contains(Flags::INVERSE),
                    hidden: flags.contains(Flags::HIDDEN),
                },
                selected: selection.as_ref().is_some_and(|s| s.contains(point)),
            });
        }
        let wraps = row[Column(cols.saturating_sub(1))]
            .flags
            .contains(Flags::WRAPLINE);
        rows.push(Row { cells, wraps });
    }

    let modes = modes_of(term.mode());
    let cursor_point = grid.cursor.point;
    let cursor_row = cursor_point.line.0 + offset as i32;
    let cursor = (modes.show_cursor && cursor_row >= 0 && (cursor_row as usize) < lines)
        .then(|| (cursor_point.column.0 as u16, cursor_row as u16));
    let input_at = (
        cursor_point.column.0 as u16,
        cursor_row.clamp(0, lines.saturating_sub(1) as i32) as u16,
    );

    Screen {
        cols: cols as u16,
        rows,
        cursor,
        input_at,
        modes,
        scrolled_back: offset,
        history: grid.history_size(),
    }
}

/// The colour, and whether it was one of the "dim" named colours.
fn color_of(color: AnsiColor) -> (Color, bool) {
    match color {
        AnsiColor::Spec(rgb) => (Color::Rgb(rgb.r, rgb.g, rgb.b), false),
        AnsiColor::Indexed(i) => (Color::Indexed(i), false),
        AnsiColor::Named(named) => named_color(named),
    }
}

fn named_color(named: NamedColor) -> (Color, bool) {
    use NamedColor::*;
    let indexed = |i: u8| (Color::Indexed(i), false);
    let dim = |i: u8| (Color::Indexed(i), true);
    match named {
        Black => indexed(0),
        Red => indexed(1),
        Green => indexed(2),
        Yellow => indexed(3),
        Blue => indexed(4),
        Magenta => indexed(5),
        Cyan => indexed(6),
        White => indexed(7),
        BrightBlack => indexed(8),
        BrightRed => indexed(9),
        BrightGreen => indexed(10),
        BrightYellow => indexed(11),
        BrightBlue => indexed(12),
        BrightMagenta => indexed(13),
        BrightCyan => indexed(14),
        BrightWhite => indexed(15),
        DimBlack => dim(0),
        DimRed => dim(1),
        DimGreen => dim(2),
        DimYellow => dim(3),
        DimBlue => dim(4),
        DimMagenta => dim(5),
        DimCyan => dim(6),
        DimWhite => dim(7),
        Foreground | BrightForeground | Cursor => (Color::Foreground, false),
        DimForeground => (Color::Foreground, true),
        Background => (Color::Background, false),
    }
}
