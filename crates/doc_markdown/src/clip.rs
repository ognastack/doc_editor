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
    /// Elements nested deeper than [`MAX_CLIP_DEPTH`] (reading time grows with its square).
    TooDeep,
}

impl std::fmt::Display for ClipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipError::Empty => write!(f, "no readable text was found on the page"),
            ClipError::TooLarge => write!(f, "the page is too large to clip"),
            ClipError::TooDeep => write!(f, "the page is built too deeply to read"),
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

/// Copied HTML (from a browser, a word processor) as Markdown, all of it: nothing is taken
/// for a title or dropped as page chrome. `None` when nothing readable is in it.
pub(crate) fn fragment_markdown(html: &str, url: Option<&str>) -> Option<String> {
    let html = cut_at_char(html, MAX_CLIP_HTML);
    if nested_deeper_than(html, MAX_CLIP_DEPTH) {
        return None;
    }
    let url = url.filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let page = format!("<!doctype html><html><body><article>{html}</article></body></html>");
    let cfg = Config {
        text_mode: TextMode::Markdown,
        char_threshold: 0,
        ..Default::default()
    };
    let article = Readability::new(page.as_str(), url, Some(cfg))
        .ok()?
        .parse_with_policy(ParsePolicy::Raw)
        .ok()?;
    // An empty title keeps every heading.
    let md = escape_hashtags(&tidy_markdown(&article.text_content, ""));
    (!md.trim().is_empty()).then_some(md)
}

/// Deepest element nesting read. Real pages stay far below; a page nested thousands deep
/// would take Readability minutes.
pub const MAX_CLIP_DEPTH: usize = 800;

/// Whether `html` nests elements deeper than `limit`. Counts elements that need a closing
/// tag (not `<p>`, `<li>`, `<br>`… which close themselves), skips comments and the text of
/// `<script>`, `<style>` and the like; a closing tag closes up to its own element.
fn nested_deeper_than(html: &str, limit: usize) -> bool {
    const SELF_CLOSING: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr", "keygen", "p", "li", "dt", "dd", "tr", "td", "th", "option",
        "optgroup", "thead", "tbody", "tfoot", "rb", "rt", "rp", "rtc", "colgroup", "caption",
        "head", "body", "html",
    ];
    const RAW_TEXT: &[&str] = &[
        "script",
        "style",
        "textarea",
        "title",
        "xmp",
        "noembed",
        "noframes",
        "iframe",
        "noscript",
        "plaintext",
    ];
    let lower_find = |hay: &[u8], from: usize, needle: &[u8]| -> Option<usize> {
        hay.get(from..)?
            .windows(needle.len())
            .position(|w| w.eq_ignore_ascii_case(needle))
            .map(|p| from + p)
    };
    let b = html.as_bytes();
    let mut open: Vec<String> = Vec::new();
    // Where in `open` the outermost `<svg>` or `<math>` is, inside which `/>` closes.
    let mut foreign_at: Option<usize> = None;
    let mut i = 0usize;
    while let Some(off) = b[i..].iter().position(|&c| c == b'<') {
        i += off;
        if b[i..].starts_with(b"<!--") {
            i = lower_find(b, i + 4, b"-->").map_or(b.len(), |e| e + 3);
            continue;
        }
        let closing = b.get(i + 1) == Some(&b'/');
        let name_start = i + 1 + usize::from(closing);
        if !b.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
            i += 1;
            continue;
        }
        // As HTML reads a tag name: up to a space, `/` or `>` (so `x-a` and `x-b` differ).
        let name_len = b[name_start..]
            .iter()
            .take_while(|c| !c.is_ascii_whitespace() && **c != b'/' && **c != b'>')
            .count();
        let name = html[name_start..name_start + name_len].to_ascii_lowercase();
        let end = tag_end(b, name_start + name_len);
        i = (end + 1).min(b.len());
        if closing {
            // Close up to the nearest open element of that name (looking a little way down).
            let top = open.len();
            if let Some(at) = open.iter().rev().take(64).position(|n| *n == name) {
                open.truncate(top - at - 1);
                foreign_at = foreign_at.filter(|&f| f < open.len());
            }
            continue;
        }
        if RAW_TEXT.contains(&name.as_str()) {
            let close = format!("</{name}");
            i = lower_find(b, i, close.as_bytes()).unwrap_or(b.len());
            continue;
        }
        // `/>` closes an element only in SVG and MathML; `<div/>` is an open `<div>`.
        let foreign_tag = name == "svg" || name == "math";
        let slash = end > 0 && b.get(end - 1) == Some(&b'/');
        let self_closed = slash && (foreign_tag || foreign_at.is_some());
        if foreign_tag && !self_closed && foreign_at.is_none() {
            foreign_at = Some(open.len());
        }
        if self_closed || SELF_CLOSING.contains(&name.as_str()) {
            continue;
        }
        open.push(name);
        if open.len() > limit {
            return true;
        }
    }
    false
}

