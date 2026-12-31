//! Links from a note out to the web: `[text](https://…)`, `<https://…>`, bare `https://…`
//! addresses and reference definitions (`[ref]: https://…`).
//!
//! Only `http` and `https` addresses count. Code blocks, inline code, images
//! (`![alt](src)`) and the front matter are skipped.

use std::ops::Range;

use crate::fence::{FenceLine, FenceTracker};
use crate::metadata::frontmatter_end_offset;

/// The longest link text, link destination or `<autolink>` looked for. Bounds the work per
/// `[` or `<`, so a line full of brackets stays linear.
const MAX_LINK_PART: usize = 2048;

/// One link from a note to a web page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalLink {
    /// The address as written (angle brackets and a `"title"` removed).
    pub url: String,
    /// The link's text, for `[text](url)`; `None` for bare addresses and autolinks.
    pub text: Option<String>,
    /// Where the whole link is in the source.
    pub byte_range: Range<usize>,
    /// 1-based line.
    pub line: usize,
}

/// Every web link in `source`, in order. See the module docs for what counts.
pub fn parse_external_links(source: &str) -> Vec<ExternalLink> {
    scan_links(source).0
}

/// A link destination that is not a web address: `[text](dest)` or `[ref]: dest`, found
/// by the same scan as web links (so code, images and front matter are skipped the same
/// way). [`crate::note_links`] decides which of these name notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalDestination {
    /// The link's text; `None` for a reference definition.
    pub text: Option<String>,
    /// Where the whole link (or definition) is in the source.
    pub link_range: Range<usize>,
    /// Where the address is, without angle brackets or a title.
    pub dest_range: Range<usize>,
    /// Whether the address was written in angle brackets (`<Other Note.md>`).
    pub angle: bool,
    /// 1-based line.
    pub line: usize,
}

/// Web links and other link destinations in `source`, each in order.
pub(crate) fn scan_links(source: &str) -> (Vec<ExternalLink>, Vec<LocalDestination>) {
    let mut out = Vec::new();
    let mut local = Vec::new();
    let mut fences = FenceTracker::new();
    let body_start = frontmatter_end_offset(source);
    let mut offset = 0usize;

    for (line_idx, raw_line) in source.split_inclusive('\n').enumerate() {
        let line_no = line_idx + 1;
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let line_start = offset;
        offset += raw_line.len();
        if line_start < body_start || fences.classify(line) != FenceLine::Outside {
            continue;
        }
        if let Some(def) = reference_definition(line, line_start) {
            if is_web_url(def.url) {
                out.push(ExternalLink {
                    url: def.url.to_owned(),
                    text: None,
                    byte_range: def.link_range,
                    line: line_no,
                });
            } else {
                local.push(LocalDestination {
                    text: None,
                    link_range: def.link_range,
                    dest_range: def.dest_range,
                    angle: def.angle,
                    line: line_no,
                });
            }
            continue;
        }
        scan_line(line, line_start, line_no, &mut out, &mut local);
    }
    (out, local)
}

/// The site an address belongs to: its host, lowercase, without `www.` or a port.
/// `None` for anything that is not an `http(s)` address with a well-formed host.
pub fn url_site(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    // Browsers end the authority at `\` as at `/`.
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        // IPv6: `[::1]:8080`
        let (inner, _) = v6.split_once(']')?;
        if inner.is_empty()
            || !inner
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        {
            return None;
        }
        return Some(format!("[{}]", inner.to_ascii_lowercase()));
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let host = host.trim_end_matches('.').to_lowercase();
    let well_formed = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '.' | '_'))
        && !host.starts_with('.');
    if !well_formed {
        return None;
    }
    let host = host
        .strip_prefix("www.")
        .filter(|h| !h.is_empty())
        .unwrap_or(&host);
    Some(host.to_owned())
}
fn is_web_url(url: &str) -> bool {
    url_site(url).is_some()
}

/// A reference definition's address and where it is.
struct Definition<'a> {
    url: &'a str,
    link_range: Range<usize>,
    dest_range: Range<usize>,
    angle: bool,
}

