//! Links from one note to another written as standard Markdown: `[text](Other.md)`,
//! `[text](sub/Other%20Note.md#Heading)`, `[text](<Other Note.md>)`, and reference
//! definitions (`[ref]: Other.md`).
//!
//! A destination counts when it has no URL scheme (`https:`, `mailto:`, `file:`, …), is not
//! only a `#heading` in the same note, and names a `.md` or `.markdown` file. It is found by
//! the same scan as web links ([`crate::links`]), so code, pictures and front matter are
//! skipped. Where it goes is [`note_link_candidates`]: beside the linking note first, then
//! from the vault's top (from the top only when it starts with `/`), the rule clicking a link
//! follows too. [`note_link_destination`] writes a link to another note the way the link
//! was written.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use crate::links::scan_links;

/// A standard Markdown link to a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownNoteLink {
    /// The link's text; `None` for a reference definition (`[ref]: Other.md`).
    pub text: Option<String>,
    /// The path as written, decoded (`%20` is a space), without `#fragment` or `?query`.
    pub path: String,
    /// The `#heading` or `#^block` after the path, decoded and without `#`.
    pub fragment: Option<String>,
    /// The destination exactly as written (without angle brackets or a title).
    pub dest: String,
    /// The whole link as written.
    pub raw: String,
    /// Where the whole link is in the source.
    pub byte_range: Range<usize>,
    /// Where the destination is in the source: what a rewrite replaces.
    pub dest_range: Range<usize>,
    /// Whether the destination was written in angle brackets (`<Other Note.md>`).
    pub angle: bool,
    /// 1-based line.
    pub line: usize,
}

/// What a link's path is counted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkBase {
    /// The linking note's folder (`Other.md`, `../Other.md`).
    NoteFolder,
    /// The vault's top, written without a leading `/` (`Notes/Other.md` that isn't beside
    /// the linking note).
    VaultTop,
    /// The vault's top, written with a leading `/` (`/Notes/Other.md`).
    Absolute,
}

/// Every Markdown link to a note in `source`, in order. See the module docs for what counts.
pub fn parse_markdown_note_links(source: &str) -> Vec<MarkdownNoteLink> {
    scan_links(source)
        .1
        .into_iter()
        .filter_map(|d| {
            let dest = source.get(d.dest_range.clone())?;
            let (path, fragment) = note_destination(dest)?;
            Some(MarkdownNoteLink {
                text: d.text,
                path,
                fragment,
                dest: dest.to_owned(),
                raw: source.get(d.link_range.clone())?.to_owned(),
                byte_range: d.link_range,
                dest_range: d.dest_range,
                angle: d.angle,
                line: d.line,
            })
        })
        .collect()
}

/// The decoded path and fragment of a link destination that names a note; `None` for web
/// addresses, other schemes, same-note `#headings` and files that aren't notes.
pub fn note_destination(dest: &str) -> Option<(String, Option<String>)> {
    let dest = dest.trim();
    if dest.is_empty() || dest.starts_with('#') || dest.starts_with("//") || has_scheme(dest) {
        return None;
    }
    let cut = dest.find(['?', '#']).unwrap_or(dest.len());
    let path = percent_decode(&dest[..cut]);
    let fragment = dest[cut..]
        .split_once('#')
        .map(|(_, f)| percent_decode(f))
        .filter(|f| !f.trim().is_empty());
    is_note_path(&path).then_some((path, fragment))
}

/// Whether `path` names a Markdown note: a file name ending in `.md` or `.markdown` (any
/// case), with something before the extension.
pub fn is_note_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    [".md", ".markdown"]
        .iter()
        .any(|ext| name.len() > ext.len() && name.ends_with(ext))
}

