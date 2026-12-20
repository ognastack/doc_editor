# Architecture

Back to [[Welcome]] | See also [[Design/Renderer]] and [[Tasks]].

## Overview

The workspace splits cleanly into two crates:

1. `doc_core` — Pure Rust domain engine (vault CRUD, `notify` watcher, wikilink index, fuzzy/full-text search, editor operations, markdown bridge).
2. `doc_app` — Native GPU UI built with `rune` and `rune-kit`.

## Data Flow

```mermaid
sequenceDiagram
    participant User
    participant Editor
    participant Core as doc_core
    participant Disk
    User->>Editor: Type markdown
    Editor->>Core: Debounced save (500ms)
    Core->>Disk: Write UTF-8 .md + record BLAKE3 hash
    Disk-->>Core: FSEvents notification
    Core-->>Core: Hash matches last_saved_hash -> ignore
```

## Key Design Decisions

- **No hidden vault lock-in:** Settings live in OS Application Support, never inside your notes folder.
- **Safe deletion:** Sidebar delete sends files to the OS Trash.
- **Incremental indexing:** Editing one note only diffs that note's outgoing links in the backlink graph.
