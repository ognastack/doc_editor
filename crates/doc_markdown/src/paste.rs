//! Smart paste: what pasting into a note should insert. A link when a URL lands on selected
//! text, Markdown when the clipboard holds formatted HTML (a web page, a word processor, Google
//! Docs), and the copied text as it is otherwise. Saving a pasted picture is the kernel's; this
//! module never touches files.

use crate::clip::fragment_markdown;

/// Whether `start..end` of `text` touches code: a fenced or indented-fence block, or an
/// inline `` `code` `` span. A paste there is the copied text, unconverted.
pub fn in_code(text: &str, start: usize, end: usize) -> bool {
    let mut fences = crate::fence::FenceTracker::new();
    let mut at = 0usize;
    for raw in text.split_inclusive('\n') {
        let line_end = at + raw.len();
        let line = raw.trim_end_matches(['\r', '\n']);
        let kind = fences.classify(line);
        // The lines the selection is on (an empty selection at a line's end counts too).
        let touches = start <= at + line.len() && end >= at;
        if touches {
            if kind != crate::fence::FenceLine::Outside {
                return true;
            }
            // Inline code spans on this line.
            let b = line.as_bytes();
            let mut i = 0usize;
            let mut open: Option<(usize, usize)> = None;
            while i < b.len() {
                if b[i] == b'`' {
                    let s = i;
                    while i < b.len() && b[i] == b'`' {
                        i += 1;
                    }
                    match open {
                        None => open = Some((s, i - s)),
                        Some((os, run)) if run == i - s => {
                            let (cs, ce) = (at + os, at + i);
                            if start < ce && end > cs {
                                return true;
                            }
                            open = None;
                        }
                        _ => {}
                    }
                    continue;
                }
                i += 1;
            }
        }
        if at > end {
            break;
        }
        at = line_end;
    }
    false
}

/// What a paste inserts in place of the selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paste {
    pub text: String,
    /// Where the cursor goes, as an offset into `text`.
    pub cursor: usize,
}

/// `text` as one web address (`http://`, `https://` or `mailto:`), or `None`.
pub fn single_url(text: &str) -> Option<&str> {
    let t = text.trim();
    let is_url =
        (t.starts_with("http://") || t.starts_with("https://") || t.starts_with("mailto:"))
            && !t.contains(char::is_whitespace)
            && t.len() > "https://".len();
    is_url.then_some(t)
}

/// A URL pasted over selected text: the text becomes a link to it. `None` (paste as usual)
/// when nothing is selected, the selection spans lines or is itself a URL, or the clipboard
/// holds more than one address.
pub fn link_paste(selected: &str, clipboard: &str) -> Option<Paste> {
    let url = single_url(clipboard)?;
    if selected.trim().is_empty() || selected.contains('\n') || single_url(selected).is_some() {
        return None;
    }
    // Keep the selection's own spaces outside the link.
    let lead = &selected[..selected.len() - selected.trim_start().len()];
    let trail = &selected[selected.trim_end().len()..];
    let label = selected
        .trim()
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    let target = if url.contains(['(', ')', ' ', '<', '>', '\\']) {
        format!("<{}>", url.replace('<', "%3C").replace('>', "%3E"))
    } else {
        url.to_owned()
    };
    let text = format!("{lead}[{label}]({target}){trail}");
    Some(Paste {
        cursor: text.len() - trail.len(),
        text,
    })
}

/// Whether HTML carries formatting worth keeping: headings, lists, tables, links, emphasis,
/// quotes, code or pictures. Code editors copy only styled `<div>`s and `<span>`s, which this
/// isn't, so their text pastes exactly as it was.
fn has_structure(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    const TAGS: &[&str] = &[
        "<h1",
        "<h2",
        "<h3",
        "<h4",
        "<h5",
        "<h6",
        "<ul",
        "<ol",
        "<table",
        "<a ",
        "<strong",
        "<b>",
        "<b ",
        "<em>",
        "<em ",
        "<i>",
        "<i ",
        "<blockquote",
        "<pre",
        "<img",
        "<code",
        "<s>",
        "<del",
    ];
    TAGS.iter().any(|t| lower.contains(t))
}

