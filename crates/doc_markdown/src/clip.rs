//! Web clippings: a page's (or a pasted selection's) HTML turned into a source note. The
//! article is found the way Firefox's Reader View finds it (`dom_smoothie`, a port of
//! Mozilla's Readability) and written as Markdown. No network or disk here: downloading is
//! `doc_web`, writing the note is the kernel's.

use dom_smoothie::{Config, ParsePolicy, Readability, ReadabilityError, TextMode};

/// Front-matter key holding a source's address.
pub const SOURCE_URL_KEY: &str = "url";

/// Property marking a source note that holds only part of a page (a pasted selection):
/// `clip: excerpt`. Clipping the whole page later still makes a note of its own.
pub const CLIP_KIND_KEY: &str = "clip";
/// The [`CLIP_KIND_KEY`] value of an excerpt.
pub const CLIP_KIND_EXCERPT: &str = "excerpt";

/// Largest HTML read, in bytes; larger pages are cut (Readability's cost grows with size).
pub const MAX_CLIP_HTML: usize = 8 * 1024 * 1024;

/// What a clipping found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clipping {
    /// The page's title, without a trailing " | Site Name".
    pub title: String,
    pub author: Option<String>,
    pub site: Option<String>,
    /// `YYYY-MM-DD`, when the page says.
    pub published: Option<String>,
    /// A sentence or two describing the page, when it has one that isn't its byline.
    pub excerpt: Option<String>,
    /// The article as Markdown, links and images made absolute when the URL was known.
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipError {
    /// Nothing readable was found.
    Empty,
    /// The page has more elements than is safe to read.
    TooLarge,
}

impl std::fmt::Display for ClipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipError::Empty => write!(f, "no readable text was found on the page"),
            ClipError::TooLarge => write!(f, "the page is too large to clip"),
        }
    }
}

impl std::error::Error for ClipError {}

/// Read the main article out of a whole page's `html`. `url` (the page's final address) makes
/// relative links absolute. Pages Readability finds no article in are read whole.
pub fn clip_page(html: &str, url: Option<&str>) -> Result<Clipping, ClipError> {
    clip(html, url, false)
}

/// Turn a selection copied from a browser (an HTML fragment) into a clipping, keeping all of
/// it rather than looking for an article.
pub fn clip_selection(html: &str, url: Option<&str>) -> Result<Clipping, ClipError> {
    let page = format!("<!doctype html><html><body><article>{html}</article></body></html>");
    clip(&page, url, true)
}

fn clip(html: &str, url: Option<&str>, whole: bool) -> Result<Clipping, ClipError> {
    let html = cut_at_char(html, MAX_CLIP_HTML);
    // Readability needs an absolute http(s) address or none.
    let url = url.filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let cfg = Config {
        text_mode: TextMode::Markdown,
        // A pasted quote is short; keep it.
        char_threshold: if whole { 0 } else { 500 },
        ..Default::default()
    };
    let run = |policy: Option<ParsePolicy>| -> Result<dom_smoothie::Article, ReadabilityError> {
        let mut r = Readability::new(html, url, Some(cfg.clone()))?;
        match policy {
            Some(p) => r.parse_with_policy(p),
            None => r.parse(),
        }
    };
    let article = match run(if whole { Some(ParsePolicy::Raw) } else { None }) {
        Ok(a) => a,
        // No article: take the page as it is.
        Err(ReadabilityError::GrabFailed) if !whole => {
            run(Some(ParsePolicy::Raw)).map_err(|_| ClipError::Empty)?
        }
        Err(ReadabilityError::TooManyElements(..)) => return Err(ClipError::TooLarge),
        Err(_) => return Err(ClipError::Empty),
    };

    let site = clean(article.site_name.as_deref());
    let author = clean(article.byline.as_deref()).map(|b| strip_by(&b));
    let mut title = clean(Some(&article.title)).unwrap_or_default();
    if let Some(site) = &site {
        title = strip_site_suffix(&title, site);
    }
    let markdown = tidy_markdown(&article.text_content, &title);
    if markdown.trim().is_empty() {
        return Err(ClipError::Empty);
    }
    if title.is_empty() {
        title = first_words(&markdown);
    }
    let excerpt = clean(article.excerpt.as_deref()).filter(|e| {
        let lower = e.to_lowercase();
        !lower.starts_with("by ") && author.as_deref().is_none_or(|a| !e.contains(a))
    });
    Ok(Clipping {
        title,
        author,
        site,
        published: article.published_time.as_deref().and_then(date_of),
        excerpt,
        markdown,
    })
}

