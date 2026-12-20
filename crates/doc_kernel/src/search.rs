use doc_storage::{VaultStore, normalize_slash_path, note_title};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickSwitchItem {
    pub rel_path: PathBuf,
    pub display_path: String,
    pub title: String,
    pub score: i64,
    pub match_indices: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatchLine {
    pub line: usize,
    pub text: String,
    pub match_ranges: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSearchResult {
    pub rel_path: PathBuf,
    pub title: String,
    pub matches: Vec<SearchMatchLine>,
}

/// Fuzzy-match vault notes for the Quick Switcher (`Cmd/Ctrl+O`).
pub fn fuzzy_match_notes(notes: &[PathBuf], query: &str) -> Vec<QuickSwitchItem> {
    let trimmed = query.trim();
    let mut results = Vec::new();

    for rel_path in notes {
        let display_path = normalize_slash_path(rel_path);
        let title = note_title(rel_path);

        if trimmed.is_empty() {
            results.push(QuickSwitchItem {
                rel_path: rel_path.clone(),
                display_path,
                title,
                score: 0,
                match_indices: Vec::new(),
            });
            continue;
        }

        let title_score = fuzzy_score(&title, trimmed);
        let path_score = fuzzy_score(&display_path, trimmed);

        match (title_score, path_score) {
            (Some((ts, _)), Some((ps, indices))) => {
                results.push(QuickSwitchItem {
                    rel_path: rel_path.clone(),
                    display_path,
                    title,
                    score: (ts + 40).max(ps),
                    match_indices: indices,
                });
            }
            (Some((ts, indices)), None) => {
                results.push(QuickSwitchItem {
                    rel_path: rel_path.clone(),
                    display_path,
                    title,
                    score: ts + 40,
                    match_indices: indices,
                });
            }
            (None, Some((ps, indices))) => {
                results.push(QuickSwitchItem {
                    rel_path: rel_path.clone(),
                    display_path,
                    title,
                    score: ps,
                    match_indices: indices,
                });
            }
            (None, None) => {}
        }
    }

    if trimmed.is_empty() {
        results.sort_by(|a, b| {
            a.display_path
                .to_lowercase()
                .cmp(&b.display_path.to_lowercase())
        });
    } else {
        results.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.display_path.len().cmp(&b.display_path.len()))
                .then_with(|| {
                    a.display_path
                        .to_lowercase()
                        .cmp(&b.display_path.to_lowercase())
                })
        });
    }

    results
}

/// Rank vault roots for the vault switcher.
///
/// An empty `query` keeps the given (recency) order. Otherwise a root matches on a fuzzy hit on
/// its folder name (ranked first) or a case-insensitive substring of its full path; roots
/// matching neither are dropped. Pure: callers pass roots already known to exist, so ranking
/// never touches the filesystem.
pub fn rank_vault_roots(roots: &[PathBuf], query: &str) -> Vec<PathBuf> {
    let query = query.trim();
    if query.is_empty() {
        return roots.to_vec();
    }
    let query_lower = query.to_lowercase();
    let mut scored: Vec<(i64, &PathBuf)> = roots
        .iter()
        .filter_map(|root| {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let by_name = fuzzy_score(&name, query).map(|(s, _)| s + 1_000);
            // Paths are long, so a fuzzy subsequence would match almost anything there.
            let by_path = root
                .to_string_lossy()
                .to_lowercase()
                .contains(&query_lower)
                .then_some(0);
            by_name.or(by_path).map(|score| (score, root))
        })
        .collect();
    // Stable: equal scores keep recency order.
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().map(|(_, root)| root.clone()).collect()
}

/// Fast case-insensitive subsequence fuzzy scorer rewarding consecutive runs and word boundaries.
pub fn fuzzy_score(haystack: &str, needle: &str) -> Option<(i64, Vec<usize>)> {
    let h_chars: Vec<char> = haystack.chars().collect();
    let n_chars: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if n_chars.is_empty() {
        return Some((0, Vec::new()));
    }

    let mut indices = Vec::with_capacity(n_chars.len());
    let mut hi = 0usize;
    let mut score: i64 = 0;
    let mut prev_match: Option<usize> = None;

    for nc in n_chars {
        let mut found = None;
        while hi < h_chars.len() {
            let hc_lower = h_chars[hi].to_lowercase().next().unwrap_or(h_chars[hi]);
            if hc_lower == nc {
                found = Some(hi);
                hi += 1;
                break;
            }
            hi += 1;
        }
        let pos = found?;
        indices.push(pos);

        score += 10;

        if let Some(pm) = prev_match {
            if pos == pm + 1 {
                score += 18;
            } else {
                score -= (pos - pm).min(10) as i64;
            }
        } else if pos == 0 {
            score += 25;
        }

        if pos > 0 {
            let prev = h_chars[pos - 1];
            if matches!(prev, '/' | '\\' | '-' | '_' | ' ' | '.')
                || (prev.is_lowercase() && h_chars[pos].is_uppercase())
            {
                score += 16;
            }
        }

        prev_match = Some(pos);
    }

    score -= (h_chars.len().saturating_sub(indices.len())) as i64;
    Some((score, indices))
}

/// Full-text search across vault `.md` files with grouped per-file line snippets.
pub fn search_vault_fulltext(
    store: &dyn VaultStore,
    files: &[PathBuf],
    query: &str,
    case_sensitive: bool,
    max_total_matches: usize,
) -> Vec<FileSearchResult> {
    search_vault_fulltext_with(
        store,
        files,
        query,
        case_sensitive,
        max_total_matches,
        &HashMap::new(),
        &AtomicBool::new(false),
    )
    .unwrap_or_default()
}