/// Google Docs wraps the whole copy in `<b style="font-weight:normal" id="docs-internal-guid…">`
/// and marks bold and italic with styled `<span>`s; turn both into what they mean.
fn tidy_word_processor_html(html: &str) -> String {
    let mut out = html.to_owned();
    if let Some(at) = out.find("id=\"docs-internal-guid") {
        if let (Some(open), Some(close)) = (out[..at].rfind("<b"), out.rfind("</b>")) {
            if let Some(end) = out[at..].find('>').map(|e| at + e + 1) {
                if close > end {
                    out.replace_range(close..close + 4, "</div>");
                    out.replace_range(open..end, "<div>");
                }
            }
        }
    }
    // `<span style="font-weight:700">x</span>` → `<strong>x</strong>`, for spans holding no
    // other span (Google Docs' never nest).
    let mut result = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(start) = rest.find("<span") {
        result.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(tag_end) = after.find('>') else {
            result.push_str(after);
            rest = "";
            break;
        };
        let tag = &after[..=tag_end];
        let style = tag.to_ascii_lowercase().replace(' ', "");
        let bold = style.contains("font-weight:700")
            || style.contains("font-weight:bold")
            || style.contains("font-weight:600")
            || style.contains("font-weight:800");
        let italic = style.contains("font-style:italic");
        let body_and_more = &after[tag_end + 1..];
        // Only a marked span looks for its end, and no further than the next span: one pass
        // over the HTML however many spans it has.
        let close = if bold || italic {
            let limit = body_and_more.find("<span").unwrap_or(body_and_more.len());
            body_and_more[..limit].find("</span>")
        } else {
            None
        };
        match close {
            Some(c) => {
                let body = &body_and_more[..c];
                let (open, shut) = match (bold, italic) {
                    (true, true) => ("<strong><em>", "</em></strong>"),
                    (true, false) => ("<strong>", "</strong>"),
                    _ => ("<em>", "</em>"),
                };
                // Spaces stay outside the marks, or `** x**` isn't bold in Markdown.
                let lead = &body[..body.len() - body.trim_start().len()];
                let trail = &body[body.trim_end().len()..];
                result.push_str(lead);
                if !body.trim().is_empty() {
                    result.push_str(open);
                    result.push_str(body.trim());
                    result.push_str(shut);
                }
                result.push_str(trail);
                rest = &body_and_more[c + "</span>".len()..];
            }
            _ => {
                result.push_str(tag);
                rest = body_and_more;
            }
        }
    }
    result.push_str(rest);
    result
}

/// Words alone, for telling whether converting changed anything but spacing.
fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

/// Formatted HTML from the clipboard as Markdown, or `None` to paste the plain text: when the
/// HTML has no formatting, can't be read, or reads as the same words with nothing added.
/// `url` (where the copy came from) makes relative links absolute.
pub fn html_paste(html: &str, plain: &str, url: Option<&str>) -> Option<String> {
    // Converting takes time on the UI thread; a copy this big pastes as its text.
    if html.len() > MAX_PASTE_HTML || !has_structure(html) || is_code_copy(html) {
        return None;
    }
    let html = tidy_word_processor_html(html);
    let md = fragment_markdown(&html, url)?;
    let md = drop_data_images(&lift_empty_table_headers(md.trim_end()));
    // Nothing gained (formatting the converter dropped): the copied text is better.
    if words(&md) == words(plain) {
        return None;
    }
    // The converter leaves out parts of a page it takes for chrome (a footer, an aside, a
    // button). Better the plain text than a paste missing words.
    if lost_words(plain, &md) {
        return None;
    }
    Some(md)
}

/// Largest copied HTML converted, in bytes.
pub const MAX_PASTE_HTML: usize = 1024 * 1024;

/// Code copied from a page that lays it out as a table (GitHub, GitLab, Gists: one row a
/// line, numbers in a column) or in `<pre>` cells: its text, indentation and all, is the paste.
fn is_code_copy(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    lower.contains("blob-code")
        || lower.contains("blob-num")
        || lower.contains("js-file-line")
        || (lower.contains("<table") && lower.contains("<pre"))
}

/// Lowercase letter-and-digit runs: the words a comparison counts.
fn word_set(s: &str) -> std::collections::HashMap<String, usize> {
    let mut out = std::collections::HashMap::new();
    for w in s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        *out.entry(w.to_lowercase()).or_insert(0) += 1;
    }
    out
}

/// Whether the Markdown is missing words the copied text has (a couple are allowed for
/// bullets and numbering the text spells out).
fn lost_words(plain: &str, md: &str) -> bool {
    let (want, have) = (word_set(plain), word_set(md));
    let missing: usize = want
        .iter()
        .map(|(w, n)| n.saturating_sub(*have.get(w).unwrap_or(&0)))
        .sum();
    let total: usize = want.values().sum();
    missing > 2.max(total / 50)
}

