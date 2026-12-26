//! Drawing ```` ```chart ```` blocks: the rows come from notes' properties (as a property
//! table picks them) or from a CSV file in the vault. The chart language and its Mermaid are in
//! `doc_markdown::chart`; this module gathers the rows.

use std::path::{Path, PathBuf};

use doc_markdown::chart::{
    ChartRow, ChartSpec, Measure, chart_data, chart_error_markdown, chart_markdown, check_sort,
    parse_chart_spec, parse_number,
};
use doc_markdown::{QueryError, value_text};

use crate::WorkspaceKernel;
use crate::files::{self, FileKind, MAX_TABLE_ROWS, TEXT_READ_LIMIT};

/// What a cached chart was drawn from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChartCacheKey {
    body: String,
    properties: u64,
    modified: u64,
    data: u64,
    templates: PathBuf,
}

/// A CSV file read for a chart: its header and rows (cells as text).
struct CsvRows {
    header: Vec<String>,
    rows: Vec<Vec<String>>,
    /// Rows past what is read.
    cut: bool,
}

/// `1.234,5` as `1234.5`, `12,5 %` as `12.5 %`; other text as it is.
fn decimal_comma(cell: &str) -> String {
    let t = cell.trim();
    if t.matches(',').count() != 1 {
        return cell.to_owned();
    }
    let swapped = t.replace('.', "").replace(',', ".");
    if parse_number(&swapped).is_some() {
        swapped
    } else {
        cell.to_owned()
    }
}

fn error(message: impl Into<String>) -> QueryError {
    QueryError {
        line: 0,
        message: message.into(),
    }
}

impl WorkspaceKernel {
    /// The Markdown a ```` ```chart ```` block with this body shows: a Mermaid chart, or what
    /// is wrong with it. Kept until the notes' properties or the vault's other files change.
    pub fn chart_block_markdown(&self, body: &str) -> String {
        let key = ChartCacheKey {
            body: body.to_owned(),
            properties: self.index.properties_generation(),
            modified: self.index.modified_generation(),
            data: self.data_generation,
            templates: self.config.notes.templates_folder.clone(),
        };
        if let Ok(cache) = self.chart_cache.lock()
            && let Some(md) = cache.get(&key)
        {
            return md.clone();
        }
        let md = match parse_chart_spec(body).and_then(|spec| self.draw_chart(&spec, body)) {
            Ok(md) => md,
            Err(e) if e.line == 0 => format!("> **Chart:** {}\n", e.message.replace('\n', " ")),
            Err(e) => chart_error_markdown(&e),
        };
        if let Ok(mut cache) = self.chart_cache.lock() {
            cache.retain(|k, _| {
                k.properties == key.properties
                    && k.modified == key.modified
                    && k.data == key.data
                    && k.templates == key.templates
            });
            cache.insert(key, md.clone());
        }
        md
    }

    fn draw_chart(&self, spec: &ChartSpec, body: &str) -> Result<String, QueryError> {
        match &spec.data {
            Some(path) => self.draw_csv_chart(spec, body, path),
            None => self.draw_notes_chart(spec, body),
        }
    }

    /// A chart of the notes `from:` and `where:` pick: `x` (a note's name unless given)
    /// labels each, `y` (how many unless given) is what it shows.
    fn draw_notes_chart(&self, spec: &ChartSpec, body: &str) -> Result<String, QueryError> {
        let mut notes = self.select_notes(&spec.query);
        let x = spec.x.as_deref().unwrap_or("name");
        // Notes in order of `x` (as a property table sorts), so a line over dates reads left
        // to right; `sort:` reorders the points after.
        self.sort_notes(&mut notes, x, false);
        let measures = if spec.y.is_empty() {
            vec![Measure::Count]
        } else {
            spec.y.clone()
        };
        check_sort(spec, body, x, &measures)?;
        // What a note lacks counts once, however many labels (list items) it has.
        let mut missing = vec![0usize; measures.len()];
        let rows: Vec<ChartRow> = notes
            .iter()
            .flat_map(|(_, n)| {
                let values: Vec<Option<String>> = measures
                    .iter()
                    .map(|m| match m {
                        Measure::Count => None,
                        Measure::Field(f) => self.field_value(n, f).map(|v| value_text(&v)),
                    })
                    .collect();
                for (m, v) in values.iter().enumerate() {
                    if matches!(measures[m], Measure::Field(_))
                        && v.as_deref().and_then(parse_number).is_none()
                    {
                        missing[m] += 1;
                    }
                }
                // A list (tags, say) counts the note once for each of its items.
                let labels: Vec<String> = match self.field_value(n, x) {
                    Some(serde_json::Value::Array(items)) if !items.is_empty() => {
                        items.iter().map(value_text).collect()
                    }
                    Some(v) => vec![value_text(&v)],
                    None => vec![String::new()],
                };
                labels.into_iter().map(move |label| ChartRow {
                    label,
                    values: values.clone(),
                })
            })
            .collect();
        let mut data = chart_data(spec, x, &measures, &rows);
        data.rows = notes.len();
        data.missing = measures
            .iter()
            .zip(missing)
            .filter(|(_, n)| *n > 0)
            .map(|(m, n)| (m.name().to_owned(), n))
            .collect();
        Ok(chart_markdown(spec, &data, "notes"))
    }

