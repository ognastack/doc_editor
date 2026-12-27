//! The terminal panel: shells running in the vault folder, under the editor.
//!
//! Sessions come from `doc_terminal`; this module keeps them per tab, routes keys, paste,
//! the wheel and selection to the active one, and follows the panel's size. The view is in
//! `views::terminal_pane`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use doc_terminal::{Key as TermKey, Mods as TermMods, Screen, SpawnSpec, TerminalSession};
use rune::{Drag, Key, KeyEvent, Phase, Tx, WheelEvent};

use super::AppState;

/// The focusable screen's key, which shortcuts check to leave terminal keys alone.
pub const TERMINAL_SCREEN_KEY: &str = "terminal-screen";
/// A cell's width before the terminal's font is measured: about 0.6 of its 13 points.
const CELL_WIDTH_GUESS: f32 = 13.0 * 0.6;
/// The editor API's command, which the app ships beside itself.
const DOC_COMMAND: &str = if cfg!(windows) { "doc.exe" } else { "doc" };
/// The folder holding `doc`: beside the app, or `../lib/doc-editor` from it (the .deb).
fn doc_command_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.to_path_buf(), dir.join("../lib/doc-editor")]
        .into_iter()
        .find(|d| d.join(DOC_COMMAND).is_file())
}

/// The editor's share of the height above the panel, by default.
pub const DEFAULT_TERMINAL_RATIO: f32 = 0.66;

/// A terminal tab.
pub struct TerminalTab {
    pub id: u64,
    pub session: TerminalSession,
    /// The session's change counter when it was last looked at.
    pub seen_generation: u64,
    /// The title and exit code last seen, so a tab that isn't shown redraws the panel only
    /// when its tab changes.
    seen_title: Option<String>,
    seen_exit: Option<i32>,
    /// The last screen drawn, kept until the session changes.
    pub screen: RefCell<Option<(u64, Rc<Screen>)>>,
    /// Rows already turned into grid rows, reused while unchanged (see the view).
    pub drawn: RefCell<crate::views::terminal_pane::DrawnRows>,
}

impl TerminalTab {
    fn new(id: u64, session: TerminalSession) -> TerminalTab {
        TerminalTab {
            id,
            session,
            seen_generation: u64::MAX,
            seen_title: None,
            seen_exit: None,
            screen: RefCell::new(None),
            drawn: RefCell::new(Default::default()),
        }
    }

    /// The screen now, copied once per change.
    pub fn screen(&self) -> Rc<Screen> {
        let generation = self.session.generation();
        let mut cached = self.screen.borrow_mut();
        match &*cached {
            Some((g, screen)) if *g == generation => screen.clone(),
            _ => {
                let screen = Rc::new(self.session.snapshot());
                *cached = Some((generation, screen.clone()));
                screen
            }
        }
    }

    /// The tab's title: what the program set, else the shell's name.
    pub fn title(&self) -> String {
        match self.session.title() {
            Some(t) if !t.trim().is_empty() => t,
            _ => format!("Terminal {}", self.id),
        }
    }

    pub fn exited(&self) -> Option<i32> {
        self.session.exit_code()
    }
}

/// The panel's state.
pub struct TerminalPanel {
    pub open: bool,
    /// The editor's share of the height when the panel is open.
    pub ratio: f32,
    pub tabs: Vec<TerminalTab>,
    pub active: usize,
    next_id: u64,
    /// A cell's width in points, measured from the font (see the view's probe).
    pub cell_w: f32,
    /// The screen's size in cells, from the panel's layout.
    pub size: (u16, u16),
    /// The screen's area at the last layout, to fit again once the cell is measured.
    area: Option<[f32; 4]>,
    /// The wheel's movement not yet a whole line.
    wheel_rest: f32,
    /// Whether the screen has keyboard focus (it draws the caret and takes the input method).
    pub focused: bool,
    /// What new tabs run instead of the user's shell (tests and scenes).
    pub program: Option<(String, Vec<String>)>,
}

impl Default for TerminalPanel {
    fn default() -> Self {
        TerminalPanel {
            open: false,
            ratio: DEFAULT_TERMINAL_RATIO,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            cell_w: CELL_WIDTH_GUESS,
            size: (80, 12),
            area: None,
            wheel_rest: 0.0,
            focused: false,
            program: None,
        }
    }
}