fn cut_at_char(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    &s[..crate::editor_ops::snap_char_boundary(s, max)]
}

/// Trimmed, single-spaced, or `None` when blank.
fn clean(s: Option<&str>) -> Option<String> {
    let s = s?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

fn strip_by(byline: &str) -> String {
    let lower = byline.to_lowercase();
    if lower.starts_with("by ") {
        byline[3..].trim().to_owned()
    } else {
        byline.to_owned()
    }
}

/// "Acme raises prices | TechNews" → "Acme raises prices" when the site is TechNews.
fn strip_site_suffix(title: &str, site: &str) -> String {
    for sep in [" | ", " - ", " — ", " – ", " · ", " :: "] {
        if let Some((head, tail)) = title.rsplit_once(sep)
            && tail.trim().eq_ignore_ascii_case(site.trim())
            && !head.trim().is_empty()
        {
            return head.trim().to_owned();
        }
    }
    title.to_owned()
}

/// `YYYY-MM-DD` from the start of an ISO date or date-time.
fn date_of(s: &str) -> Option<String> {
    let s = s.trim();
    let date = s.get(..10)?;
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .ok()
        .map(|_| date.to_owned())
}

/// The first few words, for a page without a title.
fn first_words(markdown: &str) -> String {
    let line = markdown
        .lines()
        .map(|l| l.trim_start_matches(['#', '>', '-', '*', ' ']).trim())
        .find(|l| !l.is_empty())
        .unwrap_or("Clipping");
    let plain: String = line
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect();
    let words: Vec<&str> = plain.split_whitespace().take(8).collect();
    words.join(" ")
}

/// The article's Markdown, with its own copy of the title dropped (the note has its heading),
/// a blank line after each code fence, and runs of blank lines folded to one.
fn tidy_markdown(md: &str, title: &str) -> String {
    let mut lines: Vec<&str> = md.lines().collect();
    // A leading heading that repeats the title.
    if let Some(first) = lines.iter().position(|l| !l.trim().is_empty())
        && lines[first].starts_with('#')
        && same_words(lines[first].trim_start_matches('#'), title)
    {
        lines.drain(..=first);
    }
    let mut out = String::with_capacity(md.len());
    let mut fences = crate::fence::FenceTracker::new();
    let mut blank_run = 0usize;
    let mut after_close = false;
    for line in lines {
        let kind = fences.classify(line);
        if after_close && !line.trim().is_empty() {
            out.push('\n');
        }
        after_close = kind == crate::fence::FenceLine::Close;
        if line.trim().is_empty() && kind == crate::fence::FenceLine::Outside {
            blank_run += 1;
            if blank_run > 1 || out.is_empty() {
                continue;
            }
        } else {
            blank_run = 0;
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.trim_end().to_owned() + "\n"
}

fn same_words(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.split_whitespace()
            .map(|w| w.to_lowercase())
            .collect::<Vec<_>>()
    };
    !b.trim().is_empty() && norm(a) == norm(b)
}

/// A YAML string scalar the front-matter reader reads back as `s`: quoted (so `#`, `:` and
/// leading symbols are safe) with whichever quote it doesn't contain.
fn yaml_string(s: &str) -> String {
    let s = s.replace(['\r', '\n'], " ");
    if !s.contains('"') {
        format!("\"{s}\"")
    } else if !s.contains('\'') {
        format!("'{s}'")
    } else {
        format!("\"{}\"", s.replace('"', "\u{201D}"))
    }
}

/// Plain text as HTML for [`clip_selection`]: each blank-line-separated paragraph a `<p>`,
/// line breaks kept, `<`, `>` and `&` escaped.
pub fn text_to_html(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut out = String::new();
    for para in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let escaped = para
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\n', "<br>");
        out.push_str(&format!("<p>{escaped}</p>\n"));
    }
    out
}

/// When and where a clipping was made, for its note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipSource<'a> {
    /// The page's address, if known.
    pub url: Option<&'a str>,
    /// `YYYY-MM-DD`.
    pub clipped: &'a str,
    /// Tag every source note gets (without `#`).
    pub tag: &'a str,
    /// Only part of the page (a selection), marked `clip: excerpt`.
    pub excerpt: bool,
}

