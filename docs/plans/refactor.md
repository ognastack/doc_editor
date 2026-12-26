# Plan: making features cheaper to add

The layers hold up well. Each new feature puts its rules in `doc_markdown`, its I/O in
`doc_storage` and `doc_kernel`, and its UI in `doc_ui`. What has grown is the cost of wiring a
feature into the app. Every shared file is touched again each time, and nothing reminds you of
a place you missed.

The drawing feature is a fair sample. It changed 25 files. Most of that was new code, but it
also needed edits in these places:

| Where | What a new window or insert tool adds there |
|---|---|
| `windows.rs` | an enum variant, plus arms in `title`, `note`, `scope`, `default_size`, `react` and `with_note` |
| `views/window.rs` | an arm in the view dispatch |
| `state/windows.rs` | an arm in `window_command` |
| `state/mod.rs` | a field for its per-window state, its initial value, and a sync call in `poll` |
| `shortcuts.rs` | its keys |
| `state/formatting.rs` | an entry in `FORMAT_COMMANDS`, plus an `if` in `run_format_command` |
| `state/slash.rs` | a slash item |
| `views/format_toolbar.rs` | a button |
| `icons.rs` | its icons |
| `doc_kernel/commands.rs` | its id and palette entry |
| `README.md`, `doc_app/scenes.rs` | a tour row and a scene |

Three things show the cost:

- **A bug that repeated across window kinds.** The review found that "the file was deleted or
  changed outside the app" was handled only for file viewers. Drawings needed their own copy of
  that handling, and diagram and editor windows each have another.
- **Near-identical code.** Diagram drafts and drawing pads both keep a map from window key to
  state, create an entry for each new window, follow renames, and drop entries of closed
  windows.
- **Merge conflicts in every parallel PR.** PRs #34–#39 all conflicted in the README tour,
  `scenes.rs`, `icons.rs` and the lists above.

`AppState` has 93 public fields. It is one struct, and 26 state modules all add methods to it.

## Ground rules

- **No behaviour changes.** Every step is a refactor, and the app must look and act the same.
- **Sessions stay compatible.** `WindowContent` is serialized into each vault's session, so its
  variants and fields keep their serde form. A test loads a session file saved by today's
  `main`.
- **One phase per PR, merged before the next starts.** The refactor must not conflict with
  itself. It's best done while no feature PRs are open.
- **Layers stay as they are:** storage → markdown → kernel → plugin_host → ui → app.
- **Checks for each PR:**
  - the full CI set: fmt, workspace tests, `doc_app` bins and the wasm plugin;
  - every scene snapped before and after, then compared pixel by pixel with a small script in
    the scratchpad (scenes with timestamps are compared by eye);
  - an adversarial review after phases 1 and 2.

## Phase 1: window kinds (the main one)

**Goal:** a new kind of window is one module plus one line that registers it. Lifecycle rules
are written once, for every kind.

- **Keep the enum, move the behaviour.** `WindowContent` stays the window's saved identity. Each
  kind gets a static table of operations, and the enum gets one `match` that returns it:

  ```rust
  /// What a kind of window does. One static per kind, in that kind's module.
  pub(crate) struct WindowKind {
      pub scope: WindowScope,
      pub default_size: (f32, f32),
      pub view: fn(&AppState, &mut Cx, &str, &WindowContent, &EditorTheme) -> El,
      /// Commands run while it's focused. `false` passes the command on.
      pub command: fn(&mut AppState, &str, &str) -> bool,
      /// Keys it takes before the global shortcuts (Undo in a drawing).
      pub key: Option<fn(&mut AppState, &str, &KeyEvent, &mut Tx) -> bool>,
      /// Bring its per-window state up to date with the open windows (in `poll`).
      pub sync: Option<fn(&mut AppState) -> bool>,
      /// Vault files changed on disk (the watcher's report, the app's own writes).
      pub files_changed: Option<fn(&mut AppState, &[PathBuf])>,
  }

  impl WindowContent {
      pub(crate) fn kind(&self) -> &'static WindowKind { match self { … } }
  }
  ```

  Each field is a function pointer, not a trait object stored in `AppState`, so a kind's
  functions can take `&mut AppState` without borrow problems. `title`, `note` and `with_note`
  stay on the enum, because they read the variant's fields.
- **Dispatch through the table.** The view dispatch, `window_command`, the window shortcuts and
  `poll` call the kind's functions instead of matching on the variant. `poll` runs every kind's
  `sync`, and `apply_disk_outcome` calls every kind's `files_changed`.
- **One rule for files that go away.** Any window whose `note()` names a vault file closes when
  that file leaves the vault outside the app, and it says so in the status bar. This replaces
  the copies in `poll_files` (file viewers), `sync_drawing_windows` and editor windows. Renames
  made in the app keep following through `with_note`, as they do today.
