//! The terminal panel.

use super::*;

/// A shell session as the terminal panel shows it, replayed (no process runs).
fn terminal_scene(s: &mut AppState, theme: ThemeMode) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = theme.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    let p = "\x1b[32mdemo_vault\x1b[0m \x1b[2m$\x1b[0m ";
    let output = format!(
        "{p}ls\r\n\
         Architecture.md  \x1b[1;34mDesign\x1b[0m  \x1b[1;34mResearch\x1b[0m  \x1b[1;34mScripts\x1b[0m  Tasks.md  Welcome.md\r\n\
         {p}python3 Scripts/word_count.py .\r\n\
         \x20  \x1b[33m220\x1b[0m  Welcome.md\r\n\
         \x20  \x1b[33m137\x1b[0m  Architecture.md\r\n\
         \x20   \x1b[33m88\x1b[0m  Tasks.md\r\n\
         \x20   \x1b[33m66\x1b[0m  Design/Renderer.md\r\n\
         {p}"
    );
    s.terminal.push(doc_terminal::TerminalSession::replay(
        output.as_bytes(),
        100,
        // What fits the panel at the screenshot sizes on the first frame; later frames fit
        // the terminal to the panel.
        11,
        None,
    ));
    s.terminal.open = true;
    s.terminal.focused = true;
}

pub fn scene_terminal(s: &mut AppState) {
    terminal_scene(s, ThemeMode::Dark);
}

pub fn scene_terminal_light(s: &mut AppState) {
    terminal_scene(s, ThemeMode::Light);
}

pub(super) const SCENES: &[Scene] = &[
    ("terminal", scene_terminal),
    ("terminal-light", scene_terminal_light),
];
