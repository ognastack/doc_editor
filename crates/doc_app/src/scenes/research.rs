//! Web clipping and sources.

use super::*;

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
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    let url = "https://technews.example/2026/acme-prices";
    let mut dialog = ClipDialog::new(ClipMode::Page, url);
    dialog.downloading = Some(url.into());
    s.dialogs.clip = Some(dialog);
}

/// "Clip Web Page…" explaining why a page couldn't be clipped.
pub fn scene_clip_error(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Light.into();
    s.open_note(Path::new("Welcome.md"), None);
    let mut dialog = ClipDialog::new(ClipMode::Page, "https://intranet.example/report.pdf");
    dialog.error = Some("Not clipped: that address is not a web page (application/pdf)".into());
    s.dialogs.clip = Some(dialog);
}

/// "Paste as Clipping" asking where the copied text came from.
pub fn scene_paste_clipping(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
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
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::SourcePicker);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 0;
}

/// A sources note: a live table of the clipped pages.
pub fn scene_sources_table(s: &mut AppState) {
    load_demo_vault(s);
    index_demo_sources(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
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

pub(super) const SCENES: &[Scene] = &[
    ("clip-web-page", scene_clip_web_page),
    ("clip-error", scene_clip_error),
    ("paste-clipping", scene_paste_clipping),
    ("cite-source", scene_cite_source),
    ("sources-table", scene_sources_table),
];
