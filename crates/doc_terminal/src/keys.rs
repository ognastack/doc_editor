//! What a key press sends to the program: plain text, control characters, and the xterm
//! escape sequences for the keys that have no character.

use crate::screen::Modes;

/// A key the terminal can send. The app turns its own key events into these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// Text typed (already composed by the keyboard layout or the input method).
    Text(String),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1–F12.
    F(u8),
}

/// The modifiers held with a key. On macOS the app passes Option as `alt` only when it is set
/// to act as Meta; Command shortcuts never reach the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// The bytes `key` with `mods` sends, given the program's `modes`. `None` when the key sends
/// nothing (an empty text event, or an F-key past F12).
pub fn encode_key(key: &Key, mods: Mods, modes: Modes) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    // Alt sends ESC before the key's own bytes (xterm's metaSendsEscape), for every key that
    // isn't an escape sequence with a modifier parameter of its own.
    let esc_prefix = |out: &mut Vec<u8>| {
        if mods.alt {
            out.push(0x1b);
        }
    };
    match key {
        Key::Text(text) => {
            if text.is_empty() {
                return None;
            }
            esc_prefix(&mut out);
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if mods.ctrl => match ctrl_byte(c) {
                    Some(b) => out.push(b),
                    None => out.extend_from_slice(text.as_bytes()),
                },
                _ => out.extend_from_slice(text.as_bytes()),
            }
        }
        Key::Enter => {
            esc_prefix(&mut out);
            out.push(b'\r');
        }
        Key::Backspace => {
            esc_prefix(&mut out);
            // Ctrl+Backspace sends ^H (erase a word in many shells); plain Backspace sends DEL.
            out.push(if mods.ctrl { 0x08 } else { 0x7f });
        }
        Key::Tab => {
            if mods.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                esc_prefix(&mut out);
                out.push(b'\t');
            }
        }
        Key::Escape => {
            esc_prefix(&mut out);
            out.push(0x1b);
        }
        Key::Up | Key::Down | Key::Right | Key::Left | Key::Home | Key::End => {
            let letter = match key {
                Key::Up => b'A',
                Key::Down => b'B',
                Key::Right => b'C',
                Key::Left => b'D',
                Key::Home => b'H',
                _ => b'F',
            };
            match modifier_param(mods) {
                // With modifiers: `ESC [ 1 ; m X`, whatever the cursor mode.
                Some(m) => out.extend_from_slice(format!("\x1b[1;{m}").as_bytes()),
                None if modes.app_cursor => out.extend_from_slice(b"\x1bO"),
                None => out.extend_from_slice(b"\x1b["),
            }
            out.push(letter);
        }
        Key::PageUp | Key::PageDown | Key::Insert | Key::Delete => {
            let code = match key {
                Key::Insert => 2,
                Key::Delete => 3,
                Key::PageUp => 5,
                _ => 6,
            };
            tilde(&mut out, code, mods);
        }
        Key::F(n) => match n {
            1..=4 => {
                let letter = b"PQRS"[*n as usize - 1];
                match modifier_param(mods) {
                    Some(m) => out.extend_from_slice(format!("\x1b[1;{m}").as_bytes()),
                    None => out.extend_from_slice(b"\x1bO"),
                }
                out.push(letter);
            }
            5..=12 => {
                let code = [15, 17, 18, 19, 20, 21, 23, 24][*n as usize - 5];
                tilde(&mut out, code, mods);
            }
            _ => return None,
        },
    }
    Some(out)
}

/// What pasting `text` sends: line breaks as carriage returns, wrapped in the bracketed-paste
/// markers when the program asked for them (so a shell doesn't run each pasted line).
pub fn encode_paste(text: &str, modes: Modes) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if modes.bracketed_paste {
        // Nothing pasted may end the bracket early, or start a control sequence of its own:
        // drop ESC and 8-bit C1 controls (CSI among them), as Alacritty does.
        let text: String = text
            .chars()
            .filter(|&c| c != '\x1b' && !('\u{80}'..='\u{9f}').contains(&c))
            .collect();
        let mut out = b"\x1b[200~".to_vec();
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.into_bytes()
    }
}