/// The text of a source note for `clip`: front matter (`url`, `title`, `author`, `site`,
/// `published`, `clipped`, `tags`), a heading, a line saying where it came from, then the
/// article.
pub fn source_note(clip: &Clipping, source: &ClipSource<'_>) -> String {
    let mut fm = String::from("---\n");
    let mut field = |key: &str, value: Option<&str>| {
        if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
            fm.push_str(&format!("{key}: {}\n", yaml_string(v)));
        }
    };
    field(SOURCE_URL_KEY, source.url);
    field("title", Some(&clip.title));
    field("author", clip.author.as_deref());
    field("site", clip.site.as_deref());
    field("published", clip.published.as_deref());
    field("clipped", Some(source.clipped));
    if source.excerpt {
        field(CLIP_KIND_KEY, Some(CLIP_KIND_EXCERPT));
    }
    let tag = source.tag.trim().trim_start_matches('#');
    if !tag.is_empty() {
        fm.push_str(&format!("tags: [{tag}]\n"));
    }
    fm.push_str("---\n");

    let mut out = fm;
    out.push_str(&format!("# {}\n\n", clip.title.replace(['\r', '\n'], " ")));
    let from = match (source.url, clip.site.as_deref()) {
        (Some(url), Some(site)) => format!("[{}](<{url}>)", escape_label(site)),
        (Some(url), None) => format!("<{url}>"),
        (None, Some(site)) => escape_label(site),
        (None, None) => String::new(),
    };
    let byline = clip
        .author
        .as_deref()
        .map(|a| format!(" by {}", escape_label(a)));
    if !from.is_empty() || byline.is_some() {
        out.push_str(&format!(
            "> Clipped{}{} on {}.\n\n",
            if from.is_empty() {
                String::new()
            } else {
                format!(" from {from}")
            },
            byline.unwrap_or_default(),
            source.clipped
        ));
    }
    if let Some(excerpt) = &clip.excerpt {
        out.push_str(&format!("*{}*\n\n", escape_label(excerpt)));
    }
    out.push_str(&clip.markdown);
    out
}

