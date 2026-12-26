use std::path::{Path, PathBuf};

use doc_plugin_host::PluginManager;
use doc_storage::VaultStore;
use doc_storage::config::{ThemeMode, ViewMode};
use doc_ui::state::clip::{ClipDialog, ClipMode};
use doc_ui::{
    AppState, InspectorTab, PaletteMode, SidebarMode, VaultChange, WindowContent,
    find_demo_vault_dir, windows::WindowRegistry,
};
use rune::TextEdit;

fn load_demo_vault(s: &mut AppState) {
    load_demo_vault_with_trust(s, true);
}

fn load_demo_vault_with_trust(s: &mut AppState, trust_plugins: bool) {
    s.persist_enabled = false;
    s.plugins = Box::new(PluginManager::new());
    if let Some(dir) = find_demo_vault_dir() {
        if let Ok(canonical) = std::fs::canonicalize(&dir) {
            s.kernel.config.set_vault_trusted(&canonical, trust_plugins);
        }
        // Scenes run on `fixtures/` in place: nothing they do (an autosave, a diagram window
        // writing its draft) may reach it, so the vault opens read-only from the start.
        if let Ok(store) = doc_storage::LocalFsStore::open(&dir) {
            s.open_vault_store(std::sync::Arc::new(ReadOnlyStore(std::sync::Arc::new(
                store,
            ))));
        }
    }
}

/// The demo vault as scenes see it: read as usual, while every write "succeeds" without
/// touching the disk, so the app behaves (and looks) as it would after saving.
struct ReadOnlyStore(std::sync::Arc<dyn VaultStore>);

impl VaultStore for ReadOnlyStore {
    fn root_name(&self) -> String {
        self.0.root_name()
    }
    fn root_path(&self) -> Option<&Path> {
        self.0.root_path()
    }
    fn resolve_safe(&self, rel: &Path) -> doc_storage::Result<PathBuf> {
        self.0.resolve_safe(rel)
    }
    fn relativize(&self, abs: &Path) -> Option<PathBuf> {
        self.0.relativize(abs)
    }
    fn scan_tree(&self) -> doc_storage::Result<Vec<doc_storage::VaultNode>> {
        self.0.scan_tree()
    }
    fn list_markdown_files(&self) -> doc_storage::Result<Vec<PathBuf>> {
        self.0.list_markdown_files()
    }
    fn read_note(&self, rel: &Path) -> doc_storage::Result<(String, [u8; 32])> {
        self.0.read_note(rel)
    }
    fn modified_time(&self, rel: &Path) -> Option<std::time::SystemTime> {
        self.0.modified_time(rel)
    }
    fn list_attachment_files(&self) -> doc_storage::Result<Vec<PathBuf>> {
        self.0.list_attachment_files()
    }
    fn read_file_bytes(&self, rel: &Path, limit: u64) -> doc_storage::Result<(Vec<u8>, u64)> {
        self.0.read_file_bytes(rel, limit)
    }
    fn file_info(&self, rel: &Path) -> Option<doc_storage::FileInfo> {
        self.0.file_info(rel)
    }
    // Writes: nothing reaches the disk.
    fn write_note(&self, _rel: &Path, content: &str) -> doc_storage::Result<[u8; 32]> {
        Ok(doc_storage::content_hash(content))
    }
    fn create_note(&self, rel: &Path, _initial: &str) -> doc_storage::Result<PathBuf> {
        Ok(rel.with_extension("md"))
    }
    fn create_folder(&self, rel: &Path) -> doc_storage::Result<PathBuf> {
        Ok(rel.to_path_buf())
    }
    fn rename_entry(&self, _old: &Path, new: &Path) -> doc_storage::Result<PathBuf> {
        Ok(new.to_path_buf())
    }
    fn trash_entry(&self, _rel: &Path) -> doc_storage::Result<()> {
        Ok(())
    }
    fn create_file_bytes(&self, rel: &Path, _bytes: &[u8]) -> doc_storage::Result<PathBuf> {
        Ok(rel.to_path_buf())
    }
    fn write_file_bytes(
        &self,
        rel: &Path,
        _bytes: &[u8],
        _create_new: bool,
    ) -> doc_storage::Result<PathBuf> {
        Ok(rel.to_path_buf())
    }
}

pub fn scene_welcome(s: &mut AppState) {
    s.persist_enabled = false;
    s.kernel.store = None;
    s.kernel.buffers.clear();
    s.tab_views.clear();
    s.kernel.config.theme = ThemeMode::Dark;
}

