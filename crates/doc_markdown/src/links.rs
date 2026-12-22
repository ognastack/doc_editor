//! Links from a note out to the web: `[text](https://…)`, `<https://…>`, bare `https://…`
//! addresses and reference definitions (`[ref]: https://…`).
//!
//! Only `http` and `https` addresses count. Code blocks, inline code, images
//! (`![alt](src)`) and the front matter are skipped.

use std::ops::Range;

use crate::fence::{FenceLine, FenceTracker};
use crate::metadata::frontmatter_end_offset;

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
    let mut out = Vec::new();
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
        if let Some(link) = reference_definition(line, line_start, line_no) {
            out.push(link);
            continue;
        }
        scan_line(line, line_start, line_no, &mut out);
    }
    out
}

/// The site an address belongs to: its host, lowercase, without `www.` or a port.
/// `None` for anything that is not an `http(s)` address with a host.
pub fn url_site(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if host_port.starts_with('[') {
        // IPv6: `[::1]:8080`
        host_port.split_inclusive(']').next().unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    (!host.is_empty()).then(|| host.to_owned())
}

fn is_web_url(url: &str) -> bool {
    url_site(url).is_some()
}

/// `[ref]: https://… "title"` (up to three spaces of indent).
fn reference_definition(line: &str, line_start: usize, line_no: usize) -> Option<ExternalLink> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let after_open = rest.strip_prefix('[')?;
    if after_open.starts_with('^') {
        return None; // footnote
    }
    let close = after_open.find("]:")?;
    if close == 0 {
        return None;
    }
    let dest = after_open[close + 2..].trim_start();
    let url = dest
        .strip_prefix('<')
        .and_then(|d| d.split_once('>').map(|(u, _)| u))
        .unwrap_or_else(|| dest.split_whitespace().next().unwrap_or(""));
    is_web_url(url).then(|| ExternalLink {
        url: url.to_owned(),
        text: None,
        byte_range: line_start + indent..line_start + line.len(),
        line: line_no,
    })
}

fn scan_line(line: &str, line_start: usize, line_no: usize, out: &mut Vec<ExternalLink>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut inline_code_ticks = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run = i - start;
            if inline_code_ticks == 0 {
                inline_code_ticks = run;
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
        if line[i..].starts_with("[[")
            && let Some(end) = line[i + 2..].find("]]")
        {
            i += 2 + end + 2;
            continue;
        }
        if b == b'[' || (b == b'!' && bytes.get(i + 1) == Some(&b'[')) {
            let is_image = b == b'!';
            let open = if is_image { i + 1 } else { i };
            if let Some((text, dest, end)) = inline_link(line, open) {
                if is_image {
                    // `![alt](src)`: a picture, not a link. Nothing inside counts.
                } else {
                    let url = link_destination(dest);
                    if is_web_url(url) {
                        out.push(ExternalLink {
                            url: url.to_owned(),
                            text: Some(text.trim().to_owned()),
                            byte_range: line_start + i..line_start + end,
                            line: line_no,
                        });
                    }
                    // Links inside the text (`[![img](src)](href)` holds an image) are
                    // looked at by scanning the text too.
                    scan_line(text, line_start + open + 1, line_no, out);
                }
                i = end;
                continue;
            }
        }
        if b == b'<'
            && let Some(close) = line[i + 1..].find('>')
        {
            let inner = &line[i + 1..i + 1 + close];
            if !inner.contains(char::is_whitespace) && is_web_url(inner) {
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

/// `[text](dest)` starting at the `[` at `open`: the text, the destination and where the
/// link ends.
fn inline_link(line: &str, open: usize) -> Option<(&str, &str, usize)> {
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut j = open;
    let close = loop {
        match bytes.get(j)? {
            b'\\' => j += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break j;
                }
            }
            _ => {}
        }
        j += 1;
    };
    if bytes.get(close + 1) != Some(&b'(') {
        return None;
    }
    let dest_start = close + 2;
    let mut parens = 0usize;
    let mut k = dest_start;
    let mut in_angle = false;
    loop {
        match bytes.get(k)? {
            b'\\' => k += 1,
            b'<' if k == dest_start => in_angle = true,
            b'>' if in_angle => in_angle = false,
            b'(' if !in_angle => parens += 1,
            b')' if !in_angle => {
                if parens == 0 {
                    break;
                }
                parens -= 1;
            }
            _ => {}
        }
        k += 1;
    }
    Some((&line[open + 1..close], &line[dest_start..k], k + 1))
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
    let rest = &line[i..];
    let scheme_ok = rest.len() > 8
        && (rest[..7].eq_ignore_ascii_case("http://")
            || rest[..8].eq_ignore_ascii_case("https://"));
    let before_ok = line[..i]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric() && c != '/' && c != '@');
    scheme_ok && before_ok
}

/// Where a bare address ends: at white space or `<>"'`, then without trailing punctuation
/// and without a `)` that closes a bracket opened before the address.
fn bare_url_end(line: &str, start: usize) -> usize {
    let mut end = line[start..]
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
        .map_or(line.len(), |n| start + n);
    loop {
        let url = &line[start..end];
        let Some(last) = url.chars().next_back() else {
            break;
        };
        let trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '*' | '_' | '~' => true,
            ')' => url.matches(')').count() > url.matches('(').count(),
            ']' => url.matches(']').count() > url.matches('[').count(),
            _ => false,
        };
        if !trim {
            break;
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
    }
}
