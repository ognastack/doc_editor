//! Files in the vault that aren't notes: what kind each is and a read-only preview of it.
//!
//! Everything here is pure (bytes in, preview out), so it is tested without a vault and can
//! run on a worker thread. Reading the bytes is the store's job ([`doc_storage::VaultStore`]).

use std::path::Path;

/// The most bytes read to preview a text, code or table file.
pub const TEXT_READ_LIMIT: u64 = 1024 * 1024;
/// The most bytes read to preview a PDF or an image.
pub const BINARY_READ_LIMIT: u64 = 40 * 1024 * 1024;
/// Text previews stop after this many lines.
pub const MAX_TEXT_LINES: usize = 20_000;
/// Table previews stop after this many rows (the header included) and columns.
pub const MAX_TABLE_ROWS: usize = 2_000;
pub const MAX_TABLE_COLUMNS: usize = 64;
/// A table cell longer than this is cut, so one huge field can't make a giant row.
pub const MAX_CELL_CHARS: usize = 500;
/// PDF text previews stop after this many pages.
pub const MAX_PDF_PAGES: usize = 500;

/// What a file is, from its name (and, for unknown names, its first bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Image,
    /// Plain text or code; `language` names its syntax for highlighting.
    Text {
        language: Option<&'static str>,
    },
    /// Comma- or tab-separated values.
    Table {
        tab: bool,
    },
    Pdf,
    Audio,
    Video,
    Archive,
    /// Word processor, spreadsheet and slide files: opened in their own app.
    Office,
    Other,
}

impl FileKind {
    /// How the kind is named in the viewer.
    pub fn label(self) -> &'static str {
        match self {
            FileKind::Image => "Image",
            FileKind::Text { language: Some(_) } => "Code",
            FileKind::Text { language: None } => "Text",
            FileKind::Table { tab: false } => "CSV table",
            FileKind::Table { tab: true } => "TSV table",
            FileKind::Pdf => "PDF document",
            FileKind::Audio => "Audio",
            FileKind::Video => "Video",
            FileKind::Archive => "Archive",
            FileKind::Office => "Office document",
            FileKind::Other => "File",
        }
    }

    /// How many bytes to read to preview a file of this kind (none: only its details show).
    pub fn read_limit(self) -> u64 {
        match self {
            FileKind::Text { .. } | FileKind::Table { .. } => TEXT_READ_LIMIT,
            FileKind::Pdf => BINARY_READ_LIMIT,
            // The image decoder reads the file itself.
            FileKind::Image => 0,
            // Unknown files are sniffed: they may be text.
            FileKind::Other => TEXT_READ_LIMIT,
            FileKind::Audio | FileKind::Video | FileKind::Archive | FileKind::Office => 0,
        }
    }
}