/// `[ref]: address "title"` (up to three spaces of indent): a label without brackets, the
/// address, and nothing after it but a title. Anything else is an ordinary line.
fn reference_definition(line: &str, line_start: usize) -> Option<Definition<'_>> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let after_open = rest.strip_prefix('[')?;
    if after_open.starts_with('^') {
        return None; // footnote
    }
    let close = after_open.find(']')?;
    let label = &after_open[..close];
    if label.trim().is_empty() || label.contains('[') {
        return None;
    }
    let dest = after_open[close + 1..].strip_prefix(':')?.trim_start();
    let angle = dest.starts_with('<');
    let (url, after) = match dest.strip_prefix('<') {
        Some(d) => {
            let (u, after) = d.split_once('>')?;
            (u, after)
        }
        None => {
            let end = dest.find(char::is_whitespace).unwrap_or(dest.len());
            (&dest[..end], &dest[end..])
        }
    };
    let after = after.trim();
    let title_only = after.is_empty()
        || [('"', '"'), ('\'', '\''), ('(', ')')]
            .iter()
            .any(|&(o, c)| after.len() >= 2 && after.starts_with(o) && after.ends_with(c));
    let at = line_start + offset_in(line, url);
    (title_only && !url.is_empty()).then(|| Definition {
        url,
        link_range: line_start + indent..line_start + line.len(),
        dest_range: at..at + url.len(),
        angle,
    })
}

/// Where `part` (a slice of `whole`) starts in it.
fn offset_in(whole: &str, part: &str) -> usize {
    part.as_ptr() as usize - whole.as_ptr() as usize
}

