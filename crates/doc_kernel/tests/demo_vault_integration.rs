use doc_kernel::index::VaultIndex;
use doc_kernel::search::{fuzzy_match_notes, search_vault_fulltext};
use doc_markdown::{
    VaultLinkAction, parse_vault_url, prepare_for_preview, toggle_checkbox_from_prepared_offset,
};
use doc_storage::Vault;
use std::path::{Path, PathBuf};

fn demo_vault_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/demo_vault")
}

#[test]
fn demo_vault_tree_index_search_and_markdown_bridge() {
    let vault = Vault::open(demo_vault_path()).expect("open demo_vault");
    let files = vault.list_markdown_files().expect("list markdown files");
    assert_eq!(files.len(), 4);

    let index = VaultIndex::build_from_store(&vault).expect("build index");
    assert_eq!(index.note_count(), 4);

    let welcome_backlinks = index.backlinks_for(Path::new("Welcome.md"));
    assert_eq!(welcome_backlinks.len(), 3);

    let (welcome_src, _) = vault.read_note(Path::new("Welcome.md")).unwrap();
    let prepared = prepare_for_preview(&welcome_src, vault.root(), vault.root(), |target| {
        index.resolve_wikilink(target)
    });

    assert!(
        prepared
            .rendered_markdown
            .contains("[Project Checklist](vault://note/Tasks.md)")
    );
    assert!(
        prepared
            .rendered_markdown
            .contains("[Future Ideas](vault://missing/Future%20Ideas)")
    );
    assert_eq!(
        parse_vault_url("vault://note/Design%2FRenderer.md"),
        Some(VaultLinkAction::OpenNote {
            rel_path: PathBuf::from("Design/Renderer.md"),
            heading: None,
        })
    );

    let open_bracket = prepared
        .rendered_markdown
        .find("[ ] Click this checkbox")
        .expect("checkbox present in prepared markdown");
    let (updated, checked) = toggle_checkbox_from_prepared_offset(
        &welcome_src,
        &prepared.rendered_markdown,
        open_bracket,
    )
    .expect("toggle checkbox");
    assert!(checked);
    assert!(updated.contains("- [x] Click this checkbox"));

    let quick = fuzzy_match_notes(&files, "rend");
    assert_eq!(quick[0].rel_path, PathBuf::from("Design/Renderer.md"));

    let hits = search_vault_fulltext(&vault, &files, "BLAKE3", false, 20);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rel_path, PathBuf::from("Architecture.md"));
}
