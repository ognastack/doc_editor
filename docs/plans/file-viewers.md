# Plan: viewing other file types

A research vault holds more than notes: screenshots, PDFs of papers and reports, CSV exports,
JSON and code snippets, logs. Today the file tree shows only Markdown, so those files are
invisible inside the app. This adds read-only viewers for the common kinds and a sensible
fallback for everything else.

## What you get

- The file tree lists every file in the vault, not just notes. Folders and notes behave as
  before. Notes stay the only thing that is edited.
- Clicking a non-note file shows it in the main area, in place of the editor, with a header:
  its name, what kind of file it is, size, when it changed, and buttons to **Open in Window**,
  **Open in Default App**, **Show in Folder**, **Copy Link** (a Markdown link to paste into a
  note) and close. Opening a note (tree, tab, link, switcher) goes back to the editor.
- "Open in New Window" in the tree's menu shows the file in its own window, like note viewers.
  The window follows renames, closes when the file goes to the Trash, and is saved with the
  session.

## Viewers

| Kind | Extensions | Shown as |
|---|---|---|
| Image | png, jpg/jpeg, gif, webp, bmp, ico, svg | The image, fitted to the area, with Fit / Actual size. |
| Text and code | txt, log, json, yaml/yml, toml, xml, html, css, js/ts, py, rs, go, java, c/cpp/h, sh, sql, ini, csv when asked… | Syntax-highlighted, read-only, with line numbers' worth of context: the first 1 MB / 20,000 lines, saying when cut. |
| Table | csv, tsv | A table with the header row; quoted fields, `;` and tab separators; the first 2,000 rows and 64 columns, saying when cut. A "Raw" toggle shows the text. |
| PDF | pdf | On macOS, rendered pages (the system's PDF renderer). Everywhere, the text of each page (`pdf-extract`, pure Rust), so a paper can be read and searched by eye. Layout and images need the default app. |
| Anything else | audio, video, archives, office files, unknown | A card with the kind, size and date and the open/show buttons. Files that look like text despite an unknown extension are shown as text. |

## Decisions

- **Read-only.** Editing CSV or code inside a notes app adds risk for little gain; the
  default-app button covers editing.
- **Main area, not tabs.** The tab strip is built on note buffers (saving, dirty state,
  sessions). An attachment shown in the main area needs none of that; a window gives the
  side-by-side case. Attachment tabs can come later.
- **Bounded reads.** Files are read up to a limit per kind (20 MB for PDFs and images, 1 MB
  for text), off the UI thread, with a "Reading…" state. A file that fails or panics in a
  parser shows the fallback card with the reason, never takes the app down.
- **No video or audio playback.** rune's media backends are platform-specific and heavy;
  the card's Open in Default App covers them.
- **The graph and search ignore attachments** for now.

## Layers

- **doc_storage:** `VaultStore::list_attachment_files`, `read_file_bytes(rel, limit)` and
  `file_info(rel)`, path-checked like notes. The watcher reports attachments coming and
  going so the tree refreshes.
- **doc_kernel:** `files.rs`, pure: `FileKind` from the name and first bytes, the CSV
  parser, text and PDF-text previews (`FilePreview`). `WorkspaceKernel` keeps the
  attachment list beside `vault_files`.
- **doc_ui:** `state/files.rs` (what is shown, loading on a worker thread, polled each
  frame), `views/file_view.rs`, the tree and window changes. PDF page images use rune's
  `PdfPreview` where it is supported.
- **doc_app:** a `file-viewers` headless scene per kind.

## Phases

1. Storage and kernel, with tests for listing, path safety, classification, CSV edge
   cases, text cut-offs, and a PDF fixture.
2. UI: tree, main-area viewer, window, scenes; headless tests for opening each kind and
   going back to a note.
3. Adversarial review, fixes.

## After review

Two adversarial reviews (storage/kernel/state, and UI) found 18 issues; all were fixed:

- **PDF text runs in a helper process.** A crafted PDF of a few hundred bytes overflowed the
  parser's stack, which `catch_unwind` can't catch, and a small one inflated to gigabytes.
  The app now runs itself as `--pdf-text-helper`, with a memory limit (unix) and a
  20-second time limit. A crash or a runaway ends only the helper.
- **Files are read on the worker, not the UI thread,** two at a time. Images aren't read
  at all; the decoder reads them.
- **Opening a file that is a pipe can't block.** The read checks for a regular file and
  opens with `O_NONBLOCK`. Hidden paths (`.git`, `.doc-editor`) are refused.
- **Tables are a grid of plain text cells** with windowed rows, not Markdown. Cells can't
  become links, math or formatting.
- **Text in Latin-1 (Windows-1252) or UTF-16 shows correctly.** This covers spreadsheet
  exports.
- **File windows follow renames,** close when their file is deleted outside the app, and
  come back with the session.
- **Edits on disk refresh shown files.** The watcher reports content changes only for files
  on screen, so a busy database in the vault doesn't wake the app.
- **Copy Link writes `[name](<path>)`.** The app opens such a link in the viewer.
- **With a file shown:**
  - Close closes the file, not the hidden note.
  - Editor commands (find, view modes, formatting) bring the editor back first.
  - The status bar describes the file.
  - The trust banner stays.
