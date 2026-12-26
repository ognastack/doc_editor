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

**Goal:** wiring a new kind of window can't be left half done, and the lifecycle rules are
written once.

**As built** (`crates/doc_ui/src/window_kinds.rs`):

- **`windows.rs` keeps the pure facts.** `WindowContent` stays the window's saved identity.
  Its title, scope, size, the note it follows and its reactions to renames stay in
  `windows.rs`. That module has no `AppState` and has its own tests, and its `match`es are
  exhaustive, so a new variant can't miss one.
- **A table per kind for what a window does.** Each kind gets one static `WindowKind`, and
  `kind_of()` maps every variant to its table with one exhaustive `match`:

  ```rust
  pub struct WindowKind {
      pub name: &'static str,
      pub view: fn(&AppState, &mut Cx<AppState>, &str, &WindowContent, &EditorTheme) -> El,
      pub command: Option<fn(&mut AppState, &str, &str) -> bool>,
      pub key: Option<fn(&mut AppState, &str, &KeyEvent) -> bool>,
      pub sync: Option<fn(&mut AppState) -> bool>,          // every poll, in KINDS order
      pub poll: Option<fn(&mut AppState, &mut Tx) -> bool>, // the window's own poll
      pub files_changed: Option<fn(&mut AppState, &DiskChanges)>,
      pub file_left: FileLeft, // Stays, Closes or ClosesAndSays
  }
  ```

  The fields are function pointers rather than trait objects stored in `AppState`, so a kind's
  functions can take `&mut AppState` without borrow problems. The module sits beside `state/`
  and `views/` and refers to both, so state code still never calls view code.
- **Everything goes through the tables:**
  - the window view;
  - window commands (the `_ => false` arm is gone);
  - window keys (a drawing's Undo and Redo);
  - the window poll (the vault graph);
  - `poll`, which now makes one `sync_window_kinds()` call instead of a list kept by hand;
  - disk changes, via `window_files_changed()`.
- **Sync order is explicit.** `KINDS` sets the order the syncs run in: diagram drafts reach
  their note before editor windows can close its buffer.
- **One rule for files that aren't notes and leave the vault.** Each kind's `file_left`
  says what its windows do: file viewers close silently, as before, and drawings close and
  the status bar says so, as before. Each window is checked when the vault's file list changes
  after it opened (as drawing pads were), and it closes when its file is in neither the list
  nor the store (`file_info`, so hidden folders and paths outside the vault count as gone).
  This replaces the two copies in `poll_files` and `sync_drawing_windows`. Notes keep the
  watcher's removal events, which already apply to every kind through `react`. Asking the
  store means a list that is behind never closes a window by mistake.
- **`WindowStates<T>`.** Drawing pads, diagram drafts and editor windows now share the per-window
  state map and its "take out the state of closed windows" step.
- **Tests:**
  - every kind is in `KINDS` exactly once;
  - every kind's saved session form is pinned;
  - one test takes every file-following kind through an app rename, a deletion outside the
    app, a file list that's behind, and a vault switch.

**What a new kind of window needs now:**

1. a variant, whose exhaustive arms in `windows.rs` the compiler asks for;
2. a `WindowKind` table;
3. an arm in `kind_of`, which the compiler also asks for;
4. a line in `KINDS`, which the test checks.

Before, it took hand edits in about eight places that nothing checked.

## Phase 2: `AppState` grouped by feature (as built)

**Goal:** a feature's state lives in one struct, `s.find.query` rather than `s.find_query`, and
the borrow checker can see that separate groups don't overlap.

Done one group per commit, mechanically: each group struct sits in its feature's module with a
`Default` that holds the old initial values, and every use was renamed. No logic changed. The
groups:

| Group | Module | Holds |
| --- | --- | --- |
| `find` | `find` | find and replace (8 fields) |
| `vault_search` | `vault_ops` | the background full-text search (7) |
| `palette` | `commands` | the palette's mode, query and selection (3) |
| `tree` | `vault_ops` | the file tree, its rev, filter, menus and New Note or Folder prompt (6) |
| `files` | `files` | the main file, file views, watched files and PDF text (6) |
| `windows` | `windows` | the registry, save timer, held and failed windows, pending main command, the editing window, and each kind's `WindowStates` (10) |
| `capture` | `capture` | the quick-capture draft and error (2) |
| `slash` | `slash` | the slash menu and the `/query` it replaces (2) |
| `dialogs` | `dialogs` | new vault, clip, delete and vault-change confirmations, the source picker (6) |
| `layout` | `layout` | sidebar, split, backlinks and inspector (7) |
| `preview` | `preview` | math, images, retained images, callout folds (4) |

`AppState` went from 86 fields to 36. What's left is mostly one field per feature already
(`kernel`, `agent`, `terminal`, `tags_panel`, `graph_panel`...) plus a few app-wide ones
(`status_message`, `persist_enabled`, `clock_override`). Grouping those further would mean
changing types like `AgentPanel`, which is more than a mechanical move, so it's left for when
those features change.

## Phase 3: one description per insert tool (as built)

**Goal:** a tool like Drawing or Diagram is described once, and the toolbar, slash menu and
format dispatch are all built from that description.

`crates/doc_ui/src/insert_tools.rs` holds `INSERT_TOOLS`, one `InsertTool` per tool:

```rust
pub struct InsertTool {
    pub command: &'static str,          // the kernel's id (its palette entry stays in the kernel)
    pub run: fn(&mut AppState),
    pub edits_in_place: bool,           // false: opens its own window, so it runs in Preview too
    pub toolbar: Option<ToolbarButton>, // icon, label, help
    pub slash: Option<SlashEntry>,      // name, hint, aliases
}
```

- The ten tools: link, image, table, divider, callout, footnote, diagram, drawing, property
  table and chart.
- `run_format_command` runs a tool from the table. Tools that open a window run in Preview
  too, as Diagram and Drawing did before. `FORMAT_COMMANDS` keeps only the line and inline
  styles and the table row's commands.
- The toolbar's insert group is built from the table: the in-place tools, a gap, then the
  tools that open a window.
- The slash menu is its line styles followed by every tool with a slash entry.
- One visible change: in the full slash menu, Image now comes before Table, in toolbar order.
  Filtering works as before.
- Tests: the kernel's "Insert …" commands and the tools are the same set, so one can't be
  added without the other, and no tool is also in `FORMAT_COMMANDS`.
- The layers don't change: command ids and palette entries stay in `doc_kernel`, while icons
  and handlers stay in `doc_ui`.

## Phase 4: scenes split by feature (as built)

`doc_app/src/scenes.rs` had grown to 1,352 lines, and every feature PR edited it, so parallel
PRs conflicted there.

- It's now `doc_app/src/scenes/`. `mod.rs` keeps the shared helpers: loading the demo vault
  read-only, copying a folder, and the vault scenes' setup. There is one module per feature:
  editor, navigation, graph, files, plugins, vaults, windows, diagrams, drawing, templates,
  tables, research (clipping and sources), terminal and agent.
- Each module has its own `SCENES`, and `GROUPS` in `mod.rs` joins them, so a new feature adds
  a module and one line. `scenes::all()` is the list the app's `--scene` reads.
- Each scene moved whole and unchanged. Scene names stay the same, so the `--scene` commands
  and the README screenshots don't change. Only the order of the list changed, which is now
  grouped by feature.
- Tests: scene names are unique, no group is empty, and every screenshot in
  `docs/screenshots/` has a scene that makes it. Two are saved under shorter names
  (`diagram-chart`, `diagram-quadrant`), and the test maps them.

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
