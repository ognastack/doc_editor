//! Embeds of notes: `![[Note]]` (the whole note), `![[Note#Heading]]` (a heading's section,
//! `![[Note#A#B]]` for B inside A) and `![[Note#^id]]` (one block). This module finds the
//! embed lines a preview draws as cards and the part of a note each names; the kernel reads
//! the notes.

use std::fmt;
use std::ops::Range;

use crate::blocks::block_range;
use crate::bridge::{ParsedWikilink, parse_wikilinks};
use crate::fence::{FenceLine, FenceTracker};
use crate::metadata::frontmatter_end_offset;
use crate::sections::{SubpathError, section_range};

/// What part of a note a link names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Subpath {
    /// The whole note (its text without front matter).
    Whole,
    /// A heading's section; more than one heading for one inside another (`A#B`).
    Heading(Vec<String>),
    /// A block, by its ID (without the `^`).
    Block(String),
}

impl Subpath {
    /// What it names, in a word: `"whole"`, `"heading"` or `"block"` (the editor API's
    /// `part.kind`).
    pub fn kind(&self) -> &'static str {
        match self {
            Subpath::Whole => "whole",
            Subpath::Heading(_) => "heading",
            Subpath::Block(_) => "block",
        }
    }

    /// The `#…` a link writes for it (empty for the whole note).
    pub fn suffix(&self) -> String {
        match self {
            Subpath::Whole => String::new(),
            Subpath::Heading(path) => format!("#{}", path.join("#")),
            Subpath::Block(id) => format!("#^{id}"),
        }
    }
}

/// The subpath of a link's heading part (what [`ParsedWikilink::heading`] holds: `A#B`,
/// `^id`), `None` meaning the whole note.
pub fn parse_subpath(heading: Option<&str>) -> Subpath {
    let Some(h) = heading.map(str::trim).filter(|h| !h.is_empty()) else {
        return Subpath::Whole;
    };
    if let Some(id) = h.strip_prefix('^') {
        return Subpath::Block(id.trim().to_owned());
    }
    let parts: Vec<String> = h
        .split('#')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    if parts.is_empty() {
        Subpath::Whole
    } else {
        Subpath::Heading(parts)
    }
}

/// Why a note has no such part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartError {
    /// No heading with this text.
    MissingHeading(String),
    /// No block with this ID.
    MissingBlock(String),
}

impl fmt::Display for PartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PartError::MissingHeading(h) => write!(f, "no heading \"{h}\" in the note"),
            PartError::MissingBlock(id) => write!(f, "no block ^{id} in the note"),
        }
    }
}

impl std::error::Error for PartError {}

/// The bytes of `source` that `subpath` names: the text after front matter, a heading's
/// section (its heading line included) or a block.
pub fn note_part(source: &str, subpath: &Subpath) -> Result<Range<usize>, PartError> {
    match subpath {
        Subpath::Whole => Ok(frontmatter_end_offset(source).min(source.len())..source.len()),
        Subpath::Heading(path) => section_range(source, path).map_err(|e| match e {
            SubpathError::HeadingNotFound(h) => PartError::MissingHeading(h),
        }),
        Subpath::Block(id) => block_range(source, id)
            .map(|b| b.block)
            .ok_or_else(|| PartError::MissingBlock(id.clone())),
    }
}

/// The line (from 1) a link's heading part (`Heading`, `A#B`, `^id`) jumps to in `source`:
/// a block's first line, a section's heading. `None` when there is no such part.
pub fn subpath_line(source: &str, heading: &str) -> Option<usize> {
    let subpath = parse_subpath(Some(heading));
    if subpath == Subpath::Whole {
        return None;
    }
    let range = note_part(source, &subpath).ok()?;
    Some(source[..range.start].matches('\n').count() + 1)
}

/// Extensions of pictures (lowercase): an embed shows them, the file list calls them
/// images.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif", "tif", "tiff", "ico", "heic",
];

/// Extensions (lowercase) of the other files a vault holds beside its notes, which an embed
/// shows as themselves (a PDF, a recording) and a link check doesn't take for notes.
const OTHER_ATTACHMENT_EXTENSIONS: &[&str] = &[
    "pdf",
    "mp3",
    "wav",
    "ogg",
    "m4a",
    "flac",
    "aac",
    "webm",
    "mp4",
    "mov",
    "mkv",
    "avi",
    "canvas",
    "base",
    "excalidraw",
    "txt",
    "csv",
    "json",
    "zip",
    "docx",
    "xlsx",
    "pptx",
    "html",
];