impl TerminalPanel {
    pub fn active_tab(&self) -> Option<&TerminalTab> {
        self.tabs.get(self.active)
    }

    /// Whether any tab still runs a program.
    pub fn running(&self) -> bool {
        self.tabs
            .iter()
            .any(|t| t.session.has_program() && t.exited().is_none())
    }

    /// Add a tab around `session` and make it active.
    pub fn push(&mut self, session: TerminalSession) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(TerminalTab::new(id, session));
        self.active = self.tabs.len() - 1;
    }

    /// Stop every program and forget the tabs (a vault change).
    pub fn clear(&mut self) {
        self.tabs.clear();
        self.active = 0;
        self.open = false;
        self.focused = false;
        self.next_id = 1;
    }
}

impl AppState {
    /// Show the panel (starting a shell when there is none) and focus it, or hide it.
    pub fn toggle_terminal(&mut self, tx: &mut Tx) {
        if self.terminal.open {
            self.terminal.open = false;
            self.terminal.focused = false;
            return;
        }
        // The panel lives in the workspace: with no vault there is nowhere to show it.
        if !self.has_vault() {
            self.set_status("Open a vault to use the terminal");
            return;
        }
        self.terminal.open = true;
        if self.terminal.tabs.is_empty() {
            self.new_terminal();
        }
        tx.focus(TERMINAL_SCREEN_KEY, false);
    }