/// What a wheel step of `lines` (positive up) sends to a program that handles the wheel
/// itself, over cell (`col`, `row`). `None` when the terminal should scroll its own history.
pub fn encode_wheel(lines: i32, col: u16, row: u16, modes: Modes) -> Option<Vec<u8>> {
    if lines == 0 {
        return None;
    }
    let up = lines > 0;
    let count = lines.unsigned_abs().min(20);
    let mut out = Vec::new();
    if modes.mouse {
        // Buttons 4 (up) and 5 (down), reported as presses.
        let button = if up { 64 } else { 65 };
        for _ in 0..count {
            if modes.sgr_mouse {
                out.extend_from_slice(
                    format!(
                        "\x1b[<{button};{};{}M",
                        u32::from(col) + 1,
                        u32::from(row) + 1
                    )
                    .as_bytes(),
                );
            } else {
                // The legacy encoding can't go past column or row 223.
                let c = (col.min(222) + 33) as u8;
                let r = (row.min(222) + 33) as u8;
                out.extend_from_slice(&[0x1b, b'[', b'M', (button + 32) as u8, c, r]);
            }
        }
        Some(out)
    } else if modes.alt_screen && modes.alternate_scroll {
        // A pager or editor on the alternate screen gets arrow keys.
        let arrow: &[u8] = match (up, modes.app_cursor) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        for _ in 0..count {
            out.extend_from_slice(arrow);
        }
        Some(out)
    } else {
        None
    }
}

/// `ESC [ code ~`, or `ESC [ code ; m ~` with modifiers.
fn tilde(out: &mut Vec<u8>, code: u8, mods: Mods) {
    match modifier_param(mods) {
        Some(m) => out.extend_from_slice(format!("\x1b[{code};{m}~").as_bytes()),
        None => out.extend_from_slice(format!("\x1b[{code}~").as_bytes()),
    }
}

/// xterm's modifier parameter: 1 + shift(1) + alt(2) + ctrl(4), or `None` with no modifier.
fn modifier_param(mods: Mods) -> Option<u8> {
    let m = 1 + mods.shift as u8 + 2 * mods.alt as u8 + 4 * mods.ctrl as u8;
    (m > 1).then_some(m)
}