/// The kind of file at `path`, by its extension.
pub fn classify(path: &Path) -> FileKind {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let code = |language: &'static str| FileKind::Text {
        language: Some(language),
    };
    match ext.as_str() {
        e if doc_markdown::embed::is_image_extension(e) => FileKind::Image,
        "csv" => FileKind::Table { tab: false },
        "tsv" | "tab" => FileKind::Table { tab: true },
        "pdf" => FileKind::Pdf,
        "txt" | "text" | "log" | "out" | "rst" | "org" | "adoc" | "tex" | "bib" | "srt" | "vtt" => {
            FileKind::Text { language: None }
        }
        "json" | "jsonl" | "ndjson" | "geojson" | "ipynb" => code("json"),
        "yaml" | "yml" => code("yaml"),
        "toml" => code("toml"),
        "xml" | "plist" | "rss" | "atom" | "opml" => code("xml"),
        "html" | "htm" | "xhtml" => code("html"),
        "css" | "scss" | "sass" | "less" => code("css"),
        "js" | "mjs" | "cjs" | "jsx" => code("javascript"),
        "ts" | "tsx" | "mts" => code("typescript"),
        "py" | "pyw" => code("python"),
        "rs" => code("rust"),
        "go" => code("go"),
        "java" => code("java"),
        "kt" | "kts" => code("kotlin"),
        "swift" => code("swift"),
        "c" | "h" => code("c"),
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => code("cpp"),
        "cs" => code("csharp"),
        "rb" => code("ruby"),
        "php" => code("php"),
        "lua" => code("lua"),
        "r" => code("r"),
        "sql" => code("sql"),
        "sh" | "bash" | "zsh" | "fish" => code("bash"),
        "ps1" => code("powershell"),
        "ini" | "cfg" | "conf" | "env" | "properties" => code("ini"),
        "dockerfile" => code("dockerfile"),
        "diff" | "patch" => code("diff"),
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "aac" | "opus" | "aiff" => FileKind::Audio,
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "wmv" => FileKind::Video,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" => FileKind::Archive,
        "doc" | "docx" | "odt" | "rtf" | "pages" | "xls" | "xlsx" | "ods" | "numbers" | "ppt"
        | "pptx" | "odp" | "key" | "epub" => FileKind::Office,
        _ => match name.as_str() {
            "dockerfile" | "containerfile" => code("dockerfile"),
            "makefile" | "justfile" => code("makefile"),
            "license" | "readme" | "changelog" | "authors" | "notice" => {
                FileKind::Text { language: None }
            }
            _ => FileKind::Other,
        },
    }
}

/// Whether `bytes` look like text: no NUL bytes near the start, and UTF-8 (a multi-byte
/// character cut at the end of a read is fine).
pub fn looks_like_text(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && e.valid_up_to() + 4 > head.len(),
    }
}

/// Text to show, cut to [`MAX_TEXT_LINES`] lines.
#[derive(Debug, Clone, PartialEq)]
pub struct TextPreview {
    pub text: String,
    pub lines: usize,
    /// The file goes on past what is shown.
    pub truncated: bool,
}

/// The text of a file known to hold text: UTF-8 (a character cut at the end of the read is
/// fine), UTF-16 with a byte order mark, or else Windows-1252 (Latin-1), as spreadsheets
/// often save. `None` when it has NUL bytes, so isn't text after all.
pub fn decode_text(bytes: &[u8]) -> Option<String> {
    if let Some((enc, bom)) = encoding_rs::Encoding::for_bom(bytes)
        && enc != encoding_rs::UTF_8
    {
        let (text, _) = enc.decode_without_bom_handling(&bytes[bom..]);
        return Some(text.into_owned());
    }
    let head = &bytes[..bytes.len().min(8192)];
    if head.contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        // Only a character cut by the read limit: drop it.
        Err(e) if e.error_len().is_none() => {
            Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned())
        }
        Err(_) => {
            let (text, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
            Some(text.into_owned())
        }
    }
}

/// The text of `bytes` (read from a file of `total` bytes), decoded by [`decode_text`] (or
/// as UTF-8 with bad bytes replaced), a byte order mark dropped, Windows line ends made
/// plain.
pub fn text_preview(bytes: &[u8], total: u64) -> TextPreview {
    let mut text =
        decode_text(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned());
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    if text.contains('\r') {
        text = text.replace("\r\n", "\n").replace('\r', "\n");
    }
    let mut truncated = (bytes.len() as u64) < total;
    if truncated {
        // The read stopped mid-line (and maybe mid-character): end at the last whole line.
        if let Some(end) = text.rfind('\n') {
            text.truncate(end + 1);
        }
    }
    let mut lines = 0;
    let mut cut_at = None;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            lines += 1;
            if lines == MAX_TEXT_LINES {
                cut_at = Some(i + 1);
                break;
            }
        }
    }
    if let Some(at) = cut_at
        && at < text.len()
    {
        text.truncate(at);
        truncated = true;
    }
    let lines = text.lines().count();
    TextPreview {
        text,
        lines,
        truncated,
    }
}

