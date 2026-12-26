//! Terminal sessions for the app's terminal panel: the user's shell (or a program) running in
//! a pseudo-terminal, and the screen it draws.
//!
//! A process host like `doc_agent`: it depends on no other workspace crate and knows nothing
//! about the UI. The app spawns a [`TerminalSession`], writes the bytes [`encode_key`] and
//! [`encode_paste`] give it, and draws [`TerminalSession::snapshot`] whenever the `wake`
//! callback says the screen changed. Emulation, the PTY (ConPTY on Windows) and its reader
//! thread come from Alacritty's engine, `alacritty_terminal`.

mod event_loop;
mod keys;
mod screen;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;

use event_loop::{EventLoop, EventLoopSender, Guarded, Msg};
pub use event_loop::{MAX_TITLE_CHARS, clean_title};

pub use keys::{Key, Mods, encode_key, encode_paste, encode_wheel};
pub use screen::{Cell, Color, Modes, Row, Screen, Style};

/// Lines of history kept above the screen.
pub const SCROLLBACK_LINES: usize = 10_000;

/// Called from the terminal's reader thread when the screen changed, the title changed or the
/// program exited. It should only wake the UI; the UI then reads the session.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What to run, where, and at what size.
pub struct SpawnSpec {
    /// The program and its arguments; `None` runs the user's shell (a login shell on macOS).
    pub program: Option<(String, Vec<String>)>,
    /// The folder it starts in.
    pub cwd: PathBuf,
    /// Extra environment, such as the login shell's `PATH`. `TERM` and `COLORTERM` are set.
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    /// A cell's size in pixels, for programs that ask for the text area's size.
    pub cell_px: (u16, u16),
    pub wake: Option<Wake>,
}

/// What the reader thread reports, kept for the UI.
#[derive(Default)]
struct Shared {
    title: Option<String>,
    exit_code: Option<i32>,
    /// The program's exit code, until its last output has been read (see `Event::Exit`).
    pending_exit: Option<i32>,
    /// Bumped on every change, so the UI can skip rebuilding an unchanged screen.
    generation: u64,
}

/// Passes the terminal's events to [`Shared`] and the app's wake callback.
#[derive(Clone)]
struct Listener {
    shared: Arc<Mutex<Shared>>,
    sender: Arc<OnceLock<EventLoopSender>>,
    size: Arc<Mutex<WindowSize>>,
    wake: Option<Wake>,
}

impl Listener {
    fn write(&self, text: String) {
        if let Some(sender) = self.sender.get() {
            let _ = sender.send(Msg::Input(Cow::Owned(text.into_bytes())));
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            match event {
                // Already cleaned and capped (see `event_loop::Guarded`).
                Event::Title(title) => shared.title = Some(title),
                Event::ResetTitle => shared.title = None,
                // Held until `Exit`, which comes after the program's last output is on
                // the screen; a UI that sees the code then sees everything printed.
                Event::ChildExit(status) => {
                    shared.pending_exit = Some(exit_code(&status));
                    return;
                }
                Event::Exit => shared.exit_code = Some(shared.pending_exit.unwrap_or(-1)),
                Event::PtyWrite(text) => {
                    drop(shared);
                    self.write(text);
                    return;
                }
                Event::TextAreaSizeRequest(format) => {
                    drop(shared);
                    let size = *self.size.lock().unwrap_or_else(|e| e.into_inner());
                    self.write(format(size));
                    return;
                }
                // Programs can't read the clipboard, nor write it (OSC 52): only the user
                // copies. Colour queries aren't answered.
                Event::ClipboardStore(..)
                | Event::Bell
                | Event::ClipboardLoad(..)
                | Event::ColorRequest(..)
                | Event::MouseCursorDirty
                | Event::CursorBlinkingChange
                | Event::Wakeup => {}
            }
            shared.generation += 1;
        }
        if let Some(wake) = &self.wake {
            wake();
        }
    }
}

fn exit_code(status: &std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    -1
}