    fn draw_csv_chart(
        &self,
        spec: &ChartSpec,
        body: &str,
        path: &str,
    ) -> Result<String, QueryError> {
        let csv = self.read_csv(Path::new(path))?;
        let column = |name: &str| -> Result<usize, QueryError> {
            csv.header
                .iter()
                .position(|h| h.trim().eq_ignore_ascii_case(name.trim()))
                .ok_or_else(|| {
                    error(format!(
                        "`{path}` has no column `{name}` (columns: {})",
                        csv.header.join(", ")
                    ))
                })
        };
        let x = match &spec.x {
            Some(x) => column(x)?,
            None => 0,
        };
        let measures = if spec.y.is_empty() {
            // Every column (but `x`) that holds numbers.
            let numeric: Vec<Measure> = (0..csv.header.len())
                .filter(|&c| c != x)
                .filter(|&c| {
                    let filled: Vec<&String> = csv
                        .rows
                        .iter()
                        .filter_map(|r| r.get(c))
                        .filter(|v| !v.trim().is_empty())
                        .collect();
                    !filled.is_empty() && filled.iter().all(|v| parse_number(v).is_some())
                })
                .map(|c| Measure::Field(csv.header[c].clone()))
                .take(if spec.kind == doc_markdown::chart::ChartKind::Pie {
                    1
                } else {
                    8
                })
                .collect();
            if numeric.is_empty() {
                vec![Measure::Count]
            } else {
                numeric
            }
        } else {
            spec.y.clone()
        };
        let columns: Vec<Option<usize>> = measures
            .iter()
            .map(|m| match m {
                Measure::Count => Ok(None),
                Measure::Field(f) => column(f).map(Some),
            })
            .collect::<Result<_, _>>()?;
        check_sort(spec, body, &csv.header[x], &measures)?;
        // `where:` on a CSV file's columns, as on notes' properties.
        let header = &csv.header;
        let keep = |row: &Vec<String>| {
            spec.query.conditions.iter().all(|c| {
                let value = header
                    .iter()
                    .position(|h| h.trim().eq_ignore_ascii_case(&c.field))
                    .and_then(|i| row.get(i))
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| serde_json::Value::String(v.clone()));
                c.matches(value.as_ref())
            })
        };
        if let Some(c) = spec.query.conditions.iter().find(|c| {
            !header
                .iter()
                .any(|h| h.trim().eq_ignore_ascii_case(&c.field))
        }) {
            return Err(error(format!(
                "`{path}` has no column `{}` for `where:` (columns: {})",
                c.field,
                header.join(", ")
            )));
        }
        let rows: Vec<ChartRow> = csv
            .rows
            .iter()
            .filter(|r| keep(r))
            .map(|r| ChartRow {
                label: r.get(x).cloned().unwrap_or_default(),
                values: columns
                    .iter()
                    .map(|c| c.and_then(|c| r.get(c).cloned()))
                    .collect(),
            })
            .collect();
        let data = chart_data(spec, &csv.header[x], &measures, &rows);
        let mut md = chart_markdown(spec, &data, "rows");
        if csv.cut {
            md.push_str(&format!(
                "*Only the first {} rows of `{path}` are charted.*\n",
                csv.rows.len()
            ));
        }
        Ok(md)
    }

    /// Read a CSV (or TSV) file in the vault for a chart.
    fn read_csv(&self, rel: &Path) -> Result<CsvRows, QueryError> {
        let shown = rel.to_string_lossy().replace('\\', "/");
        let FileKind::Table { tab } = files::classify(rel) else {
            return Err(error(format!(
                "`data:` reads a .csv or .tsv file, not `{shown}`"
            )));
        };
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| error("no vault is open"))?;
        let (bytes, total) = store
            .read_file_bytes(rel, TEXT_READ_LIMIT)
            .map_err(|_| error(format!("there is no file `{shown}` in this vault")))?;
        let text =
            files::decode_text(&bytes).ok_or_else(|| error(format!("`{shown}` isn't text")))?;
        // A file cut mid-row: drop the partial last line.
        let text = if (bytes.len() as u64) < total {
            text.rsplit_once('\n').map(|(a, _)| a).unwrap_or("")
        } else {
            text.as_str()
        };
        // Spreadsheets save "CSV UTF-8" with a byte-order mark, which isn't part of the header.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let delimiter = if tab {
            '\t'
        } else {
            files::sniff_delimiter(text)
        };
        let mut table = files::parse_table(text, delimiter);
        if delimiter == ';' {
            // Files split by `;` come from where `,` is the decimal mark: `1.234,5` is 1234.5.
            for cell in table.rows.iter_mut().skip(1).flatten() {
                *cell = decimal_comma(cell);
            }
        }
        let mut rows = table.rows.into_iter();
        let header = rows
            .next()
            .filter(|h| h.iter().any(|c| !c.trim().is_empty()))
            .ok_or_else(|| error(format!("`{shown}` is empty")))?;
        let rows: Vec<Vec<String>> = rows
            .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
            .collect();
        Ok(CsvRows {
            header,
            cut: table.more_rows || (bytes.len() as u64) < total || rows.len() >= MAX_TABLE_ROWS,
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use doc_storage::MemoryStore;

    use super::*;

    fn kernel(notes: &[(&str, &str)]) -> WorkspaceKernel {
        let store = Arc::new(MemoryStore::with_notes("V", notes.iter().copied()).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel
    }

    fn research() -> WorkspaceKernel {
        kernel(&[
            (
                "Competitors/Acme.md",
                "---\nsegment: SMB\npricing: 49\nstatus: open\ntags: [competitor, saas]\n---\n",
            ),
            (
                "Competitors/Globex.md",
                "---\nsegment: Enterprise\npricing: \"1,200\"\nstatus: open\ntags: [competitor]\n---\n",
            ),
            (
                "Competitors/Initech.md",
                "---\nsegment: smb\npricing: TBD\nstatus: closed\n---\n",
            ),
            (
                "Templates/Competitor.md",
                "---\nsegment: SMB\npricing: 0\n---\n",
            ),
        ])
    }

    #[test]
    fn notes_make_points_by_their_property() {
        let k = research();
        let md = k.chart_block_markdown("from: Competitors\nx: segment\ny: pricing, count");
        assert!(md.starts_with("```mermaid\nxychart-beta\n"), "{md}");
        // SMB and smb are one point; the template isn't counted.
        assert!(md.contains("x-axis [\"Enterprise\", \"SMB\"]"), "{md}");
        assert!(md.contains("bar \"pricing\" [1200, 49]"), "{md}");
        assert!(md.contains("bar \"count\" [1, 2]"), "{md}");
        assert!(
            md.contains("*3 notes · 1 without a number for `pricing`*"),
            "{md}"
        );

        // `where:` and the default `x` (the note's name) and `y` (count).
        let md = k
            .chart_block_markdown("type: pie\nfrom: Competitors\nwhere: status = open\ny: pricing");
        assert!(
            md.contains("pie\n    \"Acme\" : 49\n    \"Globex\" : 1200\n"),
            "{md}"
        );

        // A list property counts the note once per item.
        let md = k.chart_block_markdown("from: Competitors\nx: tags");
        // Notes without the property go last, as in a table.
        assert!(
            md.contains("x-axis [\"competitor\", \"saas\", \"(none)\"]"),
            "{md}"
        );
        assert!(md.contains("bar [2, 1, 1]"), "{md}");

        assert_eq!(
            k.chart_block_markdown("from: Nowhere"),
            "*No notes to chart.*\n"
        );
        assert!(
            k.chart_block_markdown("type: area")
                .starts_with("> **Chart, line 1:**")
        );
    }

    #[test]
    fn a_csv_file_charts_its_columns() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("Welcome.md"), "# Hi").unwrap();
        std::fs::create_dir(dir.path().join("Data")).unwrap();
        std::fs::write(
            dir.path().join("Data/sales.csv"),
            "month;region;revenue;units\nJan;EU;\"1.000,0\";5\nFeb;EU;1500;7\nJan;US;500;n/a\n\nMar;US;;2\n",
        )
        .unwrap();
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();
        let md = k.chart_block_markdown("type: line\ndata: Data/sales.csv\nx: month\ny: revenue");
        assert!(md.contains("x-axis [\"Jan\", \"Feb\", \"Mar\"]"), "{md}");
        assert!(md.contains("line [1500, 1500, 0]"), "{md}");
        assert!(
            md.contains("*4 rows · 1 without a number for `revenue`*"),
            "{md}"
        );

        // No `y`: every number column but `x` (units has an `n/a`, so it isn't one).
        let md = k.chart_block_markdown("data: Data/sales.csv\nx: region");
        assert!(md.contains("y-axis \"revenue\""), "{md}");
        // `where:` reads the columns.
        let md =
            k.chart_block_markdown("data: Data/sales.csv\nx: month\ny: units\nwhere: region = US");
        assert!(md.contains("x-axis [\"Jan\", \"Mar\"]"), "{md}");

        let e = k.chart_block_markdown("data: Data/sales.csv\nx: day");
        assert!(
            e.contains("no column `day` (columns: month, region, revenue, units)"),
            "{e}"
        );
        let e = k.chart_block_markdown("data: Data/sales.csv\nwhere: day = 1");
        assert!(e.contains("no column `day` for `where:`"), "{e}");
        let e = k.chart_block_markdown("data: Data/missing.csv");
        assert!(e.contains("no file `Data/missing.csv`"), "{e}");
        let e = k.chart_block_markdown("data: Welcome.md");
        assert!(e.contains(".csv or .tsv"), "{e}");
        let e = k.chart_block_markdown("data: ../outside.csv");
        assert!(e.starts_with("> **Chart:**"), "{e}");
    }

    #[test]
    fn charts_are_drawn_again_when_their_data_changes() {
        let mut k = research();
        let body = "from: Competitors\ny: count";
        let before = k.chart_block_markdown(body);
        assert_eq!(k.chart_cache.lock().unwrap().len(), 1);
        k.index.upsert_note(
            PathBuf::from("Competitors/Hooli.md"),
            "---\nsegment: SMB\n---\n",
        );
        assert_ne!(k.chart_block_markdown(body), before, "a new note shows");

        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("d.csv"), "a,b\nx,1\n").unwrap();
        k.open_local_vault(dir.path(), None).unwrap();
        let csv = "data: d.csv";
        assert!(k.chart_block_markdown(csv).contains("bar [1]"));
        std::fs::write(dir.path().join("d.csv"), "a,b\nx,2\n").unwrap();
        k.apply_disk_events_with(
            vec![doc_storage::watcher::DiskEvent::Modified(PathBuf::from(
                "d.csv",
            ))],
            |_| None,
        );
        assert!(
            k.chart_block_markdown(csv).contains("bar [2]"),
            "the file's change shows"
        );
        assert_eq!(k.chart_cache.lock().unwrap().len(), 1, "old entries go");
    }

    #[test]
    fn review_fixes_for_csv_files_and_captions() {
        let dir = tempfile::TempDir::new().unwrap();
        // Excel's "CSV UTF-8" starts with a byte-order mark; European files use `;` and `,`.
        std::fs::write(
            dir.path().join("bom.csv"),
            "\u{feff}month,revenue\nJan,10\nFeb,20\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("eu.csv"),
            "month;rate\nJan;1,5\nFeb;2,25\nMar;1.200,5\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("A.md"),
            "---\ntags: [x, y]\nprice: TBD\n---\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("B.md"), "---\ntags: [x]\nprice: 3\n---\n").unwrap();
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();

        let md = k.chart_block_markdown("data: bom.csv\nx: month\nwhere: month = Feb");
        assert!(md.contains("x-axis [\"Feb\"]"), "{md}");
        // Sorting by the default x (the first column) works.
        let md = k.chart_block_markdown("data: bom.csv\nsort: month desc");
        assert!(md.contains("x-axis [\"Jan\", \"Feb\"]"), "{md}");
        let md = k.chart_block_markdown("data: eu.csv");
        assert!(md.contains("bar [1.5, 2.25, 1200.5]"), "{md}");

        // Sorting by the notes' default x, `name`; an unknown sort is an error.
        let md = k.chart_block_markdown("y: count\nsort: name desc");
        assert!(md.contains("x-axis [\"B\", \"A\"]"), "{md}");
        let md = k.chart_block_markdown("sort: price");
        assert!(md.starts_with("> **Chart, line 1:**"), "{md}");

        // A note with a list counts once in the caption, however many labels it has.
        let md = k.chart_block_markdown("x: tags\ny: price");
        assert!(
            md.contains("*2 notes · 1 without a number for `price`*"),
            "{md}"
        );
    }
}
