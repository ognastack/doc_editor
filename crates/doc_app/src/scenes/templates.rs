//! Templates and quick capture.

use super::*;

/// The template picker in a vault with no templates: it offers the examples.
pub fn scene_template_picker(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.palette.mode = Some(PaletteMode::TemplatePicker);
    s.palette.query = TextEdit::new("");
    s.palette.selected = 0;
}

/// The name prompt for a note from a template.
pub fn scene_note_from_template(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.open_new_item_dialog(doc_ui::NewItemKind::Note, Some("Research".into()));
    if let Some(prompt) = &mut s.tree.new_item {
        prompt.template = Some("Templates/Competitor.md".into());
        prompt.template_folder = Some("Competitors".into());
        prompt.input = TextEdit::new("Acme Corp");
    }
}

/// The quick-capture window with a draft typed in; capture with `--window win-1`.
pub fn scene_quick_capture(s: &mut AppState) {
    load_demo_vault(s);
    s.kernel.config.appearance.mode = ThemeMode::Dark.into();
    s.open_note(Path::new("Welcome.md"), None);
    s.windows.registry = WindowRegistry::default();
    s.open_quick_capture();
    s.capture.draft =
        TextEdit::new("Acme raised prices 20% on the team plan\nhttps://acme.example/pricing");
}

pub(super) const SCENES: &[Scene] = &[
    ("template-picker", scene_template_picker),
    ("note-from-template", scene_note_from_template),
    ("quick-capture", scene_quick_capture),
];