/// A size in cells, as the terminal engine measures it.
struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// A program running in a terminal. Dropping it ends the program (SIGHUP on Unix).
pub struct TerminalSession {
    term: Arc<FairMutex<Term<Listener>>>,
    /// `None` for a [replay](Self::replay), which has no program.
    sender: Option<EventLoopSender>,
    listener: Listener,
    /// Where the selection being made started, and its kind.
    anchor: Mutex<Option<(Point, SelectionType)>>,
}

impl TerminalSession {
    pub fn spawn(spec: SpawnSpec) -> std::io::Result<TerminalSession> {
        let cols = spec.cols.max(2);
        let rows = spec.rows.max(1);
        let size = WindowSize {
            num_lines: rows,
            num_cols: cols,
            cell_width: spec.cell_px.0.max(1),
            cell_height: spec.cell_px.1.max(1),
        };
        let mut env: HashMap<String, String> = spec.env.into_iter().collect();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        let options = tty::Options {
            shell: spec
                .program
                .map(|(program, args)| tty::Shell::new(program, args)),
            working_directory: Some(spec.cwd),
            drain_on_exit: true,
            env,
            // Windows only: quote the arguments by the C runtime's rules.
            #[cfg(windows)]
            escape_args: true,
        };

        let listener = Listener {
            shared: Arc::new(Mutex::new(Shared::default())),
            sender: Arc::new(OnceLock::new()),
            size: Arc::new(Mutex::new(size)),
            wake: spec.wake,
        };
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            ..Config::default()
        };
        let term = Term::new(
            config,
            &Size {
                cols: cols as usize,
                lines: rows as usize,
            },
            listener.clone(),
        );
        let term = Arc::new(FairMutex::new(term));
        let pty = tty::new(&options, size, 0)?;
        let event_loop = EventLoop::new(term.clone(), listener.clone(), pty)?;
        let sender = event_loop.channel();
        let _ = listener.sender.set(sender.clone());
        event_loop.spawn()?;
        Ok(TerminalSession {
            term,
            sender: Some(sender),
            listener,
            anchor: Mutex::new(None),
        })
    }

    /// A terminal with no program that shows what `output` draws, as if a program had
    /// written it: for previews and tests. Typing into it does nothing, and it reports
    /// `exit_code` as given.
    pub fn replay(output: &[u8], cols: u16, rows: u16, exit_code: Option<i32>) -> TerminalSession {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let listener = Listener {
            shared: Arc::new(Mutex::new(Shared {
                exit_code,
                ..Shared::default()
            })),
            sender: Arc::new(OnceLock::new()),
            size: Arc::new(Mutex::new(WindowSize {
                num_lines: rows,
                num_cols: cols,
                cell_width: 1,
                cell_height: 1,
            })),
            wake: None,
        };
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            ..Config::default()
        };
        let mut term = Term::new(
            config,
            &Size {
                cols: cols as usize,
                lines: rows as usize,
            },
            listener.clone(),
        );
        let mut parser: alacritty_terminal::vte::ansi::Processor =
            alacritty_terminal::vte::ansi::Processor::new();
        parser.advance(&mut Guarded(&mut term), output);
        TerminalSession {
            term: Arc::new(FairMutex::new(term)),
            sender: None,
            listener,
            anchor: Mutex::new(None),
        }
    }

    /// Whether a program runs in it (false for a [replay](Self::replay)).
    pub fn has_program(&self) -> bool {
        self.sender.is_some()
    }

    /// Send bytes to the program, as if typed. Typing also returns the view to the bottom.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        {
            let mut term = self.term.lock();
            let moved = term.grid().display_offset() != 0 || term.selection.is_some();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
            drop(term);
            // A program that doesn't echo (a password prompt) still shows the bottom.
            if moved {
                self.bump();
            }
        }
        if let Some(sender) = &self.sender {
            let _ = sender.send(Msg::Input(Cow::Owned(bytes)));
        }
    }

    /// Change the terminal's size in cells (the program gets SIGWINCH).
    pub fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let size = {
            let mut size = self.listener.size.lock().unwrap_or_else(|e| e.into_inner());
            if size.num_cols == cols && size.num_lines == rows {
                return;
            }
            size.num_cols = cols;
            size.num_lines = rows;
            *size
        };
        self.term.lock().resize(Size {
            cols: cols as usize,
            lines: rows as usize,
        });
        if let Some(sender) = &self.sender {
            let _ = sender.send(Msg::Resize(size));
        }
        self.bump();
    }

    /// The size in cells.
    pub fn size(&self) -> (u16, u16) {
        let size = self.listener.size.lock().unwrap_or_else(|e| e.into_inner());
        (size.num_cols, size.num_lines)
    }

    /// Scroll the view through the history by `lines` (positive goes back).
    pub fn scroll(&self, lines: i32) {
        if lines != 0 {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            self.bump();
        }
    }

    /// Back to the bottom of the history.
    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
        self.bump();
    }

    /// Start selecting at screen cell (`col`, `row`); `words` selects whole words (a double
    /// click), `lines` whole lines (a triple click).
    pub fn start_selection(&self, col: u16, row: u16, words: bool, lines: bool) {
        let mut term = self.term.lock();
        let point = screen_point(&term, col, row);
        let kind = if lines {
            SelectionType::Lines
        } else if words {
            SelectionType::Semantic
        } else {
            SelectionType::Simple
        };
        let mut selection = Selection::new(kind, point, Side::Left);
        if words || lines {
            selection.update(point, Side::Right);
        }
        term.selection = Some(selection);
        *self.anchor.lock().unwrap_or_else(|e| e.into_inner()) = Some((point, kind));
        drop(term);
        self.bump();
    }

    /// Extend the selection to screen cell (`col`, `row`).
    pub fn extend_selection(&self, col: u16, row: u16) {
        let mut term = self.term.lock();
        let point = screen_point(&term, col, row);
        let anchor = *self.anchor.lock().unwrap_or_else(|e| e.into_inner());
        match anchor {
            // Both ends are selected whichever way the drag goes: the anchor's cell from the
            // side away from the pointer.
            Some((start, kind)) if term.selection.is_some() => {
                let (start_side, end_side) = if point < start {
                    (Side::Right, Side::Left)
                } else {
                    (Side::Left, Side::Right)
                };
                let mut selection = Selection::new(kind, start, start_side);
                selection.update(point, end_side);
                term.selection = Some(selection);
            }
            _ => {
                if let Some(selection) = term.selection.as_mut() {
                    selection.update(point, Side::Right);
                }
            }
        }
        drop(term);
        self.bump();
    }

    pub fn clear_selection(&self) {
        let had = self.term.lock().selection.take().is_some();
        if had {
            self.bump();
        }
    }

    /// The selected text, if anything is selected.
    pub fn selection_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|t| !t.is_empty())
    }

    /// The screen as it is now.
    pub fn snapshot(&self) -> Screen {
        screen::snapshot(&self.term.lock())
    }

    /// The program's modes (for encoding keys, paste and the wheel).
    pub fn modes(&self) -> Modes {
        screen::modes_of(self.term.lock().mode())
    }

    /// The title the program set, if any.
    pub fn title(&self) -> Option<String> {
        self.shared().title.clone()
    }

    /// The program's exit code once it has exited.
    pub fn exit_code(&self) -> Option<i32> {
        self.shared().exit_code
    }

    /// Changes on every screen, title or exit change.
    pub fn generation(&self) -> u64 {
        self.shared().generation
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.listener
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    fn bump(&self) {
        self.shared().generation += 1;
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // The loop hangs up on the program's process group (killing it if it stays), then
        // drops the PTY.
        if let Some(sender) = &self.sender {
            let _ = sender.send(Msg::Shutdown);
        }
    }
}