/// Cancellable full-text search.
///
/// - `overrides` supplies the current text of notes with unsaved edits, so results match what
///   the user sees instead of the last saved copy on disk.
/// - `cancel` is checked before each file; once set, the search stops and returns `None`
///   (a newer query superseded it).
pub fn search_vault_fulltext_with(
    store: &dyn VaultStore,
    files: &[PathBuf],
    query: &str,
    case_sensitive: bool,
    max_total_matches: usize,
    overrides: &HashMap<PathBuf, String>,
    cancel: &AtomicBool,
) -> Option<Vec<FileSearchResult>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }

    let mut results = Vec::new();
    let mut total_matches = 0usize;

    for rel_path in files {
        if cancel.load(AtomicOrdering::Relaxed) {
            return None;
        }
        if total_matches >= max_total_matches {
            break;
        }
        let content = match overrides.get(rel_path) {
            Some(text) => std::borrow::Cow::Borrowed(text.as_str()),
            None => match store.read_note(rel_path) {
                Ok((text, _)) => std::borrow::Cow::Owned(text),
                Err(_) => continue,
            },
        };

        let mut file_matches = Vec::new();
        for (idx, line) in content.lines().enumerate() {
            if total_matches >= max_total_matches {
                break;
            }
            let ranges = find_line_matches(line, trimmed, case_sensitive);
            if !ranges.is_empty() {
                total_matches += ranges.len();
                file_matches.push(SearchMatchLine {
                    line: idx + 1,
                    text: line.to_string(),
                    match_ranges: ranges,
                });
            }
        }

        if !file_matches.is_empty() {
            results.push(FileSearchResult {
                rel_path: rel_path.clone(),
                title: note_title(rel_path),
                matches: file_matches,
            });
        }
    }

    Some(results)
}

fn find_line_matches(line: &str, needle: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    if needle.is_empty() {
        return ranges;
    }

    if case_sensitive {
        let mut start = 0usize;
        while let Some(pos) = line[start..].find(needle) {
            let abs = start + pos;
            ranges.push(abs..(abs + needle.len()));
            start = abs + needle.len().max(1);
        }
    } else {
        ranges = doc_markdown::editor_ops::find_case_insensitive(line, needle);
    }

    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_roots_rank_by_name_then_path() {
        let roots: Vec<PathBuf> = [
            "/Users/me/work-notes",
            "/Users/me/journal",
            "/Users/me/archive/old-work",
            "/Users/me/Ünïcode Vault",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();

        // Empty or blank query keeps recency order.
        assert_eq!(rank_vault_roots(&roots, ""), roots);
        assert_eq!(rank_vault_roots(&roots, "   "), roots);
        // Folder-name hits only; "journal" has no "work" in its path.
        assert_eq!(
            rank_vault_roots(&roots, "work"),
            vec![roots[0].clone(), roots[2].clone()]
        );
        // Path-only hit.
        assert_eq!(rank_vault_roots(&roots, "archive"), vec![roots[2].clone()]);
        // Name hits outrank path-only hits.
        assert_eq!(rank_vault_roots(&roots, "me/j"), vec![roots[1].clone()]);
        assert_eq!(rank_vault_roots(&roots, "ÜNÏ"), vec![roots[3].clone()]);
        assert!(rank_vault_roots(&roots, "zzz").is_empty());
    }
    use doc_storage::MemoryStore;

    #[test]
    fn fuzzy_switcher_ranks_best_matches_first() {
        let notes = vec![
            PathBuf::from("Welcome.md"),
            PathBuf::from("Architecture.md"),
            PathBuf::from("Design/Renderer.md"),
            PathBuf::from("Notes/RandomEntry.md"),
        ];
        let matches = fuzzy_match_notes(&notes, "rend");
        assert!(!matches.is_empty());
        assert_eq!(matches[0].rel_path, PathBuf::from("Design/Renderer.md"));
    }

    #[test]
    fn fulltext_search_returns_grouped_line_matches() {
        let store = MemoryStore::with_notes(
            "Test",
            [
                ("Alpha.md", "# Alpha\nRune GPU renderer\nAnother RUNE line"),
                ("Beta.md", "No match here"),
            ],
        )
        .unwrap();

        let files = store.list_markdown_files().unwrap();
        let insensitive = search_vault_fulltext(&store, &files, "rune", false, 50);
        assert_eq!(insensitive.len(), 1);
        assert_eq!(insensitive[0].matches.len(), 2);
        assert_eq!(insensitive[0].matches[0].line, 2);
        assert_eq!(insensitive[0].matches[1].line, 3);

        let sensitive = search_vault_fulltext(&store, &files, "RUNE", true, 50);
        assert_eq!(sensitive.len(), 1);
        assert_eq!(sensitive[0].matches.len(), 1);
        assert_eq!(sensitive[0].matches[0].line, 3);
    }

    #[test]
    fn fulltext_search_uses_unsaved_text_and_honours_cancellation() {
        let store =
            MemoryStore::with_notes("T", [("A.md", "old text"), ("B.md", "other")]).unwrap();
        let files = store.list_markdown_files().unwrap();
        let overrides = HashMap::from([(PathBuf::from("A.md"), "fresh unsaved text".to_string())]);

        let hits = search_vault_fulltext_with(
            &store,
            &files,
            "unsaved",
            false,
            50,
            &overrides,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rel_path, PathBuf::from("A.md"));

        let cancelled = search_vault_fulltext_with(
            &store,
            &files,
            "text",
            false,
            50,
            &overrides,
            &AtomicBool::new(true),
        );
        assert!(cancelled.is_none());
    }
}