pub fn scene_split_dark(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Files;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_split_light(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Light;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Files;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
}

/// The Table row: the cursor in the Welcome note's table, its columns lined up.
pub fn scene_table_editor(s: &mut AppState) {
    scene_split_dark(s);
    s.kernel.config.view_mode = ViewMode::Editor;
    if let Some(edit) = s.active_edit_mut() {
        if let Some(p) = edit.text.find("Command Palette") {
            edit.anchor = p;
            edit.focus = p;
        }
    }
    s.run_format_command(doc_kernel::core_commands::TABLE_FORMAT);
    // A picture only: the demo vault on disk keeps its note as it is.
    if let Some(idx) = s.kernel.buffers.active_index {
        s.kernel.buffers.buffers[idx].dirty = false;
    }
}

/// Callouts and footnotes: the Welcome note with a tip, a warning and a folded question,
/// and a footnote listed under it, in the split view.
pub fn scene_callouts_footnotes(s: &mut AppState) {
    scene_split_dark(s);
    if let Some(edit) = s.active_edit_mut() {
        let mut text = edit.text.clone();
        if let Some(p) = text.find("powered by **Rune**.") {
            text.insert_str(p + "powered by **Rune**".len(), "[^rune]");
        }
        if let Some(p) = text.find("\n\n## Quick Links") {
            text.insert_str(
                p,
                "\n\n> [!tip] Plain files, always\n> Every note is a `.md` file: open it in any editor, \
                 diff it, sync it.\n\n> [!warning] Back up the vault\n> Keep it in git or a synced \
                 folder; the editor writes straight to disk.\n\n> [!faq]- How do callouts work?\n> \
                 Start a quote with `[!note]`, `[!tip]`, `[!warning]`…",
            );
        }
        // Keep the note short enough that its footnotes show too.
        if let Some(p) = text.find("\n\n## Quick Links") {
            text.truncate(p);
        }
        text.push_str(
            "\n\nThe preview numbers footnotes in reading order[^order] and lists them below.\n\n\
             [^rune]: A GPU-rendered UI toolkit; the preview draws Markdown natively, with no webview.\n\
             [^order]: Hover a number to read its footnote, or click it to jump here.\n",
        );
        edit.replace_text_recorded(&text);
    }
    s.on_active_buffer_changed();
    // A picture only: the demo vault on disk keeps its note as it is.
    if let Some(idx) = s.kernel.buffers.active_index {
        s.kernel.buffers.buffers[idx].dirty = false;
    }
}

/// Smart paste: a web page's selection pasted into the Welcome note comes in as Markdown (a
/// heading, bold, a link, a table), and a URL pasted over "Rune" links it. Through the same
/// paste handler the editor calls.
pub fn scene_smart_paste(s: &mut AppState) {
    scene_split_dark(s);
    let at = |s: &mut AppState, find: &str, len: usize| {
        if let Some(edit) = s.active_edit_mut()
            && let Some(p) = edit.text.find(find)
        {
            edit.anchor = p;
            edit.focus = p + len;
        }
    };
    at(s, "**Rune**", 0);
    if let Some(edit) = s.active_edit_mut() {
        edit.anchor += 2;
        edit.focus = edit.anchor + 4;
    }
    s.smart_paste(&rune::ClipboardContent::new(
        "https://github.com/ognastack/rune",
    ));
    at(s, "\n\n## Quick Links", 0);
    let html = "<h3>Pricing at a glance</h3>\
        <p>Copied from <a href=\"/pricing\">acme.example</a>: the <b>Team</b> plan is the one most \
        companies pick, and <i>annual billing</i> saves 20%.</p>\
        <table><tr><th>Plan</th><th>Seats</th><th>Price</th></tr>\
        <tr><td>Starter</td><td>3</td><td>$0</td></tr>\
        <tr><td>Team</td><td>25</td><td>$49</td></tr>\
        <tr><td>Business</td><td>Unlimited</td><td>$199</td></tr></table>";
    let plain = "Pricing at a glance Copied from acme.example: the Team plan…";
    s.smart_paste(
        &rune::ClipboardContent::new(plain)
            .with_html(html)
            .with_url("https://acme.example/plans"),
    );
    // A picture only: the demo vault on disk keeps its note as it is.
    if let Some(idx) = s.kernel.buffers.active_index {
        s.kernel.buffers.buffers[idx].dirty = false;
    }
}

/// The slash menu, opened on a new line in the Welcome note and filtered by "li".
pub fn scene_slash_menu(s: &mut AppState) {
    scene_split_dark(s);
    s.kernel.config.view_mode = ViewMode::Editor;
    let typed = |s: &mut AppState, add: &str| {
        if let Some(edit) = s.active_edit_mut() {
            let at = edit.focus;
            let mut text = edit.text.clone();
            text.insert_str(at, add);
            edit.replace_text_recorded(&text);
            edit.focus = at + add.len();
            edit.anchor = edit.focus;
        }
        s.on_active_buffer_changed();
        s.update_slash_menu();
    };
    if let Some(edit) = s.active_edit_mut()
        && let Some(p) = edit.text.find("\n\n## Core Features")
    {
        edit.anchor = p;
        edit.focus = p;
    }
    typed(s, "\n\n");
    typed(s, "/");
    typed(s, "li");
    // A picture only: the demo vault on disk keeps its note as it is.
    if let Some(idx) = s.kernel.buffers.active_index {
        s.kernel.buffers.buffers[idx].dirty = false;
    }
}

pub fn scene_preview_rich(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Preview;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_find_replace(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.find.open = true;
    s.find.replace_open = true;
    s.find.query = TextEdit::new("Rune");
    s.find.replacement = TextEdit::new("Rune GPU");
    s.recompute_find_matches();
}

pub fn scene_quick_switcher(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::QuickSwitcher);
    s.palette.query = TextEdit::new("rend");
    s.palette.selected = 0;
}

pub fn scene_command_palette(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::CommandPalette);
    s.palette.query = TextEdit::new("reading");
    s.palette.selected = 0;
}