/// Where a link's decoded `path` in the note at `from_note` may go, in the order to try:
/// beside the note, then from the vault's top; only from the top for a path starting with
/// `/`. A path that climbs out of the vault (`../../x.md` from a top-level note) has no
/// place there. Each comes with the base it was counted from.
pub fn note_link_candidates(from_note: &Path, path: &str) -> Vec<(PathBuf, LinkBase)> {
    if let Some(rest) = path.strip_prefix('/') {
        return join_lexically(Path::new(""), rest)
            .map(|p| (p, LinkBase::Absolute))
            .into_iter()
            .collect();
    }
    let folder = from_note.parent().unwrap_or(Path::new(""));
    let mut out = Vec::with_capacity(2);
    if let Some(p) = join_lexically(folder, path) {
        out.push((p, LinkBase::NoteFolder));
    }
    if let Some(p) = join_lexically(Path::new(""), path)
        && !out.iter().any(|(q, _)| *q == p)
    {
        out.push((p, LinkBase::VaultTop));
    }
    out
}

/// The destination to put in place of `link`'s so that it names `target` from the note at
/// `from_note`, counted from `base`. It keeps how the link was written: angle brackets (or
/// `%20` for spaces without them), a leading `./`, and the `#fragment` (or `?query`) as it
/// was.
pub fn note_link_destination(
    link: &MarkdownNoteLink,
    from_note: &Path,
    target: &Path,
    base: LinkBase,
) -> String {
    let target_slash = slash_path(target);
    let path = match base {
        LinkBase::Absolute => format!("/{target_slash}"),
        LinkBase::VaultTop => target_slash,
        LinkBase::NoteFolder => {
            let rel = relative_path(from_note.parent().unwrap_or(Path::new("")), target);
            if link.dest.trim_start().starts_with("./") && !rel.starts_with("../") {
                format!("./{rel}")
            } else {
                rel
            }
        }
    };
    let dest = link.dest.trim();
    let suffix = dest.find(['?', '#']).map_or("", |i| &dest[i..]);
    format!("{}{suffix}", encode_path(&path, link.angle))
}

/// Rewrite the destination of each Markdown note link for which `new_dest` returns one
/// (see [`note_link_destination`]). Only the destination changes. Returns the text and how
/// many links changed.
pub fn retarget_markdown_note_links(
    content: &str,
    new_dest: impl FnMut(&MarkdownNoteLink) -> Option<String>,
) -> (String, usize) {
    let edits = markdown_note_link_edits(content, new_dest);
    let n = edits.len();
    (apply_edits(content, edits), n)
}

/// The edits [`retarget_markdown_note_links`] would make, as (byte range, new text), in order.
pub fn markdown_note_link_edits(
    content: &str,
    mut new_dest: impl FnMut(&MarkdownNoteLink) -> Option<String>,
) -> Vec<(Range<usize>, String)> {
    parse_markdown_note_links(content)
        .into_iter()
        .filter_map(|link| {
            let dest = new_dest(&link)?;
            // A destination can't hold a line break, nor (in angle brackets) a `>`.
            if dest.trim().is_empty() || dest.contains(['\n', '\r']) || dest == link.dest {
                return None;
            }
            if link.angle && dest.contains(['<', '>']) {
                return None;
            }
            Some((link.dest_range, dest))
        })
        .collect()
}

/// `text` with each (byte range, replacement) made. Ranges that overlap one made before, or
/// that don't fall on character boundaries, are skipped.
pub fn apply_edits(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::with_capacity(text.len() + 32);
    let mut last = 0;
    for (range, with) in edits {
        if range.start < last || text.get(range.clone()).is_none() {
            continue;
        }
        out.push_str(&text[last..range.start]);
        out.push_str(&with);
        last = range.end;
    }
    out.push_str(&text[last..]);
    out
}

