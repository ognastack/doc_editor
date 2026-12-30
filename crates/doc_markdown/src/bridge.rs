use crate::fence::{FenceLine, FenceTracker};
use crate::html_block::{BlockLine, BlockLines};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedWikilink {
    pub raw: String,
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
    pub is_embed: bool,
    pub byte_range: Range<usize>,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckboxSpan {
    pub index: usize,
    pub line: usize,
    /// Exact byte offset of the `' '`, `'x'`, or `'X'` inside `[ ]` / `[x]`.
    pub marker_byte_offset: usize,
    pub checked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingAnchor {
    pub level: u8,
    pub title: String,
    pub slug: String,
    pub line: usize,
    pub byte_offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultLinkAction {
    OpenNote {
        rel_path: PathBuf,
        heading: Option<String>,
    },
    CreateNote {
        target: String,
        heading: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct PreparedMarkdown {
    pub rendered_markdown: String,
    pub checkboxes: Vec<CheckboxSpan>,
    pub headings: Vec<HeadingAnchor>,
    pub wikilinks: Vec<ParsedWikilink>,
}

/// Parse all `[[wikilinks]]` and `![[embeds]]` outside fenced code blocks and inline code spans.
pub fn parse_wikilinks(source: &str) -> Vec<ParsedWikilink> {
    let mut out = Vec::new();
    let mut fences = FenceTracker::new();
    let mut offset = 0usize;

    for (line_idx, raw_line) in source.split_inclusive('\n').enumerate() {
        let line_no = line_idx + 1;
        let line = raw_line.trim_end_matches(['\r', '\n']);

        if fences.classify(line) != FenceLine::Outside {
            offset += raw_line.len();
            continue;
        }

        let bytes = line.as_bytes();
        let mut i = 0usize;
        let spans = crate::fence::code_spans(line);
        let mut next_span = 0usize;

        while i < bytes.len() {
            // Inline code is skipped whole.
            while spans.get(next_span).is_some_and(|r| r.start < i) {
                next_span += 1;
            }
            if let Some(span) = spans.get(next_span).filter(|r| r.start == i) {
                i = span.end;
                next_span += 1;
                continue;
            }

            let is_embed = i + 2 < bytes.len()
                && bytes[i] == b'!'
                && bytes[i + 1] == b'['
                && bytes[i + 2] == b'[';
            let is_link =
                !is_embed && i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[';

            if is_embed || is_link {
                let content_start = if is_embed { i + 3 } else { i + 2 };
                if let Some(rel_end) = line[content_start..].find("]]") {
                    let content_end = content_start + rel_end;
                    let inner = &line[content_start..content_end];
                    if !inner.is_empty() && !inner.contains('[') && !inner.contains('\n') {
                        let (target_part, alias) = match inner.split_once('|') {
                            // In a table the pipe is escaped (`[[Note\|Alias]]`): the
                            // backslash isn't part of the target.
                            Some((t, a)) => (
                                t.strip_suffix('\\').unwrap_or(t).trim(),
                                Some(a.trim().to_string()),
                            ),
                            None => (inner.trim(), None),
                        };
                        let (target, heading) = match target_part.split_once('#') {
                            Some((t, h)) => (
                                t.trim().to_string(),
                                (!h.trim().is_empty()).then(|| h.trim().to_string()),
                            ),
                            None => (target_part.to_string(), None),
                        };
                        let full_end = content_end + 2;
                        if !target.is_empty() || heading.is_some() {
                            out.push(ParsedWikilink {
                                raw: line[i..full_end].to_string(),
                                target,
                                heading,
                                alias,
                                is_embed,
                                byte_range: (offset + i)..(offset + full_end),
                                line: line_no,
                            });
                        }
                        i = full_end;
                        continue;
                    }
                }
            }

            i += 1;
        }

        offset += raw_line.len();
    }

    out
}

/// Whether `line` is Markdown text (not code or HTML), reading it with `lines`: in front
/// matter only fences count.
fn is_text_line(lines: &mut BlockLines, line: &str, in_front_matter: bool) -> bool {
    let kind = if in_front_matter {
        lines.classify_front_matter(line)
    } else {
        lines.classify(line)
    };
    matches!(kind, BlockLine::Text | BlockLine::Math)
}

/// Extract GFM task list checkboxes outside fenced code blocks and HTML blocks (a
/// `- [ ]` inside a `<!-- comment -->` is the comment's text, not a task).
pub fn parse_checkboxes(source: &str) -> Vec<CheckboxSpan> {
    let mut out = Vec::new();
    let mut lines = BlockLines::new();
    let mut offset = 0usize;
    let body_start = crate::metadata::frontmatter_end_offset(source);

    for (line_idx, raw_line) in source.split_inclusive('\n').enumerate() {
        let line_no = line_idx + 1;
        let line = raw_line.trim_end_matches(['\r', '\n']);

        if !is_text_line(&mut lines, line, offset < body_start) {
            offset += raw_line.len();
            continue;
        }

        if let Some((local_marker_offset, checked)) = find_task_checkbox_on_line(line) {
            out.push(CheckboxSpan {
                index: out.len(),
                line: line_no,
                marker_byte_offset: offset + local_marker_offset,
                checked,
            });
        }

        offset += raw_line.len();
    }

    out
}

/// Toggle the Nth task checkbox (`0`-based) directly in source Markdown.
pub fn toggle_checkbox_in_source(source: &str, checkbox_index: usize) -> Option<(String, bool)> {
    let checkboxes = parse_checkboxes(source);
    let target = checkboxes.get(checkbox_index)?;
    let pos = target.marker_byte_offset;
    let bytes = source.as_bytes();
    if pos >= bytes.len() {
        return None;
    }
    let mut updated = source.as_bytes().to_vec();
    let now_checked = !target.checked;
    updated[pos] = if now_checked { b'x' } else { b' ' };
    String::from_utf8(updated).ok().map(|s| (s, now_checked))
}

/// Toggle a task checkbox in `raw_source` given the `[` byte offset reported against
/// `prepared_markdown`. Matching by ordinal index remains exact even when wikilinks or images
/// above the checkbox shifted byte offsets between `raw_source` and `prepared_markdown`.
pub fn toggle_checkbox_from_prepared_offset(
    raw_source: &str,
    prepared_markdown: &str,
    open_bracket_offset: usize,
) -> Option<(String, bool)> {
    let prepared_boxes = parse_checkboxes(prepared_markdown);
    let target_marker_pos = open_bracket_offset + 1;
    let idx = prepared_boxes
        .iter()
        .position(|c| c.marker_byte_offset == target_marker_pos)?;
    toggle_checkbox_in_source(raw_source, idx)
}

/// Parse ATX headings (`# H1` .. `###### H6`) outside fenced code blocks, HTML blocks and
/// front matter.
pub fn parse_headings(source: &str) -> Vec<HeadingAnchor> {
    let mut out = Vec::new();
    let mut lines = BlockLines::new();
    let mut offset = 0usize;
    // `# comment` lines in front matter are YAML, not headings.
    let body_start = crate::metadata::frontmatter_end_offset(source);

    for (line_idx, raw_line) in source.split_inclusive('\n').enumerate() {
        let line_no = line_idx + 1;
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let in_front_matter = offset < body_start;

        if !is_text_line(&mut lines, line, in_front_matter) || in_front_matter {
            offset += raw_line.len();
            continue;
        }

        // Up to three spaces before the `#`s; four (or a tab) make an indented code line.
        let trimmed = line.trim_start_matches(' ');
        let indented = line.len() - trimmed.len() > 3 || trimmed.starts_with('\t');
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if !indented && (1..=6).contains(&hashes) {
            let rest = &trimmed[hashes..];
            if rest.starts_with(' ') || rest.starts_with('\t') {
                // A closing run of `#`s goes only after white space: `## C#` is `C#`.
                let text = rest.trim();
                let unclosed = text.trim_end_matches('#');
                let title = if unclosed.is_empty() || unclosed.ends_with([' ', '\t']) {
                    unclosed.trim()
                } else {
                    text
                };
                let title = title.to_string();
                if !title.is_empty() {
                    out.push(HeadingAnchor {
                        level: hashes as u8,
                        slug: slugify_heading(&title),
                        title,
                        line: line_no,
                        byte_offset: offset,
                    });
                }
            }
        }

        offset += raw_line.len();
    }

    out
}

pub fn slugify_heading(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                slug.push(lc);
            }
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    slug.trim_end_matches('-').to_string()
}

/// Prepare raw vault Markdown for rendering.
///
/// `resolve_link` finds a wikilink's note; `resolve_asset` finds the file a local picture
/// (`![](img/a.png)`, `![[a.png]]`) names, as an absolute path, or `None` when there is no such
/// file the note may show. Both are the caller's (they look at the vault): this crate only
/// rewrites text. A picture that doesn't resolve keeps its destination, which loads nothing.
pub fn prepare_for_preview<F, A>(
    source: &str,
    resolve_link: F,
    resolve_asset: A,
) -> PreparedMarkdown
where
    F: Fn(&str) -> Option<PathBuf>,
    A: Fn(&str) -> Option<PathBuf>,
{
    let wikilinks = parse_wikilinks(source);
    let checkboxes = parse_checkboxes(source);
    let headings = parse_headings(source);
    let rendered_markdown =
        rewrite_chunk_for_preview(source, &wikilinks, &resolve_link, &resolve_asset);

    PreparedMarkdown {
        rendered_markdown,
        checkboxes,
        headings,
        wikilinks,
    }
}

pub(crate) fn rewrite_chunk_for_preview<F, A>(
    source: &str,
    wikilinks: &[ParsedWikilink],
    resolve_link: &F,
    resolve_asset: &A,
) -> String
where
    F: Fn(&str) -> Option<PathBuf>,
    A: Fn(&str) -> Option<PathBuf>,
{
    let mut after_wikilinks = String::with_capacity(source.len() + 64);
    let mut cursor = 0usize;
    for wl in wikilinks {
        if wl.byte_range.start >= cursor && wl.byte_range.end <= source.len() {
            after_wikilinks.push_str(&source[cursor..wl.byte_range.start]);
            if wl.is_embed && is_image_filename(&wl.target) {
                let resolved =
                    resolve_asset(&wl.target).unwrap_or_else(|| PathBuf::from(&wl.target));
                let alt = wl.alias.as_deref().unwrap_or(&wl.target);
                after_wikilinks.push_str(&format!(
                    "![{}]({})",
                    escape_md_label(alt),
                    path_to_md_url(&resolved)
                ));
            } else {
                let name = || {
                    if !wl.target.is_empty() {
                        wl.target.rsplit('/').next().unwrap_or(&wl.target)
                    } else {
                        wl.heading.as_deref().unwrap_or(&wl.target)
                    }
                };
                // An embed drawn as a link (in a quote, a list, among text) says which part
                // it shows: `Tasks › Inbox`.
                let part = wl
                    .heading
                    .as_deref()
                    .map(str::trim)
                    .filter(|h| wl.is_embed && !wl.target.is_empty() && !h.is_empty())
                    .filter(|h| !h.starts_with('^'));
                let with_part;
                let display = match wl.alias.as_deref().filter(|s| !s.is_empty()) {
                    Some(alias) => alias,
                    None => match part {
                        Some(h) => {
                            let path: Vec<&str> = h
                                .split('#')
                                .map(str::trim)
                                .filter(|p| !p.is_empty())
                                .collect();
                            with_part = format!("{} › {}", name(), path.join(" › "));
                            &with_part
                        }
                        None => name(),
                    },
                };
                let heading_suffix = wl
                    .heading
                    .as_deref()
                    .map(|h| format!("#{}", urlencoding::encode(h)))
                    .unwrap_or_default();

                if let Some(rel) = resolve_link(&wl.target) {
                    let slash = normalize_slash_path(&rel);
                    let url = format!(
                        "vault://note/{}{}",
                        urlencoding::encode(&slash),
                        heading_suffix
                    );
                    after_wikilinks.push_str(&format!("[{}]({})", escape_md_label(display), url));
                } else {
                    let url = format!(
                        "vault://missing/{}{}",
                        urlencoding::encode(&wl.target),
                        heading_suffix
                    );
                    after_wikilinks.push_str(&format!("[{}]({})", escape_md_label(display), url));
                }
            }
            cursor = wl.byte_range.end;
        }
    }
    after_wikilinks.push_str(&source[cursor..]);
    rewrite_relative_md_images(&after_wikilinks, resolve_asset)
}

/// Decode a `vault://` URL clicked in the preview pane.
pub fn parse_vault_url(url: &str) -> Option<VaultLinkAction> {
    if let Some(rest) = url.strip_prefix("vault://note/") {
        let (path_enc, heading_enc) = match rest.split_once('#') {
            Some((p, h)) => (p, Some(h)),
            None => (rest, None),
        };
        let decoded_path = urlencoding::decode(path_enc).ok()?.into_owned();
        if !is_plain_vault_path(&decoded_path) {
            return None;
        }
        let heading = heading_enc
            .and_then(|h| urlencoding::decode(h).ok())
            .map(|s| s.into_owned())
            .filter(|s| !s.is_empty());
        return Some(VaultLinkAction::OpenNote {
            rel_path: PathBuf::from(decoded_path),
            heading,
        });
    }

    if let Some(rest) = url.strip_prefix("vault://missing/") {
        let (target_enc, heading_enc) = match rest.split_once('#') {
            Some((t, h)) => (t, Some(h)),
            None => (rest, None),
        };
        let target = urlencoding::decode(target_enc).ok()?.into_owned();
        if !is_plain_vault_path(target.trim()) {
            return None;
        }
        let heading = heading_enc
            .and_then(|h| urlencoding::decode(h).ok())
            .map(|s| s.into_owned())
            .filter(|s| !s.is_empty());
        return Some(VaultLinkAction::CreateNote { target, heading });
    }

    None
}

/// Whether `path` (decoded from a `vault://` link) is a plain path inside the vault: names
/// only, no `..`, root, drive or `\\`, no control characters. A note could carry a
/// hand-written `vault://note/..%2F..%2Fetc%2Fpasswd`.
fn is_plain_vault_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(|c: char| c == '\\' || c.is_control())
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// Whether a non-`vault://` link from note content may be handed to the OS URL opener.
///
/// Notes can come from untrusted vaults; schemes like `file:` (e.g. a `.command` script on
/// macOS), `smb:`, or app-specific handlers would launch programs on click. Only web and mail
/// links are allowed.
pub fn is_safe_external_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.trim().split_once(':') else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
        "http" | "https" => rest.starts_with("//") && rest.len() > 2,
        "mailto" => !rest.is_empty(),
        _ => false,
    }
}

pub fn source_line_to_scroll_fraction(line: usize, total_lines: usize) -> f32 {
    if total_lines <= 1 {
        return 0.0;
    }
    ((line.saturating_sub(1)) as f32 / (total_lines - 1) as f32).clamp(0.0, 1.0)
}

pub fn scroll_fraction_to_source_line(fraction: f32, total_lines: usize) -> usize {
    if total_lines <= 1 {
        return 1;
    }
    let idx = (fraction.clamp(0.0, 1.0) * (total_lines - 1) as f32).round() as usize;
    (idx + 1).clamp(1, total_lines)
}

pub fn find_heading_line(headings: &[HeadingAnchor], query: &str) -> Option<usize> {
    let target_slug = slugify_heading(query);
    headings
        .iter()
        .find(|h| h.title.eq_ignore_ascii_case(query) || h.slug == target_slug)
        .map(|h| h.line)
}

fn find_task_checkbox_on_line(line: &str) -> Option<(usize, bool)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'>' {
            i += 1;
        } else {
            break;
        }
    }
    if i >= bytes.len() {
        return None;
    }

    if matches!(bytes[i], b'-' | b'*' | b'+') {
        i += 1;
    } else if bytes[i].is_ascii_digit() {
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i < bytes.len() && matches!(bytes[i], b'.' | b')') {
            i += 1;
        } else {
            return None;
        }
    } else {
        return None;
    }

    if i >= bytes.len() || !matches!(bytes[i], b' ' | b'\t') {
        return None;
    }
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }

    if i + 2 < bytes.len()
        && bytes[i] == b'['
        && matches!(bytes[i + 1], b' ' | b'x' | b'X')
        && bytes[i + 2] == b']'
    {
        let after = i + 3;
        if after == bytes.len() || matches!(bytes[after], b' ' | b'\t') {
            let checked = bytes[i + 1] != b' ';
            return Some((i + 1, checked));
        }
    }

    None
}

