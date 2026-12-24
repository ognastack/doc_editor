# Plan: Terminal panel

Status: **built** (first version). Planned on 2026-12-21; scope narrowed on 2026-12-24 to a
plain terminal (no agent buttons, agent panel unchanged).

Decided while building:

- Whether the panel was open is **not** saved: opening a vault never starts a shell. Only the
  panel's height is saved in the vault session.
- Quitting the app does not ask (the agent panel doesn't either); leaving the vault does.
- doc_terminal runs its own copy of alacritty's PTY reader loop (`event_loop.rs`): output reaches
  the terminal through a guard that cleans and caps window titles (alacritty keeps a stack of up
  to 4096 titles, so an uncapped title in a `cat`ed file could take gigabytes); the exit code is
  reported only after the program's last output is on screen; and closing a tab hangs up the
  program's process group, killing it after 1.5 s if it ignores the hangup.
- Programs can't touch the clipboard (OSC 52 is ignored); a bracketed paste drops ESC and C1
  controls so it can't end the bracket early.
- The terminal needs a vault: with none open the command says so instead of starting a shell.
- `TerminalSession::replay` shows recorded output with no process, for tests and the
  snapshot scenes (`terminal`, `terminal-light`).

## Why

The agent panel talks to agents over ACP (`doc_agent`). Many agents need a sign-in that
only works in a terminal: browser OAuth, device codes, first-run setup. Today the panel can
only say "run `claude …` in a terminal, then press Start", because the app has no terminal,
and it tells agents it can't run terminals (`ClientCapabilities::terminal(false)`).

An embedded terminal lets any agent CLI (Claude Code, Gemini CLI, Codex, …) run in the
vault folder and sign in the way it expects: the user types the command, as in any
terminal.

## Decisions

- **Keep both.** The ACP agent panel stays exactly as it is, for per-change review and
  undo. The terminal is for running any CLI and for signing in.
- **A plain terminal.** No buttons to start agents and no Sign in button: the user types
  `claude`, `gemini` or any other command themselves. The panel has tabs, a "+" for a new
  shell, and close.
- **Placement:** a bottom panel under the editor, toggled with `` Cmd/Ctrl+` ``, like VS
  Code. It could pop out into its own window later through the window system.
- **First version:** the terminal panel. *Send to terminal* comes next.

## What exists already

- **rune** draws a terminal screen: `rune::grid(cols, cell_w, cell_h, rows)` with
  `GridRow` (text, colour spans, background `fill` runs, pinned wide cells for CJK and
  emoji), `El::grid_caret` and `El::grid_caret_color` for the cursor, and screen-reader
  support. Only changed rows are re-shaped.
- **rune input** for an app-drawn editor:
  - `El::focusable` and `El::on_key` for keys (`Key::Text`, named keys, `Mods`);
  - `El::ime_cursor` with `ime_purpose(ImePurpose::Terminal)`, which delivers composed
    text to `App::on_ime` (set where `doc_app` builds `App::new(spec)`);
  - `ime_option_as_alt` for Option-as-Meta on macOS;
  - `El::on_paste`, `El::on_wheel`, `El::on_drag` for selection, and `El::on_layout`
    for the size.
- **rune has no PTY and no terminal emulator.** It ships no example terminal app either.
- **The file watcher** already reloads open notes changed outside the app. Unsaved edits
  get the "changed on disk" conflict, so notes a CLI edits show up in the editor.
- **`doc_agent`** has `login_shell_path()` (the user's real `PATH`), `find_program()` and
  the agent presets.

## Library choice

**`alacritty_terminal` 0.26** (Apache-2.0, Alacritty's engine) is the only new
dependency. It covers:

- the PTY, on Unix and Windows (ConPTY), through `tty::new`;
- an `EventLoop` thread that reads and writes the PTY;
- full VT emulation (`Term`), with scrollback, selection, alternate screen, mouse modes
  and bracketed paste;
- events: `Wakeup`, `Title`, `ChildExit`, `PtyWrite`, `ClipboardStore`.

Also considered:

- `portable-pty`, which isn't needed because alacritty has its own tty;
- `vt100`, which is simpler but weaker on full-screen apps.

**Prototype (scratch, not in the repo):**

- bash ran in a PTY in a chosen folder;
- the emulator returned the screen text, ANSI colours (`Named(Red)`), the cursor position
  and the exit status;
- Claude Code's first-run screen (logo, theme picker, keyboard hints) rendered correctly
  in a 100×30 terminal.

## Architecture (respects the layers)

```
doc_storage ─ doc_markdown ─ doc_kernel ─ doc_plugin_host ─ doc_ui ─ doc_app
                                          doc_agent ──────┘
                                          doc_terminal ───┘   (new; process host like doc_agent)
```

`doc_terminal` depends on no other workspace crate and not on rune. The kernel knows
nothing about terminals.

### `doc_terminal` (new crate)

- `TerminalSession::spawn(SpawnSpec { program: Option<(String, Vec<String>)>, cwd, path_env, cols, rows, wake })`:
  - `None` starts the user's login shell;
  - the environment gets `TERM=xterm-256color`, `COLORTERM=truecolor`, and the login
    `PATH`;
  - `wake` is called from the reader thread when the screen changes, and on exit.
- `write(&[u8])`, `paste(&str)` (bracketed when the app asked for it), `resize(cols, rows)`,
  `scroll(lines)`, `select(...)`, `selection_text()`, and `kill()` (also on Drop).
- `snapshot() -> Screen`:
  - `Screen { rows: Vec<Row>, cursor: Option<(col, row)>, title, exited: Option<i32>, modes }`;
  - each `Row` holds cells with `char`, width, fg/bg (named, 256-colour or RGB), and flags
    (bold, italic, underline, inverse, dim, strike);
  - `modes` covers app-cursor, bracketed paste, mouse reporting and alternate screen;
  - a generation counter, so unchanged rows can be reused.
- `encode_key(key, mods, modes) -> Vec<u8>`: a pure, tested function giving xterm
  sequences for arrows, Home/End, PgUp/PgDn, F-keys, Ctrl-letters, Alt-as-Escape,
  Backspace, Tab/Shift-Tab and Enter.
- `encode_wheel(...)`: mouse-mode sequences, used when the program asked for mouse reports.

### `doc_ui`

- **State:**
  - `terminals: Vec<TerminalTab>` (session, title, cached rows) and `active_terminal`;
  - `terminal_open` and the panel height ratio, saved in the vault session;
  - the theme's 16-colour palette for light and dark, plus 256/RGB.
- **View:** a bottom `SplitPane` under the center document area.
  - A tab strip: titles, a close button, and a "+" for a new shell.
  - The `grid` itself, with the caret plus `ime_cursor` while focused.
  - On focus:
    - keys go through `encode_key`, and `Cmd/Ctrl+C` copies when there's a selection;
    - paste uses `on_paste`;
    - the wheel scrolls back, or goes to the program in mouse mode;
    - dragging selects;
    - `on_layout` turns the size into cols and rows and calls `resize`.
  - When the process exits, it shows "Process exited (code N): Enter to restart".
- **Commands:** Toggle Terminal (`` Cmd/Ctrl+` ``), New Terminal, Close Terminal, and the
  View menu entries.