    /// Start a new shell in the vault folder (the home folder with no vault) in a new tab.
    pub fn new_terminal(&mut self) {
        let cwd = self
            .kernel
            .vault_root()
            .map(PathBuf::from)
            .or_else(doc_storage::user_home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let mut env = Vec::new();
        // `doc` (the editor API's command) comes with the app: put its folder first.
        let mut path: Vec<PathBuf> = doc_command_dir().into_iter().collect();
        if let Some(login) = self
            .login_path
            .get()
            .cloned()
            .flatten()
            .or_else(|| std::env::var_os("PATH"))
        {
            path.extend(std::env::split_paths(&login));
        }
        if let Ok(joined) = std::env::join_paths(path) {
            env.push(("PATH".to_owned(), joined.to_string_lossy().into_owned()));
        }
        // How `doc` reaches this editor.
        // Without an API, set them empty: an editor started from another editor's terminal
        // must not hand that editor's token on to its own shells.
        let (endpoint, token) = self.api_endpoint().unwrap_or_default();
        env.push((doc_api::ENV_ENDPOINT.to_owned(), endpoint));
        env.push((doc_api::ENV_TOKEN.to_owned(), token));
        let (cols, rows) = self.terminal.size;
        let cell_px = (
            self.terminal.cell_w.round() as u16,
            self.theme().t.terminal.line_height as u16,
        );
        let spawned = TerminalSession::spawn(SpawnSpec {
            program: self.terminal.program.clone(),
            cwd,
            env,
            cols,
            rows,
            cell_px,
            wake: self.waker.clone(),
        });
        match spawned {
            Ok(session) => {
                self.terminal.push(session);
                self.terminal.open = true;
            }
            Err(e) => self.set_status(format!("Could not start a terminal: {e}")),
        }
    }

    /// Close tab `index`, stopping its program. The panel hides with its last tab.
    pub fn close_terminal(&mut self, index: usize) {
        if index >= self.terminal.tabs.len() {
            return;
        }
        self.terminal.tabs.remove(index);
        if self.terminal.tabs.is_empty() {
            self.terminal.active = 0;
            self.terminal.open = false;
            self.terminal.focused = false;
        } else if self.terminal.active >= index && self.terminal.active > 0 {
            self.terminal.active -= 1;
        }
    }

    /// Close the active tab.
    pub fn close_active_terminal(&mut self) {
        if self.terminal.open {
            self.close_terminal(self.terminal.active);
        }
    }

    pub fn select_terminal(&mut self, index: usize, tx: &mut Tx) {
        if index < self.terminal.tabs.len() {
            self.terminal.active = index;
            let (cols, rows) = self.terminal.size;
            self.terminal.tabs[index].session.resize(cols, rows);
            tx.focus(TERMINAL_SCREEN_KEY, false);
        }
    }

    /// Start the active tab's shell again after it exited.
    fn restart_active_terminal(&mut self) {
        let index = self.terminal.active;
        let before = self.terminal.tabs.len();
        self.new_terminal();
        // `new_terminal` added it at the end, if it could: put it where the old one was.
        if self.terminal.tabs.len() == before + 1 && index < before {
            let tab = self.terminal.tabs.pop().expect("just added");
            self.terminal.tabs[index] = tab;
            self.terminal.active = index;
        }
    }

    /// Whether what the panel shows changed since the last frame: the shown tab's screen, or
    /// any tab's title or exit. Output to a hidden panel or a background tab redraws nothing.
    pub fn poll_terminals(&mut self) -> bool {
        let mut changed = false;
        let (open, active) = (self.terminal.open, self.terminal.active);
        for (i, tab) in self.terminal.tabs.iter_mut().enumerate() {
            let generation = tab.session.generation();
            if generation == tab.seen_generation {
                continue;
            }
            tab.seen_generation = generation;
            if !open {
                continue;
            }
            if i == active {
                changed = true;
            }
            let (title, exit) = (tab.session.title(), tab.session.exit_code());
            if title != tab.seen_title || exit != tab.seen_exit {
                tab.seen_title = title;
                tab.seen_exit = exit;
                changed = true;
            }
        }
        changed
    }

    /// The panel's screen area changed size: fit the terminals to it.
    pub fn terminal_layout(&mut self, rect: [f32; 4]) {
        self.terminal.area = Some(rect);
        let [_, _, w, h] = rect;
        let (pad, line) = self.terminal_metrics();
        let cols = ((w - 2.0 * pad) / self.terminal.cell_w.max(1.0)).floor();
        let rows = ((h - 2.0 * pad) / line).floor();
        let size = (
            cols.clamp(2.0, 1000.0) as u16,
            rows.clamp(1.0, 500.0) as u16,
        );
        if size != self.terminal.size {
            self.terminal.size = size;
            for tab in &self.terminal.tabs {
                tab.session.resize(size.0, size.1);
            }
        }
    }

    /// The font's cell width, measured by the view.
    pub fn terminal_cell_measured(&mut self, width: f32) {
        if width.is_finite() && width > 1.0 && (width - self.terminal.cell_w).abs() > 0.01 {
            self.terminal.cell_w = width;
            // The layout may have come first, with the guessed width.
            if let Some(area) = self.terminal.area {
                self.terminal_layout(area);
            }
        }
    }

    /// A key while the screen has focus. Returns whether the terminal took it.
    pub fn terminal_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(tab) = self.terminal.tabs.get(self.terminal.active) else {
            return false;
        };
        let mods = ev.mods;
        let macos = cfg!(target_os = "macos");

        // Copy and paste: Cmd+C/V on macOS; Ctrl+Shift+C/V (and Ctrl+C with a selection)
        // elsewhere, so a bare Ctrl+C still interrupts the program.
        let (copy, paste) = match &ev.key {
            Key::Command(c) if macos => (*c == 'c', *c == 'v'),
            Key::Command(c) => (
                *c == 'c' && (mods.shift || tab.session.selection_text().is_some()),
                *c == 'v' && mods.shift,
            ),
            Key::Insert if mods.shift => (false, true),
            Key::Insert if mods.ctrl => (true, false),
            _ => (false, false),
        };
        if copy {
            if let Some(text) = tab.session.selection_text() {
                tx.copy(text);
            }
            // After a bare Ctrl+C copies, the next one interrupts again (as in other
            // terminals off macOS).
            if !macos && matches!(ev.key, Key::Command('c')) && !mods.shift {
                tab.session.clear_selection();
            }
            return true;
        }
        if paste {
            tx.read_clipboard(|s: &mut AppState, content, _tx| {
                s.terminal_paste(content.text());
            });
            return true;
        }

        if let Some(code) = tab.exited() {
            let _ = code;
            if ev.key == Key::Enter && tab.session.has_program() {
                self.restart_active_terminal();
            }
            return true;
        }

        let key = match &ev.key {
            Key::Text(t) => TermKey::Text(t.clone()),
            // Off macOS, Ctrl+letter arrives as a command key: it's a control character here.
            Key::Command(c) if !macos && mods.ctrl => TermKey::Text(c.to_string()),
            // Cmd shortcuts on macOS stay the app's.
            Key::Command(_) => return false,
            Key::Enter => TermKey::Enter,
            Key::Backspace => TermKey::Backspace,
            Key::Tab => TermKey::Tab,
            Key::Escape => TermKey::Escape,
            Key::Up => TermKey::Up,
            Key::Down => TermKey::Down,
            Key::Left => TermKey::Left,
            Key::Right => TermKey::Right,
            Key::Home => TermKey::Home,
            Key::End => TermKey::End,
            Key::PageUp if mods.shift => {
                let rows = self.terminal.size.1 as i32;
                tab.session.scroll(rows.max(2) - 1);
                return true;
            }
            Key::PageDown if mods.shift => {
                let rows = self.terminal.size.1 as i32;
                tab.session.scroll(-(rows.max(2) - 1));
                return true;
            }
            Key::PageUp => TermKey::PageUp,
            Key::PageDown => TermKey::PageDown,
            Key::Insert => TermKey::Insert,
            Key::Delete => TermKey::Delete,
            Key::Function(n) => TermKey::F(*n),
            _ => return false,
        };
        // With Option as Alt (macOS), a key that still arrives as the character Option makes
        // (å for A) is sent as the key it's on, Shift kept for letters.
        let key = match (key, tx.key_base()) {
            (TermKey::Text(t), Some(base)) if mods.alt && macos && !t.is_ascii() => {
                let base = if mods.shift {
                    base.to_uppercase().to_string()
                } else {
                    base.to_string()
                };
                TermKey::Text(base)
            }
            (key, _) => key,
        };
        // On Windows, AltGr arrives as Ctrl+Alt: the character it made is plain text.
        let altgr = cfg!(windows) && mods.ctrl && mods.alt && matches!(ev.key, Key::Text(_));
        let term_mods = TermMods {
            shift: mods.shift,
            ctrl: mods.ctrl && !altgr,
            alt: mods.alt && !altgr,
        };
        if let Some(bytes) = doc_terminal::encode_key(&key, term_mods, tab.session.modes()) {
            tab.session.write(bytes);
        }
        true
    }