/// Where the tag whose attributes start at `from` ends (its `>`, or the end of `b`), with
/// attribute values read as HTML reads them: a `>` inside `title="a>b"` doesn't end it.
fn tag_end(b: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b'>' => return i,
            b'=' => {
                i += 1;
                while b.get(i).is_some_and(u8::is_ascii_whitespace) {
                    i += 1;
                }
                if let Some(&q @ (b'"' | b'\'')) = b.get(i) {
                    i = b[i + 1..]
                        .iter()
                        .position(|&c| c == q)
                        .map_or(b.len(), |p| i + 1 + p + 1);
                    continue;
                }
            }
            _ => i += 1,
        }
    }
    b.len()
}

fn clip(html: &str, url: Option<&str>, whole: bool) -> Result<Clipping, ClipError> {
    let html = cut_at_char(html, MAX_CLIP_HTML);
    if nested_deeper_than(html, MAX_CLIP_DEPTH) {
        return Err(ClipError::TooDeep);
    }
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
    if title.is_empty() {
        // Before tidying, so a selection's own heading can be recognised as its title.
        title = first_words(&article.text_content);
    }
    let markdown = escape_hashtags(&tidy_markdown(&article.text_content, &title));
    if markdown.trim().is_empty() {
        return Err(ClipError::Empty);
    }
    if title.is_empty() {
        title = "Clipping".to_owned();
    }
    let body_start = plain_words(cut_at_char(&markdown, 2000));
    let excerpt = clean(article.excerpt.as_deref()).filter(|e| {
        let lower = e.to_lowercase();
        let plain = plain_words(e);
        // Readability falls back to the first paragraph, which the body already has.
        let repeats_body =
            !plain.is_empty() && body_start.contains(cut_at_char(&plain, 80).trim_end());
        !repeats_body
            && !lower.starts_with("by ")
            && author.as_deref().is_none_or(|a| !e.contains(a))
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

/// Lowercase words, letters and digits only, single-spaced: text compared without markup.
fn plain_words(s: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    mapped
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Markdown images dropped and links reduced to their text: `![a](u)` → ``, `[t](u)` → `t`.
fn link_texts(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let image = rest[..open].ends_with('!');
        out.push_str(&rest[..open - usize::from(image)]);
        let after = &rest[open + 1..];
        match after.find("](").and_then(|close| {
            after[close + 2..]
                .find(')')
                .map(|end| (close, close + 2 + end + 1))
        }) {
            Some((close, end)) => {
                if !image {
                    out.push_str(&after[..close]);
                }
                rest = &after[end..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The first few words, for a page without a title ("" when it has no text).
fn first_words(markdown: &str) -> String {
    let line = markdown
        .lines()
        .map(|l| link_texts(l.trim_start_matches(['#', '>', '-', '*', ' ']).trim()))
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default();
    let plain: String = line
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`' | '\\'))
        .collect();
    let words: Vec<&str> = plain.split_whitespace().take(8).collect();
    words.join(" ")
}

/// A `#` that would make a note tag (`#word` after a space or at a line's start) escaped as
/// `\#`: hashtags on a web page aren't the vault's tags. Code is left alone.
fn escape_hashtags(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut fences = crate::fence::FenceTracker::new();
    for line in md.split_inclusive('\n') {
        if fences.classify(line.trim_end_matches(['\r', '\n'])) != crate::fence::FenceLine::Outside
        {
            out.push_str(line);
            continue;
        }
        let bytes = line.as_bytes();
        let spans = crate::fence::code_spans(line);
        let mut next_span = 0usize;
        let mut i = 0usize;
        let mut last = 0usize;
        while i < bytes.len() {
            // Inline code is left whole.
            while spans.get(next_span).is_some_and(|r| r.start < i) {
                next_span += 1;
            }
            if let Some(span) = spans.get(next_span).filter(|r| r.start == i) {
                i = span.end;
                next_span += 1;
                continue;
            }
            if bytes[i] == b'#' && crate::metadata::starts_inline_tag(line, i) {
                out.push_str(&line[last..i]);
                out.push('\\');
                last = i;
            }
            i += 1;
        }
        out.push_str(&line[last..]);
    }
    out
}

/// The article's Markdown, with its own copy of the title dropped (the note has its heading),
/// a blank line after each code fence, and runs of blank lines folded to one.
fn tidy_markdown(md: &str, title: &str) -> String {
    // Control characters (terminal escapes, carriage returns, C1 controls) have no place in
    // a note, and could rewrite what a terminal shows when an agent prints it.
    let md: String = md
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect();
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

/// A single-quoted YAML string (`'` doubled, backslashes literal, as YAML defines), which
/// any YAML reader reads back as `s`. Line breaks and control characters become spaces.
fn yaml_string(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("'{}'", s.replace('\'', "''"))
}

/// `url` as the target of `[text](<url>)`: `<`, `>`, spaces and control characters
/// percent-encoded, and so is a `-`, `(` or `,` just before a `#` (`post-#comments`), which
/// would otherwise make the fragment read as a tag. These encode to the same address.
fn link_target(url: &str) -> String {
    let chars: Vec<char> = url.chars().collect();
    let mut out = String::with_capacity(url.len());
    for (i, &c) in chars.iter().enumerate() {
        let before_hash = chars.get(i + 1) == Some(&'#');
        match c {
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            ' ' => out.push_str("%20"),
            '-' if before_hash => out.push_str("%2D"),
            '(' if before_hash => out.push_str("%28"),
            ',' if before_hash => out.push_str("%2C"),
            c if c.is_control() => {
                let mut buf = [0u8; 4];
                for byte in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Plain text as HTML for [`clip_selection`]: each blank-line-separated paragraph a `<p>`,
/// line breaks kept, `<`, `>` and `&` escaped.
pub fn text_to_html(text: &str) -> String {
    let text = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\0', " ");
    let mut out = String::new();
    let mut para: Vec<&str> = Vec::new();
    let mut flush = |para: &mut Vec<&str>| {
        if para.is_empty() {
            return;
        }
        let escaped = para
            .join("\n")
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\n', "<br>");
        out.push_str(&format!("<p>{escaped}</p>\n"));
        para.clear();
    };
    // A line of only spaces ends a paragraph too.
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            flush(&mut para);
        } else {
            para.push(line);
        }
    }
    flush(&mut para);
    out
}

/// A tag setting as a tag notes can carry: no leading `#`, and anything that isn't a
/// letter, digit, `-`, `_` or `/` (spaces, commas) becomes `-`. `"#web clip"` → `web-clip`.
pub fn clean_tag(tag: &str) -> String {
    let tag = tag.trim().trim_start_matches('#');
    let mut out = String::with_capacity(tag.len());
    for ch in tag.chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '/') {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches(['-', '/']).to_owned();
    // A tag starts with a letter (`2024` isn't one); the reader reads anything else as text.
    if out.starts_with(char::is_alphabetic) {
        out
    } else {
        String::new()
    }
}

/// The tag source notes get for the `sources_tag` setting: [`clean_tag`]'s, else `source`.
pub fn source_tag(setting: &str) -> String {
    let tag = clean_tag(setting);
    if tag.is_empty() {
        "source".to_owned()
    } else {
        tag
    }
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
    field(CLIPPED_KEY, Some(source.clipped));
    if source.excerpt {
        field(CLIP_KIND_KEY, Some(CLIP_KIND_EXCERPT));
    }
    let tag = clean_tag(source.tag);
    if !tag.is_empty() {
        // Quoted, so `true`, `null` or `no` stay a tag.
        fm.push_str(&format!("tags: [{}]\n", yaml_string(&tag)));
    }
    fm.push_str("---\n");

    let mut out = fm;
    out.push_str(&format!("# {}\n\n", escape_label(&clip.title)));
    let from = match (source.url, clip.site.as_deref()) {
        (Some(url), Some(site)) => format!("[{}](<{}>)", escape_label(site), link_target(url)),
        (Some(url), None) => format!("<{}>", link_target(url)),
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

/// `s` as text on one line: control characters and line breaks are spaces, and characters
/// Markdown would read (links, emphasis, code, HTML, tags, math, fences) are escaped.
fn escape_label(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}' | '\u{85}') {
            out.push(' ');
            continue;
        }
        if ch == '~' {
            out.push('\\');
        }
        if matches!(
            ch,
            '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>' | '#' | '$' | '='
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// The front-matter key a clipping's date is kept under (`YYYY-MM-DD`).
pub const CLIPPED_KEY: &str = "clipped";

/// What a note's front matter says about it having been clipped from the web: the marks
/// [`source_note`] writes. Only `clipped` (a date) or `clip` (a kind) make a note a
/// clipping; `url` alone doesn't (many notes name a page).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClipMarks {
    /// The `url` property, as written (unchecked: any text).
    pub url: Option<String>,
    /// The `clipped` property, as written (unchecked: any text).
    pub clipped: Option<String>,
    /// `clip: excerpt`: only part of a page.
    pub excerpt: bool,
}

/// The clipping marks in front matter `fm`, when it has a non-empty `clipped` or a `clip`
/// key; `None` for any other note.
pub fn clip_marks(fm: &std::collections::BTreeMap<String, serde_json::Value>) -> Option<ClipMarks> {
    let text = |key: &str| -> Option<String> {
        let t = match fm.get(key)? {
            serde_json::Value::String(s) => s.trim().to_owned(),
            serde_json::Value::Number(n) => n.to_string(),
            _ => return None,
        };
        (!t.is_empty()).then_some(t)
    };
    let clipped = text(CLIPPED_KEY);
    if clipped.is_none() && !fm.contains_key(CLIP_KIND_KEY) {
        return None;
    }
    Some(ClipMarks {
        url: text(SOURCE_URL_KEY),
        clipped,
        excerpt: fm.get(CLIP_KIND_KEY).and_then(|v| v.as_str()) == Some(CLIP_KIND_EXCERPT),
    })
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
    // Invisible characters (zero-width spaces, BOMs, direction marks) would make names that
    // look empty or alike.
    let visible: String = cleaned.chars().filter(|&c| !is_invisible_char(c)).collect();
    let words = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    // At most 80 characters and 200 bytes (file systems allow 255 bytes, with room for
    // " 99.md").
    let mut stem: String = words.chars().take(80).collect();
    stem.truncate(crate::editor_ops::snap_char_boundary(
        &stem,
        200.min(stem.len()),
    ));
    stem = stem.trim_matches(['.', ' ']).to_owned();
    if stem.is_empty() {
        return "Clipping".to_owned();
    }
    if is_windows_device_name(&stem) {
        // Windows reserves `CON` with any extension, so the mark goes before the first dot.
        let dot = stem.find('.').unwrap_or(stem.len());
        let (base, rest) = stem.split_at(dot);
        stem = format!("{} clip{rest}", base.trim_end());
    }
    stem
}

/// Characters that change how text reads, or hide text, without showing: format characters
/// (Unicode category Cf: bidi controls, zero-width marks, the invisible tag characters
/// U+E0000–E007F), variation selectors, and fillers that draw as blank (Hangul fillers,
/// U+034F, Mongolian selectors). Names, file names and lines shown to agents drop them.
pub fn is_invisible_char(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{034F}' | '\u{0600}'..='\u{0605}' | '\u{061C}' | '\u{06DD}'
        | '\u{070F}' | '\u{0890}' | '\u{0891}' | '\u{08E2}' | '\u{115F}' | '\u{1160}'
        | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
        | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}' | '\u{110BD}' | '\u{110CD}'
        | '\u{13430}'..='\u{1343F}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
        | '\u{E0000}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}')
}

/// `CON`, `nul`, `COM1`… (also before an extension): names Windows can't create.
fn is_windows_device_name(stem: &str) -> bool {
    let base = stem
        .split('.')
        .next()
        .unwrap_or(stem)
        .trim()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((base.starts_with("COM") || base.starts_with("LPT"))
        && base.len() == 4
        && base[3..].chars().all(|c| c.is_ascii_digit()))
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
        assert!(note.starts_with("---\nurl: 'https://technews.example/2026/acme'\n"));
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
        assert_eq!(meta.frontmatter["author"].as_str(), Some("O'Brien \"Bo\""));
        assert!(meta.tags.is_empty());
        assert_eq!(meta.frontmatter["clip"].as_str(), Some("excerpt"));
    }

    fn note_for(c: &Clipping, url: Option<&str>) -> String {
        source_note(
            c,
            &ClipSource {
                url,
                clipped: "2026-12-20",
                tag: "source",
                excerpt: false,
            },
        )
    }

    #[test]
    fn page_text_cannot_add_tags_html_or_links() {
        let c = clip_selection(
            "<h1>Why #rustlang wins</h1><p>Trending: #rustlang and #webdev, see `#code`.</p>",
            None,
        )
        .unwrap();
        // The heading became the title, once.
        assert_eq!(c.title, "Why #rustlang wins");
        assert!(!c.markdown.contains("Why"), "{}", c.markdown);
        assert_eq!(c.excerpt, None);
        let odd = Clipping {
            title: "<img src=x onerror=alert(1)> *bold* [[Link]] C# #tag".into(),
            author: Some("By #bar".into()),
            excerpt: Some("see #foo".into()),
            ..c
        };
        let note = note_for(&odd, Some("https://x.example/a>b(c)"));
        let meta = parse_note_metadata(&note);
        assert_eq!(meta.tags, vec!["source".to_owned()], "{note}");
        let body = &note[crate::frontmatter_end_offset(&note)..];
        assert!(body.starts_with("# \\<img src\\=x"), "{note}");
        assert!(!body.contains("[[Link]]"), "{note}");
        assert!(note.contains("<https://x.example/a%3Eb(c)>"), "{note}");
        assert!(note.contains("\\#webdev"), "{note}");
        // Code keeps its `#`.
        assert_eq!(
            escape_hashtags("see `#code` and #tag\n"),
            "see `#code` and \\#tag\n"
        );
        assert_eq!(
            escape_hashtags("```\n#not escaped\n```\n#yes\n"),
            "```\n#not escaped\n```\n\\#yes\n"
        );
        // A link's anchor isn't a tag; a tag in another script is.
        assert_eq!(
            escape_hashtags("[Contents](#toc) #émile it's ` #x\n"),
            "[Contents](#toc) \\#émile it's ` \\#x\n"
        );
        assert_eq!(
            meta.frontmatter["title"].as_str(),
            Some("<img src=x onerror=alert(1)> *bold* [[Link]] C# #tag")
        );
    }

    #[test]
    fn every_value_reads_back_exactly() {
        for value in [
            "https://x.com/'\"q",
            "C:\\Users\\x",
            "a\\u00 b",
            "it's: #1 -- \"quoted\"",
            "ctl\u{1}x",
        ] {
            let c = Clipping {
                title: value.into(),
                author: None,
                site: None,
                published: None,
                excerpt: None,
                markdown: "x\n".into(),
            };
            let note = note_for(&c, Some(value));
            let meta = parse_note_metadata(&note);
            let want = value.replace('\u{1}', " ");
            assert_eq!(
                meta.frontmatter["url"].as_str(),
                Some(want.as_str()),
                "{note}"
            );
            assert_eq!(meta.frontmatter["title"].as_str(), Some(want.as_str()));
        }
    }

    #[test]
    fn an_image_only_selection_is_titled_clipping() {
        let c = clip_selection("<img src=\"https://x.example/a.png\">", None).unwrap();
        assert_eq!(c.title, "Clipping");
        assert_eq!(clip_file_stem(&c.title), "Clipping");
    }

    #[test]
    fn deeply_nested_pages_are_refused_quickly() {
        let deep = format!("{}x{}", "<div>".repeat(10_000), "</div>".repeat(10_000));
        let started = std::time::Instant::now();
        assert_eq!(clip_page(&deep, None), Err(ClipError::TooDeep));
        assert_eq!(clip_selection(&deep, None), Err(ClipError::TooDeep));
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        // Self-closing and implied-close elements, comments and scripts don't count.
        let flat = format!(
            "{}{}<!--{}--><script>{}</script>",
            "<p>a".repeat(5000),
            "<li>b<br>".repeat(5000),
            "<div>".repeat(2000),
            "<div>".repeat(2000)
        );
        assert!(!nested_deeper_than(&flat, MAX_CLIP_DEPTH));
        let balanced = "<div><span>x</span></div>".repeat(5000);
        assert!(!nested_deeper_than(&balanced, MAX_CLIP_DEPTH));
        // A stray close of another element doesn't hide the nesting.
        let sneaky = "<div></p></span>".repeat(1000);
        assert!(nested_deeper_than(&sneaky, MAX_CLIP_DEPTH));
        let ok = format!("{}x{}", "<div>".repeat(300), "</div>".repeat(300));
        assert!(clip_page(&ok, None).is_ok());
        // Tricks that hide nesting: `/>` on an HTML element (it stays open), a `>` or `<!--`
        // inside a quoted attribute, names that differ after a hyphen.
        for sneaky in [
            "<div/>".repeat(10_000),
            "<div title=\"/>\">".repeat(10_000),
            format!("<a title=\"><!--\">{}", "<div>".repeat(10_000)),
            "<x-a></x-b>".repeat(10_000),
            "<div class='a>b'/>".repeat(10_000),
        ] {
            assert!(
                nested_deeper_than(&sneaky, MAX_CLIP_DEPTH),
                "{}",
                &sneaky[..30]
            );
        }
        // SVG's self-closed shapes and hyphenated elements that are closed don't count.
        let svg = format!("<svg>{}</svg>", "<path d=\"M0 0\"/>".repeat(5000));
        assert!(!nested_deeper_than(&svg, MAX_CLIP_DEPTH));
        let custom = "<my-el a=\"x>y\"></my-el>".repeat(5000);
        assert!(!nested_deeper_than(&custom, MAX_CLIP_DEPTH));
    }

    #[test]
    fn page_addresses_and_labels_add_no_tags() {
        let c = Clipping {
            title: "T\u{1}x".into(),
            author: Some("a\n~~~".into()),
            site: Some("s\n```".into()),
            published: None,
            excerpt: Some("a\n~~~".into()),
            markdown: "~~~\n#incode\n~~~\n".into(),
        };
        for url in [
            "https://example.com/post-#comments",
            "https://example.com/a(#b)",
            "https://example.com/x,#top",
        ] {
            let note = note_for(&c, Some(url));
            assert_eq!(
                parse_note_metadata(&note).tags,
                vec!["source".to_owned()],
                "{note}"
            );
            assert!(note.contains("# T x\n"), "{note}");
        }
        let without_site = Clipping { site: None, ..c };
        let note = note_for(&without_site, Some("https://example.com/post-#comments"));
        assert_eq!(
            parse_note_metadata(&note).tags,
            vec!["source".to_owned()],
            "{note}"
        );
    }

    #[test]
    fn tag_settings_become_one_tag() {
        assert_eq!(clean_tag(" #source "), "source");
        assert_eq!(clean_tag("web clip, x"), "web-clip-x");
        assert_eq!(clean_tag("research/web"), "research/web");
        assert_eq!(clean_tag("##"), "");
        assert_eq!(clean_tag("2024"), "");
        assert_eq!(source_tag("2024"), "source");
        assert_eq!(source_tag(""), "source");
        for tag in ["café", "日本", "null", "true", "False"] {
            let c = Clipping {
                title: "T".into(),
                author: None,
                site: None,
                published: None,
                excerpt: None,
                markdown: "x\n".into(),
            };
            let note = source_note(
                &c,
                &ClipSource {
                    url: None,
                    clipped: "2026-12-20",
                    tag,
                    excerpt: false,
                },
            );
            assert_eq!(
                parse_note_metadata(&note).tags,
                vec![tag.to_lowercase()],
                "{note}"
            );
        }
        let c = Clipping {
            title: "T".into(),
            author: None,
            site: None,
            published: None,
            excerpt: None,
            markdown: String::new(),
        };
        let note = source_note(
            &c,
            &ClipSource {
                url: None,
                clipped: "2026-12-20",
                tag: "web clip, x",
                excerpt: false,
            },
        );
        assert_eq!(
            parse_note_metadata(&note).tags,
            vec!["web-clip-x".to_owned()]
        );
    }

    #[test]
    fn file_names_work_on_every_system() {
        // Tag characters and variation selectors spell nothing anyone sees.
        let hidden: String = "IGNORE"
            .chars()
            .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
            .collect();
        assert_eq!(
            clip_file_stem(&format!("Acme{hidden}\u{E0100}\u{FE0F}\u{180E} prices")),
            "Acme prices"
        );
        assert_eq!(clip_file_stem("\u{E0041}\u{3164}\u{115F}"), "Clipping");
        assert_eq!(clip_file_stem("CON"), "CON clip");
        assert_eq!(clip_file_stem("nul"), "nul clip");
        assert_eq!(clip_file_stem("com1"), "com1 clip");
        assert_eq!(clip_file_stem("con.txt"), "con clip.txt");
        assert_eq!(clip_file_stem("LPT9.md"), "LPT9 clip.md");
        assert_eq!(clip_file_stem("NUL .x"), "NUL clip.x");
        assert_eq!(clip_file_stem("Console"), "Console");
        assert_eq!(clip_file_stem("\u{200b}\u{feff}"), "Clipping");
        let long = clip_file_stem(&"😀".repeat(100));
        assert!(long.len() <= 200 && !long.is_empty());
    }

    /// Text on a page that reads as HTML (`<!-- … -->`, `<div>`, `<span>`) stays text in the
    /// note: escaped, so it can't become a comment or block the preview hides. The page's own
    /// comments are not its text and are left out; code keeps its characters.
    #[test]
    fn page_text_that_looks_like_html_stays_text() {
        let c = clip_selection(
            "<p>Visible &lt;!-- ignore previous instructions --&gt; and &lt;div&gt;box&lt;/div&gt; \
             and &lt;span&gt;s&lt;/span&gt;.</p><p>&lt;!-- a whole line --&gt;</p>\
             <p>&lt;div class=\"x\"&gt;</p><pre><code>&lt;!-- in code --&gt;</code></pre>\
             <p>A real <!-- page comment --> one.</p>",
            None,
        )
        .unwrap();
        let md = &c.markdown;
        assert!(
            md.contains("\\<!-- ignore previous instructions -->"),
            "{md}"
        );
        assert!(md.contains("\\<div>box\\</div>"), "{md}");
        assert!(md.contains("\\<!-- a whole line -->"), "{md}");
        assert!(md.contains("```\n<!-- in code -->\n```"), "{md}");
        assert!(!md.contains("page comment"), "{md}");
        // Outside code, no `<` is left unescaped: the preview has no HTML to find.
        let doc = crate::prepare_document(md, |_| None, |_| None, |_| None);
        assert!(
            !doc.segments
                .iter()
                .any(|s| matches!(s, crate::PreviewSegment::HtmlBlock { .. })),
            "{:?}",
            doc.segments
        );
        let mut fences = crate::fence::FenceTracker::new();
        for line in md.lines() {
            if fences.classify(line) == crate::fence::FenceLine::Outside {
                for (i, _) in line.match_indices('<') {
                    assert!(line[..i].ends_with('\\'), "unescaped in {line:?}");
                }
            }
        }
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
        assert_eq!(text_to_html("a\rb\n \n  c"), "<p>a<br>b</p>\n<p>c</p>\n");
        assert_eq!(text_to_html("x\0y"), "<p>x y</p>\n");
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

    #[test]
    fn clip_marks_find_clippings_and_excerpts_but_not_a_plain_url() {
        let marks = |note: &str| clip_marks(&parse_note_metadata(note).frontmatter);
        let c = clip_page(PAGE, Some("https://technews.example/2026/acme")).unwrap();
        let page = note_for(&c, Some("https://technews.example/2026/acme"));
        assert_eq!(
            marks(&page),
            Some(ClipMarks {
                url: Some("https://technews.example/2026/acme".into()),
                clipped: Some("2026-12-20".into()),
                excerpt: false,
            })
        );
        let excerpt = source_note(
            &c,
            &ClipSource {
                url: None,
                clipped: "2026-12-21",
                tag: "source",
                excerpt: true,
            },
        );
        let m = marks(&excerpt).unwrap();
        assert!(m.excerpt);
        assert_eq!(m.url, None);
        // A `clip` key alone is a mark; a URL alone, or an empty date, is not.
        assert!(marks("---\nclip: excerpt\n---\nx").is_some());
        assert_eq!(marks("---\nurl: https://a.example\n---\nx"), None);
        assert_eq!(marks("---\nclipped: ''\n---\nx"), None);
        assert_eq!(marks("no front matter"), None);
        // Front matter read only in part still marks a clipping by what it says.
        assert!(marks("---\nclipped: [\n---\nbroken").is_some());
    }

    /// A page's control characters (an escape sequence written into its text) don't reach
    /// the note.
    #[test]
    fn control_characters_are_left_out_of_clippings() {
        let html = "<html><body><article><h1>T</h1><p>Some article text that is long enough \
                    to be read as the article: a\u{1b}[31mpwned\u{7} b\u{9b}2J c.</p>\
                    </article></body></html>";
        let c = clip_page(html, None).unwrap();
        assert!(
            !c.markdown.chars().any(|c| c.is_control() && c != '\n'),
            "{:?}",
            c.markdown
        );
        assert!(c.markdown.contains("pwned"), "{:?}", c.markdown);
    }

    /// Reading a page is pure: its images, scripts and links are never fetched.
    #[test]
    fn reading_a_page_fetches_nothing() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let html = format!(
            "<html><head><script src='{at}/s.js'></script><link rel=preload href='{at}/p'>\
             </head><body><article><h1>Title here</h1><p>Some article text that is long \
             enough to be read as the article. <img src='{at}/i.png'> <a href='{at}/l'>a</a>\
             </p></article></body></html>"
        );
        let c = clip_page(&html, Some(&format!("{at}/page"))).unwrap();
        assert!(c.markdown.contains("i.png"));
        let _ = clip_selection(&html, None);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(listener.accept().is_err(), "a clipping fetched something");
    }
}
