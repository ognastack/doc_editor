# Editor API: let agents (and scripts) use the editor, not just its files

Status: **built**: phases 1–5 (2026-12-24; the status-bar chip 2026-12-25). Builds on the terminal panel (PR #20).

Decided while building (the plan's open questions):

1. **External access:** not yet. Only shells started by the terminal panel get the endpoint and
   token, so there is no `api.json` and no setting (phase 6 is still open).
2. **Writes** apply straight away. They are undoable in open notes, listed with the agent's
   changes, and revertable there. There is no prompt per write.
3. **Headless mode:** later.
4. **Name:** `doc`. The .deb installs it in `/usr/lib/doc-editor/`, not `/usr/bin`, so the
   generic name only appears on the PATH of the editor's own terminal.
5. **The Agent panel's agent** (2026-12-29, issue #61 step 1) gets `doc mcp` in ACP's
   `session/new`, found beside the app, so it needs no `claude mcp add`. Its variables hold
   the endpoint and a token the server made for that session alone (`Server::mint_token`),
   never the launch token. The token is revoked when the session ends in any way, on vault
   switch and on quit: `hello` with it is refused, so is the next request of a connection
   that used it, and a call of its waiting for the user is given up. Calls made with it go
   through the same access level, allowed folders and Ask before each change as any other,
   and are logged as *Agent panel (agent) via MCP*, a name the app gives, not the client.
   Under Off the server isn't passed; under Read only `doc mcp` lists only the reading tools.
   Its waiting changes are counted by the token (four), apart from the terminals' tools'.
   The token and endpoint are kept out of what the panel shows (the transcript, joined
   across chunks and in any case, the log), not out of what the agent writes. The scoping
   guards against a careless agent, not a hostile one: an agent with a shell can read the
   launch token from a terminal shell's environment, as it can edit files through `fs/*`.

The environment variables are `DOC_EDITOR_ENDPOINT` and `DOC_EDITOR_TOKEN`. There is no
`DOC_EDITOR_VAULT`, because `doc info` answers that. `note.set_properties`, `query.table` and
`daily.append` are not in v1: `note.edit` covers front matter, and `capture` covers the daily
note. There was no link autocomplete in the editor to switch over to `link_to`.

## The problem

An agent in the terminal can already edit Markdown files directly. But then it bypasses
everything the editor knows:

- **Links.** It guesses `[[Some Note]]` without knowing whether that resolves, whether the stem
  is ambiguous, or what the vault's link style is.
- **Search.** It greps raw text. It can't use the link index, backlinks, tags, properties or
  the graph ("what links to this?", "what's two hops from X?").
- **Open notes.** Writing a file that's open with unsaved typing causes a disk conflict. The
  edit has no undo in the editor and doesn't show in a change log.
- **The user's view.** It can't ask "what note am I looking at?" and can't show a result
  ("open the note I just made").

The goal is one small, stable API that exposes what the editor knows, reachable from any agent
and any script.

## Shape: one set of operations, three ways in

```
 claude / gemini / scripts             MCP-capable agents
          │                                  │
   `doc` CLI (text or --json)          `doc mcp` (stdio MCP server)
          └──────────────┬───────────────────┘
                 JSON-RPC 2.0, one message per line
                 local socket (Unix socket / Windows named pipe), token
                         │
              doc_api::Server (listener thread in the app)
                         │  requests → channel + waker
              AppState::poll_api (UI thread)  ← same place as poll_agent/poll_terminals
                         │
              doc_kernel::api ops (index, buffers, store) ── doc_markdown (link text)
```

- **The CLI is the main surface.** Every agent can run shell commands, so `doc` works with
  Claude Code, Gemini CLI, Codex, aider, and plain scripts, with no setup inside the agent.
  Each subcommand prints readable text by default and JSON with `--json`.
- **MCP is a thin adapter** (`doc mcp`). It turns the same operations into typed tools for
  agents that prefer tools to shell commands (`claude mcp add doc-editor -- doc mcp`).
- **The app is the server.** Requests run on the UI thread against the live kernel, so they
  see unsaved edits and the up-to-date index, and their writes land in open buffers with undo.
  No second process writes to the vault behind the editor's back.

### Why a local socket, not HTTP on localhost

A localhost HTTP port is reachable by every web page in the user's browser (CSRF, DNS
rebinding) and needs port discovery. A Unix socket in a user-only directory, or a named pipe
with the default user-only ACL, is invisible to browsers and to other users. A per-launch
token also rules out stray local processes. It also fits the existing pattern: doc_agent
already speaks JSON-RPC over stdio.

## Operations (v1)

Paths are vault-relative. Wherever a note is named, a **note ref** is accepted: a path
(`Research/Editors.md`) or a link target (`Editors`, `Research/Editors`), resolved the same way
`[[…]]` resolves (`VaultIndex::resolve_wikilink`).

| Method | What it does | Built on |
|---|---|---|
| `vault.info` | vault name, root, note count, open notes, active note | `WorkspaceKernel` |
| `notes.list {folder?, tag?, limit}` | notes with title, tags, modified | `VaultIndex::all_notes`, `notes_with_tag` |
| `note.read {ref, lines?}` | content (the open buffer if open, unsaved text included), frontmatter, tags, outgoing links, hash | buffers, `frontmatter_for`, `outgoing_for`, `note_hash` |
| `note.create {title, folder?, template?, content?}` | a new note; returns path and the link to it | `create_note`, `create_note_from_template` |
| `note.append {ref, text, under_heading?}` | append (optionally at the end of a section) | new, small |
| `note.edit {ref, old, new, base_hash?}` | replace one exact occurrence (like an agent's Edit tool) | new, via `agent_write` path |
| `note.write {ref, content, base_hash}` | replace the whole note; refused if `base_hash` is stale | `agent_write` |
| `note.set_properties {ref, set, remove}` | merge frontmatter keys | doc_markdown metadata |
| `note.rename {ref, to, update_links: true}` | move, and rewrite `[[links]]` that pointed at it | `rename_entry` + new link rewrite |
| `link.to {from?, target, alias?, heading?}` | **the correct link text**: shortest `[[…]]` that resolves uniquely to `target` from `from` | new, see below |
| `link.resolve {target}` | what a `[[target]]` points to, or `unresolved` / `ambiguous` with candidates | `resolve_wikilink` |
| `links.out {ref}` / `links.back {ref}` | outgoing links (resolved or not) / backlinks with the linking line | `outgoing_for`, `backlinks_for` |
| `graph.around {ref, depth, filter?}` | neighbourhood: nodes and edges within N hops | `local_graph` |
| `graph.path {from, to}` | shortest link path between two notes | BFS on `VaultGraph::adjacency` |
| `search.text {query, folder?, limit}` | full-text matches with line numbers | `search_fulltext` |
| `search.titles {query, limit}` | fuzzy title match (the quick switcher) | `quick_switch` |
| `tags.list` / `tags.notes {tag}` | tags with counts / notes with a tag | `all_tags`, `notes_with_tag` |
| `query.table {query}` | the vault's existing table-query language over properties | `run_table_query` |
| `capture {text}` / `daily.append {text}` | quick capture / today's daily note | `append_capture`, `ensure_daily_note` |
| `templates.list` | templates the vault has | `list_templates` |
| `editor.active` | the note the user is looking at, cursor line, selected text | doc_ui |
| `editor.open {ref, line?}` | show a note to the user (never steals focus from typing) | doc_ui |

### Writes tell the agent what it got wrong

Every write returns the note's new hash and a **lint**: links in the written text that don't
resolve, or resolve ambiguously, each with suggestions (`link.to` output for the closest
matches). An agent that wrote `[[Editor list]]` learns that `[[Editors]]` was meant, without a
second call.

### `link.to`: the "correct format" part

A new pure function in doc_kernel (with doc_markdown doing the escaping):

1. If the target's stem is unique in the vault: `[[Stem]]`.
2. Otherwise, the shortest path suffix that is unique: `[[Design/Renderer]]`.
3. Add `#heading` and `|alias` if given. Escape `|` and `]` in aliases.
4. Round-trip check: `resolve_wikilink(result) == target`, or fall back to the full path.

The editor's own link autocomplete should use the same function, so humans and agents write
identical links.

## Safety

- **Socket and token.** The socket lives in a user-only runtime directory
  (`$XDG_RUNTIME_DIR/doc-editor/` with mode 0700, `~/Library/Caches/…` on macOS, a named pipe
  on Windows). A 32-byte random token is created per app launch and is required on the first
  message of each connection.
- **How clients find it.**
  - Shells started by the terminal panel get `DOC_EDITOR_SOCKET`, `DOC_EDITOR_TOKEN` and
    `DOC_EDITOR_VAULT` in their environment, and `doc` on their `PATH`. Inside the editor it
    just works.
  - Outside the editor (another terminal, a cron job), the user turns on **Settings ▸ Allow
    external API access**. The app then writes `api.json` (socket and token, mode 0600) to the
    runtime directory, and `doc` reads it. This is off by default.
- **Scoped to the open vault.** Every path goes through the existing safe-relative-path checks
  (`normalize_safe_rel_path`), so nothing outside the vault is reachable. If the user switches
  vaults, existing connections get `vault_changed` and are not silently re-pointed.
- **Reviewable writes.** API writes go into a change log like the agent panel's (reuse
  `doc_agent::ChangeLog` and `agent_revert`): each change can be shown as a diff and reverted.
  A status-bar chip ("2 agent changes +6 −0") opens it, and **Keep all** clears the list once
  reviewed. It counts the coding agent's changes and the API's together, since both are in
  one list.
- **Destructive operations are rarer and logged.** There is no delete in v1, only rename and
  move. Trash comes later, behind a confirmation in the app.
- **Concurrency.** `note.write` and `note.edit` take `base_hash`. A stale hash is refused with
  `conflict`, and the response includes the current text. Edits to an open note go through
  `replace_buffer_content`, so the user's undo covers them. A note with an unresolved disk
  conflict refuses writes, as `agent_write` already does.
- **Limits.** Results are paginated (`limit`, `cursor`), requests over 8 MB are rejected, and
  slow operations (full-text search on a huge vault) run off the UI thread the way search
  already does.

## Crates and layering

- **`doc_api` (new, leaf crate like doc_agent and doc_terminal; serde only).** It holds the
  protocol types (request, response, error codes), the line-delimited JSON-RPC framing, the
  `Client` used by the CLI, and the `Server` (an accept loop on a thread). The server hands
  each request to the app over a channel and calls a wake callback. It knows nothing of vaults.
- **`doc_kernel::api` (new module).** The operations as plain functions on `WorkspaceKernel`
  taking and returning kernel types: `link_to`, `note_append`, `note_edit`, `graph_path`,
  `rewrite_links_on_rename`, `lint_links`. They are unit-tested with no sockets. The kernel
  doesn't depend on doc_api.
- **`doc_ui::state::api` (new).** `poll_api` drains requests, maps protocol to kernel calls,
  records changes, and answers. `editor.*` lives here because only the UI knows the active
  note and cursor.
- **`doc_cli` (new binary `doc`; depends on doc_api only).** It starts fast and has no GPU or
  rune dependencies. Packaging ships it next to `doc-editor`. It includes:
  - `doc mcp`: an MCP stdio server whose tools are generated from the same method table;
  - `doc guide`: prints a short "how to use this vault through `doc`" text that users can
    paste into `CLAUDE.md` or `GEMINI.md`, or the agent can read itself.

## CLI sketch

```
$ doc search "pricing" --limit 5
Research/Competitors.md:14  Pricing starts at $8/seat…
Notes/2026-12-20.md:3       call w/ vendor — pricing tiers

$ doc link Competitors
[[Competitors]]

$ doc create "Pricing summary" --folder Research --template Brief
Research/Pricing summary.md  [[Pricing summary]]

$ doc append "Pricing summary" --under "## Sources" "- [[Competitors]]"
ok  (links: 1 resolved)

$ doc back Competitors
Research/Pricing summary.md:7   - [[Competitors]]
Weekly/2026-W51.md:12           compared against [[Competitors]]

$ doc path "Pricing summary" "Roadmap"
Pricing summary → Competitors → Roadmap

$ doc open "Pricing summary"        # shows it in the editor
```

## Phases

1. **Kernel operations.** `link_to`, link lint, append under a heading, exact edit,
   `graph_path`, link rewrite on rename. Pure and unit-tested. The editor's link autocomplete
   switches to `link_to`.
2. **Protocol and server.**
   - The `doc_api` crate, the socket and token, and `poll_api` with the read methods.
   - Environment injection into terminal shells.
   - Tests that start a real server with a temp vault and call it from a client.
3. **`doc` CLI.** Read and write commands with text and `--json` output, plus `doc guide`.
   Packaging puts `doc` next to the app, and terminal shells get it on `PATH`.
4. **Writes, made safe.** Change log, diff and revert, the status-bar chip, `base_hash`
   conflicts, and lint in responses.
5. **`doc mcp`.** Tools generated from the method table, tested with Claude Code and Gemini
   CLI.
6. **External access setting.** `api.json`, the settings toggle, and docs.
7. *(Later)* **Plugins.** WASM plugins' `vault:read` and `vault:write` capabilities call the
   same `doc_kernel::api` functions, so plugins, agents and the CLI share one set of
   operations. A headless `doc --vault PATH` mode could run the kernel without the app for CI
   and scripts.

## Open questions for the user

1. **External access.** Should agents in other terminals (not the editor's panel) be able to
   connect, behind a setting? Or should the API stay terminal-panel-only at first?
2. **Writes.** Apply them straight away and make them revertable (proposed), or ask before
   each write, like the agent panel's permission prompts?
3. **Headless mode.** Is a `doc --vault PATH` mode that works with the app closed (for
   scripts, CI and cron) wanted early, or later?
4. **The name.** `doc` is short but generic and might clash with something on `PATH`.
   Alternatives: `docx`, `dedit`, `vault`.
