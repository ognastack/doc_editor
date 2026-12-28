//! The editor and preview: split layouts, the table editor, the slash menu, callouts, pasting, find.

use super::*;

pub fn scene_welcome(s: &mut AppState) {
    s.persist_enabled = false;
    s.kernel.activity.set_dir(None);
    s.kernel.store = None;
    s.kernel.buffers.clear();
    s.tab_views.clear();
    s.kernel.config.appearance.theme = CLASSIC.to_owned();
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
}

pub fn scene_split_dark(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.sidebar_mode = SidebarMode::Files;
    s.layout.backlinks_open = false;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_split_light(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Light.into();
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
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Preview;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Welcome.md"), None);
}

pub fn scene_find_replace(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.open_note(Path::new("Welcome.md"), None);
    s.find.open = true;
    s.find.replace_open = true;
    s.find.query = TextEdit::new("Rune");
    s.find.replacement = TextEdit::new("Rune GPU");
    s.recompute_find_matches();
}

pub fn scene_mermaid(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Architecture.md"), None);
}

pub fn scene_local_image(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.kernel.config.view_mode = ViewMode::Split;
    s.layout.sidebar_open = true;
    s.layout.backlinks_open = true;
    s.open_note(Path::new("Design/Renderer.md"), None);
}

pub(super) const SCENES: &[Scene] = &[
    ("welcome", scene_welcome),
    ("split-dark", scene_split_dark),
    ("split-light", scene_split_light),
    ("table-editor", scene_table_editor),
    ("slash-menu", scene_slash_menu),
    ("callouts-footnotes", scene_callouts_footnotes),
    ("smart-paste", scene_smart_paste),
    ("preview-rich", scene_preview_rich),
    ("find-replace", scene_find_replace),
    ("mermaid", scene_mermaid),
    ("local-image", scene_local_image),
];