- **A shared map for per-window state.** `WindowStates<T>` holds state by window key. It creates
  state for new windows (restored ones included), follows renames, and drops the state of
  closed windows. The diagram drafts, drawing pads, editor windows, file views and viewer
  documents all move onto it, with their own code only for what differs.
- **A test that covers every kind.** It opens each kind through the registry, renames its file,
  deletes its file outside the app, and switches vaults, then checks that each one followed
  the rename, closed when its file went, and closed on the vault switch. A new kind gets this
  test by registering.

Moves: `Diagram`, `Drawing`, `FileViewer`, `NoteViewer`, `VaultGraph`, `QuickCapture` and
`Probe`. `PluginSlot` moves too, but its plugin bookkeeping (held and failed windows) stays its
own.

## Phase 2: `AppState` grouped by feature

**Goal:** a feature's state lives in one struct, `s.find.query` rather than `s.find_query`, and
the borrow checker can see that separate groups don't overlap.

The groups, taken from the current fields:

- `find`: the 8 find and replace fields.
- `vault_search`: 7 fields.
- `palette`: 3 fields.
- `tree`: the file tree, its rev, filter, menus and the new-item dialog.
- `files`: the main file, file views, `files_seen_rev`, the view version, watched files and
  PDF text.
- `windows`: the registry, the save timer, held and failed plugin windows, pending main
  commands, `editing_window`, and the phase 1 `WindowStates` maps.
- `dialogs`: new vault, clip, delete and vault-change confirmations, and the source picker.
- `capture`, `slash`, `layout` (sidebar, split, inspector and backlinks sizes), and `preview`
  (images, retained images, math, callout folds).

It's done one group per commit, mechanically, with no logic edits. It ends with about 15
top-level fields instead of 93. Because the diff is large, it should land when no other branch
is open.

## Phase 3: one description per insert tool

**Goal:** a tool like Drawing or Diagram is described once, and the toolbar, slash menu and
format dispatch are all built from that description.

```rust
pub(crate) struct InsertTool {
    pub command: &'static str,           // the kernel's id (its palette entry stays in the kernel)
    pub icon: &'static Icon,
    pub toolbar: Option<ToolbarGroup>,    // where its button goes, if it has one
    pub slash: Option<SlashMeta>,         // name, hint, aliases
    pub run: fn(&mut AppState),
}
pub(crate) static INSERT_TOOLS: &[InsertTool] = &[ … ];
```

- `FORMAT_COMMANDS`, the `if` chain in `run_format_command`, the slash menu's list and the
  toolbar's insert group all read `INSERT_TOOLS`.
- The headings, bold and list buttons keep their own rows. Only the insert tools (link, image,
  table, divider, diagram, drawing, property table, chart) move.
- A test checks that every kernel command in the Edit and Insert groups has a handler, so a
  command can't be added without one.
- The layers don't change: command ids and palette entries stay in `doc_kernel`, while icons
  and handlers stay in `doc_ui`.

## Phase 4: scenes split by feature

`doc_app/src/scenes.rs` has grown to 1,277 lines, and every feature PR edits it, so parallel
PRs conflict there.

- It becomes `doc_app/src/scenes/`: a `mod.rs` with the shared helpers (loading the demo vault,
  copying it to a temp folder, the split and dark setups) and one module per feature: editor,
  windows, graph, files, diagrams, drawing, terminal, agent, tables and charts, callouts, and
  so on.
- Each module exports its own `SCENES` list. The top-level list joins them, so a new feature
  adds a module and one line.
- Scene names stay the same, so the `--scene` commands and the README screenshots don't change.
  A test checks that the names are unique, and that every screenshot in `docs/screenshots/`
  has a scene that makes it.

## Order and size

| PR | Phases | Size | Risk |
|---|---|---|---|
| 1 | Phase 1: window kinds | large (≈1,500 lines moved, ≈300 new) | medium: lifecycle edge cases, so it gets an adversarial review |
| 2 | Phase 2: `AppState` groups | large but mechanical | low, though it touches every module |
| 3 | Phase 3: one registration per insert tool | medium | low |
| 4 | Phase 4: scenes split by feature | medium, mechanical | low |

Each PR is merged before the next one starts. After PR 1, a new window is a variant, one
module and one line in `kind()`, instead of edits in about 8 files. After PRs 3 and 4, a new
insert tool or scene is one entry in a list, instead of edits spread over several shared
files.

## Later, not in this plan

- **One way to write files that aren't notes.** Smart paste's `create_file_bytes` and drawings'
  `write_file_bytes` would become one method with a `WriteMode`, so pasted pictures get the
  symlink guard too.
- **A generated README tour.** Each feature would get its own file under `docs/tour/`, and a
  test would keep the README in step, which ends README conflicts.
- **`icons.rs` split by area.**

- Changing how plugins draw windows, or the plugin API.
- Moving features out of `doc_ui` into crates of their own. This is possible after phase 1,
  but it isn't needed yet.
- Feature work found along the way, such as storing drawing undo steps as diffs. Those are
  noted, not done.