/// Pictures embedded in the HTML as `data:` URLs would put their bytes in the note: drop them.
///
/// Linear in the text: brackets are matched once up front, and a stretch known to hold no
/// `)` is not searched again (a long line of `![![![…` or `![a](data:` stays fast).
fn drop_data_images(md: &str) -> String {
    let closes = bracket_matches(md);
    // No `)` in `md[no_paren_from..]`.
    let mut no_paren_from = md.len();
    let mut out = String::with_capacity(md.len());
    let (mut kept, mut search) = (0, 0);
    while let Some(off) = md[search..].find("![") {
        let at = search + off;
        if let Some(end) = data_image_end(md, at, &closes, &mut no_paren_from) {
            out.push_str(&md[kept..at]);
            (kept, search) = (end, end);
        } else {
            search = at + 2;
        }
    }
    out.push_str(&md[kept..]);
    out
}

/// Each `[`'s matching `]` on its line, by byte offset (a `\` escapes the next byte).
fn bracket_matches(md: &str) -> std::collections::HashMap<usize, usize> {
    let b = md.as_bytes();
    let mut open = Vec::new();
    let mut matches = std::collections::HashMap::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'[' => open.push(i),
            b']' => {
                if let Some(o) = open.pop() {
                    matches.insert(o, i);
                }
            }
            b'\n' => open.clear(),
            _ => {}
        }
        i += 1;
    }
    matches
}

/// Where the `![alt](data:…)` picture starting at `at` ends, if it is one (the scheme in
/// any case, the destination bare or in `<…>`; the alt text to its own `]`, nested
/// brackets and escapes allowed).
fn data_image_end(
    md: &str,
    at: usize,
    closes: &std::collections::HashMap<usize, usize>,
    no_paren_from: &mut usize,
) -> Option<usize> {
    let alt_end = *closes.get(&(at + 1))?;
    let dest_at = alt_end + 2;
    let dest = md.get(alt_end + 1..)?.strip_prefix('(')?;
    let url = dest.strip_prefix('<').unwrap_or(dest);
    if !url.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    if dest_at >= *no_paren_from {
        return None;
    }
    match md[dest_at..*no_paren_from].find(')') {
        Some(close) => Some(dest_at + close + 1),
        None => {
            *no_paren_from = dest_at;
            None
        }
    }
}

/// A table copied from a spreadsheet has no header row, so the converter makes an empty
/// one: the first row becomes the header instead.
fn lift_empty_table_headers(md: &str) -> String {
    let lines: Vec<&str> = md.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    let is_row = |l: &str| l.trim_start().starts_with('|');
    let empty_row = |l: &str| is_row(l) && l.chars().all(|c| c == '|' || c.is_whitespace());
    let rule_row = |l: &str| {
        is_row(l) && l.contains('-') && l.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
    };
    while i < lines.len() {
        if empty_row(lines[i])
            && lines.get(i + 1).is_some_and(|l| rule_row(l))
            && lines.get(i + 2).is_some_and(|l| is_row(l))
        {
            out.push(lines[i + 2].to_owned());
            out.push(lines[i + 1].to_owned());
            i += 3;
            continue;
        }
        out.push(lines[i].to_owned());
        i += 1;
    }
    out.join("\n")
}

/// Where pasted Markdown goes: blocks (headings, lists, tables, quotes, code) start on a line
/// of their own, so text before the cursor doesn't swallow them.
pub fn place_block(md: &str, before: &str, after: &str) -> Paste {
    let first = md.lines().next().unwrap_or("").trim_start();
    let is_block = first.starts_with('#')
        || first.starts_with("- ")
        || first.starts_with("* ")
        || first.starts_with("> ")
        || first.starts_with('|')
        || first.starts_with("```")
        || first
            .split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let multi = md.contains('\n');
    let line_before = before.rsplit('\n').next().unwrap_or("");
    let lead = if (is_block || multi) && !line_before.trim().is_empty() {
        "\n\n"
    } else {
        ""
    };
    let line_after = after.split('\n').next().unwrap_or("");
    let trail = if multi && !line_after.trim().is_empty() {
        "\n\n"
    } else {
        ""
    };
    let text = format!("{lead}{md}{trail}");
    Paste {
        cursor: lead.len() + md.len(),
        text,
    }
}

/// The file name a pasted picture is saved under: `Pasted image 20261226-143210.png` becomes
/// `Pasted-image-20261226-143210.png` (no spaces, so the link needs no brackets).
pub fn pasted_image_name(stamp: &str, n: usize) -> String {
    if n <= 1 {
        format!("Pasted-image-{stamp}.png")
    } else {
        format!("Pasted-image-{stamp}-{n}.png")
    }
}

