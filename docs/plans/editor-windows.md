# Editor windows

A note can be edited in a window of its own: beside the main window, or on another monitor.

## What you get

- **A note window is an editor.** The note viewer window becomes a full editor for one note:
  - **Editor / Split / Preview**;
  - Find and Replace;
  - the formatting shortcuts, smart lists and indenting;
  - autosave, and the conflict banner when the note changes on disk while edited.
- **Shared, live text.** A note open both as a tab and in a window is one note. Typing in either shows in the other at once, and it is saved once. Each place keeps its own cursor, selection, scroll and find bar.
- **Opening one:**
  - **Dragging a tab off the tab strip** moves the note into a window, and the tab closes.
  - **Open in New Window** (tree menu, command, `Cmd/Ctrl`+click a wikilink) keeps the tab, if there is one.
  - **Open in Main Window**, in the window's header, puts the note back in a tab and closes the window.
- **Closing a window** saves its note. If the note has no tab, it is closed too.
- Windows still follow renames, close when their note goes to the Trash, and reopen with their vault.
- **Window mode:**
  - Windows saved by earlier versions reopen as they were, in Preview.
  - New windows open in Split, or in Editor when narrower than 900 px.

## Undo

Each place has its own undo history. A change made in the other place is recorded there as a step of its own, so `Cmd/Ctrl+Z` undoes the last change you can see, wherever it was typed. Editors that share one document across views (VS Code, Zed) behave the same.

## Design, by layer

### `doc_kernel`: buffers that aren't tabs

`DocumentBuffer` gets `in_tab: bool`. `BufferSet` keeps this invariant: **tab buffers come first** (`buffers[..tab_count()]`), and window-only buffers come after them.

| Kind | What changes |
|---|---|
| Unchanged | Everything that must see every open note: autosave, conflict detection, agent writes (`agent_fs` refuses to overwrite a dirty buffer), disk sync, the index, rename following |
| Tab-only | Tab-space helpers (`tab_count`, `tabs()`), and the tab-space code: `push_and_activate`, `select_by_id`, `close_index`, `reorder`, next/previous tab, the session's tab list. `active_index` only ever names a tab |
| New | `detach(idx)`: a tab becomes window-only, and the next tab is activated as when it closes. `attach(idx)`: a window-only buffer becomes the last tab and is activated. `drop_detached(idx)` |

The kernel still knows nothing of windows: a buffer is in the tab strip or it isn't.

### `doc_ui` state: one note, several editors

- **Views by place.**
  - `tab_views` (by note id) stays for tabs.
  - A new `window_editors: HashMap<window key, NoteEditorView>` holds each window's own `TabViewState` (text edit, layout handle, preview scroll), its mode, and its find bar.
- **One write path.**
  - `set_note_text(id, text, origin)` updates the buffer and the index, and prepares the preview.
  - It then brings every *other* view of that note up to date with `amend_text`, which keeps their cursors and records an undo step.
  - The ~10 places that today write a tab's text directly (agent writes, plugin edits, checkbox toggles, disk reloads, find/replace, tables, templates) go through it, so a window can never show stale text.
- **Which editor commands act on.**
  - `focused_editor: EditorPlace` (`Main` or `Window(key)`) is set when a place's editor takes input or focus.
  - Commands that today use `active_edit_mut()` (formatting, smart Enter, indent, find, insert table or template, cite source) use `focused_edit_mut()`.
  - In a window, its shortcut handler sets the place first, so `Cmd+B` in a window never edits the main tab.
- **Lifecycle.**
  - Opening an editor window for a note with no buffer opens one, window-only.
  - Closing the window saves the note, and drops the buffer if it has no tab.
  - Closing a tab whose note is open in a window *detaches* it instead of dropping it.
  - On a vault switch or quit, everything is saved first, as now.

### `doc_ui` views

- **The window's editor.**
  - `editor_pane_view` is split into a part that draws any place's editor (`note_editor(place)`) and the main window's wrapper.
  - The window lays out a header: title, unsaved dot, Editor/Split/Preview, Find, Open in Main Window.
  - Below the header it shows the editor, the preview, or both, with the existing scroll sync per place.
- **Tab strip.** It draws `tabs()` only.
- **Tear-out.** `tear_out_tab` detaches and opens the window.

### `WindowContent`

- It keeps `NoteViewer { note }`, so saved sessions keep working.
- It gains `#[serde(default)] mode`. The default is Preview, which is what old sessions showed.

## Phases

1. **Kernel:** window-only buffers, the tab-first invariant, `detach`/`attach`, tests.
2. **State:**
   - places and the shared write path;
   - focused-editor routing;
   - open, close, tear-out and attach;
   - tests: live sync both ways, cursor kept, undo, autosave once, agent refusal while the window is dirty, rename/Trash, vault switch, session restore.
3. **Views:**
   - the window editor, header and mode;
   - the find bar per place;
   - an `editor-window` scene, a README update, and a check with screenshots.
4. **Adversarial review**, fixes, CI, PR.

## Risks

- **Two editors on one buffer drifting apart.** Mitigated by one write path and a debug assertion that every view of a note has its buffer's text after each update.
- **Large notes typed in two places.** `amend_text` diffs the whole text: O(n) per keystroke in the *other* view only, and only while both are open.
- **Keyboard focus between windows.** rune routes keys to the focused window. The window handler sets `focused_editor` before it runs a command.

## As built

Changes from the plan above, made while building it:

- **The buffer is the one copy, and every place pulls from it.**
  - Typing in a place writes to the buffer (`note_text_edited`), then passes the change to the other places at once with `amend_text`.
  - App changes (a checkbox ticked in a preview) use `set_note_text`, which updates every place.
  - The other write paths (agent writes, plugin edits, disk reloads) still update the buffer and the tab as before. `sync_window_editors` runs on every poll of the main window and the extra windows, and brings any window whose text differs back in step. So no write path has to know about windows, and none can leave one stale for more than a frame.
- **Routing:** `editing_window`, set by `in_window_editor` while a window's key handler or command runs. `active_edit_mut`, `on_active_buffer_changed` and `on_active_selection_changed` follow it, so formatting, smart Enter and indenting needed no change.
- **Commands in a window:** `note_window_command` handles formatting, Save and Editor/Split/Preview for the window's note.
- **Lifecycle:**
  - Closing a window doesn't drop its buffer directly: the next sync saves and closes buffers that no window and no tab holds.
  - A note that can't be saved (or is in conflict) becomes a tab instead, so its edits stay where they can be seen. The active tab doesn't change.
- **Mode:**
  - The mode isn't saved with the window, so "open this note in a window" still finds the window that shows it.
  - Every editor window opens in Split, restored ones included.
  - The default window size is 1100×780.
- **Not in this change:**
  - **Find in editor windows:** Find and its state belong to the main window's tab. In a window, `Cmd/Ctrl+F` does nothing rather than send the keyboard to the main window.
  - **Scroll sync between a window's editor and its preview.**