/// Whether `ext` (any case) is a picture's ([`IMAGE_EXTENSIONS`]).
pub fn is_image_extension(ext: &str) -> bool {
    IMAGE_EXTENSIONS.iter().any(|a| ext.eq_ignore_ascii_case(a))
}

/// Whether `ext` (any case) is an attachment's, a file notes never are: a picture, a PDF, a
/// recording, a canvas…; the one list the editor goes by.
pub fn is_attachment_extension(ext: &str) -> bool {
    is_image_extension(ext)
        || OTHER_ATTACHMENT_EXTENSIONS
            .iter()
            .any(|a| ext.eq_ignore_ascii_case(a))
}

/// An embed target that is a note by its name alone: `![[Draft]]`, `![[Draft.md]]`, or
/// none (`![[#Heading]]`, this note). A name with some other dot in it (`![[Release 1.0]]`,
/// `![[notes.txt]]`) may be a note or a file: see [`may_name_a_note`].
pub fn names_a_note(target: &str) -> bool {
    let name = target.rsplit(['/', '\\']).next().unwrap_or(target);
    match name.rsplit_once('.') {
        Some((_, ext)) => {
            ext.eq_ignore_ascii_case("md")
                || ext.eq_ignore_ascii_case("markdown")
                // Not an extension: part of the name.
                || ext.is_empty()
                || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
        }
        None => true,
    }
}

/// An embed target that can be a note: anything but a file of a kind notes never are
/// (`![[chart.png]]`, `![[report.pdf]]`). Whether `![[Release 1.0]]` is one depends on the
/// vault: a note of that name is, else it is a file's name.
pub fn may_name_a_note(target: &str) -> bool {
    let name = target.rsplit(['/', '\\']).next().unwrap_or(target);
    names_a_note(target)
        || name
            .rsplit_once('.')
            .is_none_or(|(_, ext)| !is_attachment_extension(ext))
}

/// An embed of a note on a line of its own, which the preview draws as a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEmbed {
    pub link: ParsedWikilink,
    /// The line's bytes, its line break included.
    pub line_range: Range<usize>,
}