pub fn scene_vault_search(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Search;
    s.vault_search.query = TextEdit::new("Rune");
    s.trigger_vault_search();
}

pub fn scene_backlinks(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.layout.inspector_tab = InspectorTab::Backlinks;
    s.open_note(Path::new("Architecture.md"), None);
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_graph_local(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Editor;
    s.layout.sidebar_open = false;
    s.open_note(Path::new("Welcome.md"), None);
    s.open_graph_tab();
    s.set_graph_depth(2);
    s.settle_graph_now();
}

/// The whole demo vault's graph in its window (capture it with `--window win-1`).
pub fn scene_graph_vault(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.windows.registry = WindowRegistry::default();
    s.open_note(Path::new("Welcome.md"), None);
    s.open_vault_graph();
    s.settle_one_graph_now(doc_ui::state::graph::GraphWhich::Vault);
}

pub fn scene_mermaid(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Architecture.md"), None);
}

pub fn scene_local_image(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Design/Renderer.md"), None);
}

/// A vault file that isn't a note, shown in place of the editor.
fn show_file(s: &mut AppState, path: &str) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
    s.open_file(Path::new(path));
}

pub fn scene_file_table(s: &mut AppState) {
    show_file(s, "Research/editors.csv");
}

pub fn scene_file_code(s: &mut AppState) {
    show_file(s, "Scripts/word_count.py");
}

pub fn scene_file_image(s: &mut AppState) {
    show_file(s, "Design/badge.svg");
}

pub fn scene_plugin_inspector(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.layout.inspector_tab = InspectorTab::PluginSlot {
        plugin_id: "reading-stats".into(),
        slot_id: "stats-inspector".into(),
    };
}

pub fn scene_plugin_blocks(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Welcome.md"), None);

    let demo_blocks = "\
---
title: Plugin Preview Blocks
author: Doc Editor
status: live
tags: [wasm, plugins, renderer/svg]
---
# Plugin Preview Blocks

This note demonstrates YAML frontmatter, `#tags` (#architecture), and custom fenced blocks executed inside **wasmi** (`reading-stats/plugin.wasm`):

```callout tip
title: Sandboxed Wasm Callout
Custom callouts render as native Rune UI cards that automatically follow the active Dark/Light theme.
```

```sparkline
title: Weekly Vault Velocity (Wasm SVG)
18, 26, 22, 42, 54, 49, 71, 88
```

```doc-stats
```

- [x] Layer 1: File & Storage (`doc_storage`)
- [x] Layer 2: Markdown Pipeline (`doc_markdown`)
- [x] Layer 3: Headless Kernel (`doc_kernel`)
- [x] Layer 4: Wasm Plugin Host (`doc_plugin_host`)
- [ ] Write your own custom Wasm plugin!
";
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(demo_blocks);
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
    s.layout.inspector_tab = InspectorTab::PluginSlot {
        plugin_id: "reading-stats".into(),
        slot_id: "stats-inspector".into(),
    };
    s.sync_plugins_after_change();
}

pub fn scene_plugin_manager(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.plugin_manager_open = true;
}

pub fn scene_plugin_untrusted(s: &mut AppState) {
    load_demo_vault_with_trust(s, false);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
}

/// A shell session as the terminal panel shows it, replayed (no process runs).
fn terminal_scene(s: &mut AppState, theme: ThemeMode) {
    load_demo_vault(s);
    s.kernel.config.theme = theme;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    let p = "\x1b[32mdemo_vault\x1b[0m \x1b[2m$\x1b[0m ";
    let output = format!(
        "{p}ls\r\n\
         Architecture.md  \x1b[1;34mDesign\x1b[0m  \x1b[1;34mResearch\x1b[0m  \x1b[1;34mScripts\x1b[0m  Tasks.md  Welcome.md\r\n\
         {p}python3 Scripts/word_count.py .\r\n\
         \x20  \x1b[33m220\x1b[0m  Welcome.md\r\n\
         \x20  \x1b[33m137\x1b[0m  Architecture.md\r\n\
         \x20   \x1b[33m88\x1b[0m  Tasks.md\r\n\
         \x20   \x1b[33m66\x1b[0m  Design/Renderer.md\r\n\
         {p}"
    );
    s.terminal.push(doc_terminal::TerminalSession::replay(
        output.as_bytes(),
        100,
        // What fits the panel at the screenshot sizes on the first frame; later frames fit
        // the terminal to the panel.
        11,
        None,
    ));
    s.terminal.open = true;
    s.terminal.focused = true;
}

pub fn scene_terminal(s: &mut AppState) {
    terminal_scene(s, ThemeMode::Dark);
}

pub fn scene_terminal_light(s: &mut AppState) {
    terminal_scene(s, ThemeMode::Light);
}

fn agent_scene_base(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = false;
    s.layout.backlinks_open = true;
    s.layout.backlinks_ratio = 0.64;
    s.layout.inspector_tab = InspectorTab::Agent;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_agent_setup(s: &mut AppState) {
    agent_scene_base(s);
    s.kernel.config.agent.preset = Some("gemini".into());
    s.agent.detected = vec![None, Some("/usr/local/bin/gemini".into()), None];
}

/// The status bar's chip for files agents changed, with the agent panel closed.
pub fn scene_agent_changes(s: &mut AppState) {
    agent_scene_base(s);
    s.layout.backlinks_open = false;
    s.agent.changes.record(
        Path::new("Welcome.md"),
        Some("a\n".into()),
        "a\nb\nc\nd\n".into(),
    );
    s.agent.changes.record(
        Path::new("Research/Pricing.md"),
        None,
        "# Pricing\n\n- see [[Competitors]]\n".into(),
    );
}

pub fn scene_agent_session(s: &mut AppState) {
    use doc_agent::acp;
    agent_scene_base(s);
    s.agent.agent_name = Some("Gemini CLI".into());
    s.agent.status = doc_ui::AgentStatus::Working;
    let chunk = |t: &str| {
        acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
            acp::TextContent::new(t),
        )))
    };
    let tr = &mut s.agent.transcript;
    tr.notice("Gemini CLI is ready", false);
    tr.push_user(
        "Summarize this note and add a short TODO section at the end",
        vec!["Welcome.md".into()],
    );
    tr.apply_update(acp::SessionUpdate::Plan(acp::Plan::new(vec![
        acp::PlanEntry::new(
            "Read Welcome.md",
            acp::PlanEntryPriority::Medium,
            acp::PlanEntryStatus::Completed,
        ),
        acp::PlanEntry::new(
            "Draft the TODO section",
            acp::PlanEntryPriority::Medium,
            acp::PlanEntryStatus::InProgress,
        ),
    ])));
    tr.apply_update(chunk(
        "**Summary:** the note introduces the vault, its *wikilinks*, and the plugin system.\n\nI'll append a `## TODO` section with three items.",
    ));
    let root = s.kernel.agent_vault_root().unwrap_or_default();
    tr.apply_update(acp::SessionUpdate::ToolCall(
        acp::ToolCall::new("t1", "Edit Welcome.md")
            .kind(acp::ToolKind::Edit)
            .status(acp::ToolCallStatus::Completed)
            .content(vec![acp::ToolCallContent::Diff(
                acp::Diff::new(root.join("Welcome.md"), "a\nb\nc\nd\n").old_text("a\n".to_string()),
            )]),
    ));
    let perm = acp::RequestPermissionRequest::new(
        "s",
        acp::ToolCallUpdate::new(
            "t2",
            acp::ToolCallUpdateFields::new().title("Run `git status` in the vault".to_string()),
        ),
        vec![
            acp::PermissionOption::new("once", "Allow once", acp::PermissionOptionKind::AllowOnce),
            acp::PermissionOption::new(
                "always",
                "Always allow",
                acp::PermissionOptionKind::AllowAlways,
            ),
            acp::PermissionOption::new("no", "Reject", acp::PermissionOptionKind::RejectOnce),
        ],
    );
    tr.push_permission(acp::RequestId::Number(1), &perm);
    s.agent.changes.record(
        Path::new("Welcome.md"),
        Some("a\n".into()),
        "a\nb\nc\nd\n".into(),
    );
    s.agent
        .changes
        .record(Path::new("Ideas/Roadmap.md"), None, "x\ny\n".into());
}

