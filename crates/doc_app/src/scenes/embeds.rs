//! Embeds of notes, heading sections and blocks (`![[Note#Heading]]`, `![[Note#^id]]`).

use super::*;

/// Give note `rel` the text `edit(text)` in its buffer, as if typed and not saved yet (the
/// demo vault is read-only to scenes), and leave the buffer clean-looking.
pub(super) fn set_buffer(s: &mut AppState, rel: &str, edit: impl FnOnce(String) -> String) {
    s.open_note(Path::new(rel), None);
    let Some(text) = s.active_edit_mut().map(|e| e.text.clone()) else {
        return;
    };
    let text = edit(text);
    if let Some(edit) = s.active_edit_mut() {
        edit.replace_text(&text);
    }
    s.on_active_buffer_changed();
    s.poll_note_updates(true);
    if let Some(buf) = s.kernel.buffers.active_mut() {
        buf.dirty = false;
    }
}

fn embed_base(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = false;
    s.layout.backlinks_open = false;
    super::modern::light_if_asked(s);
}

/// A note embedding a heading's section, a whole note and a block (from an open note with a
/// block ID), with a missing heading and a self-embed saying why they show nothing.
pub fn scene_embed_note(s: &mut AppState) {
    embed_base(s);
    set_buffer(s, "Tasks.md", |t| {
        t.replace(
            "integrates cleanly with undo history and auto-save.",
            "integrates cleanly with undo history and auto-save. ^sync-rule",
        )
    });
    set_buffer(s, "Welcome.md", |_| {
        "\
# Release Brief

The rule every preview follows, straight from the checklist:

![[Tasks#^sync-rule]]

Still to write, and a slip:

![[Architecture#Testing]]

![[Welcome]]

How an edit reaches the disk:

![[Architecture#Data Flow]]

![[Design/Renderer]]
"
        .to_owned()
    });
}

/// A long embed, folded after its first lines, with "Show all".
pub fn scene_embed_long(s: &mut AppState) {
    embed_base(s);
    set_buffer(s, "Tasks.md", |_| {
        let mut t = String::from("# Interview Notes\n\n");
        for (i, who) in [
            "Dana", "Lee", "Sam", "Ari", "Kim", "Noor", "Jo", "Max", "Ivy", "Ren", "Pat", "Uma",
            "Teo", "Zoe", "Eli", "Bo", "Cy", "Di", "Ed", "Flo",
        ]
        .iter()
        .enumerate()
        {
            t.push_str(&format!(
                "- **{who}** (call {}): wants faster search and shared folders.\n\n",
                i + 1
            ));
        }
        t
    });
    set_buffer(s, "Welcome.md", |_| {
        "# Research Summary\n\nEvery interview so far:\n\n![[Tasks]]\n\nNext: sort them by theme.\n"
            .to_owned()
    });
}

/// An embed of a web clip: its card names the site it came from.
pub fn scene_embed_clip(s: &mut AppState) {
    embed_base(s);
    set_buffer(s, "Tasks.md", |_| {
        "\
---
url: \"https://technews.example/2026/acme-prices\"
title: \"Acme raises team prices by 20%\"
site: \"Tech News\"
clipped: \"2026-12-18\"
tags: [source]
---
# Acme raises team prices by 20%

## Key quote

> \"Teams of five or more pay $14 a seat from January,\" the company said.[^1]

[^1]: Acme press release, 18 December 2026.
"
        .to_owned()
    });
    set_buffer(s, "Welcome.md", |_| {
        "# Competitor Brief\n\nWhat Acme announced:\n\n![[Tasks#Key quote]]\n\nOur plan stays at $12.\n"
            .to_owned()
    });
}

/// "Insert Embed…" listing a note's blocks (`Note#^`).
pub fn scene_embed_picker(s: &mut AppState) {
    embed_base(s);
    set_buffer(s, "Tasks.md", |t| {
        t.replace(
            "integrates cleanly with undo history and auto-save.",
            "integrates cleanly with undo history and auto-save. ^sync-rule",
        )
        .replace(
            "- [x] Design pure-Rust `doc_core` engine",
            "- [x] Design pure-Rust `doc_core` engine ^core",
        )
    });
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::EmbedPicker);
    s.palette.query = TextEdit::new("Tasks#^");
    s.palette.query.focused = true;
    s.palette.selected = 0;
}

pub(super) const SCENES: &[Scene] = &[
    ("embed-note", scene_embed_note),
    ("embed-long", scene_embed_long),
    ("embed-clip", scene_embed_clip),
    ("embed-picker", scene_embed_picker),
];
