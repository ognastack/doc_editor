//! The PTY's reader and writer thread, and the guard that output passes through.
//!
//! Adapted from `alacritty_terminal`'s `event_loop.rs` (Apache-2.0, © the Alacritty
//! contributors), with two changes:
//!
//! - the parser drives the terminal through [`Guarded`], which cleans up and caps window
//!   titles before the terminal keeps them (the terminal stacks up to 4096 copies of the title
//!   on `CSI 22 t`, so a huge title printed by `cat` could take gigabytes);
//! - on shutdown it hangs up the program's whole process group, and kills it if it is still
//!   running a moment later, so a program that ignores SIGHUP doesn't keep the thread, the PTY
//!   and itself alive.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::tty::{self, EventedPty, EventedReadWrite};
use alacritty_terminal::vte::ansi::{
    self, Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink,
    KeyboardModes, KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, PrivateMode,
    Rgb, ScpCharPath, ScpUpdateMode, StandardCharset, TabulationClearMode,
};
use cursor_icon::CursorIcon;
use polling::{Event as PollingEvent, Events, PollMode, Poller};

/// Max bytes to read from the PTY before forced terminal synchronization.
const READ_BUFFER_SIZE: usize = 0x10_0000;

/// Most bytes of input queued for a program that isn't reading it; more is dropped. Keeps a
/// program that floods queries (`CSI 6 n`) without reading the answers from using up memory.
const MAX_QUEUED_INPUT: usize = 16 * 1024 * 1024;

/// Max bytes to read from the PTY while the terminal is locked.
const MAX_LOCKED_READ: usize = u16::MAX as usize;

// The poller keys alacritty registers the PTY under (private in alacritty).
#[cfg(unix)]
const PTY_READ_WRITE_TOKEN: usize = 0;
#[cfg(unix)]
const PTY_CHILD_EVENT_TOKEN: usize = 1;
#[cfg(windows)]
const PTY_CHILD_EVENT_TOKEN: usize = 1;
#[cfg(windows)]
const PTY_READ_WRITE_TOKEN: usize = 2;

/// The longest window title kept, in characters.
pub const MAX_TITLE_CHARS: usize = 120;

/// Messages for the loop.
#[derive(Debug)]
pub enum Msg {
    /// Bytes to write to the PTY.
    Input(Cow<'static, [u8]>),
    /// Stop the program and the loop.
    Shutdown,
    /// Resize the PTY.
    Resize(WindowSize),
}

/// Sends messages to the loop and wakes it.
#[derive(Clone)]
pub struct EventLoopSender {
    sender: Sender<Msg>,
    poller: Arc<Poller>,
}

impl EventLoopSender {
    pub fn send(&self, msg: Msg) -> io::Result<()> {
        self.sender
            .send(msg)
            .map_err(|_| io::Error::new(ErrorKind::BrokenPipe, "terminal loop has ended"))?;
        self.poller.notify()
    }
}

/// A title as the app shows it: control and bidi-override characters dropped, whitespace runs
/// as single spaces, at most [`MAX_TITLE_CHARS`] characters.
pub fn clean_title(title: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut space = false;
    for c in title.chars() {
        let bidi = matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if c.is_control() || bidi {
            continue;
        }
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            if count + 1 >= MAX_TITLE_CHARS {
                break;
            }
            out.push(' ');
            count += 1;
            space = false;
        }
        if count >= MAX_TITLE_CHARS {
            break;
        }
        out.push(c);
        count += 1;
    }
    out
}

/// The terminal as the parser sees it: every call goes straight through, except titles,
/// which are cleaned and capped first.
pub(crate) struct Guarded<'a, L: EventListener>(pub &'a mut Term<L>);