/// Demo vault first, then other existing folders of this repository as stand-in vaults.
fn seed_recent_vaults(s: &mut AppState) {
    let Some(demo) = find_demo_vault_dir().and_then(|d| std::fs::canonicalize(d).ok()) else {
        return;
    };
    let mut recent = vec![demo.clone()];
    if let Some(repo) = demo.parent().and_then(Path::parent) {
        for name in ["docs", "examples", "packaging"] {
            let dir = repo.join(name);
            if dir.is_dir() {
                recent.push(dir);
            }
        }
    }
    s.kernel.config.recent_vaults = recent;
    s.refresh_recent_vaults();
}

fn vault_scene_base(s: &mut AppState) {
    load_demo_vault(s);
    seed_recent_vaults(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Files;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_vault_menu(s: &mut AppState) {
    vault_scene_base(s);
    s.vault_menu_open = true;
}

pub fn scene_vault_switcher(s: &mut AppState) {
    vault_scene_base(s);
    s.palette.mode = Some(PaletteMode::VaultSwitcher);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 1;
}

pub fn scene_vault_switcher_filtered(s: &mut AppState) {
    vault_scene_base(s);
    s.palette.mode = Some(PaletteMode::VaultSwitcher);
    s.palette.query = TextEdit::new("ex");
    s.palette.selected = 0;
}

pub fn scene_vault_change_confirm(s: &mut AppState) {
    vault_scene_base(s);
    let target = s.kernel.config.recent_vaults.get(1).cloned();
    s.dialogs.vault_change = target.map(|root| VaultChange::Open { root, note: None });
}

pub fn scene_vault_closed(s: &mut AppState) {
    vault_scene_base(s);
    s.close_vault();
}

/// The demo vault with a probe window on Welcome.md (capture it with `--window win-1`).
pub fn scene_window_probe(s: &mut AppState) {
    vault_scene_base(s);
    // Start from no windows, so the probe is `win-1` whatever the user's last vault restored.
    s.windows.registry = WindowRegistry::default();
    s.open_window(WindowContent::Probe {
        label: "Probe window".into(),
        note: Some("Welcome.md".into()),
    });
}

/// The probe window with a modal open. Modals are drawn in the window with focus; in a
/// headless run that is the window being captured, so `--window win-1` shows the modal in
/// the probe window and a capture of the main window shows it there.
pub fn scene_window_probe_modal(s: &mut AppState) {
    scene_window_probe(s);
    s.plugin_manager_open = true;
}

/// The probe window with the command palette open; capture small with `--window win-1`.
pub fn scene_window_probe_palette(s: &mut AppState) {
    scene_window_probe(s);
    s.palette.mode = Some(PaletteMode::CommandPalette);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 0;
}

/// The probe window with the New Vault dialog open; capture small with `--window win-1`.
pub fn scene_window_probe_new_vault(s: &mut AppState) {
    scene_window_probe(s);
    s.open_new_vault_dialog();
    s.set_new_vault_parent(std::path::PathBuf::from("/Users/you/Documents/Doc Editor"));
    if let Some(dialog) = &mut s.dialogs.new_vault {
        dialog.name = TextEdit::new("Thesis");
    }
}

/// An editor window on a note with no open tab, in Split; capture with `--window win-1`.
pub fn scene_note_viewer(s: &mut AppState) {
    vault_scene_base(s);
    s.windows.registry = WindowRegistry::default();
    s.open_note_window(Path::new("Design/Renderer.md"));
}

/// A viewer window on the note open in the active tab, in the light theme.
pub fn scene_note_viewer_light(s: &mut AppState) {
    vault_scene_base(s);
    s.kernel.config.theme = ThemeMode::Light;
    s.windows.registry = WindowRegistry::default();
    s.open_note_window(Path::new("Welcome.md"));
}

/// The sample plugin's window slot, following the active note; capture with `--window win-1`.
pub fn scene_plugin_window(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    s.open_plugin_window("reading-stats", "stats-window");
}

/// A note in its own window, in Split mode, with the formatting toolbar; the cursor is on a
/// heading, so H1 shows as on. Capture with `--window win-1`.
pub fn scene_note_window_toolbar(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    if let Some(key) = s.open_note_window(Path::new("Welcome.md")) {
        s.sync_window_editors();
        s.set_window_mode(&key, ViewMode::Split);
        if let Some(edit) = s.window_edit_mut(&key) {
            edit.anchor = 4;
            edit.focus = 4;
        }
    }
}

/// The drawing window with a small sketch: boxes, arrows, an ellipse and pen strokes in a
/// few colours, the rectangle tool and blue chosen.
pub fn scene_drawing_window(s: &mut AppState) {
    use doc_ui::state::drawing::{Drawing, Item, PALETTE, PadTool, Tool};
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    let shape = |tool: Tool, pts: &[[f32; 2]], color: usize, width: f32, fill: bool| {
        let mut it = Item::new(tool, pts[0], PALETTE[color].1, width, fill);
        for p in &pts[1..] {
            it.extend(*p);
        }
        it
    };
    let mut d = Drawing::default();
    // Three steps, left to right, with arrows between them.
    d.items.push(shape(
        Tool::Rect,
        &[[80.0, 220.0], [260.0, 330.0]],
        6,
        4.0,
        true,
    ));
    d.items.push(shape(
        Tool::Rect,
        &[[390.0, 220.0], [570.0, 330.0]],
        5,
        4.0,
        true,
    ));
    d.items.push(shape(
        Tool::Ellipse,
        &[[700.0, 205.0], [890.0, 345.0]],
        7,
        4.0,
        true,
    ));
    d.items.push(shape(
        Tool::Arrow,
        &[[270.0, 275.0], [380.0, 275.0]],
        0,
        4.0,
        false,
    ));
    d.items.push(shape(
        Tool::Arrow,
        &[[580.0, 275.0], [690.0, 275.0]],
        0,
        4.0,
        false,
    ));
    // A loop back underneath, drawn by hand.
    let mut back = Vec::new();
    for i in 0..=40 {
        let t = i as f32 / 40.0;
        let x = 795.0 - t * 625.0;
        let y = 360.0 + (t * std::f32::consts::PI).sin() * 110.0 + (t * 23.0).sin() * 2.0;
        back.push([x, y]);
    }
    d.items.push(shape(Tool::Pen, &back, 3, 4.0, false));
    d.items.push(shape(
        Tool::Arrow,
        &[[200.0, 380.0], [170.0, 345.0]],
        3,
        4.0,
        false,
    ));
    // A sun in the corner, and an underline.
    let mut sun = Vec::new();
    for i in 0..=48 {
        let a = i as f32 / 48.0 * std::f32::consts::TAU;
        sun.push([110.0 + 38.0 * a.cos(), 100.0 + 38.0 * a.sin()]);
    }
    d.items.push(shape(Tool::Pen, &sun, 4, 8.0, false));
    for i in 0..8 {
        let a = i as f32 / 8.0 * std::f32::consts::TAU;
        let (c, s2) = (a.cos(), a.sin());
        d.items.push(shape(
            Tool::Line,
            &[
                [110.0 + 52.0 * c, 100.0 + 52.0 * s2],
                [110.0 + 66.0 * c, 100.0 + 66.0 * s2],
            ],
            4,
            4.0,
            false,
        ));
    }
    d.items.push(shape(
        Tool::Line,
        &[[390.0, 120.0], [570.0, 120.0]],
        2,
        8.0,
        false,
    ));
    let key = s.show_drawing_unsaved(Path::new("Drawings/Plan sketch.svg"), d);
    s.set_drawing_tool(&key, PadTool::Draw(Tool::Rect));
    s.set_drawing_color(&key, PALETTE[6].1);
}

/// A drawing in a note: the sketch saved and linked under the Welcome note's intro, shown
/// in the preview. Runs on a copy of the demo vault (the drawing is a real file).
pub fn scene_drawing_in_note(s: &mut AppState) {
    scene_drawing_window(s);
    let Some(drawing) = s
        .windows
        .drawing_pads
        .values()
        .next()
        .map(|p| p.canvas.borrow().drawing.clone())
    else {
        return;
    };
    let Some(src) = find_demo_vault_dir() else {
        return;
    };
    // One fixed folder, emptied first, so runs leave one copy behind at most.
    let copy = std::env::temp_dir().join("doc-editor-drawing-scene");
    let _ = std::fs::remove_dir_all(&copy);
    if copy_dir(&src, &copy).is_err() {
        return;
    }
    s.windows.registry = WindowRegistry::default();
    s.windows.drawing_pads.clear();
    if let Ok(canonical) = std::fs::canonicalize(&copy) {
        s.kernel.config.set_vault_trusted(&canonical, true);
    }
    s.open_vault_path(copy);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = false;
    s.open_note(Path::new("Welcome.md"), None);
    let Ok(file) = s.kernel.create_drawing(&drawing) else {
        return;
    };
    if let Some(edit) = s.active_edit_mut() {
        let at = edit.text.find("\n\n> Plain").unwrap_or(0);
        let link = format!("\n\n![Drawing]({})", file.display()).replace(' ', "%20");
        let text = format!("{}{link}{}", &edit.text[..at], &edit.text[at..]);
        edit.replace_text_recorded(&text);
        edit.anchor = 0;
        edit.focus = 0;
    }
    s.on_active_buffer_changed();
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The diagram window on the demo vault's architecture diagram, beside its live drawing.
pub fn scene_diagram_window(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Architecture.md"), None);
    s.windows.registry = WindowRegistry::default();
    s.open_diagram_window(Path::new("Architecture.md"), 0);
}

/// The diagram window after adding a decision and a step from the Add row.
pub fn scene_diagram_window_items(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Architecture.md"), None);
    s.windows.registry = WindowRegistry::default();
    if let Some(key) = s.open_diagram_window(Path::new("Architecture.md"), 0) {
        s.apply_diagram_template(&key, 0);
        if let Some(edit) = s.diagram_edit_mut(&key) {
            edit.focus = edit.text.len();
            edit.anchor = edit.focus;
        }
        s.add_diagram_item(&key, 5);
        s.add_diagram_item(&key, 2);
    }
}

/// The diagram window with the Bar Chart template and a line series added over it.
pub fn scene_diagram_window_chart(s: &mut AppState) {
    scene_diagram_window(s);
    let key = s.windows.registry.entries()[0].key.clone();
    let bar = AppState::diagram_template_named("Bar Chart").unwrap_or(0);
    s.apply_diagram_template(&key, bar);
    if let Some(edit) = s.diagram_edit_mut(&key) {
        edit.text.push_str("\n    line [40, 58, 85, 104]");
        edit.focus = edit.text.len();
        edit.anchor = edit.focus;
    }
}

/// The diagram window with the Quadrant template, in light.
pub fn scene_diagram_window_quadrant(s: &mut AppState) {
    scene_diagram_window(s);
    s.kernel.config.theme = ThemeMode::Light;
    let key = s.windows.registry.entries()[0].key.clone();
    let quadrant = AppState::diagram_template_named("Quadrant").unwrap_or(0);
    s.apply_diagram_template(&key, quadrant);
}

/// The diagram window with a source that can't be drawn: it says why.
pub fn scene_diagram_window_error(s: &mut AppState) {
    scene_diagram_window(s);
    let key = s.windows.registry.entries()[0].key.clone();
    if let Some(edit) = s.diagram_edit_mut(&key) {
        edit.text = "kanban\n  Todo\n    Write the plan".into();
    }
}

/// The diagram window after a template was picked (a sequence diagram), in light.
pub fn scene_diagram_window_light(s: &mut AppState) {
    scene_diagram_window(s);
    s.kernel.config.theme = ThemeMode::Light;
    let key = s.windows.registry.entries()[0].key.clone();
    s.apply_diagram_template(&key, 1);
}

/// The template picker in a vault with no templates: it offers the examples.
pub fn scene_template_picker(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::TemplatePicker);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 0;
}

/// The name prompt for a note from a template.
pub fn scene_note_from_template(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.open_new_item_dialog(doc_ui::NewItemKind::Note, Some("Research".into()));
    if let Some(prompt) = &mut s.tree.new_item {
        prompt.template = Some("Templates/Competitor.md".into());
        prompt.template_folder = Some("Competitors".into());
        prompt.input = TextEdit::new("Acme Corp");
    }
}

/// A research board: a property table over competitor notes (indexed only, never written).
pub fn scene_property_table(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = false;
    s.layout.backlinks_open = false;
    for (name, body) in [
        (
            "Acme",
            "website: acme.example\nsegment: Enterprise\npricing: 49\nstatus: open",
        ),
        (
            "Globex",
            "website: globex.example\nsegment: Mid-market\npricing: 120\nstatus: closed",
        ),
        (
            "Initech",
            "website: initech.example\nsegment: SMB\npricing: 9\nstatus: open",
        ),
        (
            "Umbrella",
            "website: umbrella.example\nsegment: Enterprise\npricing: 75\nstatus: open",
        ),
        ("Hooli", "segment: Enterprise\nstatus: watching"),
    ] {
        s.kernel.index.upsert_note(
            format!("Competitors/{name}.md").into(),
            &format!("---\n{body}\ntags: [competitor]\n---\n# {name}\n"),
        );
    }
    s.open_note(Path::new("Welcome.md"), None);
    let board = "\
# Competitor Board

Open competitors with a known price, most expensive first.

```table
from: #competitor
columns: name, segment, pricing, website
where: status = open and pricing exists
sort: pricing desc
```

Everything in the folder, with every property:

```table
from: Competitors
```
";
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(board);
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
}

/// The Tags panel in the sidebar, one tag open, and the inspector's Outline of a long note.
pub fn scene_outline_tags(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Editor;
    for (path, text) in [
        (
            "Competitors/Acme.md",
            "---\ntags: [competitor, pricing]\n---\n",
        ),
        (
            "Competitors/Globex.md",
            "---\ntags: [competitor]\n---\n#competitor/enterprise",
        ),
        (
            "Competitors/Initech.md",
            "---\ntags: [competitor/smb]\n---\n",
        ),
        (
            "Interviews/Dana.md",
            "#interview #customer/churned #pricing",
        ),
        ("Interviews/Lee.md", "#interview #customer/active"),
        ("Interviews/Sam.md", "#interview #customer/active #idea"),
        ("Ideas/Usage pricing.md", "#idea #pricing"),
        ("Meetings/2026-12-18 Pricing review.md", "#meeting #pricing"),
    ] {
        s.kernel.index.upsert_note(path.into(), text);
    }
    s.open_note(Path::new("Welcome.md"), None);
    let note = "\
# Market Research

Where the team plan stands against the competition, and what to change.

## Questions
What do teams pay for today, and what makes them switch?

## Competitors
### Acme
Raised the team plan 20% in December.
### Globex
Enterprise only; no self-serve plan.
### Initech
Cheapest, and small teams love it.

## Interviews
### What churned customers said
### What active customers said

## Pricing options
### Per seat
### Usage based

## Next steps
- [ ] Share with the team #pricing
";
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(note);
        let at = note.find("### Globex").unwrap_or(0) + 4;
        edit.anchor = at;
        edit.focus = at;
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Tags;
    s.refresh_tags_panel();
    s.tags_panel.open.insert("customer".into());
    s.layout.backlinks_open = true;
    s.layout.inspector_tab = InspectorTab::Outline;
}

/// Charts from notes' properties and from a CSV file in the vault, in Split view.
pub fn scene_data_charts(s: &mut AppState) {
    scene_property_table(s);
    let board = "\
# Market Charts

```chart
type: bar
title: Price by competitor
from: #competitor
where: pricing exists
x: name
y: pricing
sort: pricing desc
```

```chart
type: pie
title: Competitors by segment
from: Competitors
x: segment
```

```chart
type: line
title: Signups and churn
data: Research/signups.csv
x: month
```
";
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(board);
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
}

/// The quick-capture window with a draft typed in; capture with `--window win-1`.
pub fn scene_quick_capture(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    s.open_quick_capture();
    s.capture.draft =
        TextEdit::new("Acme raised prices 20% on the team plan\nhttps://acme.example/pricing");
}

/// Source notes in the demo vault, for the clipping scenes.
fn index_demo_sources(s: &mut AppState) {
    for (name, title, site, url, clipped) in [
        (
            "Acme raises team prices",
            "Acme raises team prices by 20%",
            "Tech News",
            "https://technews.example/2026/acme-prices",
            "2026-12-18",
        ),
        (
            "State of note-taking 2026",
            "The State of Note-Taking 2026",
            "Research Weekly",
            "https://research.example/notes-2026",
            "2026-12-02",
        ),
        (
            "Globex pricing page",
            "Pricing | Globex",
            "Globex",
            "https://globex.example/pricing",
            "2026-11-21",
        ),
    ] {
        s.kernel.index.upsert_note(
            format!("Sources/{name}.md").into(),
            &format!(
                "---\nurl: \"{url}\"\ntitle: \"{title}\"\nsite: \"{site}\"\nclipped: \"{clipped}\"\ntags: [source]\n---\n# {title}\n"
            ),
        );
    }
}

/// "Clip Web Page…" while the page downloads.
pub fn scene_clip_web_page(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    let url = "https://technews.example/2026/acme-prices";
    let mut dialog = ClipDialog::new(ClipMode::Page, url);
    dialog.downloading = Some(url.into());
    s.dialogs.clip = Some(dialog);
}

/// "Clip Web Page…" explaining why a page couldn't be clipped.
pub fn scene_clip_error(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Light;
    s.open_note(Path::new("Welcome.md"), None);
    let mut dialog = ClipDialog::new(ClipMode::Page, "https://intranet.example/report.pdf");
    dialog.error = Some("Not clipped: that address is not a web page (application/pdf)".into());
    s.dialogs.clip = Some(dialog);
}

/// "Paste as Clipping" asking where the copied text came from.
pub fn scene_paste_clipping(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.open_selection_clip(
        "<p>Copied text</p>".into(),
        "https://globex.example/pricing",
    );
}

/// "Cite Source…" listing the vault's source notes, newest first.
pub fn scene_cite_source(s: &mut AppState) {
    load_demo_vault(s);
    index_demo_sources(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::SourcePicker);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 0;
}

/// A sources note: a live table of the clipped pages.
pub fn scene_sources_table(s: &mut AppState) {
    load_demo_vault(s);
    index_demo_sources(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Preview;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(doc_storage::SOURCES_NOTE_TEXT);
    }
    s.on_active_buffer_changed();
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
}

/// The "New Vault…" dialog over the welcome screen, with a name typed in. The location is
/// fixed so the scene looks the same on every machine.
pub fn scene_new_vault(s: &mut AppState) {
    vault_scene_base(s);
    s.close_vault();
    s.open_new_vault_dialog();
    s.set_new_vault_parent(std::path::PathBuf::from("/Users/you/Documents/Doc Editor"));
    if let Some(dialog) = &mut s.dialogs.new_vault {
        dialog.name = TextEdit::new("Thesis");
    }
}

/// The "New Vault…" dialog explaining why a name can't be used.
pub fn scene_new_vault_error(s: &mut AppState) {
    scene_new_vault(s);
    if let Some(dialog) = &mut s.dialogs.new_vault {
        dialog.name = TextEdit::new("Thesis/Draft");
    }
}

pub const SCENES: &[(&str, fn(&mut AppState))] = &[
    ("agent-setup", scene_agent_setup),
    ("agent-session", scene_agent_session),
    ("agent-changes", scene_agent_changes),
    ("welcome", scene_welcome),
    ("split-dark", scene_split_dark),
    ("split-light", scene_split_light),
    ("table-editor", scene_table_editor),
    ("slash-menu", scene_slash_menu),
    ("callouts-footnotes", scene_callouts_footnotes),
    ("smart-paste", scene_smart_paste),
    ("preview-rich", scene_preview_rich),
    ("find-replace", scene_find_replace),
    ("quick-switcher", scene_quick_switcher),
    ("command-palette", scene_command_palette),
    ("vault-search", scene_vault_search),
    ("backlinks", scene_backlinks),
    ("graph-local", scene_graph_local),
    ("graph-vault", scene_graph_vault),
    ("mermaid", scene_mermaid),
    ("local-image", scene_local_image),
    ("file-table", scene_file_table),
    ("file-code", scene_file_code),
    ("file-image", scene_file_image),
    ("plugin-inspector", scene_plugin_inspector),
    ("plugin-blocks", scene_plugin_blocks),
    ("plugin-manager", scene_plugin_manager),
    ("plugin-untrusted", scene_plugin_untrusted),
    ("vault-menu", scene_vault_menu),
    ("vault-switcher", scene_vault_switcher),
    ("vault-switcher-filtered", scene_vault_switcher_filtered),
    ("vault-change-confirm", scene_vault_change_confirm),
    ("vault-closed", scene_vault_closed),
    ("window-probe", scene_window_probe),
    ("window-probe-modal", scene_window_probe_modal),
    ("window-probe-palette", scene_window_probe_palette),
    ("window-probe-new-vault", scene_window_probe_new_vault),
    ("note-viewer", scene_note_viewer),
    ("note-viewer-light", scene_note_viewer_light),
    ("plugin-window", scene_plugin_window),
    ("note-window-toolbar", scene_note_window_toolbar),
    ("diagram-window", scene_diagram_window),
    ("drawing-window", scene_drawing_window),
    ("drawing-in-note", scene_drawing_in_note),
    ("diagram-window-error", scene_diagram_window_error),
    ("diagram-window-items", scene_diagram_window_items),
    ("diagram-window-chart", scene_diagram_window_chart),
    ("diagram-window-quadrant", scene_diagram_window_quadrant),
    ("diagram-window-light", scene_diagram_window_light),
    ("template-picker", scene_template_picker),
    ("note-from-template", scene_note_from_template),
    ("quick-capture", scene_quick_capture),
    ("property-table", scene_property_table),
    ("outline-tags", scene_outline_tags),
    ("data-charts", scene_data_charts),
    ("new-vault", scene_new_vault),
    ("new-vault-error", scene_new_vault_error),
    ("clip-web-page", scene_clip_web_page),
    ("clip-error", scene_clip_error),
    ("paste-clipping", scene_paste_clipping),
    ("cite-source", scene_cite_source),
    ("sources-table", scene_sources_table),
    ("terminal", scene_terminal),
    ("terminal-light", scene_terminal_light),
];
