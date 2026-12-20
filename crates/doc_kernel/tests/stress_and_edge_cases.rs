use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use doc_kernel::index::VaultIndex;
use doc_kernel::search::{fuzzy_match_notes, search_vault_fulltext};
use doc_markdown::{prepare_for_preview, toggle_checkbox_from_prepared_offset};
use doc_storage::watcher::{DiskChangeAction, DiskEvent, SyncTracker, VaultWatcher};
use doc_storage::{StorageError, Vault, content_hash};
use tempfile::TempDir;

#[test]
fn stress_test_1000_interconnected_notes_and_edge_cases() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git/secret.md"), "# Ignored [[Note_0001]]").unwrap();

    for i in 0..1000usize {
        let folder = format!("group_{:02}", i / 50);
        fs::create_dir_all(root.join(&folder)).unwrap();
        let next = (i + 1) % 1000;
        let hub = i % 10;
        let content = format!(
            "# Note {i:04}\n\nLinks to [[Note_{next:04}]] and [[Note_{hub:04}|Hub {hub}]].\n\n- [ ] Task for item {i}\n- [x] Completed item\n\nMarker: needle_{i:04}\n"
        );
        fs::write(root.join(&folder).join(format!("Note_{i:04}.md")), content).unwrap();
    }

    fs::write(root.join("Empty.md"), "").unwrap();
    fs::write(root.join("BrokenUtf8.md"), [0xff, 0xfe, 0x00, 0x80]).unwrap();

    let t0 = Instant::now();
    let vault = Vault::open(root).unwrap();
    let files = vault.list_markdown_files().unwrap();
    assert_eq!(files.len(), 1002);

    assert!(matches!(
        vault.read_note(Path::new("BrokenUtf8.md")),
        Err(StorageError::InvalidUtf8(_))
    ));

    let index = VaultIndex::build_from_store(&vault).unwrap();
    let index_elapsed = t0.elapsed();
    assert_eq!(index.note_count(), 1001);
    assert!(
        index_elapsed < Duration::from_secs(5),
        "1000-note index build took too long: {index_elapsed:?}"
    );

    let hub0_backlinks = index.backlinks_for(Path::new("group_00/Note_0000.md"));
    assert!(
        hub0_backlinks.len() >= 99,
        "expected >= 99 backlinks for Note_0000, got {}",
        hub0_backlinks.len()
    );

    let qs = fuzzy_match_notes(&files, "Note_0742");
    assert_eq!(qs[0].rel_path, PathBuf::from("group_14/Note_0742.md"));

    let t_search = Instant::now();
    let hits = search_vault_fulltext(&vault, &files, "needle_0742", false, 50);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].rel_path, PathBuf::from("group_14/Note_0742.md"));
    assert!(
        t_search.elapsed() < Duration::from_secs(3),
        "1000-note search took too long: {:?}",
        t_search.elapsed()
    );

    let (empty_src, _) = vault.read_note(Path::new("Empty.md")).unwrap();
    let prepared_empty = prepare_for_preview(&empty_src, root, root, |t| index.resolve_wikilink(t));
    assert_eq!(prepared_empty.rendered_markdown, "");
    assert!(prepared_empty.checkboxes.is_empty());

    let (n742_src, _) = vault.read_note(Path::new("group_14/Note_0742.md")).unwrap();
    let prep = prepare_for_preview(&n742_src, &root.join("group_14"), root, |t| {
        index.resolve_wikilink(t)
    });
    let open = prep
        .rendered_markdown
        .find("[ ] Task for item 742")
        .expect("checkbox found");
    let (toggled, checked) =
        toggle_checkbox_from_prepared_offset(&n742_src, &prep.rendered_markdown, open).unwrap();
    assert!(checked);
    assert!(toggled.contains("- [x] Task for item 742"));
}

#[test]
fn live_vault_watcher_detects_external_edits_and_suppresses_self_writes() {
    let dir = TempDir::new().unwrap();
    let vault = Vault::open(dir.path()).unwrap();
    let rel = vault
        .create_note(Path::new("Live.md"), "# Initial\n")
        .unwrap();

    let mut tracker = SyncTracker::default();
    let initial_hash = content_hash("# Initial\n");
    tracker.record_saved(rel.clone(), initial_hash);

    let watcher = VaultWatcher::start(vault.root().to_path_buf()).unwrap();
    std::thread::sleep(Duration::from_millis(120));

    fs::write(vault.root().join("Live.md"), "# Externally Edited\n").unwrap();

    let mut saw_modify = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for ev in watcher.drain_events() {
            if matches!(ev, DiskEvent::Modified(ref p) | DiskEvent::Created(ref p) if p == &rel) {
                saw_modify = true;
            }
        }
        if saw_modify {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(saw_modify, "watcher did not emit event for external edit");

    let (_, disk_hash) = vault.read_note(&rel).unwrap();
    assert_eq!(
        tracker.classify_disk_change(&rel, disk_hash, false),
        DiskChangeAction::AutoReload
    );
    assert_eq!(
        tracker.classify_disk_change(&rel, disk_hash, true),
        DiskChangeAction::ShowConflict
    );

    tracker.record_saved(rel.clone(), disk_hash);
    assert_eq!(
        tracker.classify_disk_change(&rel, disk_hash, false),
        DiskChangeAction::IgnoreSelfWrite
    );
}