impl<L: EventListener> Handler for Guarded<'_, L> {
    fn set_title(&mut self, title: Option<String>) {
        self.0.set_title(title.map(|t| clean_title(&t)))
    }
    fn set_cursor_style(&mut self, a0: Option<CursorStyle>) {
        self.0.set_cursor_style(a0)
    }
    fn set_cursor_shape(&mut self, a0: CursorShape) {
        self.0.set_cursor_shape(a0)
    }
    fn input(&mut self, a0: char) {
        self.0.input(a0)
    }
    fn goto(&mut self, a0: i32, a1: usize) {
        self.0.goto(a0, a1)
    }
    fn goto_line(&mut self, a0: i32) {
        self.0.goto_line(a0)
    }
    fn goto_col(&mut self, a0: usize) {
        self.0.goto_col(a0)
    }
    fn insert_blank(&mut self, a0: usize) {
        self.0.insert_blank(a0)
    }
    fn move_up(&mut self, a0: usize) {
        self.0.move_up(a0)
    }
    fn move_down(&mut self, a0: usize) {
        self.0.move_down(a0)
    }
    fn identify_terminal(&mut self, a0: Option<char>) {
        self.0.identify_terminal(a0)
    }
    fn device_status(&mut self, a0: usize) {
        self.0.device_status(a0)
    }
    fn move_forward(&mut self, a0: usize) {
        self.0.move_forward(a0)
    }
    fn move_backward(&mut self, a0: usize) {
        self.0.move_backward(a0)
    }
    fn move_down_and_cr(&mut self, a0: usize) {
        self.0.move_down_and_cr(a0)
    }
    fn move_up_and_cr(&mut self, a0: usize) {
        self.0.move_up_and_cr(a0)
    }
    fn put_tab(&mut self, a0: u16) {
        self.0.put_tab(a0)
    }
    fn backspace(&mut self) {
        self.0.backspace()
    }
    fn carriage_return(&mut self) {
        self.0.carriage_return()
    }
    fn linefeed(&mut self) {
        self.0.linefeed()
    }
    fn bell(&mut self) {
        self.0.bell()
    }
    fn substitute(&mut self) {
        self.0.substitute()
    }
    fn newline(&mut self) {
        self.0.newline()
    }
    fn set_horizontal_tabstop(&mut self) {
        self.0.set_horizontal_tabstop()
    }
    fn scroll_up(&mut self, a0: usize) {
        self.0.scroll_up(a0)
    }
    fn scroll_down(&mut self, a0: usize) {
        self.0.scroll_down(a0)
    }
    fn insert_blank_lines(&mut self, a0: usize) {
        self.0.insert_blank_lines(a0)
    }
    fn delete_lines(&mut self, a0: usize) {
        self.0.delete_lines(a0)
    }
    fn erase_chars(&mut self, a0: usize) {
        self.0.erase_chars(a0)
    }
    fn delete_chars(&mut self, a0: usize) {
        self.0.delete_chars(a0)
    }
    fn move_backward_tabs(&mut self, a0: u16) {
        self.0.move_backward_tabs(a0)
    }
    fn move_forward_tabs(&mut self, a0: u16) {
        self.0.move_forward_tabs(a0)
    }
    fn save_cursor_position(&mut self) {
        self.0.save_cursor_position()
    }
    fn restore_cursor_position(&mut self) {
        self.0.restore_cursor_position()
    }
    fn clear_line(&mut self, a0: LineClearMode) {
        self.0.clear_line(a0)
    }
    fn clear_screen(&mut self, a0: ClearMode) {
        self.0.clear_screen(a0)
    }
    fn clear_tabs(&mut self, a0: TabulationClearMode) {
        self.0.clear_tabs(a0)
    }
    fn set_tabs(&mut self, a0: u16) {
        self.0.set_tabs(a0)
    }
    fn reset_state(&mut self) {
        self.0.reset_state()
    }
    fn reverse_index(&mut self) {
        self.0.reverse_index()
    }
    fn terminal_attribute(&mut self, a0: Attr) {
        self.0.terminal_attribute(a0)
    }
    fn set_mode(&mut self, a0: Mode) {
        self.0.set_mode(a0)
    }
    fn unset_mode(&mut self, a0: Mode) {
        self.0.unset_mode(a0)
    }
    fn report_mode(&mut self, a0: Mode) {
        self.0.report_mode(a0)
    }
    fn set_private_mode(&mut self, a0: PrivateMode) {
        self.0.set_private_mode(a0)
    }
    fn unset_private_mode(&mut self, a0: PrivateMode) {
        self.0.unset_private_mode(a0)
    }
    fn report_private_mode(&mut self, a0: PrivateMode) {
        self.0.report_private_mode(a0)
    }
    fn set_scrolling_region(&mut self, a0: usize, a1: Option<usize>) {
        self.0.set_scrolling_region(a0, a1)
    }
    fn set_keypad_application_mode(&mut self) {
        self.0.set_keypad_application_mode()
    }
    fn unset_keypad_application_mode(&mut self) {
        self.0.unset_keypad_application_mode()
    }
    fn set_active_charset(&mut self, a0: CharsetIndex) {
        self.0.set_active_charset(a0)
    }
    fn configure_charset(&mut self, a0: CharsetIndex, a1: StandardCharset) {
        self.0.configure_charset(a0, a1)
    }
    fn set_color(&mut self, a0: usize, a1: Rgb) {
        self.0.set_color(a0, a1)
    }
    fn dynamic_color_sequence(&mut self, a0: String, a1: usize, a2: &str) {
        self.0.dynamic_color_sequence(a0, a1, a2)
    }
    fn reset_color(&mut self, a0: usize) {
        self.0.reset_color(a0)
    }
    fn clipboard_store(&mut self, a0: u8, a1: &[u8]) {
        self.0.clipboard_store(a0, a1)
    }
    fn clipboard_load(&mut self, a0: u8, a1: &str) {
        self.0.clipboard_load(a0, a1)
    }
    fn decaln(&mut self) {
        self.0.decaln()
    }
    fn push_title(&mut self) {
        self.0.push_title()
    }
    fn pop_title(&mut self) {
        self.0.pop_title()
    }
    fn text_area_size_pixels(&mut self) {
        self.0.text_area_size_pixels()
    }
    fn text_area_size_chars(&mut self) {
        self.0.text_area_size_chars()
    }
    // OSC 8 links aren't shown or followed; storing them would only let output pin large URIs
    // in every cell of the scrollback.
    fn set_hyperlink(&mut self, _: Option<Hyperlink>) {}
    fn set_mouse_cursor_icon(&mut self, a0: CursorIcon) {
        self.0.set_mouse_cursor_icon(a0)
    }
    fn report_keyboard_mode(&mut self) {
        self.0.report_keyboard_mode()
    }
    fn push_keyboard_mode(&mut self, a0: KeyboardModes) {
        self.0.push_keyboard_mode(a0)
    }
    fn pop_keyboard_modes(&mut self, a0: u16) {
        self.0.pop_keyboard_modes(a0)
    }
    fn set_keyboard_mode(&mut self, a0: KeyboardModes, a1: KeyboardModesApplyBehavior) {
        self.0.set_keyboard_mode(a0, a1)
    }
    fn set_modify_other_keys(&mut self, a0: ModifyOtherKeys) {
        self.0.set_modify_other_keys(a0)
    }
    fn report_modify_other_keys(&mut self) {
        self.0.report_modify_other_keys()
    }
    fn set_scp(&mut self, a0: ScpCharPath, a1: ScpUpdateMode) {
        self.0.set_scp(a0, a1)
    }
}