/// The lines of `source` (from `body_start`) that hold nothing but one `![[…]]` of what may
/// be a note ([`may_name_a_note`]), with at most three spaces before it. Embeds in a list,
/// quote or table, in code (fenced or indented), in an HTML block, or among other text stay
/// links.
pub fn find_block_embeds(source: &str, body_start: usize) -> Vec<BlockEmbed> {
    if !source.contains("![[") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut fences = FenceTracker::new();
    let mut offset = 0usize;
    // Inside an HTML block (it runs to the next blank line), and after a blank line.
    let mut in_html = false;
    for raw in source.split_inclusive('\n') {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        if fences.classify(line) != FenceLine::Outside || start < body_start {
            continue;
        }
        let t = line.trim();
        if t.is_empty() {
            in_html = false;
            continue;
        }
        let indent: usize = line
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .map(|b| if b == b'\t' { 4 } else { 1 })
            .sum();
        if indent <= 3
            && t.starts_with('<')
            && t[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!')
        {
            in_html = true;
        }
        if in_html || indent > 3 || !t.starts_with("![[") || !t.ends_with("]]") {
            continue;
        }
        let mut links = parse_wikilinks(line);
        if links.len() != 1 {
            continue;
        }
        let mut link = links.remove(0);
        if !link.is_embed || link.raw != t || !may_name_a_note(&link.target) {
            continue;
        }
        link.byte_range = start + link.byte_range.start..start + link.byte_range.end;
        out.push(BlockEmbed {
            link,
            line_range: start..offset,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subpaths_read_headings_paths_and_blocks() {
        assert_eq!(parse_subpath(None), Subpath::Whole);
        assert_eq!(parse_subpath(Some(" ")), Subpath::Whole);
        assert_eq!(parse_subpath(Some("^abc")), Subpath::Block("abc".into()));
        assert_eq!(
            parse_subpath(Some("A#B")),
            Subpath::Heading(vec!["A".into(), "B".into()])
        );
        assert_eq!(
            Subpath::Heading(vec!["A".into(), "B".into()]).suffix(),
            "#A#B"
        );
        assert_eq!(Subpath::Block("x".into()).suffix(), "#^x");
    }

    #[test]
    fn parts_are_the_body_a_section_or_a_block() {
        let src = "---\ntags: a\n---\n# T\n## Q3\nRose. ^r\n## Q4\nFlat\n";
        assert_eq!(
            &src[note_part(src, &Subpath::Whole).unwrap()],
            "# T\n## Q3\nRose. ^r\n## Q4\nFlat\n"
        );
        let q3 = note_part(src, &parse_subpath(Some("Q3"))).unwrap();
        assert_eq!(&src[q3], "## Q3\nRose. ^r\n");
        let r = note_part(src, &parse_subpath(Some("^r"))).unwrap();
        assert_eq!(&src[r], "Rose. ^r");
        assert_eq!(
            note_part(src, &parse_subpath(Some("Q5"))),
            Err(PartError::MissingHeading("Q5".into()))
        );
        assert_eq!(
            note_part(src, &parse_subpath(Some("^zz"))),
            Err(PartError::MissingBlock("zz".into()))
        );
    }

    #[test]
    fn only_embeds_of_notes_on_their_own_line_are_cards() {
        let src = "Text ![[Inline]] here\n![[Note#Head|Alias]]\n  ![[Other]]\r\n    ![[Code]]\n- ![[InList]]\n> ![[InQuote]]\n![[pic.png]]\n![[doc.pdf]]\n![[v1.2 plan]]\n![[#Local]]\n```\n![[Fenced]]\n```\n![[A]] ![[B]]\n";
        let found: Vec<(String, String)> = find_block_embeds(src, 0)
            .into_iter()
            .map(|e| (e.link.raw.clone(), src[e.line_range].to_owned()))
            .collect();
        assert_eq!(
            found,
            [
                (
                    "![[Note#Head|Alias]]".into(),
                    "![[Note#Head|Alias]]\n".into()
                ),
                ("![[Other]]".into(), "  ![[Other]]\r\n".into()),
                ("![[v1.2 plan]]".into(), "![[v1.2 plan]]\n".into()),
                ("![[#Local]]".into(), "![[#Local]]\n".into()),
            ]
        );
        let e = &find_block_embeds(src, 0)[0];
        assert_eq!(&src[e.link.byte_range.clone()], "![[Note#Head|Alias]]");
        assert!(find_block_embeds("no embeds", 0).is_empty());
        // Front matter is skipped.
        assert!(find_block_embeds("![[x]]\n", 3).is_empty());
    }

    #[test]
    fn links_jump_to_blocks_and_nested_sections() {
        let src = "# T\n## A\n### B\nx\n## C\n### B\nPara\nends ^p\n";
        assert_eq!(subpath_line(src, "C#B"), Some(6));
        assert_eq!(subpath_line(src, "B"), Some(3));
        assert_eq!(subpath_line(src, "^p"), Some(7));
        assert_eq!(subpath_line(src, "^zz"), None);
    }

    #[test]
    fn note_names_and_files() {
        assert!(names_a_note("Draft"));
        assert!(names_a_note("Folder/Draft.MD"));
        assert!(names_a_note("Draft.markdown"));
        assert!(names_a_note(""));
        assert!(names_a_note("v1.2 plan"));
        assert!(!names_a_note("chart.png"));
        assert!(!names_a_note("report.pdf"));
    }

    #[test]
    fn dotted_names_may_be_notes_but_files_are_not() {
        for name in ["Release 1.0", "v1.2", "Meeting 2024.01", "Draft.md", "#H"] {
            assert!(may_name_a_note(name), "{name}");
        }
        for name in ["chart.png", "report.PDF", "talk.mp3", "notes.txt"] {
            assert!(!may_name_a_note(name), "{name}");
        }
        assert!(!names_a_note("Release 1.0"), "the vault decides");
    }

    #[test]
    fn embed_lines_in_code_or_html_stay_links() {
        assert!(find_block_embeds("\t![[TabCode]]\n", 0).is_empty());
        assert!(find_block_embeds("    ![[Indented]]\n", 0).is_empty());
        assert!(find_block_embeds("<div>\n![[InHtml]]\n</div>\n", 0).is_empty());
        assert_eq!(find_block_embeds("<div></div>\n\n![[After]]\n", 0).len(), 1);
        assert_eq!(find_block_embeds("![[Release 1.0]]\n", 0).len(), 1);
        assert!(find_block_embeds("![[chart.png]]\n", 0).is_empty());
    }

    #[test]
    fn a_hash_in_a_heading_is_found_whole() {
        let src = "# Top\n\n## C# tips\nbody\n";
        assert_eq!(subpath_line(src, "C# tips"), Some(3));
        let part = note_part(src, &parse_subpath(Some("C# tips"))).unwrap();
        assert_eq!(&src[part], "## C# tips\nbody\n");
    }
}