    /// Text an input method composed (accents, CJK, emoji), for the focused screen.
    pub fn terminal_ime_commit(&mut self, text: &str) -> bool {
        if !self.terminal.open || !self.terminal.focused {
            return false;
        }
        match self.terminal.tabs.get(self.terminal.active) {
            Some(tab) if tab.exited().is_none() => {
                tab.session.write(text.as_bytes().to_vec());
                true
            }
            _ => false,
        }
    }

    pub fn terminal_paste(&mut self, text: &str) {
        if let Some(tab) = self.terminal.tabs.get(self.terminal.active)
            && tab.exited().is_none()
            && !text.is_empty()
        {
            tab.session
                .write(doc_terminal::encode_paste(text, tab.session.modes()));
        }
    }

    /// The wheel over the screen: the program's, when it asked for it, else the history's.
    pub fn terminal_wheel(&mut self, ev: WheelEvent) -> bool {
        let Some(tab) = self.terminal.tabs.get(self.terminal.active) else {
            return false;
        };
        // Whole lines, keeping the remainder of a trackpad's small steps for the next event.
        let (_, line) = self.terminal_metrics();
        let rest = &mut self.terminal.wheel_rest;
        if rest.signum() != ev.dy.signum() {
            *rest = 0.0;
        }
        *rest += ev.dy;
        let lines = (*rest / line).trunc();
        *rest -= lines * line;
        let lines = lines as i32;
        if lines == 0 {
            return true;
        }
        let (col, row) = self.terminal_cell_at(ev.x, ev.y);
        match doc_terminal::encode_wheel(lines, col, row, tab.session.modes()) {
            Some(bytes) => tab.session.write(bytes),
            None => tab.session.scroll(lines),
        }
        true
    }

