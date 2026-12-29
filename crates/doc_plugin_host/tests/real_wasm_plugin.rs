use std::path::{Path, PathBuf};

use doc_kernel::{PluginRuntime, WorkspaceKernel};
use doc_markdown::{BlockReplacement, parse_fenced_blocks};
use doc_plugin_api::{
    BlockRenderOutput, PluginEffect, PluginResponse, PluginStatus, SlotLocation, UiNode,
};
use doc_plugin_host::PluginManager;

fn demo_vault_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/demo_vault")
}

#[test]
fn real_wasm_reading_stats_plugin_end_to_end() {
    let mut kernel = WorkspaceKernel::default();
    kernel.open_local_vault(demo_vault_path(), None).unwrap();
    kernel.open_note(Path::new("Welcome.md")).unwrap();

    let mut mgr = PluginManager::new();
    mgr.reload_plugins(&mut kernel);

    // 0. By default, untrusted vaults start in Restricted Mode (PendingTrust — Wasm NOT executed!)
    let untrusted = mgr.list_plugins();
    let pending_info = untrusted
        .iter()
        .find(|p| p.manifest.id == "reading-stats")
        .expect("reading-stats discovered in restricted mode");
    assert_eq!(pending_info.status, PluginStatus::PendingTrust);
    assert!(
        kernel
            .commands
            .get("reading-stats.insert-summary")
            .is_none()
    );
    assert!(kernel.slots.all().is_empty());

    // 1. Explicitly trusting the vault compiles and activates the Wasm plugin
    let root = kernel.vault_root().unwrap().to_path_buf();
    kernel.config.set_vault_trusted(&root, true);
    mgr.reload_plugins(&mut kernel);

    let plugins = mgr.list_plugins();
    let stats_info = plugins
        .iter()
        .find(|p| p.manifest.id == "reading-stats")
        .expect("reading-stats wasm plugin discovered");
    assert_eq!(stats_info.status, PluginStatus::Active);
    assert_eq!(stats_info.source_label, "Vault");

    // 2. Dynamic command was registered and executes inside wasmi (including host_call ListNotes!)
    assert!(
        kernel
            .commands
            .get("reading-stats.insert-summary")
            .is_some()
    );
    let cmd_resp = mgr
        .execute_command("reading-stats.insert-summary", &mut kernel)
        .expect("command executed");
    match cmd_resp {
        PluginResponse::CommandResult { message, effects } => {
            assert_eq!(message.as_deref(), Some("Inserted reading time summary"));
            assert_eq!(effects.len(), 1);
            match &effects[0] {
                PluginEffect::InsertText { text } => {
                    assert!(text.contains("Reading Summary:"));
                    assert!(text.contains("Vault: 4 notes"), "got: {text}");
                }
                other => panic!("expected InsertText effect, got {other:?}"),
            }
        }
        other => panic!("unexpected command response: {other:?}"),
    }

    // 3. Custom ```callout, ```doc-stats, and ```sparkline (SVG) fenced blocks render inside wasmi
    let sample_md = "\
---
title: Plugin Demo
tags: [wasm, architecture]
---
# Plugin Demo

Notes with #svg-blocks.

```callout tip
title: Sandboxed Wasm
This callout card was produced by reading-stats/plugin.wasm inside wasmi!
```

```doc-stats
```

```sparkline
title: Velocity
10, 25, 20, 40, 60
```
";
    let blocks = parse_fenced_blocks(sample_md);
    assert_eq!(blocks.len(), 3);

    let callout_rep = mgr
        .render_block(&blocks[0], "Welcome.md", &kernel)
        .expect("callout block handled by wasm");
    let BlockReplacement::Custom {
        plugin_id, payload, ..
    } = callout_rep
    else {
        panic!("expected custom block output");
    };
    assert_eq!(plugin_id, "reading-stats");
    let parsed_callout: BlockRenderOutput = serde_json::from_value(payload).unwrap();
    assert!(matches!(
        parsed_callout,
        BlockRenderOutput::Ui {
            node: UiNode::Card {
                title: Some(ref t),
                ..
            }
        } if t == "Sandboxed Wasm"
    ));

    let stats_rep = mgr
        .render_block(&blocks[1], "Welcome.md", &kernel)
        .expect("doc-stats block handled by wasm");
    assert!(matches!(stats_rep, BlockReplacement::Custom { .. }));

    let spark_rep = mgr
        .render_block(&blocks[2], "Welcome.md", &kernel)
        .expect("sparkline SVG block handled by wasm");
    let BlockReplacement::Custom {
        payload: spark_payload,
        ..
    } = spark_rep
    else {
        panic!("expected custom SVG block");
    };
    let parsed_svg: BlockRenderOutput = serde_json::from_value(spark_payload).unwrap();
    assert!(matches!(
        parsed_svg,
        BlockRenderOutput::Svg {
            ref svg,
            caption: Some(ref cap),
        } if svg.contains("<svg") && svg.contains("<polyline") && cap.contains("Velocity")
    ));
    let BlockRenderOutput::Svg { svg, .. } = parsed_svg else {
        unreachable!()
    };
    assert!(
        svg.contains("#a78bfa"),
        "no theme yet: the plugin's own colours"
    );

    // With the app's theme published, the sparkline takes its colours (`get_theme_tokens`).
    let mut tokens = doc_plugin_api::ThemeTokens {
        schema: doc_plugin_api::THEME_TOKENS_SCHEMA,
        mode: "light".into(),
        ..Default::default()
    };
    tokens.colors.accent = "#123456".into();
    tokens.colors.accent_solid = "#234567".into();
    tokens.colors.raised = "not a colour\"/><script/>".into();
    kernel.plugin_look.tokens = Some(std::sync::Arc::new(tokens));
    let Some(BlockReplacement::Custom { payload, .. }) =
        mgr.render_block(&blocks[2], "Welcome.md", &kernel)
    else {
        panic!("expected custom SVG block");
    };
    let Ok(BlockRenderOutput::Svg { svg, .. }) = serde_json::from_value(payload) else {
        panic!("expected SVG");
    };
    assert!(
        svg.contains("stroke=\"#123456\"") && svg.contains("#234567"),
        "{svg}"
    );
    assert!(!svg.contains("script"), "only hex colours go into the SVG");

    // Also verify NoteSnapshot exposes parsed YAML frontmatter & inline #tags to plugins
    kernel.update_active_content_with(sample_md.to_string(), 0, 0, |_| None);
    let snap = kernel.active_note_snapshot().expect("active note snapshot");
    assert_eq!(snap.tags, vec!["architecture", "svg-blocks", "wasm"]);
    assert_eq!(
        snap.frontmatter.get("title"),
        Some(&serde_json::json!("Plugin Demo"))
    );

    // 4. Inspector tab & status bar right slots are populated with live UiNode trees
    let inspector_slots = kernel.slots.by_location(SlotLocation::InspectorTab);
    assert_eq!(inspector_slots.len(), 1);
    assert_eq!(inspector_slots[0].title, "Stats");
    assert!(inspector_slots[0].rendered.is_some());

    let pill_slots = kernel.slots.by_location(SlotLocation::StatusBarRight);
    assert_eq!(pill_slots.len(), 1);
    assert!(matches!(
        pill_slots[0].rendered,
        Some(UiNode::Badge { ref label, .. }) if label.contains("min read")
    ));

    // 5. Clicking the inspector's "Insert Reading Summary" button dispatches back into Wasm
    let ui_resp = mgr
        .handle_ui_action(
            "reading-stats",
            "stats-inspector",
            "insert_summary",
            None,
            &mut kernel,
        )
        .expect("ui action handled");
    assert!(matches!(ui_resp, PluginResponse::CommandResult { .. }));

    // 5b. The window slot is registered and rendered, and both the command and the
    //     inspector's "Open in Window" button ask for it
    let window_slots = kernel.slots.by_location(SlotLocation::Window);
    assert_eq!(window_slots.len(), 1);
    assert_eq!(window_slots[0].slot_id, "stats-window");
    assert_eq!(window_slots[0].title, "Reading Stats");
    assert!(window_slots[0].rendered.is_some());
    let open_window = PluginEffect::OpenWindow {
        slot_id: "stats-window".into(),
    };
    let cmd_resp = mgr
        .execute_command("reading-stats.open-window", &mut kernel)
        .expect("open-window command executed");
    assert!(matches!(
        cmd_resp,
        PluginResponse::CommandResult { ref effects, .. } if effects == &[open_window.clone()]
    ));
    let ui_resp = mgr
        .handle_ui_action(
            "reading-stats",
            "stats-inspector",
            "open_window",
            None,
            &mut kernel,
        )
        .expect("ui action handled");
    assert!(matches!(
        ui_resp,
        PluginResponse::CommandResult { ref effects, .. } if effects == &[open_window]
    ));

    // 6. Revoking vault trust immediately unregisters commands & slots and drops the Wasm instance
    kernel.config.set_vault_trusted(&root, false);
    mgr.reload_plugins(&mut kernel);
    assert!(
        kernel
            .commands
            .get("reading-stats.insert-summary")
            .is_none()
    );
    assert!(kernel.slots.all().is_empty());
    assert_eq!(
        mgr.list_plugins()
            .iter()
            .find(|p| p.manifest.id == "reading-stats")
            .unwrap()
            .status,
        PluginStatus::PendingTrust
    );
}