fn escape_label(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// A file name for a clipping titled `title`: characters file systems refuse (and `[`, `]`,
/// `#`, `|`, `^`, which break wikilinks) become spaces, at most 80 characters.
pub fn clip_file_stem(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '[' | ']' | '#' | '^'
                )
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut stem: String = words.chars().take(80).collect();
    stem = stem.trim_matches(['.', ' ']).to_owned();
    if stem.is_empty() {
        "Clipping".to_owned()
    } else {
        stem
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_note_metadata;

    const PAGE: &str = r#"<!doctype html><html><head><title>Acme raises prices | TechNews</title>
<meta property="og:site_name" content="TechNews"><meta name="author" content="Jane Doe">
<meta name="description" content="Acme will charge 20% more for its team plan from January.">
<meta property="article:published_time" content="2026-11-03T09:00:00Z"></head><body>
<nav><a href="/">Home</a> <a href="/about">About</a></nav>
<article><h1>Acme raises prices</h1>
<p>Acme said on Tuesday it would raise the price of its <strong>team plan</strong> by 20%, citing <a href="/costs">rising costs</a>. The change takes effect in January and applies to all new and renewing customers across every region where the company sells its software.</p>
<p>Analysts expect competitors such as Globex and Initech to follow. "This is the market resetting," said one analyst, who asked not to be named because she was not authorised to speak publicly about clients.</p>
<pre><code>curl https://api.acme.example/v2/prices</code></pre>
<img src="/img/chart.png" alt="Price chart">
<p>The company's shares rose 3% in early trading after the announcement, which came alongside quarterly results that beat expectations on revenue but missed on margins.</p>
</article><footer>© TechNews</footer></body></html>"#;

    #[test]
    fn a_page_becomes_its_article_with_metadata() {
        let c = clip_page(PAGE, Some("https://technews.example/2026/acme")).unwrap();
        assert_eq!(c.title, "Acme raises prices");
        assert_eq!(c.author.as_deref(), Some("Jane Doe"));
        assert_eq!(c.site.as_deref(), Some("TechNews"));
        assert_eq!(c.published.as_deref(), Some("2026-11-03"));
        assert_eq!(
            c.excerpt.as_deref(),
            Some("Acme will charge 20% more for its team plan from January.")
        );
        // The title isn't repeated, links are absolute, nav and footer are gone.
        assert!(!c.markdown.starts_with('#'), "{}", c.markdown);
        assert!(
            c.markdown
                .contains("[rising costs](https://technews.example/costs)")
        );
        assert!(
            c.markdown
                .contains("![Price chart](https://technews.example/img/chart.png)")
        );
        assert!(!c.markdown.contains("About") && !c.markdown.contains("©"));
        assert!(
            c.markdown.contains("```\n\n![Price chart]"),
            "{}",
            c.markdown
        );
    }

    #[test]
    fn a_pasted_selection_is_kept_whole_even_when_short() {
        let c = clip_selection("<p>Pricing is <em>up</em> 20%.</p>", None).unwrap();
        assert_eq!(c.markdown, "Pricing is *up* 20%.\n");
        assert_eq!(c.title, "Pricing is up 20%.");
        assert_eq!(clip_selection("<div>  </div>", None), Err(ClipError::Empty));
    }

    #[test]
    fn the_note_reads_back_with_its_properties() {
        let c = clip_page(PAGE, Some("https://technews.example/2026/acme")).unwrap();
        let note = source_note(
            &c,
            &ClipSource {
                url: Some("https://technews.example/2026/acme"),
                clipped: "2026-12-20",
                tag: "source",
                excerpt: false,
            },
        );
        assert!(note.starts_with("---\nurl: \"https://technews.example/2026/acme\"\n"));
        assert!(note.contains(
            "# Acme raises prices\n\n> Clipped from [TechNews](<https://technews.example/2026/acme>) by Jane Doe on 2026-12-20.\n"
        ));
        let meta = parse_note_metadata(&note);
        let prop = |k: &str| {
            meta.frontmatter
                .get(k)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        };
        assert_eq!(
            prop("url").as_deref(),
            Some("https://technews.example/2026/acme")
        );
        assert_eq!(prop("published").as_deref(), Some("2026-11-03"));
        assert_eq!(prop("clipped").as_deref(), Some("2026-12-20"));
        assert_eq!(meta.tags, vec!["source".to_owned()]);

        // Quotes, colons and hashes in values survive the trip.
        let odd = Clipping {
            title: "Q: \"why\" #1".into(),
            author: Some("O'Brien \"Bo\"".into()),
            ..c
        };
        let note = source_note(
            &odd,
            &ClipSource {
                url: None,
                clipped: "2026-12-20",
                tag: "",
                excerpt: true,
            },
        );
        let meta = parse_note_metadata(&note);
        assert_eq!(meta.frontmatter["title"].as_str(), Some("Q: \"why\" #1"));
        assert_eq!(
            meta.frontmatter["author"].as_str(),
            Some("O'Brien \u{201D}Bo\u{201D}")
        );
        assert!(meta.tags.is_empty());
        assert_eq!(meta.frontmatter["clip"].as_str(), Some("excerpt"));
    }

    #[test]
    fn plain_text_becomes_paragraphs() {
        let html = text_to_html("a < b & c\r\nnext line\r\n\r\n\r\nSecond");
        assert_eq!(
            html,
            "<p>a &lt; b &amp; c<br>next line</p>\n<p>Second</p>\n"
        );
        let clip = clip_selection(&html, None).unwrap();
        assert!(clip.markdown.contains("a \\< b & c"), "{}", clip.markdown);
        assert!(clip.markdown.contains("Second"));
        assert!(text_to_html("  \n\n ").is_empty());
    }

    #[test]
    fn file_names_are_safe_and_short() {
        assert_eq!(
            clip_file_stem("Acme: prices | Q3 [draft] #1?"),
            "Acme prices Q3 draft 1"
        );
        assert_eq!(clip_file_stem("  ...  "), "Clipping");
        assert_eq!(clip_file_stem(&"é".repeat(200)).chars().count(), 80);
        assert_eq!(
            strip_site_suffix("Pricing - Acme Blog", "acme blog"),
            "Pricing"
        );
        assert_eq!(strip_site_suffix("A | B", "C"), "A | B");
    }
}