    /// Selecting with the pointer: a press starts (by words on a double click, lines on a
    /// triple), a drag extends.
    pub fn terminal_drag(&mut self, drag: &Drag, tx: &mut Tx) {
        let (col, row) = self.terminal_cell_at(drag.x, drag.y);
        let Some(tab) = self.terminal.tabs.get(self.terminal.active) else {
            return;
        };
        match drag.phase {
            Phase::Down => {
                tx.focus(TERMINAL_SCREEN_KEY, false);
                if drag.clicks >= 2 {
                    tab.session
                        .start_selection(col, row, drag.clicks == 2, drag.clicks >= 3);
                } else {
                    tab.session.clear_selection();
                }
            }
            Phase::Move => {
                if drag.clicks <= 1 && tab.session.selection_text().is_none() {
                    let (c0, r0) = self.terminal_cell_at(drag.start_x, drag.start_y);
                    tab.session.start_selection(c0, r0, false, false);
                }
                tab.session.extend_selection(col, row);
            }
            Phase::Up => {}
        }
    }

    /// The room around the terminal's screen and its line height, from the theme.
    pub fn terminal_metrics(&self) -> (f32, f32) {
        let t = &self.theme().t.terminal;
        (t.padding, t.line_height)
    }

    /// The cell under a point in the screen element's own coordinates.
    fn terminal_cell_at(&self, x: f32, y: f32) -> (u16, u16) {
        let (pad, line) = self.terminal_metrics();
        let col = ((x - pad) / self.terminal.cell_w.max(1.0)).floor();
        let row = ((y - pad) / line).floor();
        let (cols, rows) = self.terminal.size;
        (
            col.clamp(0.0, cols.saturating_sub(1) as f32) as u16,
            row.clamp(0.0, rows.saturating_sub(1) as f32) as u16,
        )
    }
}

