//! Smart paste: what pasting into a note should insert. A link when a URL lands on selected
//! text, Markdown when the clipboard holds formatted HTML (a web page, a word processor, Google
//! Docs), and the copied text as it is otherwise. Saving a pasted picture is the kernel's; this
//! module never touches files.

use crate::clip::fragment_markdown;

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
    let label = selected.trim().replace('[', "\\[").replace(']', "\\]");
    let target = if url.contains(['(', ')', ' ', '<', '>']) {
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
        let close = body_and_more.find("</span>");
        let nested = body_and_more.find("<span");
        match close {
            Some(c) if (bold || italic) && nested.is_none_or(|n| n > c) => {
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
    if !has_structure(html) {
        return None;
    }
    let html = tidy_word_processor_html(html);
    let md = fragment_markdown(&html, url)?;
    let md = md.trim_end().to_owned();
    // Nothing gained (formatting the converter dropped): the copied text is better.
    if words(&md) == words(plain) {
        return None;
    }
    Some(md)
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
