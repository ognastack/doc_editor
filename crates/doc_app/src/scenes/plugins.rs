//! Plugins: the inspector, blocks, manager, untrusted vaults and plugin windows.

use super::*;

pub fn scene_plugin_inspector(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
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
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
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
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.plugin_manager_open = true;
}

pub fn scene_plugin_untrusted(s: &mut AppState) {
    load_demo_vault_with_trust(s, false);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
}

/// The sample plugin's window slot, following the active note; capture with `--window win-1`.
pub fn scene_plugin_window(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    s.open_plugin_window("reading-stats", "stats-window");
}

pub(super) const SCENES: &[Scene] = &[
    ("plugin-inspector", scene_plugin_inspector),
    ("plugin-blocks", scene_plugin_blocks),
    ("plugin-manager", scene_plugin_manager),
    ("plugin-untrusted", scene_plugin_untrusted),
    ("plugin-window", scene_plugin_window),
];