/// `App::on_ime`: what an input method composed goes to the focused terminal. (Preedit isn't
/// drawn: the composition shows in the input method's own window.)
pub fn on_ime(s: &mut AppState, ime: &rune::Ime, _tx: &mut Tx) -> bool {
    match ime {
        rune::Ime::Commit(text) => s.terminal_ime_commit(text),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::config::AppConfig;
    use rune::{Env, Runtime, el};

    fn new_state() -> AppState {
        let mut s = AppState::with_config(
            AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s
    }

    fn state_with_replay(output: &[u8]) -> AppState {
        let mut s = new_state();
        s.terminal
            .push(TerminalSession::replay(output, 40, 6, None));
        s.terminal.open = true;
        s
    }

    #[test]
    fn closing_tabs_keeps_a_valid_active_tab_and_hides_with_the_last() {
        let mut s = state_with_replay(b"one");
        s.terminal
            .push(TerminalSession::replay(b"two", 40, 6, None));
        s.terminal
            .push(TerminalSession::replay(b"three", 40, 6, None));
        assert_eq!(s.terminal.active, 2);
        s.close_terminal(2);
        assert_eq!(s.terminal.active, 1);
        s.close_terminal(0);
        assert_eq!(s.terminal.active, 0);
        assert!(
            s.terminal
                .active_tab()
                .unwrap()
                .screen()
                .text()
                .starts_with("two"),
            "the second tab is left"
        );
        s.close_terminal(0);
        assert!(s.terminal.tabs.is_empty());
        assert!(!s.terminal.open);
    }

    #[test]
    fn the_layout_sets_the_size_in_cells() {
        let mut s = state_with_replay(b"");
        s.terminal_cell_measured(8.0);
        let (pad, line) = s.terminal_metrics();
        s.terminal_layout([0.0, 0.0, 8.0 * 100.0 + 2.0 * pad, line * 20.0 + 20.0]);
        assert_eq!(s.terminal.size, (100, 20));
        assert_eq!(s.terminal.tabs[0].screen().rows.len(), 20);
        assert_eq!(s.terminal.tabs[0].screen().cols, 100);
    }

    #[test]
    fn measuring_the_cell_after_the_layout_fits_the_terminal_again() {
        let mut s = state_with_replay(b"");
        let (pad, line) = s.terminal_metrics();
        let area = [0.0, 0.0, 800.0 + 2.0 * pad, line * 10.0 + 20.0];
        s.terminal_layout(area);
        s.terminal_cell_measured(10.0);
        assert_eq!(s.terminal.size, (80, 10));
        assert_eq!(s.terminal.tabs[0].screen().cols, 80);
    }

    #[test]
    fn small_wheel_steps_add_up_to_lines() {
        let lines: String = (1..=40).map(|i| format!("line{i}\r\n")).collect();
        let mut s = state_with_replay(lines.as_bytes());
        let mut step = WheelEvent::default();
        step.dy = 2.0;
        // Ten 2-point steps are a little over one 17-point line.
        for _ in 0..10 {
            s.terminal_wheel(step);
        }
        assert_eq!(s.terminal.tabs[0].screen().scrolled_back, 1);
        for _ in 0..7 {
            s.terminal_wheel(step);
        }
        assert_eq!(s.terminal.tabs[0].screen().scrolled_back, 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_restart_that_fails_keeps_the_other_tabs() {
        let mut s = new_state();
        for name in ["A", "B", "C"] {
            s.terminal
                .push(TerminalSession::replay(name.as_bytes(), 40, 6, Some(0)));
        }
        s.terminal.active = 0;
        s.terminal.program = Some(("/nonexistent/doc_editor_shell".into(), vec![]));
        s.restart_active_terminal();
        let names: Vec<String> = s
            .terminal
            .tabs
            .iter()
            .map(|t| t.screen().text().trim().to_owned())
            .collect();
        assert_eq!(names, ["A", "B", "C"]);
        assert_eq!(s.terminal.active, 0);
    }

    #[test]
    fn with_no_vault_the_terminal_does_not_start() {
        let s = new_state();
        let mut rt = Runtime::new(s, |_, _| el(), (800.0, 600.0), Env::default());
        rt.update(|s: &mut AppState, tx: &mut Tx| s.toggle_terminal(tx));
        assert!(!rt.state.terminal.open);
        assert!(rt.state.terminal.tabs.is_empty());
    }

    #[test]
    fn output_in_a_background_tab_redraws_only_its_tab() {
        let mut s = state_with_replay(b"one");
        s.terminal
            .push(TerminalSession::replay(b"two", 40, 6, None));
        s.poll_terminals();
        s.terminal.active = 1;
        // Tab 0 changes (a selection bumps it) but isn't shown, and its title didn't change.
        s.terminal.tabs[0]
            .session
            .start_selection(0, 0, true, false);
        assert!(!s.poll_terminals());
        s.terminal.tabs[1]
            .session
            .start_selection(0, 0, true, false);
        assert!(s.poll_terminals());
        s.terminal.open = false;
        s.terminal.tabs[1].session.clear_selection();
        assert!(!s.poll_terminals(), "a hidden panel redraws nothing");
    }

    #[test]
    fn a_replay_does_not_count_as_running() {
        let s = state_with_replay(b"$ ");
        assert!(!s.terminal.running());
    }

    #[cfg(unix)]
    #[test]
    fn a_new_terminal_runs_in_the_vault_and_typing_reaches_it() {
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut s = new_state();
        s.open_vault_path(root.clone());
        s.terminal.program = Some(("/bin/sh".into(), vec![]));
        s.new_terminal();
        assert!(s.terminal.open);
        assert!(s.terminal.running());
        let mut rt = Runtime::new(s, |_, _| el(), (800.0, 600.0), Env::default());
        rt.update(|s: &mut AppState, tx: &mut Tx| {
            for key in [Key::Text("pwd".into()), Key::Enter] {
                let ev = KeyEvent {
                    key,
                    mods: rune::Mods::NONE,
                };
                assert!(s.terminal_key(&ev, tx));
            }
        });
        let mut s = rt.state;
        let deadline = Instant::now() + Duration::from_secs(10);
        let want = root.to_string_lossy().into_owned();
        loop {
            s.poll_terminals();
            let text = s.terminal.tabs[0].screen().text();
            // Typed before the shell's first prompt, the output can follow that prompt on
            // its line (`$ /tmp/…`).
            if text
                .lines()
                .any(|l| l.trim().trim_start_matches(['$', '#', '%', '>']).trim() == want)
            {
                break;
            }
            assert!(Instant::now() < deadline, "no pwd output:\n{text}");
            std::thread::sleep(Duration::from_millis(30));
        }
        // Leaving the vault asks first, then stops it.
        let other = tempfile::tempdir().unwrap();
        s.request_open_vault(other.path().to_path_buf());
        assert!(
            s.dialogs.vault_change.is_some(),
            "asks before stopping the shell"
        );
        assert!(s.kernel.is_open_vault(&root));
        s.confirm_vault_change();
        assert!(s.terminal.tabs.is_empty());
        assert!(!s.terminal.open);
        assert!(!s.kernel.is_open_vault(&root));
    }
}
