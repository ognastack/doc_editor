# Plan: connection graph

A picture of how things in a vault connect: notes linking to notes, notes linking out to
websites, notes sharing tags, notes citing clipped sources, and links to notes not yet
written.

## What you get

- **Local graph**: a tab in the right-hand panel, beside Backlinks. It shows the open note,
  what it links to and what links to it, one hop out (a toggle shows two hops). It follows
  the active tab.
- **Vault graph**: everything in the vault, in its own window (the window system's new
  `WindowContent::Graph`). Keep it on a second screen while you write. It is saved with the
  vault session like the note viewer. Open it with **Open graph** in the command palette,
  Cmd/Ctrl+Shift+G, or the expand button on the local graph.
- **Clicking a node** opens it and re-centres the graph on it, highlighting its
  neighbours:
  - note: opens in the main window's editor (the window system's main-window hand-off);
  - web link: opens in the browser;
  - website: expands to show its links;
  - tag: highlights every note with the tag;
  - missing note: creates the note, as clicking its link does;
  - source: opens the source note.
- **Hover** dims everything but the node and its neighbours and shows its full name.
- **Pan** by dragging the background; **zoom** with pinch or Cmd/Ctrl+wheel; **drag a node**
  to pin it (Alt+click, or the toolbar's Unpin, lets it go; a double-click would open
  the node first).
- **Filters** in the vault graph: show or hide each kind of node, hide notes with no links,
  and a search box that finds a node and centres on it.

## Nodes and edges

| Node | Comes from | Looks |
|---|---|---|
| Note | every note in the index | filled dot, size grows with links |
| Missing note | a `[[link]]` that resolves to nothing | hollow, faded dot |
| Source | a note `list_sources` counts as a source (sources folder or tag) | note dot with a ring |
| Website | the domain of web links in notes and of sources' `url:` | square, one per domain |
| Web link | a single URL, shown only when its website is expanded | small square |
| Tag | each `#tag` | diamond |

| Edge | Between |
|---|---|
| Link | note → note or missing note (`[[wikilink]]`, embeds included) |
| Cites | note → source (a link to a source note) |
| Web | note → website (or web link when expanded); source → its website |
| Tagged | note → tag |

Web links are grouped by website so a vault full of research links stays readable: one
node per domain, expandable on click.

## Layers

Same layering as the rest of the app: storage → markdown → kernel → plugin_host → ui → app.

### doc_markdown (pure, no I/O)

- `parse_external_links(source) -> Vec<ExternalLink>`: `[text](url)`, `<url>` autolinks
  and bare `https://` URLs, outside code blocks and inline code (the crate's
  `FenceTracker`), with byte range and line. Images (`![](…)`) are left out.
- `url_site(url) -> Option<String>`: the host, lowercase, without `www.`.

### doc_kernel

- `VaultIndex` stores each note's external links next to its wikilinks, updated in
  `upsert_note` the same way, and bumps a `links_generation` when any note's links or tags
  change (not on every text change).
- New `graph.rs`: `VaultGraph { nodes, edges }` with stable string ids (`note:Path.md`,
  `site:example.com`, `tag:research`, …). Two queries:
  - `vault_graph(&GraphFilter)`;
  - `local_graph(center, depth, &GraphFilter)`.
  These are plain data with no positions and no UI, and are unit-tested.

### doc_ui

- `graph/layout.rs`: a force layout (repulsion, springs along edges, light pull to the
  centre) with no rune types, so it can be tested on its own.
  - It steps a few times per frame and cools until still, then stops waking the app, so an
    idle graph costs nothing.
  - Above 300 nodes it switches to a Barnes–Hut quadtree (done in phase 2: a tag hub
    two steps out can bring thousands of notes into the local graph).
  - New nodes start beside a neighbour. Each node's starting spot comes from its id, so
    the same vault lays out the same way.
  - Positions are kept by id when the graph is rebuilt, so the picture doesn't jump when
    you add a link.
- `views/graph.rs`: one element draws every edge and dot as a single `Shape`
  (`shape_with_rev`, redrawn only when positions or highlights change).
  - Labels are text elements, only for nodes on screen and only when the zoom makes them
    readable, or for the hovered node and its neighbours.
  - Input: `on_drag` (pan, move a node), `on_wheel` and `on_magnify` (zoom),
    `on_pointer_move_local` (hover).
  - Hit-testing uses a grid of the visible nodes.
- `state/graph.rs`: the graph state (positions, pan, zoom, filters, expanded websites).
  - The graph is rebuilt from the kernel when `graph_generation()` changes, and only
    while a graph is showing. Typing a link or a tag letter by letter moves that counter on
    each key, so the rebuild waits until it has been still for about 300 ms.
  - Node and edge indices change with every rebuild: positions, pins and the selection are
    kept by node id. Hover and highlight use `VaultGraph::adjacency()`, built once.
- `WindowContent::Graph`, an inspector tab `Graph`, the command and its shortcut, and the
  `graph-local` and `graph-vault` headless scenes.

## Phases

1. **Data** (done): `parse_external_links`, external links in the index, `VaultGraph` with filters
   and local and vault queries. Tests for the parser cases, missing notes, sources, tags
   and generations.
2. **Local graph** (done):
   - the layout engine with tests for determinism, settling, and positions kept across
     rebuilds;
   - the graph view and the inspector tab;
   - hover, click to open and re-centre;
   - the `graph-local` scene.
3. **Vault graph window** (done):
   - `WindowContent::Graph`, saved with the session;
   - pan and zoom, node pinning, filters and search;
   - expanding websites;
   - Barnes–Hut for big vaults;
   - the `graph-vault` scene and a timing check on the 1,000-note stress vault.
4. **Later**:
   - colour nodes by folder or tag;
   - keep pinned positions between sessions;
   - let plugins add nodes and edges through the plugin API.

Each phase ends with adversarial review, as before.

## Performance targets

- A 1,000-note vault: the graph rebuild stays under 20 ms, a settling frame under 4 ms, and
  an idle graph costs nothing (no wakeups once settled).
- Typing never rebuilds the graph.