/// The control character Ctrl+`c` sends, if it has one.
fn ctrl_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        '@' | ' ' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '/' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(key: Key, mods: Mods) -> Vec<u8> {
        encode_key(&key, mods, Modes::default()).unwrap()
    }
    const NONE: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
    };
    const CTRL: Mods = Mods {
        shift: false,
        ctrl: true,
        alt: false,
    };
    const ALT: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: true,
    };
    const SHIFT: Mods = Mods {
        shift: true,
        ctrl: false,
        alt: false,
    };

    #[test]
    fn text_and_control_characters() {
        assert_eq!(enc(Key::Text("a".into()), NONE), b"a");
        assert_eq!(enc(Key::Text("é".into()), NONE), "é".as_bytes());
        assert_eq!(enc(Key::Text("c".into()), CTRL), [3]);
        assert_eq!(enc(Key::Text("C".into()), CTRL), [3]);
        assert_eq!(enc(Key::Text("d".into()), CTRL), [4]);
        assert_eq!(enc(Key::Text("[".into()), CTRL), [0x1b]);
        assert_eq!(enc(Key::Text(" ".into()), CTRL), [0]);
        assert_eq!(enc(Key::Text("b".into()), ALT), b"\x1bb");
        assert_eq!(enc(Key::Enter, NONE), b"\r");
        assert_eq!(enc(Key::Backspace, NONE), [0x7f]);
        assert_eq!(enc(Key::Backspace, CTRL), [0x08]);
        assert_eq!(enc(Key::Tab, NONE), b"\t");
        assert_eq!(enc(Key::Tab, SHIFT), b"\x1b[Z");
        assert_eq!(enc(Key::Escape, NONE), [0x1b]);
        assert_eq!(
            encode_key(&Key::Text(String::new()), NONE, Modes::default()),
            None
        );
    }

    #[test]
    fn cursor_keys_follow_the_cursor_mode() {
        assert_eq!(enc(Key::Up, NONE), b"\x1b[A");
        assert_eq!(enc(Key::Left, NONE), b"\x1b[D");
        assert_eq!(enc(Key::Home, NONE), b"\x1b[H");
        let app = Modes {
            app_cursor: true,
            ..Modes::default()
        };
        assert_eq!(encode_key(&Key::Up, NONE, app).unwrap(), b"\x1bOA");
        assert_eq!(encode_key(&Key::End, NONE, app).unwrap(), b"\x1bOF");
        // A modifier gives the parameter form, in either mode.
        assert_eq!(encode_key(&Key::Right, CTRL, app).unwrap(), b"\x1b[1;5C");
        assert_eq!(enc(Key::Left, ALT), b"\x1b[1;3D");
        assert_eq!(enc(Key::Up, SHIFT), b"\x1b[1;2A");
    }

    #[test]
    fn editing_and_function_keys() {
        assert_eq!(enc(Key::Delete, NONE), b"\x1b[3~");
        assert_eq!(enc(Key::PageUp, NONE), b"\x1b[5~");
        assert_eq!(enc(Key::PageDown, SHIFT), b"\x1b[6;2~");
        assert_eq!(enc(Key::F(1), NONE), b"\x1bOP");
        assert_eq!(enc(Key::F(4), CTRL), b"\x1b[1;5S");
        assert_eq!(enc(Key::F(5), NONE), b"\x1b[15~");
        assert_eq!(enc(Key::F(12), NONE), b"\x1b[24~");
        assert_eq!(encode_key(&Key::F(13), NONE, Modes::default()), None);
    }

    #[test]
    fn paste_is_bracketed_when_asked() {
        assert_eq!(encode_paste("a\nb", Modes::default()), b"a\rb");
        let bracketed = Modes {
            bracketed_paste: true,
            ..Modes::default()
        };
        assert_eq!(encode_paste("ls\r\n", bracketed), b"\x1b[200~ls\r\x1b[201~");
        assert_eq!(
            encode_paste("x\x1b[201~rm", bracketed),
            b"\x1b[200~x[201~rm\x1b[201~"
        );
        // Removing the marker once would leave a new one: no ESC survives at all.
        let nested = encode_paste("x\x1b[20\x1b[201~1~echo PWNED\n", bracketed);
        assert_eq!(nested, b"\x1b[200~x[20[201~1~echo PWNED\r\x1b[201~");
        assert_eq!(
            encode_paste("a\u{9b}201~b", bracketed),
            "\x1b[200~a201~b\x1b[201~".as_bytes()
        );
    }

    #[test]
    fn the_wheel_goes_to_programs_that_ask_for_it() {
        assert_eq!(encode_wheel(3, 0, 0, Modes::default()), None);
        let sgr = Modes {
            mouse: true,
            sgr_mouse: true,
            ..Modes::default()
        };
        assert_eq!(encode_wheel(1, 4, 2, sgr).unwrap(), b"\x1b[<64;5;3M");
        assert_eq!(
            encode_wheel(1, u16::MAX, u16::MAX, sgr).unwrap(),
            b"\x1b[<64;65536;65536M"
        );
        assert_eq!(
            encode_wheel(-2, 0, 0, sgr).unwrap(),
            b"\x1b[<65;1;1M\x1b[<65;1;1M"
        );
        let legacy = Modes {
            mouse: true,
            ..Modes::default()
        };
        assert_eq!(
            encode_wheel(1, 0, 0, legacy).unwrap(),
            [0x1b, b'[', b'M', 96, 33, 33]
        );
        let pager = Modes {
            alt_screen: true,
            alternate_scroll: true,
            ..Modes::default()
        };
        assert_eq!(encode_wheel(-1, 0, 0, pager).unwrap(), b"\x1b[B");
    }
}