/// The grid point at screen cell (`col`, `row`), given how far the view is scrolled back.
fn screen_point<T>(term: &Term<T>, col: u16, row: u16) -> Point {
    let grid = term.grid();
    let offset = grid.display_offset() as i32;
    let row = (row as usize).min(grid.screen_lines().saturating_sub(1)) as i32;
    let col = (col as usize).min(grid.columns().saturating_sub(1));
    Point::new(Line(row - offset), Column(col))
}

#[cfg(test)]
mod replay_tests {
    use super::*;

    #[test]
    fn a_replay_shows_what_its_output_draws() {
        let session =
            TerminalSession::replay(b"$ ls\r\n\x1b[34mNotes\x1b[0m  a.md\r\n$ ", 30, 4, None);
        let screen = session.snapshot();
        assert_eq!(screen.text(), "$ ls\nNotes  a.md\n$\n");
        assert_eq!(screen.rows[1].cells[0].fg, Color::Indexed(4));
        assert_eq!(screen.cursor, Some((2, 2)));
        assert!(!session.has_program());
        session.write(b"x".to_vec());
        session.resize(40, 6);
        assert_eq!(session.snapshot().rows.len(), 6);
        assert_eq!(
            TerminalSession::replay(b"", 10, 2, Some(1)).exit_code(),
            Some(1)
        );
    }