/// Rows of a table file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TablePreview {
    /// The first row is the header. Every row has `columns` cells.
    pub rows: Vec<Vec<String>>,
    pub columns: usize,
    /// More rows (or more columns) than are shown.
    pub more_rows: bool,
    pub more_columns: bool,
}

/// The field separator a CSV file most likely uses: `,`, `;`, tab or `|`, whichever splits
/// the first lines most consistently.
pub fn sniff_delimiter(text: &str) -> char {
    let sample: Vec<&str> = text.lines().filter(|l| !l.is_empty()).take(20).collect();
    let mut best = (',', 0usize);
    for d in [',', ';', '\t', '|'] {
        let counts: Vec<usize> = sample
            .iter()
            .map(|l| split_row(l, d).len().saturating_sub(1))
            .collect();
        let Some(&first) = counts.first() else {
            continue;
        };
        // Lines that agree with the first, weighted by how many fields that gives.
        let agree = counts.iter().filter(|&&c| c == first).count();
        let score = if first == 0 { 0 } else { agree * 100 + first };
        if score > best.1 {
            best = (d, score);
        }
    }
    best.0
}

/// One line's fields (quotes handled within the line; used to sniff the separator).
fn split_row(line: &str, delimiter: char) -> Vec<String> {
    parse_table(line, delimiter)
        .rows
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// Parse delimited text (RFC 4180: fields in double quotes may hold the separator, line
/// breaks and doubled quotes). Rows are padded to the widest row; at most
/// [`MAX_TABLE_ROWS`] rows and [`MAX_TABLE_COLUMNS`] columns are kept.
pub fn parse_table(text: &str, delimiter: char) -> TablePreview {
    let mut out = TablePreview::default();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut field_chars = 0usize;
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    let push_char = |field: &mut String, field_chars: &mut usize, c: char| {
        if *field_chars < MAX_CELL_CHARS {
            field.push(c);
        } else if *field_chars == MAX_CELL_CHARS {
            field.push('…');
        }
        *field_chars += 1;
    };
    let end_field = |row: &mut Vec<String>,
                     field: &mut String,
                     field_chars: &mut usize,
                     more_columns: &mut bool| {
        if row.len() < MAX_TABLE_COLUMNS {
            // Line breaks inside a quoted field show as spaces in a cell.
            row.push(std::mem::take(field).replace('\n', " "));
        } else {
            *more_columns = true;
            field.clear();
        }
        *field_chars = 0;
    };
    let mut row_has_content = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    push_char(&mut field, &mut field_chars, '"');
                } else {
                    in_quotes = false;
                }
            } else {
                push_char(
                    &mut field,
                    &mut field_chars,
                    if c == '\r' { ' ' } else { c },
                );
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => {
                in_quotes = true;
                row_has_content = true;
            }
            '\r' => {}
            '\n' => {
                if row_has_content || !field.is_empty() || !row.is_empty() {
                    end_field(
                        &mut row,
                        &mut field,
                        &mut field_chars,
                        &mut out.more_columns,
                    );
                    if out.rows.len() < MAX_TABLE_ROWS {
                        out.rows.push(std::mem::take(&mut row));
                    } else {
                        out.more_rows = true;
                        break;
                    }
                }
                row.clear();
                row_has_content = false;
            }
            c if c == delimiter => {
                row_has_content = true;
                end_field(
                    &mut row,
                    &mut field,
                    &mut field_chars,
                    &mut out.more_columns,
                );
            }
            c => {
                row_has_content = true;
                push_char(&mut field, &mut field_chars, c);
            }
        }
    }
    if !out.more_rows && (row_has_content || !field.is_empty() || !row.is_empty()) {
        end_field(
            &mut row,
            &mut field,
            &mut field_chars,
            &mut out.more_columns,
        );
        if out.rows.len() < MAX_TABLE_ROWS {
            out.rows.push(row);
        } else {
            out.more_rows = true;
        }
    }
    out.columns = out.rows.iter().map(Vec::len).max().unwrap_or(0);
    for r in &mut out.rows {
        r.resize(out.columns, String::new());
    }
    out
}