/// The loop: reads the PTY into the terminal, writes what the app sends, follows resizes,
/// and reports the program's exit.
pub(crate) struct EventLoop<L: EventListener> {
    poll: Arc<Poller>,
    pty: tty::Pty,
    rx: PeekableReceiver<Msg>,
    tx: Sender<Msg>,
    terminal: Arc<FairMutex<Term<L>>>,
    event_proxy: L,
}

impl<L> EventLoop<L>
where
    L: EventListener + Send + 'static,
{
    pub fn new(
        terminal: Arc<FairMutex<Term<L>>>,
        event_proxy: L,
        pty: tty::Pty,
    ) -> io::Result<EventLoop<L>> {
        let (tx, rx) = mpsc::channel();
        let poll = Poller::new()?.into();
        Ok(EventLoop {
            poll,
            pty,
            tx,
            rx: PeekableReceiver::new(rx),
            terminal,
            event_proxy,
        })
    }

    pub fn channel(&self) -> EventLoopSender {
        EventLoopSender {
            sender: self.tx.clone(),
            poller: self.poll.clone(),
        }
    }

    /// Returns `false` when a shutdown message was received.
    fn drain_recv_channel(&mut self, state: &mut State) -> bool {
        while let Some(msg) = self.rx.recv() {
            match msg {
                Msg::Input(input) => state.queue(input),
                Msg::Resize(window_size) => self.pty.on_resize(window_size),
                Msg::Shutdown => return false,
            }
        }
        true
    }

    /// Read what the PTY has into the terminal. `block` waits for the terminal's lock rather
    /// than reading on while the UI holds it (used for the last read after the program exits,
    /// when another read would fail and lose what was read).
    fn pty_read(&mut self, state: &mut State, buf: &mut [u8], block: bool) -> io::Result<()> {
        let mut unprocessed = 0;
        let mut processed = 0;

        // Reserve the next terminal lock for PTY reading.
        let _terminal_lease = Some(self.terminal.lease());
        let mut terminal = None;

        let mut failed = None;

        loop {
            match self.pty.reader().read(&mut buf[unprocessed..]) {
                // Windows and macOS report this when nothing more is readable.
                Ok(0) if unprocessed == 0 => break,
                Ok(got) => unprocessed += got,
                Err(err) => match err.kind() {
                    ErrorKind::Interrupted | ErrorKind::WouldBlock => {
                        if unprocessed == 0 {
                            break;
                        }
                    }
                    // Parse what was read before reporting the error.
                    _ if unprocessed > 0 => failed = Some(err),
                    _ => return Err(err),
                },
            }

            let terminal = match &mut terminal {
                Some(terminal) => terminal,
                None => terminal.insert(match self.terminal.try_lock_unfair() {
                    // Block at the buffer size limit, after an error, or when asked to.
                    None if block || failed.is_some() || unprocessed >= READ_BUFFER_SIZE => {
                        self.terminal.lock_unfair()
                    }
                    None => continue,
                    Some(terminal) => terminal,
                }),
            };

            state
                .parser
                .advance(&mut Guarded(&mut **terminal), &buf[..unprocessed]);

            processed += unprocessed;
            unprocessed = 0;

            if failed.is_some() || processed >= MAX_LOCKED_READ {
                break;
            }
        }

        // Queue a redraw unless all processed bytes were synchronized.
        if state.parser.sync_bytes_count() < processed && processed > 0 {
            self.event_proxy.send_event(Event::Wakeup);
        }
        match failed {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn pty_write(&mut self, state: &mut State) -> io::Result<()> {
        state.ensure_next();
        'write_many: while let Some(mut current) = state.take_current() {
            'write_one: loop {
                match self.pty.writer().write(current.remaining_bytes()) {
                    Ok(0) => {
                        state.set_current(Some(current));
                        break 'write_many;
                    }
                    Ok(n) => {
                        current.advance(n);
                        if current.finished() {
                            state.goto_next();
                            break 'write_one;
                        }
                    }
                    Err(err) => {
                        state.set_current(Some(current));
                        match err.kind() {
                            ErrorKind::Interrupted | ErrorKind::WouldBlock => break 'write_many,
                            _ => return Err(err),
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn spawn(mut self) -> io::Result<()> {
        std::thread::Builder::new()
            .name("terminal-pty".into())
            .spawn(move || {
                let end = self.run();
                if end != LoopEnd::ChildExited {
                    self.hang_up();
                }
                if end == LoopEnd::Failed {
                    // The loop broke (a PTY error): the terminal is done, so say so, rather
                    // than leave the UI waiting for an exit that will never be reported.
                    self.terminal.lock().exit();
                    self.event_proxy.send_event(Event::Wakeup);
                }
                // Dropping the PTY closes it and waits for the program.
            })?;
        Ok(())
    }

    fn run(&mut self) -> LoopEnd {
        let mut state = State::default();
        let mut buf = vec![0u8; READ_BUFFER_SIZE];

        let poll_opts = PollMode::Level;
        let mut interest = PollingEvent::readable(0);

        // SAFETY: the PTY is deregistered below, before it is dropped.
        if let Err(err) = unsafe { self.pty.register(&self.poll, interest, poll_opts) } {
            eprintln!("doc_terminal: event loop registration error: {err}");
            return LoopEnd::Failed;
        }
        let mut end = LoopEnd::Failed;

        let mut events = Events::with_capacity(NonZeroUsize::new(1024).unwrap());

        'event_loop: loop {
            // Wake up when a synchronized update times out.
            let timeout = state
                .parser
                .sync_timeout()
                .sync_timeout()
                .map(|st| st.saturating_duration_since(Instant::now()));

            events.clear();
            if let Err(err) = self.poll.wait(&mut events, timeout) {
                match err.kind() {
                    ErrorKind::Interrupted => continue,
                    _ => {
                        eprintln!("doc_terminal: event loop polling error: {err}");
                        break 'event_loop;
                    }
                }
            }

            // A synchronized update timed out.
            if events.is_empty() && self.rx.peek().is_none() {
                state
                    .parser
                    .stop_sync(&mut Guarded(&mut *self.terminal.lock()));
                self.event_proxy.send_event(Event::Wakeup);
                continue;
            }

            if !self.drain_recv_channel(&mut state) {
                end = LoopEnd::Shutdown;
                break;
            }

            for event in events.iter() {
                match event.key {
                    PTY_CHILD_EVENT_TOKEN => {
                        if let Some(tty::ChildEvent::Exited(status)) = self.pty.next_child_event() {
                            // Draw what the program printed last, then report the exit.
                            let _ = self.pty_read(&mut state, &mut buf, true);
                            if let Some(status) = status {
                                self.event_proxy.send_event(Event::ChildExit(status));
                            }
                            self.terminal.lock().exit();
                            self.event_proxy.send_event(Event::Wakeup);
                            end = LoopEnd::ChildExited;
                            break 'event_loop;
                        }
                    }
                    PTY_READ_WRITE_TOKEN => {
                        if event.is_interrupt() {
                            continue;
                        }
                        if event.readable
                            && let Err(err) = self.pty_read(&mut state, &mut buf, false)
                        {
                            // On Linux a read fails with EIO once the program hangs up; the
                            // exit event follows.
                            #[cfg(target_os = "linux")]
                            if err.raw_os_error() == Some(libc::EIO) {
                                continue;
                            }
                            eprintln!("doc_terminal: error reading from the PTY: {err}");
                            break 'event_loop;
                        }
                        if event.writable
                            && let Err(err) = self.pty_write(&mut state)
                        {
                            eprintln!("doc_terminal: error writing to the PTY: {err}");
                            break 'event_loop;
                        }
                    }
                    _ => (),
                }
            }

            let needs_write = state.needs_write();
            if needs_write != interest.writable {
                interest.writable = needs_write;
                if self
                    .pty
                    .reregister(&self.poll, interest, poll_opts)
                    .is_err()
                {
                    break 'event_loop;
                }
            }
        }

        let _ = self.pty.deregister(&self.poll);
        end
    }

    /// Hang up the program and the processes it started in its group, then kill them if they
    /// are still running shortly after, so dropping the PTY (which waits for the program)
    /// doesn't wait forever. Not called once the program was reaped: its id may then be
    /// another process's.
    #[cfg(unix)]
    fn hang_up(&mut self) {
        let pid = self.pty.child().id() as libc::pid_t;
        if exited(pid) {
            return;
        }
        // The program leads its own session and process group (setsid).
        unsafe {
            libc::kill(-pid, libc::SIGHUP);
            libc::kill(pid, libc::SIGHUP);
        }
        let deadline = Instant::now() + std::time::Duration::from_millis(1500);
        while Instant::now() < deadline {
            if exited(pid) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
            libc::kill(pid, libc::SIGKILL);
        }
    }

    #[cfg(not(unix))]
    fn hang_up(&mut self) {}
}

/// Whether `pid` has exited (without reaping it: dropping the PTY does).
#[cfg(unix)]
fn exited(pid: libc::pid_t) -> bool {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if r != 0 && io::Error::last_os_error().kind() == ErrorKind::Interrupted {
            continue;
        }
        // An error means there is no such child (already reaped).
        return r != 0 || unsafe { info.si_pid() } != 0;
    }
}

/// Why the loop ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoopEnd {
    /// The program exited and the exit was reported.
    ChildExited,
    /// The session asked it to stop.
    Shutdown,
    /// An error broke it; the exit isn't reported yet.
    Failed,
}

struct Writing {
    source: Cow<'static, [u8]>,
    written: usize,
}

impl Writing {
    fn new(c: Cow<'static, [u8]>) -> Writing {
        Writing {
            source: c,
            written: 0,
        }
    }

    fn advance(&mut self, n: usize) {
        self.written += n;
    }

    fn remaining_bytes(&self) -> &[u8] {
        &self.source[self.written..]
    }

    fn finished(&self) -> bool {
        self.written >= self.source.len()
    }
}

#[derive(Default)]
struct State {
    write_list: VecDeque<Cow<'static, [u8]>>,
    /// Bytes in `write_list`.
    queued: usize,
    writing: Option<Writing>,
    parser: ansi::Processor,
}

impl State {
    /// Queue input for the program, unless [`MAX_QUEUED_INPUT`] is already waiting.
    fn queue(&mut self, input: Cow<'static, [u8]>) {
        if self.queued + input.len() > MAX_QUEUED_INPUT {
            return;
        }
        self.queued += input.len();
        self.write_list.push_back(input);
    }

    fn ensure_next(&mut self) {
        if self.writing.is_none() {
            self.goto_next();
        }
    }

    fn goto_next(&mut self) {
        let next = self.write_list.pop_front();
        if let Some(next) = &next {
            self.queued -= next.len();
        }
        self.writing = next.map(Writing::new);
    }

    fn take_current(&mut self) -> Option<Writing> {
        self.writing.take()
    }

    fn needs_write(&self) -> bool {
        self.writing.is_some() || !self.write_list.is_empty()
    }

    fn set_current(&mut self, new: Option<Writing>) {
        self.writing = new;
    }
}

struct PeekableReceiver<T> {
    rx: Receiver<T>,
    peeked: Option<T>,
}

impl<T> PeekableReceiver<T> {
    fn new(rx: Receiver<T>) -> Self {
        Self { rx, peeked: None }
    }

    fn peek(&mut self) -> Option<&T> {
        if self.peeked.is_none() {
            self.peeked = self.rx.try_recv().ok();
        }
        self.peeked.as_ref()
    }

    fn recv(&mut self) -> Option<T> {
        if self.peeked.is_some() {
            self.peeked.take()
        } else {
            // The loop holds a sender itself, so the channel never disconnects.
            match self.rx.try_recv() {
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
                Ok(msg) => Some(msg),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_input_is_capped() {
        let mut state = State::default();
        state.queue(Cow::Owned(vec![0; MAX_QUEUED_INPUT - 10]));
        state.queue(Cow::Borrowed(b"0123456789"));
        state.queue(Cow::Borrowed(b"x"));
        assert_eq!(state.write_list.len(), 2);
        state.goto_next();
        state.goto_next();
        assert_eq!(state.queued, 0);
        state.queue(Cow::Borrowed(b"x"));
        assert_eq!(state.write_list.len(), 1);
    }

    #[test]
    fn titles_are_cleaned_and_capped() {
        assert_eq!(clean_title("  vim  \t notes.md "), "vim notes.md");
        assert_eq!(clean_title("a\u{202e}b\x7fc\u{2066}d"), "abcd");
        let long = "x".repeat(100_000);
        assert_eq!(clean_title(&long).chars().count(), MAX_TITLE_CHARS);
    }
}