    #[test]
    fn a_drag_selects_both_ends_whichever_way_it_goes() {
        let session = TerminalSession::replay(b"0123456789", 20, 2, None);
        session.start_selection(5, 0, false, false);
        session.extend_selection(2, 0);
        assert_eq!(session.selection_text().as_deref(), Some("2345"));
        session.extend_selection(4, 0);
        assert_eq!(session.selection_text().as_deref(), Some("45"));
        session.extend_selection(7, 0);
        assert_eq!(session.selection_text().as_deref(), Some("567"));
    }

    #[test]
    fn titles_from_output_are_cleaned_and_capped() {
        let mut out = b"\x1b]0;".to_vec();
        out.extend(std::iter::repeat_n(b'x', 50_000));
        out.extend_from_slice("\u{202e}\x07".as_bytes());
        // Pushing the title many times keeps only short copies.
        out.extend(b"\x1b[22t".repeat(4096));
        let session = TerminalSession::replay(&out, 20, 2, None);
        assert_eq!(session.title().unwrap().chars().count(), MAX_TITLE_CHARS);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn spawn(
        program: &str,
        args: &[&str],
        cols: u16,
        rows: u16,
    ) -> (TerminalSession, mpsc::Receiver<()>) {
        spawn_in(program, args, cols, rows, std::env::temp_dir(), Vec::new())
    }

    fn spawn_in(
        program: &str,
        args: &[&str],
        cols: u16,
        rows: u16,
        cwd: PathBuf,
        env: Vec<(String, String)>,
    ) -> (TerminalSession, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let session = TerminalSession::spawn(SpawnSpec {
            program: Some((program.into(), args.iter().map(|a| a.to_string()).collect())),
            cwd,
            env,
            cols,
            rows,
            cell_px: (8, 16),
            wake: Some(Arc::new(move || {
                let _ = tx.lock().unwrap().send(());
            })),
        })
        .unwrap();
        (session, rx)
    }

    /// Wait until `done` holds for the session, or fail after a few seconds.
    fn wait_for(
        session: &TerminalSession,
        rx: &mpsc::Receiver<()>,
        done: impl Fn(&TerminalSession) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(session) {
            assert!(
                Instant::now() < deadline,
                "timed out; screen:\n{}",
                session.snapshot().text()
            );
            let _ = rx.recv_timeout(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_program_draws_text_colours_and_exits() {
        let (session, rx) = spawn(
            "/bin/sh",
            &[
                "-c",
                "printf 'hello \\033[31mred\\033[0m \\033[1mbold\\033[0m'; exit 3",
            ],
            40,
            5,
        );
        wait_for(&session, &rx, |s| s.exit_code().is_some());
        let screen = session.snapshot();
        assert_eq!(session.exit_code(), Some(3));
        assert!(
            screen.text().starts_with("hello red bold"),
            "{}",
            screen.text()
        );
        let row = &screen.rows[0];
        assert_eq!(row.cells[0].fg, Color::Foreground);
        assert_eq!(row.cells[6].text, "r");
        assert_eq!(row.cells[6].fg, Color::Indexed(1));
        assert!(row.cells[10].style.bold);
        assert_eq!(screen.cols, 40);
        assert_eq!(screen.rows.len(), 5);
    }

    #[test]
    fn typing_reaches_the_program() {
        // `cat` echoes what it reads; the terminal echoes what's typed.
        let (session, rx) = spawn("/bin/cat", &[], 40, 5);
        let modes = session.modes();
        session.write(encode_key(&Key::Text("hi".into()), Mods::default(), modes).unwrap());
        session.write(encode_key(&Key::Enter, Mods::default(), modes).unwrap());
        wait_for(&session, &rx, |s| {
            s.snapshot().text().matches("hi").count() >= 2
        });
        // Ctrl+D ends it.
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        session.write(encode_key(&Key::Text("d".into()), ctrl, modes).unwrap());
        wait_for(&session, &rx, |s| s.exit_code().is_some());
        assert_eq!(session.exit_code(), Some(0));
    }

    #[test]
    fn it_starts_in_the_given_folder_with_the_terminal_set() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let (session, rx) = spawn_in(
            "/bin/sh",
            &["-c", "pwd; echo $TERM $FOO"],
            80,
            5,
            dir.clone(),
            vec![("FOO".into(), "bar".into())],
        );
        wait_for(&session, &rx, |s| s.exit_code().is_some());
        let text = session.snapshot().text();
        assert!(text.contains(dir.to_str().unwrap()), "{text}");
        assert!(text.contains("xterm-256color bar"), "{text}");
    }

    #[test]
    fn resizing_reaches_the_program_and_the_screen() {
        let (session, rx) = spawn("/bin/sh", &["-c", "sleep 0.3; stty size; sleep 5"], 40, 5);
        session.resize(60, 7);
        assert_eq!(session.size(), (60, 7));
        wait_for(&session, &rx, |s| s.snapshot().text().contains("7 60"));
        let screen = session.snapshot();
        assert_eq!((screen.cols, screen.rows.len()), (60, 7));
    }

    #[test]
    fn history_scrolls_and_selection_copies() {
        let (session, rx) = spawn(
            "/bin/sh",
            &["-c", "for i in $(seq 1 30); do echo line$i; done"],
            20,
            5,
        );
        wait_for(&session, &rx, |s| {
            s.exit_code().is_some() && s.snapshot().text().contains("line30")
        });
        assert!(session.snapshot().history > 0);
        session.scroll(10);
        let back = session.snapshot();
        assert_eq!(back.scrolled_back, 10);
        assert!(!back.text().contains("line30"));
        // Select the whole top row on screen.
        session.start_selection(0, 0, false, true);
        let first = back.rows[0].text().trim_end().to_owned();
        assert_eq!(session.selection_text().unwrap().trim_end(), first);
        assert!(session.snapshot().rows[0].cells[0].selected);
        session.scroll_to_bottom();
        assert_eq!(session.snapshot().scrolled_back, 0);
    }

    #[test]
    fn dropping_the_session_ends_the_program() {
        let marker = std::env::temp_dir().join(format!("doc_terminal_drop_{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!("trap 'touch {}' HUP; sleep 30 & wait", marker.display());
        let (session, rx) = spawn("/bin/sh", &["-c", &script], 40, 5);
        // Give the shell time to set its trap.
        std::thread::sleep(Duration::from_millis(300));
        let _ = rx.try_recv();
        drop(session);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.exists() {
            assert!(Instant::now() < deadline, "the program wasn't hung up on");
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_file(&marker);
    }

    #[test]
    fn the_last_output_is_on_screen_when_the_exit_shows() {
        for _ in 0..40 {
            let (session, rx) = spawn("/bin/sh", &["-c", "echo hello; exit 3"], 20, 3);
            wait_for(&session, &rx, |s| s.exit_code().is_some());
            assert_eq!(session.exit_code(), Some(3));
            assert!(session.snapshot().text().contains("hello"));
        }
    }

    #[test]
    fn dropping_the_session_ends_a_program_that_ignores_hangups() {
        let marker =
            std::env::temp_dir().join(format!("doc_terminal_nohup_{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!(
            "trap '' HUP; echo $$ > {0}.tmp; mv {0}.tmp {0}; exec sleep 600",
            marker.display()
        );
        let (session, _rx) = spawn("/bin/sh", &["-c", &script], 40, 5);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.exists() {
            assert!(Instant::now() < deadline, "the program didn't start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid: i32 = std::fs::read_to_string(&marker)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let _ = std::fs::remove_file(&marker);
        drop(session);
        let deadline = Instant::now() + Duration::from_secs(10);
        // Signal 0 fails once the process is gone (it is reaped by the PTY's drop).
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < deadline, "the program is still running");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