/// What a file shows in the viewer.
#[derive(Debug, Clone, PartialEq)]
pub enum FilePreview {
    /// Shown from its path by the image decoder.
    Image,
    Text {
        text: TextPreview,
        language: Option<&'static str>,
    },
    Table {
        table: TablePreview,
        /// The file as text too, for the Raw view.
        raw: TextPreview,
    },
    /// The text of each page.
    Pdf {
        pages: Vec<String>,
        /// More pages than are shown.
        more_pages: bool,
    },
    /// Only the file's details (and why, when it couldn't be read).
    Details { reason: Option<String> },
}

/// The preview of a file of `kind`, from its first bytes (`total` is its whole size). Never
/// panics: a parser that fails (or panics on a broken file) gives [`FilePreview::Details`]
/// with the reason.
pub fn preview(kind: FileKind, bytes: &[u8], total: u64) -> FilePreview {
    preview_with(kind, bytes, total, extract_pdf_text)
}

/// [`preview`], reading a PDF's text with `pdf_text`. PDF parsing can't be made safe in
/// the app's own process (a crafted file can overflow the stack or inflate to gigabytes),
/// so the app passes a reader that runs it in a helper process it can kill.
pub fn preview_with(
    kind: FileKind,
    bytes: &[u8],
    total: u64,
    pdf_text: impl FnOnce(&[u8]) -> Result<Vec<String>, String>,
) -> FilePreview {
    match kind {
        FileKind::Image => FilePreview::Image,
        FileKind::Text { language } => {
            if decode_text(bytes).is_some() {
                FilePreview::Text {
                    text: text_preview(bytes, total),
                    language,
                }
            } else {
                FilePreview::Details {
                    reason: Some("This file isn't text.".into()),
                }
            }
        }
        FileKind::Table { tab } => {
            if decode_text(bytes).is_none() {
                return FilePreview::Details {
                    reason: Some("This file isn't text.".into()),
                };
            }
            let raw = text_preview(bytes, total);
            let delimiter = if tab {
                '\t'
            } else {
                sniff_delimiter(&raw.text)
            };
            let mut table = parse_table(&raw.text, delimiter);
            table.more_rows |= raw.truncated;
            FilePreview::Table { table, raw }
        }
        FileKind::Pdf => {
            if (bytes.len() as u64) < total {
                return FilePreview::Details {
                    reason: Some(format!(
                        "This PDF is over {} MB, too big to read here.",
                        BINARY_READ_LIMIT / (1024 * 1024)
                    )),
                };
            }
            match pdf_text(bytes) {
                Ok(mut pages) => {
                    let more_pages = pages.len() > MAX_PDF_PAGES;
                    pages.truncate(MAX_PDF_PAGES);
                    FilePreview::Pdf { pages, more_pages }
                }
                Err(reason) => FilePreview::Details {
                    reason: Some(reason),
                },
            }
        }
        FileKind::Other if !bytes.is_empty() && looks_like_text(bytes) => FilePreview::Text {
            text: text_preview(bytes, total),
            language: None,
        },
        FileKind::Other
        | FileKind::Audio
        | FileKind::Video
        | FileKind::Archive
        | FileKind::Office => FilePreview::Details { reason: None },
    }
}

/// The text of each page of a PDF, tidied: runs of blank lines folded, trailing spaces cut.
///
/// Run this only where a crash or a runaway can be contained (a helper process with
/// limits): `catch_unwind` catches the parser's panics but not a stack overflow.
pub fn extract_pdf_text(bytes: &[u8]) -> Result<Vec<String>, String> {
    if !bytes.starts_with(b"%PDF-")
        && !bytes[..bytes.len().min(1024)]
            .windows(5)
            .any(|w| w == b"%PDF-")
    {
        return Err("This isn't a PDF file.".into());
    }
    // The PDF parser can panic on a damaged file: that must not take the app down.
    let result = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(bytes));
    let pages = match result {
        Ok(Ok(pages)) => pages,
        Ok(Err(e)) => return Err(format!("This PDF couldn't be read ({e}).")),
        Err(_) => return Err("This PDF couldn't be read: it may be damaged.".into()),
    };
    Ok(pages.into_iter().map(|p| tidy_page(&p)).collect())
}

