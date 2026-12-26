//! Running property tables over the vault index. The query language and the table's Markdown
//! are in `doc_markdown::query`; this module picks the notes and fills in the cells.

use std::cmp::Ordering;

use doc_markdown::{
    BUILTIN_COLUMNS, BlockReplacement, Condition, DEFAULT_ROW_LIMIT, FencedCodeBlock, Source,
    TABLE_BLOCK_LANG, TableQuery, compare_text, note_link_cell, parse_table_query,
    query_error_markdown, table_cell, table_markdown, value_text,
};
use doc_storage::vault::normalize_slash_path;
use serde_json::Value;

use crate::WorkspaceKernel;
use crate::index::NoteProperties;

/// What a cached table was drawn from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TableCacheKey {
    body: String,
    properties: u64,
    modified: u64,
    templates: std::path::PathBuf,
}

/// A query's result, ready for [`table_markdown`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRows {
    pub columns: Vec<String>,
    /// Cells as Markdown, one row per note, at most the query's limit.
    pub rows: Vec<Vec<String>>,
    /// Matching notes past the limit.
    pub hidden: usize,
}

/// Whether `/`-separated `path` is `folder` or inside it, ignoring case; `""` is the vault.
fn in_folder(path: &str, folder: &str) -> bool {
    if folder.is_empty() {
        return true;
    }
    let path = path.to_lowercase();
    let folder = folder.to_lowercase();
    path == folder
        || path
            .strip_prefix(&folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn is_builtin(field: &str) -> bool {
    BUILTIN_COLUMNS
        .iter()
        .any(|b| b.eq_ignore_ascii_case(field))
}

impl WorkspaceKernel {
    /// The preview's built-in fenced blocks (today only ```` ```table ````). Runs before
    /// plugins' renderers, so a plugin can't take over a built-in block.
    pub fn builtin_block(&self, block: &FencedCodeBlock) -> Option<BlockReplacement> {
        if block.lang == TABLE_BLOCK_LANG {
            Some(BlockReplacement::Markdown(
                self.table_block_markdown(&block.body),
            ))
        } else if block.lang == doc_markdown::chart::CHART_BLOCK_LANG {
            Some(BlockReplacement::Markdown(
                self.chart_block_markdown(&block.body),
            ))
        } else {
            None
        }
    }

    /// The Markdown a ```` ```table ```` block with this body shows: its table, or what is
    /// wrong with the query.
    ///
    /// Results are kept until the index's generations move, so typing in a note with tables
    /// doesn't run its queries again on every keystroke.
    pub fn table_block_markdown(&self, body: &str) -> String {
        let key = TableCacheKey {
            body: body.to_owned(),
            properties: self.index.properties_generation(),
            modified: self.index.modified_generation(),
            templates: self.config.notes.templates_folder.clone(),
        };
        if let Ok(cache) = self.table_cache.lock()
            && let Some(md) = cache.get(&key)
        {
            return md.clone();
        }
        let md = match parse_table_query(body) {
            Ok(query) => {
                let t = self.run_table_query(&query);
                table_markdown(&t.columns, &t.rows, t.hidden)
            }
            Err(e) => query_error_markdown(&e),
        };
        if let Ok(mut cache) = self.table_cache.lock() {
            // Only the current generations are worth keeping.
            cache.retain(|k, _| {
                k.properties == key.properties
                    && k.modified == key.modified
                    && k.templates == key.templates
            });
            cache.insert(key, md.clone());
        }
        md
    }

    /// The notes a query picks, sorted and cut to its limit, with their cells filled in.
    ///
    /// A note in the templates folder is left out unless a `from:` folder in the templates
    /// folder holds it, so templates' example properties don't show up as real notes (not
    /// even through a tag they share with real ones).
    pub fn run_table_query(&self, query: &TableQuery) -> TableRows {
        let mut notes = self.select_notes(query);
        // From the notes in path order, so headers don't change with `sort:` or the data's order.
        let columns = query.columns.clone().unwrap_or_else(|| {
            let mut columns = vec!["name".to_owned()];
            for (_, n) in &notes {
                for key in n.frontmatter.keys() {
                    if !is_builtin(key) && !columns.iter().any(|c| c.eq_ignore_ascii_case(key)) {
                        columns.push(key.clone());
                    }
                }
            }
            columns
        });
        if let Some(sort) = &query.sort {
            self.sort_notes(&mut notes, &sort.field, sort.descending);
        }

        let limit = query.limit.unwrap_or(DEFAULT_ROW_LIMIT);
        let hidden = notes.len().saturating_sub(limit);
        let rows = notes
            .iter()
            .take(limit)
            .map(|(slash, n)| {
                columns
                    .iter()
                    .map(|col| {
                        if col.eq_ignore_ascii_case("name") {
                            note_link_cell(slash, n.title)
                        } else {
                            self.field_value(n, col)
                                .map(|v| table_cell(&value_text(&v)))
                                .unwrap_or_default()
                        }
                    })
                    .collect()
            })
            .collect();
        TableRows {
            columns,
            rows,
            hidden,
        }
    }

    /// The notes a query's `from:` and `where:` pick, in path order (`/`-separated path and
    /// the note).
    pub(crate) fn select_notes(&self, query: &TableQuery) -> Vec<(String, NoteProperties<'_>)> {
        let templates = normalize_slash_path(&self.config.notes.templates_folder);
        let templates = templates.trim_start_matches("./").trim_matches('/');
        let templates = if templates == "." { "" } else { templates };
        let template_sources: Vec<&str> = query
            .sources
            .iter()
            .filter_map(|s| match s {
                Source::Folder(f) if !f.is_empty() && in_folder(f, templates) => Some(f.as_str()),
                _ => None,
            })
            .collect();
        // Tags are stored without `#`, so `tags contains #ai` means `ai`.
        let conditions: Vec<Condition> = query
            .conditions
            .iter()
            .map(|c| {
                let mut c = c.clone();
                if c.field.eq_ignore_ascii_case("tags") {
                    c.value = c.value.trim_start_matches('#').to_owned();
                }
                c
            })
            .collect();

        let mut notes: Vec<(String, NoteProperties<'_>)> = self
            .index
            .note_properties()
            .map(|n| (normalize_slash_path(n.rel_path), n))
            .filter(|(slash, n)| {
                let in_sources = if !templates.is_empty() && in_folder(slash, templates) {
                    template_sources.iter().any(|f| in_folder(slash, f))
                } else {
                    query.sources.is_empty()
                        || query.sources.iter().any(|s| match s {
                            Source::Folder(f) => in_folder(slash, f),
                            Source::Tag(t) => n.tags.iter().any(|tag| {
                                tag == t
                                    || tag
                                        .strip_prefix(t.as_str())
                                        .is_some_and(|rest| rest.starts_with('/'))
                            }),
                        })
                };
                in_sources
                    && conditions
                        .iter()
                        .all(|c| c.matches(self.field_value(n, &c.field).as_ref()))
            })
            .collect();

        notes.sort_by_cached_key(|(slash, _)| slash.to_lowercase());
        notes
    }

    /// Order notes by `field` (notes without it last either way).
    pub(crate) fn sort_notes(
        &self,
        notes: &mut Vec<(String, NoteProperties<'_>)>,
        field: &str,
        descending: bool,
    ) {
        let taken = std::mem::take(notes);
        let mut keyed: Vec<(Option<String>, (String, NoteProperties<'_>))> = taken
            .into_iter()
            .map(|n| {
                let key = self
                    .field_value(&n.1, field)
                    .map(|v| value_text(&v))
                    .filter(|t| !t.trim().is_empty());
                (key, n)
            })
            .collect();
        keyed.sort_by(|(a, _), (b, _)| match (a, b) {
            (Some(a), Some(b)) => {
                let ord = compare_text(a, b);
                if descending { ord.reverse() } else { ord }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        });
        *notes = keyed.into_iter().map(|(_, n)| n).collect();
    }

    /// A note's value for a column or condition: a built-in column, else its property (an
    /// exact name first, then one differing only in case).
    pub(crate) fn field_value(&self, note: &NoteProperties<'_>, field: &str) -> Option<Value> {
        match field.to_ascii_lowercase().as_str() {
            "name" => Some(Value::String(note.title.to_owned())),
            "folder" => Some(Value::String(
                note.rel_path
                    .parent()
                    .map(normalize_slash_path)
                    .unwrap_or_default(),
            )),
            "tags" => {
                let mut tags: Vec<&String> = note.tags.iter().collect();
                tags.sort();
                Some(Value::Array(
                    tags.into_iter().map(|t| Value::String(t.clone())).collect(),
                ))
            }
            "modified" => {
                let local: chrono::DateTime<chrono::Local> = note.modified?.into();
                Some(Value::String(local.format("%Y-%m-%d %H:%M").to_string()))
            }
            _ => note.frontmatter.get(field).cloned().or_else(|| {
                note.frontmatter
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(field))
                    .map(|(_, v)| v.clone())
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use doc_markdown::PreviewSegment;
    use doc_storage::MemoryStore;

    use super::*;

    fn kernel(notes: &[(&str, &str)]) -> WorkspaceKernel {
        let store = Arc::new(MemoryStore::with_notes("V", notes.iter().copied()).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel
    }

    fn run(k: &WorkspaceKernel, body: &str) -> TableRows {
        k.run_table_query(&parse_table_query(body).unwrap())
    }

    fn competitors() -> WorkspaceKernel {
        kernel(&[
            (
                "Competitors/Acme.md",
                "---\nwebsite: acme.example\npricing: 49\nstatus: open\ntags: [competitor]\n---\n# Acme",
            ),
            (
                "Competitors/Globex.md",
                "---\nwebsite: globex.example\npricing: 120\nstatus: closed\ntags: [competitor]\n---\n",
            ),
            (
                "Competitors/Initech.md",
                "---\nPricing: 9\nstatus: Open\n---\n#competitor/smb",
            ),
            ("Competitors/Notes.md", "No properties here."),
            (
                "Templates/Competitor.md",
                "---\nwebsite:\npricing: 0\nstatus: open\ntags: [competitor]\n---\n",
            ),
            ("Ideas.md", "---\nstatus: open\n---\n"),
        ])
    }

    #[test]
    fn a_query_filters_sorts_and_fills_in_cells() {
        let k = competitors();
        let t = run(
            &k,
            "from: Competitors\ncolumns: name, pricing, status\nwhere: status != closed and pricing exists\nsort: pricing desc",
        );
        assert_eq!(t.columns, vec!["name", "pricing", "status"]);
        assert_eq!(
            t.rows,
            vec![
                vec![
                    "[Acme](vault://note/Competitors%2FAcme.md)".to_owned(),
                    "49".into(),
                    "open".into()
                ],
                // `Pricing` matches `pricing`; 9 < 49 as numbers.
                vec![
                    "[Initech](vault://note/Competitors%2FInitech.md)".to_owned(),
                    "9".into(),
                    "Open".into()
                ],
            ]
        );
        assert_eq!(t.hidden, 0);

        // Missing values sort last, ascending too.
        let t = run(&k, "from: competitors\ncolumns: name\nsort: website");
        let names: Vec<&str> = t.rows.iter().map(|r| r[0].as_str()).collect();
        assert!(names[0].starts_with("[Acme]") && names[1].starts_with("[Globex]"));
        assert_eq!(names.len(), 4);

        let t = run(&k, "from: Competitors\ncolumns: name\nlimit: 3");
        assert_eq!((t.rows.len(), t.hidden), (3, 1));
    }

    #[test]
    fn tags_include_nested_ones_and_templates_stay_out_unless_named() {
        let k = competitors();
        let t = run(&k, "from: #competitor\ncolumns: name, folder");
        let names: Vec<&str> = t.rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.iter().all(|n| !n.contains("Templates")));
        assert_eq!(t.rows[0][1], "Competitors");

        let t = run(&k, "where: tags contains #competitor/smb");
        assert_eq!(t.rows.len(), 1);

        // The whole vault, still without templates.
        assert_eq!(run(&k, "where: status = open").rows.len(), 3);
        // Named: templates are what's asked for.
        assert_eq!(run(&k, "from: Templates").rows.len(), 1);
    }

    #[test]
    fn without_columns_every_property_is_shown_once() {
        let k = competitors();
        let t = run(&k, "from: Competitors");
        // `tags` is the built-in column (body tags too), so it isn't listed as a property.
        assert_eq!(t.columns, vec!["name", "pricing", "status", "website"]);
        let initech = t.rows.iter().find(|r| r[0].contains("Initech")).unwrap();
        assert_eq!(initech[1], "9");
        assert_eq!(initech[3], "");
    }

    #[test]
    fn a_note_with_a_table_block_shows_the_table_or_the_mistake() {
        let k = competitors();
        let doc = k.prepare_markdown(
            Path::new("Board.md"),
            "# Board\n\n```table\nfrom: Competitors\ncolumns: name, status\nwhere: status = closed\n```\n",
        );
        let PreviewSegment::MarkdownChunk { markdown, .. } = &doc.segments[0] else {
            panic!("expected Markdown");
        };
        assert!(
            markdown.contains("| [Globex](vault://note/Competitors%2FGlobex.md) | closed |"),
            "{markdown}"
        );

        let doc = k.prepare_markdown(Path::new("Board.md"), "```table\nwhere: a ~ b\n```\n");
        let PreviewSegment::MarkdownChunk { markdown, .. } = &doc.segments[0] else {
            panic!("expected Markdown");
        };
        assert!(markdown.contains("> **Table query, line 1:** unknown operator `~`"));
    }

    #[test]
    fn only_property_changes_move_the_generation() {
        let mut k = competitors();
        let mut g = k.index.properties_generation();
        let mut moved = |k: &WorkspaceKernel| {
            let now = k.index.properties_generation();
            let changed = now != g;
            g = now;
            changed
        };
        k.index
            .upsert_note("Ideas.md".into(), "---\nstatus: open\n---\nmore words");
        assert!(!moved(&k), "body text alone");
        k.index
            .upsert_note("Ideas.md".into(), "---\nstatus: done\n---\nmore words");
        assert!(moved(&k), "a property");
        k.index
            .upsert_note("Ideas.md".into(), "---\nstatus: done\n---\nmore #words");
        assert!(moved(&k), "a body tag");
        k.index.upsert_note("New.md".into(), "x");
        assert!(moved(&k), "a new note");
        k.index
            .rename_note(Path::new("New.md"), "Renamed.md".into());
        assert!(moved(&k), "a rename");
        k.index.remove_note(Path::new("Renamed.md"));
        assert!(moved(&k), "a removal");
    }

    #[test]
    fn moving_or_removing_a_folder_keeps_the_tag_index_right() {
        let mut k = competitors();
        k.index
            .rename_prefix(Path::new("Competitors"), Path::new("Rivals"));
        assert!(
            k.index
                .notes_with_tag("competitor")
                .iter()
                .all(|p| !p.starts_with("Competitors"))
        );
        assert!(
            k.index
                .notes_with_tag("competitor")
                .contains(&"Rivals/Acme.md".into())
        );
        k.index.remove_prefix(Path::new("Rivals"));
        assert_eq!(
            k.index.notes_with_tag("competitor"),
            vec![std::path::PathBuf::from("Templates/Competitor.md")]
        );
    }

    #[test]
    fn a_templates_subfolder_doesnt_let_other_templates_in_by_tag() {
        let mut k = competitors();
        k.index
            .upsert_note("Templates/Sub/Only.md".into(), "---\nx: 1\n---\n");
        let t = run(&k, "from: Templates/Sub, #competitor\ncolumns: name");
        let names: Vec<&str> = t.rows.iter().map(|r| r[0].as_str()).collect();
        assert!(names.iter().any(|n| n.contains("Only")), "{names:?}");
        assert!(
            !names.iter().any(|n| n.contains("Templates%2FCompetitor")),
            "{names:?}"
        );
        assert_eq!(names.len(), 4, "{names:?}");
    }

    #[test]
    fn modified_follows_edits_and_compares_by_day() {
        let mut k = competitors();
        // In-memory notes have no file time until they change.
        assert_eq!(run(&k, "where: modified exists").rows.len(), 0);
        let g = k.index.modified_generation();
        k.index
            .upsert_note("Ideas.md".into(), "---\nstatus: open\n---\nnew text");
        assert!(
            k.index.modified_generation() > g,
            "a body edit moves `modified`"
        );
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let t = run(
            &k,
            &format!("columns: name, modified\nwhere: modified <= {today}"),
        );
        assert_eq!(t.rows.len(), 1);
        assert!(t.rows[0][1].starts_with(&today), "{:?}", t.rows);
        assert_eq!(run(&k, &format!("where: modified = {today}")).rows.len(), 1);
        // Typing on within the minute redraws nothing more (unless the minute just turned).
        let g = k.index.modified_generation();
        k.index
            .upsert_note("Ideas.md".into(), "---\nstatus: open\n---\nnew text!");
        assert!(k.index.modified_generation() <= g + 1);
        // Re-reading the same text keeps the time and the counters.
        let (p, m) = (
            k.index.properties_generation(),
            k.index.modified_generation(),
        );
        k.index
            .upsert_note("Ideas.md".into(), "---\nstatus: open\n---\nnew text!");
        assert_eq!(
            (
                k.index.properties_generation(),
                k.index.modified_generation()
            ),
            (p, m)
        );
    }

    #[test]
    fn mixed_numbers_and_text_sort_numbers_first_without_panicking() {
        let notes: Vec<(String, String)> = (0..200)
            .map(|i| {
                let price = match i % 3 {
                    0 => format!("{}", i % 17),
                    1 => "TBD".to_owned(),
                    _ => format!("{}a", i % 7),
                };
                (
                    format!("P/n{i:03}.md"),
                    format!("---\nprice: {price}\n---\n"),
                )
            })
            .collect();
        let refs: Vec<(&str, &str)> = notes
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let k = kernel(&refs);
        let t = run(&k, "columns: price\nsort: price desc");
        let prices: Vec<&str> = t.rows.iter().map(|r| r[0].as_str()).collect();
        let first_number = prices
            .iter()
            .position(|p| p.parse::<f64>().is_ok())
            .unwrap();
        assert!(
            prices[first_number..]
                .iter()
                .all(|p| p.parse::<f64>().is_ok())
        );
    }

    #[test]
    fn tables_are_cached_until_the_index_changes() {
        let mut k = competitors();
        let body = "from: Competitors\ncolumns: name, status";
        let first = k.table_block_markdown(body);
        assert_eq!(k.table_cache.lock().unwrap().len(), 1);
        assert_eq!(k.table_block_markdown(body), first);
        k.index
            .upsert_note("Competitors/Acme.md".into(), "---\nstatus: won\n---\n");
        let second = k.table_block_markdown(body);
        assert_ne!(second, first);
        assert!(second.contains("| won |"));
        assert_eq!(k.table_cache.lock().unwrap().len(), 1, "old entries go");
    }

    #[test]
    fn a_thousand_notes_query_quickly() {
        let notes: Vec<(String, String)> = (0..1000)
            .map(|i| {
                (
                    format!("Research/n{i:04}.md"),
                    format!(
                        "---\nscore: {}\nstatus: {}\ntags: [r]\n---\nbody",
                        i % 97,
                        if i % 3 == 0 { "open" } else { "done" }
                    ),
                )
            })
            .collect();
        let refs: Vec<(&str, &str)> = notes
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let k = kernel(&refs);
        let start = std::time::Instant::now();
        let t = run(
            &k,
            "from: Research, #r\nwhere: status = open and score > 10\nsort: score desc",
        );
        let took = start.elapsed();
        assert!(t.rows.len() > 250);
        assert!(took.as_millis() < 500, "took {took:?}");
    }
}