- **Vault switch and quit:** if terminals are running, ask before stopping them, as the
  agent panel does. Terminals belong to the vault they were opened in.

## Later (not in the first version)

- **Send to terminal:** insert the current note's path (`@Notes/Acme.md`) or the selected
  text into the active terminal.
- **Pop-out:** a terminal in its own window through the window system
  (`WindowContent::Terminal`).
- **ACP terminal capability:** let ACP agents run commands in our terminal
  (`terminal: true`).

## Tests and checks

- **`doc_terminal`:**
  - `encode_key` tables;
  - spawning `sh -c 'printf …'` and reading the snapshot (text, colours, cursor, exit
    code);
  - resizing;
  - bracketed paste;
  - killing a process on Drop.
- **`doc_ui`:**
  - headless `Runtime` tests: the panel toggles and fits under the editor, rows render, and
    keys reach the session (using a fake session);
  - vault-switch confirmation.
- **Snapshot scenes:** terminal panel, dark and light.
- **CI checks:** `cargo fmt --check`, `cargo test --workspace`,
  `cargo check -p doc_app --bins`, and the wasm plugin build.
- **Manual check on each OS:** typing, the IME, Option-as-Meta (macOS), ConPTY (Windows),
  and Claude Code's sign-in flow, typed in the terminal.

## Risks

- **Windows ConPTY** needs Windows 10 1809 or later, and behaves a little differently.
  Test early.
- **Key encoding edge cases** (Alt, dead keys, IME). Lean on rune's `ime_cursor` and
  `Tx::key_base`.
- **Fonts:** the grid needs a monospace font with box-drawing and wide-glyph fallback. Use
  the editor's mono font.
- **Security:** the terminal runs the user's own shell with their permissions, like any
  terminal. It only starts when the user asks; nothing runs automatically on vault open.