/// The Markdown linking a picture saved at vault path `rel` (`/`-separated). The preview
/// finds pictures by the path as written, so it isn't percent-encoded; a path with spaces or
/// brackets goes in `<…>`.
pub fn image_markdown(rel: &str) -> String {
    if rel.contains([' ', '(', ')', '<', '>']) {
        format!("![](<{rel}>)")
    } else {
        format!("![]({rel})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_data_pictures_are_dropped() {
        assert_eq!(
            drop_data_images("![Logo](https://a/b.png) Note [x](data:text/plain,1)"),
            "![Logo](https://a/b.png) Note [x](data:text/plain,1)"
        );
        assert_eq!(
            drop_data_images(
                "a ![p](data:image/png;base64,AA) b ![Q [1]](DATA:x) c ![r](<data:y>) d"
            ),
            "a  b  c  d"
        );
        assert_eq!(
            drop_data_images("![ok](img.png) ![x](data:"),
            "![ok](img.png) ![x](data:"
        );
    }

    #[test]
    fn data_pictures_are_dropped_in_linear_time() {
        let started = std::time::Instant::now();
        for (input, want) in [
            ("![".repeat(200_000), "![".repeat(200_000)),
            ("![![x]".repeat(50_000), "![![x]".repeat(50_000)),
            ("![a](data:".repeat(50_000), "![a](data:".repeat(50_000)),
            (
                format!("{}![p](data:x)", "![a ".repeat(50_000)),
                "![a ".repeat(50_000),
            ),
        ] {
            assert!(drop_data_images(&input) == want, "{}", &input[..20]);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // A picture nested in another's unclosed alt text is still dropped.
        assert_eq!(drop_data_images("![a ![b](data:x) c"), "![a  c");
    }

    #[test]
    fn a_url_over_selected_text_makes_a_link() {
        let p = link_paste("our pricing", "https://acme.example/pricing").unwrap();
        assert_eq!(p.text, "[our pricing](https://acme.example/pricing)");
        assert_eq!(p.cursor, p.text.len());
        // Spaces around the selection stay outside; brackets are escaped; odd URLs wrapped.
        let p = link_paste(" a [b] ", "https://x.example/a_(b)").unwrap();
        assert_eq!(p.text, " [a \\[b\\]](<https://x.example/a_(b)>) ");
        assert_eq!(&p.text[p.cursor..], " ");
        assert_eq!(
            link_paste("x", " mailto:jo@acme.example\n").unwrap().text,
            "[x](mailto:jo@acme.example)"
        );
        // Not a link: nothing selected, two lines, a URL over a URL, text that isn't one URL.
        assert!(link_paste("", "https://a.example").is_none());
        assert!(link_paste("a\nb", "https://a.example").is_none());
        assert!(link_paste("https://old.example", "https://a.example").is_none());
        assert!(link_paste("x", "see https://a.example").is_none());
        assert!(link_paste("x", "https://").is_none());
        // Backslashes can't break out of the label or the target.
        assert_eq!(
            link_paste("foo\\", "https://a.example").unwrap().text,
            "[foo\\\\](https://a.example)"
        );
        assert_eq!(
            link_paste("x", "https://a.example/a\\").unwrap().text,
            "[x](<https://a.example/a\\>)"
        );
    }

    #[test]
    fn code_is_told_apart() {
        let t = "intro\n```\nlet x\n```\nrun `cargo` now\n";
        assert!(in_code(t, 10, 10), "inside the fence");
        assert!(!in_code(t, 2, 2));
        let run = t.find("run").unwrap();
        assert!(!in_code(t, run, run + 3));
        let cargo = t.find("cargo").unwrap();
        assert!(in_code(t, cargo, cargo + 5), "inline code");
        assert!(!in_code(t, cargo - 2, cargo - 2), "before the backtick");
        assert!(!in_code(t, t.len(), t.len()));
    }

    #[test]
    fn a_huge_spanned_paste_converts_in_one_pass() {
        let html = format!(
            "<b>x</b>{}",
            "<span style=\"font-weight:700\">a".repeat(100_000)
        );
        let t = std::time::Instant::now();
        let _ = tidy_word_processor_html(&html);
        assert!(t.elapsed().as_secs_f64() < 2.0, "{:?}", t.elapsed());
        assert_eq!(
            html_paste(&"<b>x</b>".repeat(200_000), "x", None),
            None,
            "over the size cap"
        );
    }

    #[test]
    fn pastes_that_would_lose_words_or_embed_bytes_are_declined_or_cleaned() {
        let html =
            "<p>Main <b>point</b></p><aside>Aside keep</aside><footer>Footer text keep</footer>";
        assert_eq!(
            html_paste(html, "Main point Aside keep Footer text keep", None),
            None
        );
        let md = html_paste(
            "<p>Look <b>here</b></p><img src=\"data:image/png;base64,AAAA\">",
            "Look here",
            None,
        )
        .unwrap();
        assert!(!md.contains("data:"), "{md}");
        // Code laid out as a table pastes as its text.
        let gist = "<table class=\"highlight\"><tr><td class=\"blob-num\">1</td><td class=\"blob-code\">  let x = 1;</td></tr></table>";
        assert_eq!(html_paste(gist, "  let x = 1;", None), None);
        // A spreadsheet's rows: the first is the header.
        let sheet =
            "<table><tr><td>Plan</td><td>Price</td></tr><tr><td>Team</td><td>49</td></tr></table>";
        let md = html_paste(sheet, "Plan\tPrice\nTeam\t49", None).unwrap();
        assert!(md.starts_with("| Plan | Price |"), "{md}");
    }

    #[test]
    fn formatted_html_becomes_markdown() {
        let html = "<h2>Pricing</h2><p>Acme is <strong>expensive</strong>, see <a href=\"/plans\">plans</a>.</p><ul><li>Team</li><li>Business</li></ul>";
        let md = html_paste(
            html,
            "Pricing\nAcme is expensive, see plans.\nTeam\nBusiness",
            Some("https://acme.example/x"),
        )
        .unwrap();
        assert!(md.starts_with("## Pricing\n"), "{md}");
        assert!(md.contains("**expensive**"), "{md}");
        assert!(md.contains("[plans](https://acme.example/plans)"), "{md}");
        assert!(md.contains("- Team\n- Business"), "{md}");

        let table =
            "<table><tr><th>Name</th><th>Price</th></tr><tr><td>Acme</td><td>49</td></tr></table>";
        let md = html_paste(table, "Name Price Acme 49", None).unwrap();
        assert!(md.contains("| Name | Price |"), "{md}");

        // Web hashtags aren't the vault's tags.
        let md = html_paste("<p><b>Launch</b> #news</p>", "Launch #news", None).unwrap();
        assert!(md.contains("\\#news"), "{md}");
    }

    #[test]
    fn code_and_plain_html_paste_as_text() {
        // VS Code copies styled divs and spans: the text, indentation and all, is kept.
        let vscode = "<div style=\"color: #d4d4d4\"><div><span style=\"color: #569cd6\">fn</span> main() {}</div></div>";
        assert_eq!(html_paste(vscode, "fn main() {}", None), None);
        // Formatting that converts to the same words adds nothing.
        assert_eq!(
            html_paste("<p><b></b>hello world</p>", "hello world", None),
            None
        );
    }

    #[test]
    fn google_docs_bold_and_italic_survive() {
        let html = "<meta charset=\"utf-8\"><b style=\"font-weight:normal;\" id=\"docs-internal-guid-1234\"><p dir=\"ltr\"><span style=\"font-weight:400;\">Plan: </span><span style=\"font-weight:700;\">ship it</span><span style=\"font-weight:400;\"> and </span><span style=\"font-style:italic;\">tell them </span></p></b>";
        let md = html_paste(html, "Plan: ship it and tell them", None).unwrap();
        assert_eq!(md, "Plan: **ship it** and *tell them*", "{md}");
    }

    #[test]
    fn blocks_go_on_lines_of_their_own() {
        let p = place_block("- a\n- b", "Intro: ", "");
        assert_eq!(p.text, "\n\n- a\n- b");
        assert_eq!(p.cursor, p.text.len());
        let p = place_block("- a\n- b", "Intro\n", " tail");
        assert_eq!(p.text, "- a\n- b\n\n");
        assert_eq!(&p.text[..p.cursor], "- a\n- b");
        // A few words of inline formatting go where the cursor is.
        let p = place_block("**bold** text", "Say ", " now");
        assert_eq!(p.text, "**bold** text");
        let p = place_block("1. one", "x", "");
        assert!(p.text.starts_with("\n\n"));
    }

    #[test]
    fn pasted_pictures_have_safe_names_and_links() {
        assert_eq!(
            pasted_image_name("20261226-143210", 1),
            "Pasted-image-20261226-143210.png"
        );
        assert_eq!(
            pasted_image_name("20261226-143210", 3),
            "Pasted-image-20261226-143210-3.png"
        );
        assert_eq!(
            image_markdown("Attachments/Pasted-image-1.png"),
            "![](Attachments/Pasted-image-1.png)"
        );
        assert_eq!(
            image_markdown("My files/a (1).png"),
            "![](<My files/a (1).png>)"
        );
    }
}