/// Whether `dest` starts with a URL scheme (`https:`, `mailto:`, `C:`): letters, digits,
/// `+`, `-` or `.` after a letter, then `:`, before any `/`, `?` or `#`.
fn has_scheme(dest: &str) -> bool {
    let Some(colon) = dest.find(':') else {
        return false;
    };
    let scheme = &dest[..colon];
    scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// `%XX` sequences decoded; anything else, including a `%` not followed by two hex digits,
/// kept as it is.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `path` encoded for a link destination: what would end it or be read as something else
/// (`#`, `?`, `<`, `>`, a `%` before two hex digits, control characters, and, outside angle
/// brackets, white space and brackets) as `%XX`. Other characters, accents included, stay.
fn encode_path(path: &str, angle: bool) -> String {
    let mut out = String::with_capacity(path.len());
    let chars: Vec<char> = path.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let hex_follows = || {
            chars.get(i + 1).is_some_and(char::is_ascii_hexdigit)
                && chars.get(i + 2).is_some_and(char::is_ascii_hexdigit)
        };
        let encode = match c {
            '%' => hex_follows(),
            '#' | '?' | '<' | '>' | '\\' => true,
            c if c.is_control() => true,
            '(' | ')' => !angle,
            c if c.is_whitespace() => !angle,
            _ => false,
        };
        if encode {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `rel` (slash-separated) joined to the vault folder `base`, with `.` and `..` worked out;
/// `None` if it climbs out of the vault or names nothing.
fn join_lexically(base: &Path, rel: &str) -> Option<PathBuf> {
    let mut parts: Vec<String> = Vec::new();
    for c in base.components() {
        if let Component::Normal(p) = c {
            parts.push(p.to_string_lossy().into_owned());
        }
    }
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s.to_owned()),
        }
    }
    (!parts.is_empty()).then(|| parts.iter().collect())
}

