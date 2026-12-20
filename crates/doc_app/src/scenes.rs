use std::path::Path;

use doc_plugin_host::PluginManager;
use doc_storage::config::{ThemeMode, ViewMode};
use doc_ui::{AppState, InspectorTab, PaletteMode, SidebarMode, find_demo_vault_dir};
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
        s.open_vault_path(dir);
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
    s.sidebar_open = true;
    s.sidebar_mode = SidebarMode::Files;
    s.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_split_light(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Light;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.sidebar_mode = SidebarMode::Files;
    s.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_preview_rich(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Preview;
    s.sidebar_open = true;
    s.backlinks_open = true;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_find_replace(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.find_open = true;
    s.find_replace_open = true;
    s.find_query = TextEdit::new("Rune");
    s.replace_query = TextEdit::new("Rune GPU");
    s.recompute_find_matches();
}

pub fn scene_quick_switcher(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette = Some(PaletteMode::QuickSwitcher);
    s.palette_query = TextEdit::new("rend");
    s.palette_selected = 0;
}

pub fn scene_command_palette(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.open_note(Path::new("Welcome.md"), None);
    s.palette = Some(PaletteMode::CommandPalette);
    s.palette_query = TextEdit::new("reading");
    s.palette_selected = 0;
}

pub fn scene_vault_search(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.sidebar_mode = SidebarMode::Search;
    s.vault_search_query = TextEdit::new("Rune");
    s.trigger_vault_search();
}

pub fn scene_backlinks(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.backlinks_open = true;
    s.inspector_tab = InspectorTab::Backlinks;
    s.open_note(Path::new("Architecture.md"), None);
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_mermaid(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.backlinks_open = true;
    s.open_note(Path::new("Architecture.md"), None);
}

pub fn scene_local_image(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.backlinks_open = true;
    s.open_note(Path::new("Design/Renderer.md"), None);
}

pub fn scene_plugin_inspector(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.backlinks_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.inspector_tab = InspectorTab::PluginSlot {
        plugin_id: "reading-stats".into(),
        slot_id: "stats-inspector".into(),
    };
}

pub fn scene_plugin_blocks(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.backlinks_open = true;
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
    s.inspector_tab = InspectorTab::PluginSlot {
        plugin_id: "reading-stats".into(),
        slot_id: "stats-inspector".into(),
    };
    s.sync_plugins_after_change();
}

pub fn scene_plugin_manager(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.plugin_manager_open = true;
}

pub fn scene_plugin_untrusted(s: &mut AppState) {
    load_demo_vault_with_trust(s, false);
    s.kernel.config.theme = ThemeMode::Dark;
    s.kernel.config.view_mode = ViewMode::Split;
    s.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
}

pub const SCENES: &[(&str, fn(&mut AppState))] = &[
    ("welcome", scene_welcome),
    ("split-dark", scene_split_dark),
    ("split-light", scene_split_light),
    ("preview-rich", scene_preview_rich),
    ("find-replace", scene_find_replace),
    ("quick-switcher", scene_quick_switcher),
    ("command-palette", scene_command_palette),
    ("vault-search", scene_vault_search),
    ("backlinks", scene_backlinks),
    ("mermaid", scene_mermaid),
    ("local-image", scene_local_image),
    ("plugin-inspector", scene_plugin_inspector),
    ("plugin-blocks", scene_plugin_blocks),
    ("plugin-manager", scene_plugin_manager),
    ("plugin-untrusted", scene_plugin_untrusted),
];