fn normalize_slash_path(rel_path: &Path) -> String {
    rel_path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn is_image_filename(target: &str) -> bool {
    let lower = target.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".bmp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn escape_md_label(s: &str) -> String {
    s.replace('[', "\\[").replace(']', "\\]")
}

fn rewrite_relative_md_images<A>(source: &str, resolve_asset: &A) -> String
where
    A: Fn(&str) -> Option<PathBuf>,
{
    let mut out = String::with_capacity(source.len());
    let mut fences = FenceTracker::new();

    for raw_line in source.split_inclusive('\n') {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let newline = &raw_line[line.len()..];

        if fences.classify(line) != FenceLine::Outside {
            out.push_str(raw_line);
            continue;
        }

        out.push_str(&rewrite_images_in_line(line, resolve_asset));
        out.push_str(newline);
    }

    out
}

fn rewrite_images_in_line<A>(line: &str, resolve_asset: &A) -> String
where
    A: Fn(&str) -> Option<PathBuf>,
{
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    let spans = crate::fence::code_spans(line);
    let mut next_span = 0usize;

    while i < bytes.len() {
        // Inline code is copied whole.
        while spans.get(next_span).is_some_and(|r| r.start < i) {
            next_span += 1;
        }
        if let Some(span) = spans.get(next_span).filter(|r| r.start == i) {
            out.push_str(&line[span.clone()]);
            i = span.end;
            next_span += 1;
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'!' && bytes[i + 1] == b'[' {
            if let Some(close_bracket) = line[i + 2..].find("](") {
                let alt_end = i + 2 + close_bracket;
                let url_start = alt_end + 2;
                // `<…>` destination (what Copy Link and drawings write for paths with spaces
                // or brackets): the path is everything up to `>`, `)` included.
                if let Some(angled) = line[url_start..].strip_prefix('<')
                    && let Some(gt) = angled.find(['>', '<'])
                    && angled.as_bytes()[gt] == b'>'
                {
                    let url_part = &angled[..gt];
                    let after = url_start + 1 + gt + 1;
                    if let Some(close_paren) = line[after..].find(')')
                        && let Some(resolved) = is_relative_asset_url(url_part)
                            .then(|| resolve_asset(url_part))
                            .flatten()
                    {
                        let title = line[after..after + close_paren].trim();
                        out.push_str(&line[i..url_start]);
                        out.push('<');
                        out.push_str(&path_to_md_url(&resolved));
                        out.push('>');
                        if !title.is_empty() {
                            out.push(' ');
                            out.push_str(title);
                        }
                        out.push(')');
                        i = after + close_paren + 1;
                        continue;
                    }
                }
                if let Some(close_paren) = line[url_start..].find(')') {
                    let url_end = url_start + close_paren;
                    let raw_dest = line[url_start..url_end].trim();
                    let (url_part, title_part) = match raw_dest.split_once(char::is_whitespace) {
                        Some((u, t)) => (u.trim(), Some(t.trim())),
                        None => (raw_dest, None),
                    };
                    if let Some(resolved) = is_relative_asset_url(url_part)
                        .then(|| resolve_asset(url_part))
                        .flatten()
                    {
                        out.push_str(&line[i..url_start]);
                        out.push_str(&path_to_md_url(&resolved));
                        if let Some(title) = title_part {
                            out.push(' ');
                            out.push_str(title);
                        }
                        out.push(')');
                        i = url_end + 1;
                        continue;
                    }
                }
            }
        }

        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn path_to_md_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = raw.strip_prefix("//?/UNC/") {
        return format!("//{rest}");
    }
    raw.strip_prefix("//?/").unwrap_or(&raw).to_string()
}

fn is_relative_asset_url(url: &str) -> bool {
    !url.is_empty()
        && !url.starts_with("http://")
        && !url.starts_with("https://")
        && !url.starts_with("data:")
        && !url.starts_with("file://")
        && !url.starts_with('/')
        && !Path::new(url).is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_windows_paths_become_plain_urls() {
        let url = |p: &str| path_to_md_url(Path::new(p));
        assert_eq!(url(r"\\?\C:\v\img\b.png"), "C:/v/img/b.png");
        assert_eq!(url(r"\\?\UNC\srv\share\v\b.png"), "//srv/share/v/b.png");
        assert_eq!(url("/home/v/b.png"), "/home/v/b.png");
    }

    #[test]
    fn angle_bracket_image_destinations_are_resolved_whole() {
        let resolve = |raw: &str| Some(Path::new("/vault").join(raw));
        let out = rewrite_relative_md_images(
            "![chart (v2).png](<img/chart (v2).png>) and ![b](<a b.png> \"t\")\n",
            &resolve,
        );
        assert_eq!(
            out,
            "![chart (v2).png](</vault/img/chart (v2).png>) and ![b](</vault/a b.png> \"t\")\n"
        );
        // Plain destinations are rewritten as before.
        assert_eq!(
            rewrite_relative_md_images("![a](img/a.png)", &resolve),
            "![a](/vault/img/a.png)"
        );
    }

    #[test]
    fn only_web_and_mail_links_are_opened_externally() {
        for ok in [
            "https://example.com",
            "HTTP://example.com/x",
            "mailto:someone@example.com",
        ] {
            assert!(is_safe_external_url(ok), "{ok}");
        }
        for bad in [
            "file:///Users/me/Downloads/run.command",
            "javascript:alert(1)",
            "smb://server/share",
            "vscode://file/etc/passwd",
            "x-apple.systempreferences:",
            "https:",
            "Other.md",
            "",
        ] {
            assert!(!is_safe_external_url(bad), "{bad}");
        }
    }

    #[test]
    fn parses_wikilinks_and_ignores_code() {
        let md = "\
See [[Architecture]] and [[Tasks|Checklist]] and [[Design/Renderer#Pipeline]].
Inline `[[IgnoredInline]]` stays untouched.
```rust
let s = \"[[IgnoredFence]]\";
```
Also ![[badge.svg]] and [[Missing Note]].
";
        let links = parse_wikilinks(md);
        assert_eq!(links.len(), 5);
        assert_eq!(links[0].target, "Architecture");
        assert_eq!(links[1].alias.as_deref(), Some("Checklist"));
        assert_eq!(links[2].target, "Design/Renderer");
        assert_eq!(links[2].heading.as_deref(), Some("Pipeline"));
        assert!(links[3].is_embed);
        assert_eq!(links[3].target, "badge.svg");
        assert_eq!(links[4].target, "Missing Note");
    }

    #[test]
    fn toggles_checkbox_exact_offset_skipping_code_fence() {
        let md = "\
- [x] Done
```md
- [ ] Not a real checkbox
```
- [ ] Todo item
  * [X] Nested done
";
        let boxes = parse_checkboxes(md);
        assert_eq!(boxes.len(), 3);
        assert!(boxes[0].checked);
        assert!(!boxes[1].checked);
        assert!(boxes[2].checked);

        let (toggled, checked) = toggle_checkbox_in_source(md, 1).unwrap();
        assert!(checked);
        assert!(toggled.contains("- [x] Todo item"));
        assert!(toggled.contains("- [ ] Not a real checkbox"));

        let (untoggled, checked2) = toggle_checkbox_in_source(&toggled, 2).unwrap();
        assert!(!checked2);
        assert!(untoggled.contains("  * [ ] Nested done"));
    }

    #[test]
    fn toggles_checkbox_from_prepared_offset_after_wikilink_expansion() {
        let raw = "See [[Architecture]] first.\n\n- [ ] Task A\n- [x] Task B\n";
        let prepared = prepare_for_preview(
            raw,
            |t| (t == "Architecture").then(|| PathBuf::from("Architecture.md")),
            |_| None,
        );
        let open_bracket = prepared.rendered_markdown.find("[ ] Task A").unwrap();
        let (updated, checked) =
            toggle_checkbox_from_prepared_offset(raw, &prepared.rendered_markdown, open_bracket)
                .unwrap();
        assert!(checked);
        assert_eq!(
            updated,
            "See [[Architecture]] first.\n\n- [x] Task A\n- [x] Task B\n"
        );
    }

    #[test]
    fn prepares_preview_and_decodes_vault_urls() {
        let md = "Go to [[Tasks|My Tasks]] or [[New Idea#Top]]\n![Badge](./badge.svg)\n";
        let prepared = prepare_for_preview(
            md,
            |target| (target == "Tasks").then(|| PathBuf::from("Tasks.md")),
            |raw| (raw == "./badge.svg").then(|| PathBuf::from("/vault/Design/badge.svg")),
        );

        assert!(
            prepared
                .rendered_markdown
                .contains("[My Tasks](vault://note/Tasks.md)")
        );
        assert!(
            prepared
                .rendered_markdown
                .contains("[New Idea](vault://missing/New%20Idea#Top)")
        );
        assert!(
            prepared
                .rendered_markdown
                .contains("![Badge](/vault/Design/badge.svg)")
        );

        assert_eq!(
            parse_vault_url("vault://note/Design%2FRenderer.md#Pipeline"),
            Some(VaultLinkAction::OpenNote {
                rel_path: PathBuf::from("Design/Renderer.md"),
                heading: Some("Pipeline".into()),
            })
        );
        assert_eq!(
            parse_vault_url("vault://missing/New%20Idea#Top"),
            Some(VaultLinkAction::CreateNote {
                target: "New Idea".into(),
                heading: Some("Top".into()),
            })
        );
    }

    #[test]
    fn parses_headings_and_finds_by_slug() {
        let md = "# Welcome\n## Data Flow!\n```\n# Not A Heading\n```\n";
        let headings = parse_headings(md);
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[1].slug, "data-flow");
        assert_eq!(find_heading_line(&headings, "data flow"), Some(2));
        // Front matter comments are YAML.
        let md = "---\n# owner: me\ntitle: x\n---\n# Real\n";
        let headings = parse_headings(md);
        assert_eq!(headings.len(), 1);
        assert_eq!((headings[0].title.as_str(), headings[0].line), ("Real", 5));
    }

    #[test]
    fn only_pictures_the_caller_finds_are_pointed_at_files() {
        // The caller decides (it looks at the vault); what it doesn't find, and absolute,
        // UNC and web addresses, keep their destination, which the preview doesn't load.
        let asked = std::cell::RefCell::new(Vec::new());
        let md = "![a](img/a.png) ![b](/etc/b.png) ![c](//srv/share/c.png) \
                  ![d](https://x.example/d.png) ![[e.png]] ![[../../f.png]]\n";
        let prepared = prepare_for_preview(
            md,
            |_| None,
            |raw| {
                asked.borrow_mut().push(raw.to_owned());
                (raw == "img/a.png").then(|| PathBuf::from("/vault/img/a.png"))
            },
        );
        let out = prepared.rendered_markdown;
        assert!(out.contains("![a](/vault/img/a.png)"), "{out}");
        assert!(out.contains("![b](/etc/b.png)"), "{out}");
        assert!(out.contains("![c](//srv/share/c.png)"), "{out}");
        assert!(out.contains("![e.png](e.png)"), "{out}");
        assert!(out.contains("![../../f.png](../../f.png)"), "{out}");
        // Web addresses and absolute paths are never asked about.
        let mut asked = asked.into_inner();
        asked.sort();
        asked.dedup();
        assert_eq!(asked, ["../../f.png", "e.png", "img/a.png"]);
    }

    #[test]
    fn vault_links_with_traversal_are_not_vault_links() {
        for url in [
            "vault://note/..%2F..%2Fetc%2Fpasswd",
            "vault://note/%2Fetc%2Fpasswd",
            "vault://note/a%5C..%5Cb.md",
            "vault://note/",
            "vault://missing/..%2F..%2Fevil",
            "vault://missing/a%00b",
        ] {
            assert_eq!(parse_vault_url(url), None, "{url}");
        }
        assert_eq!(
            parse_vault_url("vault://missing/Ideas%2FNew"),
            Some(VaultLinkAction::CreateNote {
                target: "Ideas/New".into(),
                heading: None,
            })
        );
    }

    #[test]
    fn unmatched_or_escaped_backticks_do_not_hide_links() {
        let targets = |md: &str| {
            parse_wikilinks(md)
                .into_iter()
                .map(|l| l.target)
                .collect::<Vec<_>>()
        };
        assert_eq!(targets("it's a ` tick [[A]]\n"), ["A"]);
        assert_eq!(targets("\\`not code [[B]] `[[C]]`\n"), ["B"]);
        assert_eq!(targets("`[[D]]` and ``[[E]]` `` [[F]]\n"), ["F"]);
        let resolve = |raw: &str| Some(Path::new("/v").join(raw));
        assert_eq!(
            rewrite_relative_md_images("a ` b ![x](i.png)\n`![y](j.png)`", &resolve),
            "a ` b ![x](/v/i.png)\n`![y](j.png)`"
        );
    }

    #[test]
    fn heading_closing_hashes_and_indented_code() {
        let titles = |md: &str| {
            parse_headings(md)
                .into_iter()
                .map(|h| h.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(
                "## C#
## F# ##
# Done ###
"
            ),
            ["C#", "F#", "Done"]
        );
        assert_eq!(
            titles(
                "# a #b
#  x\\#
"
            ),
            ["a #b", "x\\#"]
        );
        // Four spaces or a tab: an indented code line, not a heading.
        assert_eq!(
            titles(
                "    # comment
\t# also
   # Kept
"
            ),
            ["Kept"]
        );
    }
}
