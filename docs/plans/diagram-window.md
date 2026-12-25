# Diagram window: a live Mermaid editor

Status: **building** (2026-12-25). Issue #29, option A.

## What

A window for writing a Mermaid diagram, with its source on the left and the live diagram on
the right. The diagram lives in the note as an ordinary ` ```mermaid ` block, so it renders in
the preview, in other windows and anywhere else Markdown goes, and agents and the `doc` command
can read and write it.

- **Open it:** the **Diagram** button on the formatting toolbar, or **Diagram: Edit or Insert**
  in the command palette.
  - With the cursor in a Mermaid block, it opens that diagram.
  - Elsewhere, it inserts a new flowchart block below the cursor's line and opens it.
- **Templates:** a row of starting points replaces the source in one undoable step. They are
  Flowchart, Sequence, Mind map, Timeline, State, Class, ER, Gantt, Pie, Journey, Bar Chart,
  Line Chart, Quadrant and Sankey.
- **Add items:** one-click Mermaid lines for the diagram's type (boxes, decisions, arrows to a
  next step, groups; participants and messages; classes, states, entities, tasks…), inserted
  below the cursor's line with fresh ids and their text selected. No dragging: Mermaid lays
  the diagram out.
- **Live render:** the diagram redraws as you type. When nothing can be drawn, the window says
  why: Mermaid's reason, with the line when there is one.
- **Back into the note:** the source is written into the block a moment after you stop typing,
  on **Save** (`Cmd/Ctrl+S`), and when the window closes.
  - Each write is one undo step in the note's tab, and is autosaved like typing.
  - The note's preview and any note window update with it.
- **Changes elsewhere:** if the block changes in the note while the window has no unwritten
  edits, the window follows it. If both changed, the window stops writing and asks: **Use the
  note's version** or **Keep mine**. Nothing is overwritten silently.
- **Finding its block:** each change to the note is compared with the text the window last
  saw. A block before or after the change stays or moves with it. A block the change touched is
  the same block only if its opening fence is untouched and the note has as many blocks as
  before. Otherwise it is gone: the window says so and offers to insert it again, and an undo
  that brings the block back is found by its source.
- **Nothing typed is lost:** edits that can't go back into their block when the window closes
  (a conflict, or the block is gone) are added to the end of the note as a new block.
- **Follows the note:** the window follows renames, closes when the note goes to the Trash, and
  reopens with the vault like other windows.

## Why this approach

- **Mermaid already renders natively** (`rune_kit::mermaid`: 17 diagram types), and
  `try_render` returns the reason a source can't be drawn. So the live preview is the same
  renderer as the note's preview: what you see is what the note shows.
- **Plain text in the note:** it diffs, survives sync, and agents can edit it. A canvas format
  (options B and C in #29) would have needed a new file type.
- **The write path is the editor API's:** `replace_buffer_content` plus `sync_buffer_view`.
  That path is already undoable in tabs, autosaved and kept in step with note windows.

## Layering

| Layer | Change |
|---|---|
| `doc_markdown::diagram` (pure) | `mermaid_blocks`, `mermaid_block_at`, `replace_mermaid_body`, `insert_mermaid_block` (on its own lines, like the toolbar's blocks), and the templates. Unit-tested. |
| `doc_kernel` | The `core.edit.diagram` command and its palette entry. |
| `doc_ui` | `WindowContent::Diagram { note, index }`; `state/diagrams.rs` (drafts, finding the block, debounced writes, conflicts, flush on close); `views/diagram_window.rs`; the toolbar button. Note windows keep their buffers open, and the buffer of a diagram window's note is kept open too. |
| `doc_app` | A `diagram-window` headless scene. |

## Not in this version

- An **Edit** button on diagrams in the preview. It needs a hook in `rune_kit::Markdown`.
- **Exporting** a diagram as SVG or PNG.
- A drag-and-drop canvas (option B).
