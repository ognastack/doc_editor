# Writing Plugins for Doc Editor

Doc Editor supports sandboxed **WebAssembly (Wasm)** plugins executed via **`wasmi`** with hard CPU fuel limits, linear-memory caps (16 MiB), and explicit capability permissions.

A single compiled `.wasm` binary runs identically on **macOS (Apple Silicon & Intel)**, **Linux (x86_64 & ARM64)**, and **Windows (x86_64)**—no native `.dylib`/`.so`/`.dll` builds or unsafe Rust ABI coupling.

## Plugin Discovery & Layout

Doc Editor automatically discovers plugins from two directories. The first source to provide an `id` wins: a vault-local plugin can never replace a built-in or user-global plugin with the same `id` (it would otherwise inherit that plugin's enabled state and key-value storage), so it is ignored instead.

1. **User global plugins:** `<OS Application Support>/DocEditor/plugins/<plugin-id>/`
2. **Vault-local plugins:** `<vault_root>/.doc-editor/plugins/<plugin-id>/`

> **Restricted Mode (Vault Trust):** Vault-local `.doc-editor/plugins/` binaries are never compiled or executed automatically when opening an untrusted vault. Doc Editor displays a **Restricted Mode** banner so you can inspect requested capabilities and explicitly click **Trust Vault Plugins** (revocable anytime via **Restrict Vault** or the Command Palette).
>
> Trust is pinned to the exact contents of each plugin folder at the moment you trust the vault (a BLAKE3 fingerprint of every file). A plugin that is added or modified afterwards — for example by `git pull` — returns to **Untrusted** until you approve it again. The check runs on the very bytes of `plugin.json` and the module that are loaded, so a file swapped while the plugin loads cannot run under the earlier approval. A plugin folder may itself be a symlink, but a plugin containing a folder symlink can never be trusted.
>
> A vault's own coding-agent settings (`.claude/`, `.mcp.json`, `.gemini/`, `CLAUDE.md`…) are trusted the same way, apart from plugins: see *Vault agent settings* in the README's Coding Agent section.

Each plugin folder contains two files:

```text
my-plugin/
├── plugin.json   # Manifest declaring metadata, capabilities, and contributions
└── plugin.wasm   # Compiled WebAssembly module
```

## Manifest (`plugin.json`)

```json
{
  "id": "reading-stats",
  "name": "Reading Stats & Callouts",
  "version": "0.1.0",
  "api_version": 1,
  "entry": "plugin.wasm",
  "description": "Adds live reading-time metrics and custom callout blocks.",
  "capabilities": [
    "editor:read",
    "editor:write",
    "vault:read",
    "commands:register",
    "markdown:block",
    "ui:slot"
  ],
  "contributes": {
    "commands": [
      {
        "id": "reading-stats.insert-summary",
        "title": "Insert Reading Time Summary",
        "category": "Reading Stats"
      },
      {
        "id": "reading-stats.open-window",
        "title": "Open Reading Stats Window",
        "category": "Reading Stats"
      }
    ],
    "markdown_blocks": ["callout", "doc-stats", "sparkline"],
    "ui_slots": [
      { "id": "stats-inspector", "location": "inspector_tab", "title": "Stats" },
      { "id": "reading-pill", "location": "status_bar_right", "title": "Reading Time" },
      { "id": "stats-window", "location": "window", "title": "Reading Stats" }
    ],
    "events": ["note_opened", "note_changed", "note_saved", "theme_changed"]
  }
}
```

`events` may list `note_opened`, `note_changed`, `note_saved` and `theme_changed`. A
manifest is read by apps older and newer than it: an event name the app doesn't know is read
as unknown and never sent (in the SDK, `PluginEventKind::Unknown`), so listing an event a
newer app added doesn't stop the plugin loading in an older one.

### Capabilities

Every host call and extension point is gated by `capabilities`:

| Capability | Access Granted |
| :--- | :--- |
| `vault:read` | List notes and read note contents inside the open vault. Also needed to return the `OpenNote` effect (an opened note becomes the active note) |
| `vault:write` | Create and update notes inside the open vault (path-traversal guarded) |
| `editor:read` | Read the active note snapshot (path, content, cursor, link counts, `#tags`, YAML frontmatter). Without it, requests carry no `active_note` and `GetActiveNote` is refused |
| `editor:write` | Insert text into the active editor buffer, by the `InsertEditorText` host call or the `InsertText` effect |
| `commands:register` | Register commands in the Command Palette (`Cmd/Ctrl+P`). Command ids must be namespaced as `<plugin-id>.<name>`; ids outside your namespace (including `core.*`) are ignored |
| `markdown:block` | Intercept declared fenced code blocks (` ```lang `) as Markdown, `UiNode` cards, or GPU-rasterized SVG (`BlockRenderOutput::Svg`) |
| `markdown:transform` | Run pre-render Markdown transforms |
| `ui:slot` | Contribute declarative `UiNode` widgets to sidebar, inspector, status bar, or a window of their own |
| `storage:kv` | Read/write isolated per-plugin JSON settings via `KvGet` / `KvSet`. A vault plugin's store is per vault: the same plugin ID in another vault, or installed globally, has a store of its own |

### Slot locations & plugin windows

A `ui_slots` entry's `location` is one of `sidebar_tab`, `inspector_tab`, `status_bar_left`, `status_bar_right` or `window`. The host asks for every slot's content with `RenderSlot` and draws the returned `UiNode` tree; buttons and list items send `UiAction` back with the slot's id.

A `window` slot is not shown until the plugin asks for it: a command or UI action returns the `OpenWindow` effect with the slot's id, and the editor opens a window titled with the slot's `title` (or focuses it if it is already open).

```rust
PluginResponse::CommandResult {
    message: None,
    effects: vec![PluginEffect::OpenWindow { slot_id: "stats-window".into() }],
}
```

- A plugin can only open its own slots whose location is `window`; requests for anything else are ignored with a status message. No capability beyond `ui:slot` is needed. A plugin can have at most 4 windows open at once.
- Plugin windows reopen with their vault. While the plugin isn't active (the vault isn't trusted yet, or the plugin failed to load or faulted) its windows are hidden but kept, and they come back once it is active again. They close for good when the plugin is disabled or removed, or no longer declares that slot.
- `OpenNote` from a plugin window opens the note in the main window's editor (scrolled to `line`, if given) and brings that window forward. Plugin commands run from the palette in a plugin window run there.

### Host call rules & limits

- `vault:read` / `vault:write` only reach visible Markdown notes (`.md` / `.markdown`). Paths through hidden or ignored folders (`.git`, `.doc-editor`, `.obsidian`, any `.name`, `node_modules`, `target`) and paths that resolve outside the vault (including via symlinks) are refused.
- **Render requests are read-only.** During `RenderBlock`, `TransformMarkdown` and `RenderSlot` (which run speculatively on every keystroke) the host refuses `WriteNote`, `CreateNote`, `InsertEditorText`, `ShowToast` and `KvSet`. Perform side effects from commands, UI actions, lifecycle events or `Init`.
- Each `host_call` costs 10,000 fuel plus 1 fuel per request/response byte, and one plugin invocation may make at most 512 host calls.
- Per invocation: at most 16 toasts (500 characters each) and 1 MiB of editor inserts. Per plugin KV store: keys ≤ 256 bytes, values ≤ 64 KiB, ≤ 256 keys, ≤ 1 MiB total.
- **Returned effects are capped too.** A response carries at most 64 effects, 16 `Notify` effects (500 characters each, as is a `CommandResult` message), 1 MiB of `InsertText` and one `RefreshSlots`; effects past a cap, and effects the plugin lacks the capability for (`InsertText` without `editor:write`, `OpenNote` without `vault:read`), are dropped. Inserts and toasts made through host calls count against the same caps as the returned effects, not on top of them.

### Themes a plugin ships

A plugin can ship themes: theme files (the same TOML as a theme of your own in the app's
themes folder) in its folder, listed under `contributes.themes`. No capability is
needed, and a plugin may ship only themes (with or without a module of its own).

```json
"contributes": {
  "themes": [
    { "id": "dusk", "path": "themes/dusk.toml" }
  ]
}
```

- A plugin that ships themes needs an id of 1–64 letters, digits, `.`, `-` or `_` (its themes'
  ids are built from it). A theme's `id` is 1–64 letters, digits, `-` or `_`, unique in the
  plugin. The app lists it as `plugin:<plugin id>/<theme id>`, in the theme picker and on
  Appearance, labelled "From <plugin name>".
- At most 16 themes, each a UTF-8 file of at most 1 MiB, inside the plugin's folder: a path
  that is absolute (`/x`, `C:\x`, `\\server\share`), names a drive (`C:x`) or a stream
  (`x:stream`), uses `\`, climbs out with `..`, goes through a linked folder or is itself a link
  is refused, and so is the plugin's whole manifest. Theme files are opened without following
  links, and only regular files are read.
- A plugin's theme builds on a built-in theme or another plugin theme (`extends`), never on
  one of the user's themes; the user's themes can't build on a plugin's either (duplicate it
  instead).
- The theme files are part of what you trust when you trust a vault's plugins: they count
  towards its fingerprint, so changing one asks for trust again. A plugin that isn't trusted,
  is disabled or failed to load gives no themes.
- When the plugin goes away (disabled, removed, untrusted) while its theme is in use, the app
  draws Modern until it is back, and says so in the status bar; the choice itself is kept, so
  the theme comes back with the plugin (also after a restart).
- A plugin's themes can't be edited in place; Customize offers to duplicate one to edit, and
  the copy holds all of its values (it doesn't depend on the plugin).

### Theme tokens (`get_theme_tokens`)

`GetThemeTokens` gives the resolved values of the theme the app draws, in the current mode, so
SVG blocks and panels can match it. It needs no capability, is read-only, and may be called
while rendering.

```json
{ "call": "get_theme_tokens", "schema": 1 }
```

answers (the values here are only examples)

```json
{
  "status": "theme_tokens",
  "tokens": {
    "schema": 1,
    "revision": 7,
    "theme_id": "builtin:modern",
    "theme_name": "Modern",
    "mode": "dark",
    "palette": { "accent": "#8ab4ff", "red": "#f87171", "editor": "#16181d", "...": "..." },
    "colors": {
      "page": "#…", "sunken": "#…", "base": "#…", "raised": "#…", "overlay": "#…",
      "preview": "#…", "text": "#…", "text_muted": "#…", "text_faint": "#…",
      "on_accent": "#…", "border_muted": "#…", "border": "#…", "border_strong": "#…",
      "focus": "#…", "accent": "#…", "accent_solid": "#…", "success": "#…",
      "warning": "#…", "danger": "#…", "info": "#…", "selection": "#…", "link": "#…"
    },
    "radius": { "none": 0, "xs": 2, "sm": 4, "md": 6, "lg": 8, "xl": 12, "xxl": 16, "full": 999 },
    "space": { "hair": 1, "s1": 2, "...": "...", "s40": 160 },
    "border_width": 1,
    "fonts": { "ui": null, "mono": null, "prose": null },
    "font_sizes": { "ui": 13, "small": 12, "body": 15, "mono": 13, "editor": 15 }
  }
}
```

- Colours are sRGB hex: `#rrggbb`, or `#rrggbbaa` when translucent. Sizes are in points.
  Spacing is after the user's density. A font is a family name, or `null` for the platform's.
- **Versioning.** `schema` is `1` (`THEME_TOKENS_SCHEMA` in the SDK). Fields are only ever
  added within a schema; a change that removes or changes the meaning of a field gets a new
  schema number. Asking for a schema the host doesn't give is an error naming the one it gives;
  leave `schema` out to take the host's own, and check the `schema` of the answer before
  reading it. The SDK does that: it asks for the host's own and reads only schema 1, so a
  plugin built against it keeps working (without tokens) in an app that moved on.
- **Changes.** `revision` changes when something a plugin can see changes (another theme, the
  mode, an accent, a snippet, an edit in Customize to a value in `tokens`); an edit to a value
  that isn't in `tokens` changes nothing, and several changes between two frames are one.
  Plugins that subscribe to `theme_changed`,
  `{ "event": "theme_changed", "revision": 8, "dark": false }`, get it once per change (never
  for the first theme), and their Markdown blocks are drawn again with the new tokens. UI
  slots are drawn again at every plugin sync. A plugin that doesn't subscribe keeps the blocks
  it drew until their note changes: subscribe if your blocks use the tokens.
- **Privacy.** A built-in theme and a plugin's theme are named (`builtin:modern`,
  `plugin:<plugin>/<theme>`); the user's own themes and a vault's are not: their `theme_id` is
  `user` or `vault` and their `theme_name` is "Your theme" or "Vault theme", so a theme's file
  name never reaches a plugin.
- **Fonts.** A font is a family name as the user typed it. Escape it before putting it in SVG,
  HTML or CSS (quote it, and escape `"`, `<`, `>`, `&`): a name can hold any character.
- In the Rust SDK: `doc_plugin_sdk::theme_tokens() -> Option<ThemeTokens>` (`None` outside the
  app, before it has drawn, or for a schema the SDK doesn't read). The reading stats example
  draws its sparkline in `colors.accent`, `colors.accent_solid`, `colors.raised` and the border
  colours, falling back to fixed colours without tokens.

## Quickstart in Rust (`doc_plugin_sdk`)

See the complete working reference plugin in [`examples/plugins/reading_stats`](../examples/plugins/reading_stats/src/lib.rs).

```rust
use doc_plugin_sdk::{
    BadgeTone, BlockRenderOutput, PluginEffect, PluginRequest, PluginResponse, TextTone, UiNode,
    export_plugin,
};

fn handle(req: PluginRequest) -> PluginResponse {
    match req {
        PluginRequest::ExecuteCommand { command_id, .. } if command_id == "hello.greet" => {
            PluginResponse::CommandResult {
                message: Some("Hello from Wasm!".into()),
                effects: vec![PluginEffect::InsertText {
                    text: "\n> Hello from a sandboxed Wasm plugin!\n".into(),
                }],
            }
        }
        PluginRequest::RenderBlock { lang, body, .. } if lang == "callout" => {
            PluginResponse::BlockOutput {
                output: BlockRenderOutput::Ui {
                    node: UiNode::Card {
                        title: Some("Note".into()),
                        accent: Some(BadgeTone::Accent),
                        children: vec![UiNode::text(body, TextTone::Body)],
                    },
                },
            }
        }
        _ => PluginResponse::Ok,
    }
}

export_plugin!(handle);
```

Compile to WebAssembly:

```bash
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown -p reading_stats_plugin
cp target/wasm32-unknown-unknown/release/reading_stats_plugin.wasm \
   <your-vault>/.doc-editor/plugins/reading-stats/plugin.wasm
cp examples/plugins/reading_stats/plugin.json \
   <your-vault>/.doc-editor/plugins/reading-stats/plugin.json
```

Then open **Plugins → Reload** in Doc Editor (top bar plug icon or Command Palette `Plugins: Reload All Plugins`).

## Language-Agnostic Wasm ABI

Plugins written in **AssemblyScript, TinyGo, Zig, C, or TypeScript (Javy)** only need to implement three exports and one optional import:

- **Exports:**
  - `memory`: WebAssembly linear memory
  - `doc_alloc(len: i32) -> i32`: allocate `len` bytes in guest memory
  - `doc_dealloc(ptr: i32, len: i32)` *(optional)*: release guest buffer
  - `doc_handle(req_ptr: i32, req_len: i32) -> i64`: receive UTF-8 JSON `PluginRequest`, return packed `((resp_ptr as u64) << 32) | (resp_len as u64)` pointing to UTF-8 JSON `PluginResponse`
- **Import (`doc_host` module):**
  - `host_call(req_ptr: i32, req_len: i32) -> i64`: pass UTF-8 JSON `HostRequest`, receive packed `(resp_ptr, resp_len)` pointing to UTF-8 JSON `HostResponse` (allocated via guest's `doc_alloc`).

## Declarative `UiNode` Primitives

Plugins return serializable `UiNode` JSON trees that `doc_ui` renders natively with Rune and the active Dark/Light theme:

- Layout: `col`, `row`, `card`, `divider`
- Display: `text` (`heading`, `subheading`, `body`, `muted`, `mono`, `accent`), `badge` (`neutral`, `accent`, `success`, `warning`, `danger`), `key_value`, `progress`, `markdown`
- Interactive: `button` and `list_item` (clicking either dispatches `PluginRequest::UiAction { slot_id, action_id, payload }` back to your plugin)