/// `path` with `/` between its parts.
fn slash_path(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The path from the vault folder `from_dir` to `target`, with `..` where it climbs.
fn relative_path(from_dir: &Path, target: &Path) -> String {
    let from: Vec<String> = slash_path(from_dir)
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let to_slash = slash_path(target);
    let to: Vec<&str> = to_slash.split('/').collect();
    // The target's last part is its file name: only the folders can be shared.
    let common = from
        .iter()
        .zip(&to[..to.len().saturating_sub(1)])
        .take_while(|(a, b)| a.as_str() == **b)
        .count();
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend(&to[common..]);
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(source: &str) -> Vec<(String, Option<String>)> {
        parse_markdown_note_links(source)
            .into_iter()
            .map(|l| (l.path, l.fragment))
            .collect()
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn finds_each_way_of_writing_a_note_link() {
        let src = "See [plain](Other.md), [spaces](sub/Other%20Note.md#Heading), \
                   [angle](<Other Note.md>) and [block](./Daily.MD#^abc12).\n\
                   [up](../Up.markdown \"title\")\n\
                   [ref]: <Ref Note.md> \"t\"\n";
        assert_eq!(
            paths(src),
            [
                ("Other.md".into(), None),
                ("sub/Other Note.md".into(), Some("Heading".into())),
                ("Other Note.md".into(), None),
                ("./Daily.MD".into(), Some("^abc12".into())),
                ("../Up.markdown".into(), None),
                ("Ref Note.md".into(), None),
            ]
        );
        let links = parse_markdown_note_links(src);
        assert_eq!(links[0].raw, "[plain](Other.md)");
        assert_eq!(links[0].text.as_deref(), Some("plain"));
        assert_eq!(
            &src[links[1].dest_range.clone()],
            "sub/Other%20Note.md#Heading"
        );
        assert_eq!(&src[links[2].dest_range.clone()], "Other Note.md");
        assert!(links[2].angle);
        assert_eq!(links[4].line, 2);
        assert_eq!(links[5].text, None);
        assert_eq!(links[5].line, 3);
    }

    #[test]
    fn web_links_schemes_anchors_code_and_other_files_are_not_note_links() {
        let src = "---\nsee: [x](Front.md)\n---\n\
                   [web](https://a.com/x.md) [mail](mailto:a@b.md) [file](file:///x.md) \
                   [app](obsidian://open?file=x.md) [win](C:/x.md) [proto](//host/x.md)\n\
                   [here](#Heading) [pic](image.png) [pdf](<docs/a.pdf>) [none](Other)\n\
                   `[code](Code.md)` ![img](Pic.md)\n\
                   ```\n[fenced](Fenced.md)\n```\n\
                   [[Wiki.md]] \\[escaped](Esc.md) [dir](.md)\n";
        assert_eq!(paths(src), Vec::new());
    }

    #[test]
    fn candidates_are_beside_the_note_then_from_the_top() {
        let from = p("Projects/Plan.md");
        assert_eq!(
            note_link_candidates(&from, "Other.md"),
            [
                (p("Projects/Other.md"), LinkBase::NoteFolder),
                (p("Other.md"), LinkBase::VaultTop)
            ]
        );
        assert_eq!(
            note_link_candidates(&from, "../Notes/./Other.md"),
            [(p("Notes/Other.md"), LinkBase::NoteFolder)]
        );
        assert_eq!(
            note_link_candidates(&from, "/Notes/Other.md"),
            [(p("Notes/Other.md"), LinkBase::Absolute)]
        );
        assert_eq!(note_link_candidates(&from, "../../Out.md"), []);
        assert_eq!(
            note_link_candidates(&p("Top.md"), "Other.md"),
            [(p("Other.md"), LinkBase::NoteFolder)]
        );
    }

    fn rewrite(src: &str, from: &str, to: &str, base: LinkBase) -> String {
        retarget_markdown_note_links(src, |l| {
            Some(note_link_destination(
                l,
                Path::new(from),
                Path::new(to),
                base,
            ))
        })
        .0
    }

    #[test]
    fn rewriting_keeps_the_links_style() {
        use LinkBase::*;
        // Plain, with a heading kept as written.
        assert_eq!(
            rewrite("[x](Old.md#My%20Part)", "A.md", "New.md", NoteFolder),
            "[x](New.md#My%20Part)"
        );
        // Spaces: `%20` without angle brackets, as they are inside them.
        assert_eq!(
            rewrite("[x](Old.md)", "A.md", "New Name.md", NoteFolder),
            "[x](New%20Name.md)"
        );
        assert_eq!(
            rewrite("[x](<Old.md> \"t\")", "A.md", "New Name.md", NoteFolder),
            "[x](<New Name.md> \"t\")"
        );
        // Relative to the linking note's folder, `./` kept.
        assert_eq!(
            rewrite(
                "[x](./Old.md#^b1)",
                "Sub/A.md",
                "Sub/Deep/New.md",
                NoteFolder
            ),
            "[x](./Deep/New.md#^b1)"
        );
        assert_eq!(
            rewrite("[x](./Old.md)", "Sub/A.md", "Other/New.md", NoteFolder),
            "[x](../Other/New.md)"
        );
        // From the top, with or without `/`.
        assert_eq!(
            rewrite("[x](/Old.md)", "Sub/A.md", "Archive/New.md", Absolute),
            "[x](/Archive/New.md)"
        );
        assert_eq!(
            rewrite("[x](Notes/Old.md)", "Sub/A.md", "Archive/New.md", VaultTop),
            "[x](Archive/New.md)"
        );
        // Reference definitions too; characters that would end the link are encoded.
        assert_eq!(
            rewrite("[r]: Old.md\n", "A.md", "a (b) #1 100%25.md", NoteFolder),
            "[r]: a%20%28b%29%20%231%20100%2525.md\n"
        );
        assert_eq!(
            rewrite("[x](Old.md)", "A.md", "Café 50%.md", NoteFolder),
            "[x](Café%2050%.md)"
        );
    }

    #[test]
    fn rewritten_destinations_decode_to_the_target() {
        for name in ["New Name.md", "a (b) #1 100%25.md", "Café 50%.md", "x?y.md"] {
            for angle in [false, true] {
                let src = if angle {
                    "[x](<Old.md>)"
                } else {
                    "[x](Old.md)"
                };
                let out = rewrite(src, "A.md", name, LinkBase::NoteFolder);
                let link = &parse_markdown_note_links(&out)[0];
                assert_eq!(link.path, name, "{out}");
            }
        }
    }

    #[test]
    fn edits_skip_overlaps_and_keep_order() {
        assert_eq!(
            apply_edits(
                "abcdef",
                vec![(4..5, "E".into()), (0..2, "AB".into()), (1..3, "x".into())]
            ),
            "ABcdEf"
        );
    }

    #[test]
    fn decoding_keeps_what_isnt_an_escape() {
        assert_eq!(percent_decode("a%20b%zz%2"), "a b%zz%2");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
    }
}