fn tidy_page(page: &str) -> String {
    let mut out = String::new();
    let mut blank_run = 0;
    for line in page.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank_run += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank_run > 0 { "\n\n" } else { "\n" });
        }
        blank_run = 0;
        out.push_str(line);
    }
    out
}

/// A byte count as people read it: `812 B`, `14.2 KB`, `3.1 MB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_come_from_names() {
        assert_eq!(classify(Path::new("a/Chart.PNG")), FileKind::Image);
        // Every picture the editor embeds is an image here too, and never a note.
        for ext in doc_markdown::embed::IMAGE_EXTENSIONS {
            let name = format!("a/Pic.{}", ext.to_uppercase());
            assert_eq!(classify(Path::new(&name)), FileKind::Image, "{name}");
            assert!(!doc_markdown::embed::may_name_a_note(&name), "{name}");
        }
        assert_eq!(classify(Path::new("x.tsv")), FileKind::Table { tab: true });
        assert_eq!(
            classify(Path::new("main.rs")),
            FileKind::Text {
                language: Some("rust")
            }
        );
        assert_eq!(
            classify(Path::new("Dockerfile")),
            FileKind::Text {
                language: Some("dockerfile")
            }
        );
        assert_eq!(classify(Path::new("talk.mp4")), FileKind::Video);
        assert_eq!(classify(Path::new("report.docx")), FileKind::Office);
        assert_eq!(classify(Path::new("noext")), FileKind::Other);
        assert_eq!(FileKind::Audio.read_limit(), 0);
    }

    #[test]
    fn text_is_cut_at_whole_lines_and_cleaned() {
        let p = text_preview("\u{feff}a\r\nb\r\nc".as_bytes(), 9);
        assert_eq!(p.text, "a\nb\nc");
        assert!(!p.truncated);
        // A read that stopped mid-line (and mid-character) ends at the last whole line.
        let bytes = "one\ntwo\nthré".as_bytes();
        let p = text_preview(&bytes[..bytes.len() - 1], 100);
        assert_eq!(p.text, "one\ntwo\n");
        assert!(p.truncated);
        let many = "x\n".repeat(MAX_TEXT_LINES + 5);
        let p = text_preview(many.as_bytes(), many.len() as u64);
        assert_eq!(p.lines, MAX_TEXT_LINES);
        assert!(p.truncated);
    }

    #[test]
    fn binary_is_not_text() {
        assert_eq!(
            decode_text(b"name,caf\xe9\n").as_deref(),
            Some("name,caf\u{e9}\n")
        );
        assert_eq!(
            decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]).as_deref(),
            Some("hi"),
            "UTF-16 with a byte order mark"
        );
        assert_eq!(decode_text(b"a\0b"), None);
        assert_eq!(
            decode_text("caf\u{e9}".as_bytes()).as_deref(),
            Some("caf\u{e9}")
        );
        assert!(looks_like_text(b"hello"));
        assert!(!looks_like_text(b"PNG\0\x01"));
        assert!(!looks_like_text(&[
            0xff, 0xfe, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46
        ]));
        // A character cut at the end of the read is fine.
        let s = "abc é".as_bytes();
        assert!(looks_like_text(&s[..s.len() - 1]));
        assert!(matches!(
            preview(FileKind::Other, b"\0\0\0", 3),
            FilePreview::Details { reason: None }
        ));
        assert!(matches!(
            preview(FileKind::Other, b"plain words", 11),
            FilePreview::Text { .. }
        ));
    }

    #[test]
    fn csv_handles_quotes_separators_and_ragged_rows() {
        let t = parse_table(
            "name,note\n\"Smith, J\",\"said \"\"hi\"\"\nthen left\"\nshort\n\n",
            ',',
        );
        assert_eq!(
            t.rows,
            [
                vec!["name".to_string(), "note".to_string()],
                vec!["Smith, J".to_string(), "said \"hi\" then left".to_string()],
                vec!["short".to_string(), String::new()],
            ]
        );
        assert_eq!(t.columns, 2);
        assert_eq!(sniff_delimiter("a;b;c\n1;2;3\n"), ';');
        assert_eq!(sniff_delimiter("a,b\n\"x;y\",2\n"), ',');
        assert_eq!(sniff_delimiter("a\tb\n1\t2\n"), '\t');
        // Empty fields and a missing final newline.
        let t = parse_table("a,,c\n1,2,3", ',');
        assert_eq!(t.rows[0], ["a", "", "c"]);
        assert_eq!(t.rows[1], ["1", "2", "3"]);
    }

    #[test]
    fn big_tables_are_capped() {
        let wide = (0..100)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let t = parse_table(&format!("{wide}\n{wide}\n"), ',');
        assert_eq!(t.columns, MAX_TABLE_COLUMNS);
        assert!(t.more_columns);
        let long = "1,2\n".repeat(MAX_TABLE_ROWS + 10);
        let t = parse_table(&long, ',');
        assert_eq!(t.rows.len(), MAX_TABLE_ROWS);
        assert!(t.more_rows);
        let cell = "x".repeat(MAX_CELL_CHARS * 3);
        let t = parse_table(&cell, ',');
        assert_eq!(t.rows[0][0].chars().count(), MAX_CELL_CHARS + 1);
        // An unclosed quote doesn't loop or lose the rest.
        let t = parse_table("\"open,1\n2,3", ',');
        assert_eq!(t.rows.len(), 1);
    }

    /// A two-page PDF with a line of text on each page.
    pub(crate) fn sample_pdf() -> Vec<u8> {
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> >>".to_owned(),
            stream("BT /F1 18 Tf 20 100 Td (Hello research notes) Tj ET"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 7 0 R /Resources << /Font << /F1 6 0 R >> >> >>".to_owned(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            stream("BT /F1 18 Tf 20 100 Td (Second page text) Tj ET"),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
        for o in offsets {
            out.extend(format!("{o:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .bytes(),
        );
        out
    }

    fn stream(content: &str) -> String {
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
    }

    #[test]
    fn pdf_text_is_read_per_page_and_broken_pdfs_explain() {
        let pdf = sample_pdf();
        match preview(FileKind::Pdf, &pdf, pdf.len() as u64) {
            FilePreview::Pdf { pages, more_pages } => {
                assert_eq!(pages, ["Hello research notes", "Second page text"]);
                assert!(!more_pages);
            }
            other => panic!("{other:?}"),
        }
        for broken in [
            b"not a pdf at all".to_vec(),
            b"%PDF-1.4 garbage".to_vec(),
            pdf[..pdf.len() / 2].to_vec(),
        ] {
            assert!(
                matches!(
                    preview(FileKind::Pdf, &broken, broken.len() as u64),
                    FilePreview::Details { reason: Some(_) }
                ),
                "{:?}",
                String::from_utf8_lossy(&broken[..broken.len().min(20)])
            );
        }
        // Cut by the read limit: not parsed.
        assert!(matches!(
            preview(FileKind::Pdf, &pdf, pdf.len() as u64 * 10),
            FilePreview::Details { reason: Some(_) }
        ));
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(human_size(812), "812 B");
        assert_eq!(human_size(14_540), "14.2 KB");
        assert_eq!(human_size(3 * 1024 * 1024 + 200_000), "3.2 MB");
        assert_eq!(human_size(500 * 1024 * 1024), "500 MB");
    }
}