fn scan_line(
    line: &str,
    line_start: usize,
    line_no: usize,
    out: &mut Vec<ExternalLink>,
    local: &mut Vec<LocalDestination>,
) {
    let bytes = line.as_bytes();
    let pairs = Pairs::of(line);
    let mut i = 0usize;
    // Once a `]]` (or `>`) isn't found after some point it isn't found after any later one.
    let mut no_wikilink_close_from = usize::MAX;
    let mut inline_code_ticks = 0usize;
    // Run length -> a point after which no closing run of that length exists.
    let mut no_code_close_from: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - start;
            if inline_code_ticks == 0 {
                // A run with no closing run of the same length is plain text.
                if no_code_close_from.get(&run).is_none_or(|&from| i < from) {
                    if closing_ticks(bytes, i, run) {
                        inline_code_ticks = run;
                    } else {
                        no_code_close_from.insert(run, i);
                    }
                }
            } else if inline_code_ticks == run {
                inline_code_ticks = 0;
            }
            continue;
        }
        if inline_code_ticks > 0 {
            i += 1;
            continue;
        }
        if b == b'\\' {
            // An escaped character is plain text.
            i += 1 + line[i + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        // `[[wikilink]]`: not a web link, and its text must not be read as one.
        if line[i..].starts_with("[[") && i < no_wikilink_close_from {
            match line[i + 2..].find("]]") {
                Some(end) => {
                    i += 2 + end + 2;
                    continue;
                }
                None => no_wikilink_close_from = i,
            }
        }
        if b == b'[' || (b == b'!' && bytes.get(i + 1) == Some(&b'[')) {
            let is_image = b == b'!';
            let open = if is_image { i + 1 } else { i };
            if let Some((text, dest, end)) = inline_link(line, open, &pairs) {
                if is_image {
                    // `![alt](src)`: a picture, not a link. Nothing inside counts.
                    // (Nor does anything inside a link's text: links don't nest.)
                } else {
                    let url = link_destination(dest);
                    if is_web_url(url) {
                        out.push(ExternalLink {
                            url: url.to_owned(),
                            text: Some(text.trim().to_owned()),
                            byte_range: line_start + i..line_start + end,
                            line: line_no,
                        });
                    } else if !url.is_empty() {
                        let at = line_start + offset_in(line, url);
                        local.push(LocalDestination {
                            text: Some(text.trim().to_owned()),
                            link_range: line_start + i..line_start + end,
                            dest_range: at..at + url.len(),
                            angle: dest.trim_start().starts_with('<'),
                            line: line_no,
                        });
                    }
                }
                i = end;
                continue;
            }
        }
        if b == b'<'
            && let Some(close) = pairs.next_gt[i + 1]
                .checked_sub(i + 1)
                .filter(|&n| n <= MAX_LINK_PART)
        {
            let inner = &line[i + 1..i + 1 + close];
            if !inner.contains(|c: char| c.is_whitespace() || c == '<') && is_web_url(inner) {
                out.push(ExternalLink {
                    url: inner.to_owned(),
                    text: None,
                    byte_range: line_start + i..line_start + i + close + 2,
                    line: line_no,
                });
                i += close + 2;
                continue;
            }
        }
        if (b == b'h' || b == b'H') && starts_bare_url(line, i) {
            let end = bare_url_end(line, i);
            let url = &line[i..end];
            if is_web_url(url) {
                out.push(ExternalLink {
                    url: url.to_owned(),
                    text: None,
                    byte_range: line_start + i..line_start + end,
                    line: line_no,
                });
            }
            i = end.max(i + 1);
            continue;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
}

/// Each bracket on a line paired with the one that closes it, found in one pass so that
/// a line full of brackets costs no more than its length. Escaped brackets don't count.
struct Pairs {
    square: Vec<usize>,
    round: Vec<usize>,
    /// The next `>` at or after each position (`usize::MAX`: none).
    next_gt: Vec<usize>,
}

impl Pairs {
    fn of(line: &str) -> Self {
        let bytes = line.as_bytes();
        let mut square = vec![usize::MAX; bytes.len()];
        let mut round = vec![usize::MAX; bytes.len()];
        let (mut open_square, mut open_round) = (Vec::new(), Vec::new());
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 1,
                b'[' => open_square.push(i),
                b']' => {
                    if let Some(o) = open_square.pop() {
                        square[o] = i;
                    }
                }
                b'(' => open_round.push(i),
                b')' => {
                    if let Some(o) = open_round.pop() {
                        round[o] = i;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let mut next_gt = vec![usize::MAX; bytes.len() + 1];
        for i in (0..bytes.len()).rev() {
            next_gt[i] = if bytes[i] == b'>' { i } else { next_gt[i + 1] };
        }
        Self {
            square,
            round,
            next_gt,
        }
    }
}

/// A run of exactly `run` backticks after `from` on the line.
fn closing_ticks(bytes: &[u8], from: usize, run: usize) -> bool {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == run {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

/// `[text](dest)` starting at the `[` at `open`: the text, the destination and where the
/// link ends.
fn inline_link<'a>(line: &'a str, open: usize, pairs: &Pairs) -> Option<(&'a str, &'a str, usize)> {
    let close = *pairs.square.get(open)?;
    if close == usize::MAX || close - open > MAX_LINK_PART {
        return None;
    }
    let paren = close + 1;
    if line.as_bytes().get(paren) != Some(&b'(') {
        return None;
    }
    let end = pairs.round[paren];
    if end == usize::MAX || end - paren > MAX_LINK_PART {
        return None;
    }
    Some((&line[open + 1..close], &line[paren + 1..end], end + 1))
}

/// The address in a link destination: `<url>` or `url "title"`.
fn link_destination(dest: &str) -> &str {
    let dest = dest.trim();
    if let Some(inner) = dest.strip_prefix('<') {
        return inner.split_once('>').map_or(inner, |(u, _)| u);
    }
    dest.split_whitespace().next().unwrap_or("")
}

/// A bare `http://` or `https://` address starts at `i`, not inside a word.
fn starts_bare_url(line: &str, i: usize) -> bool {
    let rest = &line.as_bytes()[i..];
    let starts = |scheme: &[u8]| {
        rest.len() > scheme.len()
            && rest
                .get(..scheme.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(scheme))
    };
    let before_ok = line[..i]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric() && c != '/' && c != '@');
    (starts(b"http://") || starts(b"https://")) && before_ok
}

/// Where a bare address ends: at white space or `<>"'`, then without trailing punctuation
/// and without a `)` that closes a bracket opened before the address.
fn bare_url_end(line: &str, start: usize) -> usize {
    let mut end = line[start..]
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`' | '|'))
        .map_or(line.len(), |n| start + n);
    let count = |c: u8| {
        line.as_bytes()[start..end]
            .iter()
            .filter(|&&b| b == c)
            .count()
    };
    let (mut open_paren, mut close_paren) = (count(b'('), count(b')'));
    let (mut open_square, mut close_square) = (count(b'['), count(b']'));
    while let Some(last) = line[start..end].chars().next_back() {
        let trim = match last {
            '.' | ',' | ':' | '!' | '?' | '*' | '_' | '~' | '\\' => true,
            // `;` ends an entity (`&amp;`) that belongs to the text, not the address.
            ';' => {
                let url = &line[start..end - 1];
                if let Some(amp) = url.rfind('&')
                    && url[amp + 1..]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '#')
                    && amp + 1 < url.len()
                {
                    end = start + amp + 1;
                }
                true
            }
            ')' => close_paren > open_paren,
            ']' => close_square > open_square,
            _ => false,
        };
        if !trim {
            break;
        }
        match last {
            ')' => close_paren -= 1,
            ']' => close_square -= 1,
            '(' => open_paren -= 1,
            '[' => open_square -= 1,
            _ => {}
        }
        end -= last.len_utf8();
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(source: &str) -> Vec<String> {
        parse_external_links(source)
            .into_iter()
            .map(|l| l.url)
            .collect()
    }

    #[test]
    fn finds_each_kind_of_web_link() {
        let src = "Read [the report](https://acme.com/report \"Q3\") and <https://example.org/a>.\n\
                   Also https://news.site/x?y=1, then (see http://b.io/p).\n\
                   [ref]: https://ref.example/page\n";
        assert_eq!(
            urls(src),
            [
                "https://acme.com/report",
                "https://example.org/a",
                "https://news.site/x?y=1",
                "http://b.io/p",
                "https://ref.example/page",
            ]
        );
        let first = &parse_external_links(src)[0];
        assert_eq!(first.text.as_deref(), Some("the report"));
        assert_eq!(
            &src[first.byte_range.clone()],
            "[the report](https://acme.com/report \"Q3\")"
        );
        assert_eq!(first.line, 1);
    }

    #[test]
    fn skips_code_images_front_matter_and_other_schemes() {
        let src = "---\nurl: https://front.matter/x\n---\n\
                   `https://inline.code` ![pic](https://img.host/a.png)\n\
                   ```\nhttps://in.fence\n```\n\
                   [mail](mailto:a@b.c) [local](notes/a.md) [file](file:///etc/passwd)\n\
                   [[https://wiki.link]] \\https://escaped.example\n\
                   https://kept.example\n";
        assert_eq!(urls(src), ["https://kept.example"]);
    }

    #[test]
    fn an_image_inside_a_link_counts_only_the_link() {
        let src = "[![badge](https://img.shields.io/x.svg)](https://ci.example/build)";
        assert_eq!(urls(src), ["https://ci.example/build"]);
    }

    #[test]
    fn bare_addresses_lose_trailing_punctuation_but_keep_their_brackets() {
        assert_eq!(urls("Go to https://a.com/b."), ["https://a.com/b"]);
        assert_eq!(
            urls("Wiki https://en.wikipedia.org/wiki/Rust_(language) here"),
            ["https://en.wikipedia.org/wiki/Rust_(language)"]
        );
        assert_eq!(urls("(https://a.com/b)"), ["https://a.com/b"]);
        assert_eq!(urls("xhttps://not.a.link"), Vec::<String>::new());
        assert_eq!(urls("**https://bold.example**"), ["https://bold.example"]);
    }

    #[test]
    fn link_destinations_with_brackets_and_angle_brackets() {
        assert_eq!(
            urls("[a](https://x.org/a_(b)) [c](<https://y.org/with space>)"),
            ["https://x.org/a_(b)", "https://y.org/with space"]
        );
    }

    #[test]
    fn non_ascii_text_around_links() {
        let src = "Résumé → https://café.example/é and [日本](https://jp.example)";
        assert_eq!(urls(src), ["https://café.example/é", "https://jp.example"]);
        for link in parse_external_links(src) {
            assert!(src.is_char_boundary(link.byte_range.start));
            assert!(src.is_char_boundary(link.byte_range.end));
        }
    }

    #[test]
    fn words_starting_with_h_and_accents_are_not_links() {
        for text in [
            "habitués de la maison",
            "hôtel-dieu",
            "Les habitués sont là.",
            "h",
            "httpé",
        ] {
            assert_eq!(urls(text), Vec::<String>::new(), "{text}");
        }
    }

    #[test]
    fn pathological_lines_stay_fast() {
        let start = std::time::Instant::now();
        for line in [
            "[".repeat(200_000),
            "<".repeat(200_000),
            "[[".repeat(100_000),
            format!("https://a.com/{}", ")".repeat(200_000)),
            format!(
                "{}https://a.com{}",
                "[a](".repeat(20_000),
                ")".repeat(20_000)
            ),
            "[x](".repeat(50_000),
        ] {
            parse_external_links(&line);
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn review_cases() {
        // A line that only looks like a reference definition is read as text.
        assert_eq!(
            urls("[a](https://a.com) vs [b]: https://b.com"),
            ["https://a.com", "https://b.com"]
        );
        assert_eq!(
            urls("[[Meeting]]: https://zoom.us/j/1, https://b.com"),
            ["https://zoom.us/j/1", "https://b.com"]
        );
        assert_eq!(
            urls("[foo]: https://a.com and https://b.com"),
            ["https://a.com", "https://b.com"]
        );
        assert_eq!(urls("[foo]: https://a.com \"Title\""), ["https://a.com"]);
        // An unclosed backtick is text.
        assert_eq!(urls("`unclosed https://a.com"), ["https://a.com"]);
        assert_eq!(urls("``code` https://a.com"), ["https://a.com"]);
        assert_eq!(urls("Use `x` and `y https://c.com"), ["https://c.com"]);
        // Tables, entities, escapes, autolinks, links in link text.
        assert_eq!(urls("|https://a.com|b|"), ["https://a.com"]);
        assert_eq!(urls("https://a.com/&amp;"), ["https://a.com/"]);
        assert_eq!(urls("see https://a.com/x;"), ["https://a.com/x"]);
        assert_eq!(urls("<https://a.com/<x>"), ["https://a.com/"]);
        assert_eq!(urls("[https://a.com](https://a.com)"), ["https://a.com"]);
        assert_eq!(urls("[a](<https:// /x>)"), Vec::<String>::new());
        // Deep nesting neither overflows the stack nor takes long.
        let deep = format!(
            "{}x{}",
            "[a".repeat(100_000),
            "](https://a.com)".repeat(100_000)
        );
        let found = urls(&deep);
        assert!(found.len() <= 1, "{}", found.len());
    }

    #[test]
    fn sites() {
        assert_eq!(
            url_site("https://www.Example.com:8080/a?b#c").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            url_site("http://user:pw@host.io").as_deref(),
            Some("host.io")
        );
        assert_eq!(url_site("https://[::1]:80/").as_deref(), Some("[::1]"));
        assert_eq!(url_site("mailto:a@b.c"), None);
        assert_eq!(url_site("https://"), None);
        assert_eq!(url_site("ftp://files.example"), None);
        assert_eq!(url_site("https:// /x"), None);
        assert_eq!(url_site("https://exa mple.com"), None);
        assert_eq!(url_site("https://host;x"), None);
        assert_eq!(url_site("https://[::1"), None);
        assert_eq!(url_site("https://CAFÉ.com").as_deref(), Some("café.com"));
        assert_eq!(
            url_site("https://evil.com\\@good.com").as_deref(),
            Some("evil.com")
        );
        assert_eq!(url_site("https://www").as_deref(), Some("www"));
    }
}
