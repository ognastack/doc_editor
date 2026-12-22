//! Web clippings in the vault: downloading a page into a [`Clipping`] (blocking, for a
//! background thread), saving it as a source note without duplicates, and listing sources.

use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;
use doc_markdown::{
    CLIP_KIND_EXCERPT, CLIP_KIND_KEY, ClipError, ClipSource, Clipping, SOURCE_URL_KEY,
    clip_file_stem, clip_page, source_note,
};
use doc_storage::{Result, StorageError, normalize_slash_path};
pub use doc_web::FetchError;
use doc_web::{Limits, fetch_page_cancellable, normalize_url};

use crate::WorkspaceKernel;

/// A page downloaded and read, ready for [`WorkspaceKernel::save_clipping`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedClip {
    /// The page's final address, after redirects.
    pub url: String,
    pub clipping: Clipping,
}

/// Why a page could not be clipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipFailure {
    Download(FetchError),
    Read(ClipError),
}

impl std::fmt::Display for ClipFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClipFailure::Download(e) => e.fmt(f),
            ClipFailure::Read(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ClipFailure {}

/// Download the page at `url` and read its article. Blocks (network, then parsing): run it
/// off the UI thread. Needs no kernel, so a thread can run it with only the address.
pub fn download_clipping(url: &str) -> std::result::Result<DownloadedClip, ClipFailure> {
    download_clipping_cancellable(url, &std::sync::atomic::AtomicBool::new(false))
}

/// [`download_clipping`], stopping soon after `cancel` is set (the dialog was closed).
pub fn download_clipping_cancellable(
    url: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> std::result::Result<DownloadedClip, ClipFailure> {
    let page =
        fetch_page_cancellable(url, Limits::default(), cancel).map_err(ClipFailure::Download)?;
    let clipping = clip_page(&page.html, Some(&page.url)).map_err(ClipFailure::Read)?;
    Ok(DownloadedClip {
        url: page.url,
        clipping,
    })
}

/// The address `input` names, as it would be downloaded (`https://` added when missing), or
/// why it can't be.
pub fn clip_address(input: &str) -> std::result::Result<String, ClipFailure> {
    normalize_url(input).map_err(ClipFailure::Download)
}

/// Notes with the same title a sources folder holds at most (`T.md`, `T 2.md` …).
const MAX_SAME_NAME: usize = 9999;

/// A saved clipping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedClip {
    pub path: PathBuf,
    /// The page was already clipped (same address); nothing new was written.
    pub existed: bool,
}

/// A source note, for the Cite Source picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    pub path: PathBuf,
    /// Its `title:`, else its file name.
    pub title: String,
    /// Its `clipped:` date, when it has one.
    pub clipped: Option<String>,
    pub url: Option<String>,
}

/// An address compared loosely: scheme and host lowercase, no default port, no `/` ending
/// the path, no `#fragment` (except one that routes a single-page app: `#/…`, `#!…`).
fn same_page_key(url: &str) -> String {
    let url = url.trim();
    let (url, fragment) = match url.split_once('#') {
        Some((u, f)) if f.starts_with('/') || f.starts_with('!') => (u, format!("#{f}")),
        Some((u, _)) => (u, String::new()),
        None => (url, String::new()),
    };
    let (url, query) = match url.split_once('?') {
        Some((u, q)) => (u, format!("?{q}")),
        None => (url, String::new()),
    };
    let Some((scheme, rest)) = url.split_once("://") else {
        return format!("{}{query}{fragment}", url.trim_end_matches('/'));
    };
    let scheme = scheme.to_lowercase();
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut host = host.to_lowercase();
    let default_port = match scheme.as_str() {
        "https" => ":443",
        "http" => ":80",
        _ => "",
    };
    if !default_port.is_empty() && host.ends_with(default_port) {
        host.truncate(host.len() - default_port.len());
    }
    let path = path.trim_end_matches('/');
    format!("{scheme}://{host}{path}{query}{fragment}")
}

/// The sources tag as notes carry it, lowercase (see [`doc_markdown::source_tag`]).
fn sources_tag(kernel: &WorkspaceKernel) -> String {
    doc_markdown::source_tag(&kernel.config.notes.sources_tag).to_lowercase()
}

/// `tags` includes `tag` or a tag nested under it (`source/web`), as table queries match.
fn has_tag(tags: &std::collections::HashSet<String>, tag: &str) -> bool {
    !tag.is_empty()
        && tags
            .iter()
            .any(|t| t == tag || t.strip_prefix(tag).is_some_and(|r| r.starts_with('/')))
}

/// A `clipped:` value as text: a string, or a number or date YAML read as something else.
pub(crate) fn property_text(value: &serde_json::Value) -> Option<String> {
    let text = match value {
        serde_json::Value::String(s) => s.trim().to_owned(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

impl WorkspaceKernel {
    /// Whether the note at `path` with `tags` is a source note: tagged with the sources tag
    /// (or one nested under it), or in the sources folder.
    pub(crate) fn is_source(&self, path: &Path, tags: &std::collections::HashSet<String>) -> bool {
        let folder = normalize_slash_path(&self.config.notes.sources_folder)
            .trim_matches('/')
            .to_lowercase();
        let in_folder = !folder.is_empty()
            && normalize_slash_path(path)
                .to_lowercase()
                .starts_with(&format!("{folder}/"));
        in_folder || has_tag(tags, &sources_tag(self))
    }

    /// The source note already clipped from `url` (its `url:` property), if any. Only
    /// source notes count (another note may name a page in `url:`), and not excerpts
    /// (`clip: excerpt`), which hold only part of a page.
    pub fn find_source(&self, url: &str) -> Option<PathBuf> {
        let key = same_page_key(url);
        let mut found: Vec<PathBuf> = self
            .index
            .note_properties()
            .filter(|n| self.is_source(n.rel_path, n.tags))
            .filter(|n| {
                n.frontmatter.get(CLIP_KIND_KEY).and_then(|v| v.as_str()) != Some(CLIP_KIND_EXCERPT)
            })
            .filter(|n| {
                n.frontmatter
                    .get(SOURCE_URL_KEY)
                    .and_then(|v| v.as_str())
                    .is_some_and(|u| same_page_key(u) == key)
            })
            .map(|n| n.rel_path.to_path_buf())
            .collect();
        found.sort();
        found.into_iter().next()
    }

    /// Save `clip` as a source note in the sources folder, named after its title (with a
    /// number when the name is taken). A page clipped before (same `url`) is not saved
    /// twice: its note is returned instead.
    pub fn save_clipping(
        &mut self,
        clip: &Clipping,
        url: Option<&str>,
        now: NaiveDateTime,
    ) -> Result<SavedClip> {
        if let Some(existing) = url.and_then(|u| self.find_source(u)) {
            return Ok(SavedClip {
                path: existing,
                existed: true,
            });
        }
        self.write_clipping(clip, url, now, false)
    }

    /// Save part of a page (a pasted selection) as a new source note, marked
    /// `clip: excerpt`. Never deduplicated: each selection is its own note.
    pub fn save_excerpt(
        &mut self,
        clip: &Clipping,
        url: Option<&str>,
        now: NaiveDateTime,
    ) -> Result<SavedClip> {
        self.write_clipping(clip, url, now, true)
    }

    fn write_clipping(
        &mut self,
        clip: &Clipping,
        url: Option<&str>,
        now: NaiveDateTime,
        excerpt: bool,
    ) -> Result<SavedClip> {
        let clipped = now.format("%Y-%m-%d").to_string();
        let tag = doc_markdown::source_tag(&self.config.notes.sources_tag);
        let text = source_note(
            clip,
            &ClipSource {
                url,
                clipped: &clipped,
                tag: &tag,
                excerpt,
            },
        );
        let folder = self.sources_folder()?;
        let stem = clip_file_stem(&clip.title);
        // Pages often share a title ("Home", "Login"): numbered names go a long way.
        for n in 1..=MAX_SAME_NAME {
            let name = if n == 1 {
                format!("{stem}.md")
            } else {
                format!("{stem} {n}.md")
            };
            let path = folder.join(name);
            if self.index.find_note_ignoring_case(&path).is_some() {
                continue;
            }
            match self.create_note(&path, &text) {
                Ok(path) => {
                    return Ok(SavedClip {
                        path,
                        existed: false,
                    });
                }
                // On disk but not indexed yet (a sync, another app): the same page clipped
                // there is that clipping; anything else, try the next name.
                Err(StorageError::AlreadyExists(_)) => {
                    if !excerpt
                        && let Some(url) = url
                        && self.unindexed_clip_of(&path, url)
                    {
                        return Ok(SavedClip {
                            path,
                            existed: true,
                        });
                    }
                    continue;
                }
                Err(StorageError::Io(e)) => {
                    return Err(StorageError::Io(std::io::Error::new(
                        e.kind(),
                        format!(
                            "could not save in the sources folder “{}”: {e}",
                            folder.display()
                        ),
                    )));
                }
                Err(e) => return Err(e),
            }
        }
        Err(StorageError::Io(std::io::Error::other(format!(
            "{} already has {MAX_SAME_NAME} notes named “{stem}”",
            folder.display()
        ))))
    }

    /// Whether the note at `path`, on disk but not in the index, is a whole-page clipping of
    /// `url`.
    fn unindexed_clip_of(&self, path: &Path, url: &str) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        let Ok((text, _)) = store.read_note(path) else {
            return false;
        };
        let meta = doc_markdown::parse_note_metadata(&text);
        let excerpt =
            meta.frontmatter.get(CLIP_KIND_KEY).and_then(|v| v.as_str()) == Some(CLIP_KIND_EXCERPT);
        !excerpt
            && meta
                .frontmatter
                .get(SOURCE_URL_KEY)
                .and_then(|v| v.as_str())
                .is_some_and(|u| same_page_key(u) == same_page_key(url))
    }

    /// The sources folder setting as a folder inside the vault (`""` is the vault itself).
    fn sources_folder(&self) -> Result<PathBuf> {
        let setting = &self.config.notes.sources_folder;
        let slashed = setting.to_string_lossy().replace('\\', "/");
        let trimmed = slashed.trim().trim_end_matches('/');
        let trimmed = trimmed.strip_prefix("./").unwrap_or(trimmed);
        let inside = !slashed.trim().starts_with('/')
            && !trimmed.contains(':')
            && trimmed.split('/').all(|part| part != "..");
        if !inside {
            return Err(StorageError::InvalidName(format!(
                "the sources folder setting “{}” is not a folder inside the vault",
                setting.display()
            )));
        }
        Ok(PathBuf::from(if trimmed == "." { "" } else { trimmed }))
    }

    /// Source notes: those tagged with the sources tag or in the sources folder, newest
    /// clipped first, then by title.
    pub fn list_sources(&self) -> Vec<SourceEntry> {
        let text = |n: &crate::NoteProperties<'_>, key: &str| {
            n.frontmatter.get(key).and_then(property_text)
        };
        let mut sources: Vec<SourceEntry> = self
            .index
            .note_properties()
            .filter(|n| self.is_source(n.rel_path, n.tags))
            .map(|n| SourceEntry {
                path: n.rel_path.to_path_buf(),
                title: text(&n, "title").unwrap_or_else(|| n.title.to_owned()),
                clipped: text(&n, "clipped"),
                url: text(&n, SOURCE_URL_KEY),
            })
            .collect();
        // Dated (`YYYY-MM-DD…`) newest first, then the rest; ties by title.
        let date = |e: &SourceEntry| {
            e.clipped
                .as_deref()
                .and_then(|c| c.get(..10))
                .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        };
        // Keys worked out once per note, not per comparison.
        sources.sort_by_cached_key(|e| (std::cmp::Reverse(date(e)), e.title.to_lowercase()));
        sources
    }
}

/// A wikilink citing `source`: `[[Sources/Acme raises prices|Acme raises prices]]`. `None`
/// when its path has a character a wikilink can't hold (`[`, `]`, `|`, `#`, `^`).
pub fn cite_link(source: &SourceEntry) -> Option<String> {
    let target = normalize_slash_path(&source.path);
    let target = match target.len().checked_sub(3) {
        Some(cut) if target.is_char_boundary(cut) && target[cut..].eq_ignore_ascii_case(".md") => {
            &target[..cut]
        }
        _ => target.as_str(),
    };
    if target.is_empty() || target.contains(['[', ']', '|', '#', '^']) {
        return None;
    }
    let label: String = source
        .title
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | '|' | '\n' | '\r'))
        .collect();
    let label = label.trim();
    let label = if label.is_empty() {
        doc_storage::note_title(&source.path)
    } else {
        label.to_owned()
    };
    Some(format!("[[{target}|{label}]]"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::NaiveDate;
    use doc_storage::{MemoryStore, VaultStore};

    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(9, 0, 0)
            .unwrap()
    }

    fn kernel(notes: &[(&str, &str)]) -> (WorkspaceKernel, Arc<MemoryStore>) {
        let store = Arc::new(MemoryStore::with_notes("V", notes.iter().copied()).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store.clone(), None).unwrap();
        (kernel, store)
    }

    fn clipping(title: &str) -> Clipping {
        Clipping {
            title: title.into(),
            author: Some("Jane Doe".into()),
            site: Some("TechNews".into()),
            published: Some("2026-11-03".into()),
            excerpt: None,
            markdown: "Body text.\n".into(),
        }
    }

    #[test]
    fn a_clipping_is_saved_once_per_page() {
        let (mut k, store) = kernel(&[("Sources/Acme raises prices.md", "# taken")]);
        let clip = clipping("Acme raises prices");
        let saved = k
            .save_clipping(&clip, Some("https://TechNews.example/a/#top"), now())
            .unwrap();
        assert_eq!(
            saved,
            SavedClip {
                path: "Sources/Acme raises prices 2.md".into(),
                existed: false
            }
        );
        let text = store.read_note(&saved.path).unwrap().0;
        assert!(text.contains("url: 'https://TechNews.example/a/#top'"));
        assert!(text.contains("clipped: '2026-12-20'\ntags: ['source']\n"));

        // The same page again (another fragment, a trailing slash): the note it already has.
        let again = k
            .save_clipping(&clip, Some("https://technews.example/a"), now())
            .unwrap();
        assert_eq!(again.path, saved.path);
        assert!(again.existed);
        // A pasted selection without an address is always new.
        let pasted = k
            .save_clipping(&clipping("Acme raises prices"), None, now())
            .unwrap();
        assert_eq!(
            pasted.path,
            PathBuf::from("Sources/Acme raises prices 3.md")
        );

        // A selection from a page is its own note, and doesn't stand in for the whole page.
        let page = "https://technews.example/other";
        let excerpt = k
            .save_excerpt(&clipping("Other"), Some(page), now())
            .unwrap();
        assert!(!excerpt.existed);
        let text = store.read_note(&excerpt.path).unwrap().0;
        assert!(text.contains("clip: 'excerpt'\n"));
        let second = k
            .save_excerpt(&clipping("Other"), Some(page), now())
            .unwrap();
        assert_ne!(second.path, excerpt.path);
        assert_eq!(k.find_source(page), None);
        let whole = k
            .save_clipping(&clipping("Other"), Some(page), now())
            .unwrap();
        assert!(!whole.existed);
        assert_eq!(k.find_source(page), Some(whole.path));
    }

    #[test]
    fn sources_are_listed_newest_first_and_cited_by_path() {
        let (mut k, _) = kernel(&[
            (
                "Sources/Old.md",
                "---\ntitle: \"Old [news]\"\nclipped: \"2026-01-02\"\ntags: [source]\n---\n",
            ),
            (
                "Research/Paper.md",
                "---\nclipped: \"2026-05-01\"\n---\n#source",
            ),
            ("Ideas.md", "# not a source"),
        ]);
        k.save_clipping(&clipping("New"), Some("https://x.example"), now())
            .unwrap();
        let sources = k.list_sources();
        let titles: Vec<&str> = sources.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, vec!["New", "Paper", "Old [news]"]);
        assert_eq!(sources[0].url.as_deref(), Some("https://x.example"));
        assert_eq!(
            cite_link(&sources[2]).as_deref(),
            Some("[[Sources/Old|Old news]]")
        );
    }

    #[test]
    fn page_keys_match_the_same_page_only() {
        let same = |a: &str, b: &str| same_page_key(a) == same_page_key(b);
        assert!(same("https://A.example:443/x/", "https://a.example/x#top"));
        assert!(same("http://a.example:80/x", "http://a.example/x"));
        assert!(same("https://a.example/x/?q=1", "https://a.example/x?q=1"));
        assert!(!same("https://a.example?Q=1", "https://a.example?q=1"));
        assert!(!same(
            "https://app.example/#/one",
            "https://app.example/#/two"
        ));
        assert!(!same("https://app.example/#!a", "https://app.example/#!b"));
    }

    #[test]
    fn only_source_notes_count_as_clipped() {
        let (k, _) = kernel(&[
            (
                "Projects/Acme.md",
                "---\nurl: https://acme.example/pricing\n---\n",
            ),
            (
                "Web/N.md",
                "---\nurl: https://n.example\ntags: [source/web]\n---\n",
            ),
        ]);
        assert_eq!(k.find_source("https://acme.example/pricing"), None);
        assert_eq!(
            k.find_source("https://n.example/"),
            Some(PathBuf::from("Web/N.md"))
        );
        let listed: Vec<_> = k.list_sources().into_iter().map(|s| s.path).collect();
        assert_eq!(listed, [PathBuf::from("Web/N.md")]);
    }

    #[test]
    fn dates_sort_as_dates_and_odd_paths_are_not_linked() {
        let (k, _) = kernel(&[
            ("Sources/A.md", "---\nclipped: Dec 5 2026\n---\n"),
            ("Sources/B.md", "---\nclipped: 2026-12-01\n---\n"),
            ("Sources/C.md", "---\nclipped: 20261201\n---\n"),
        ]);
        let listed = k.list_sources();
        assert_eq!(listed[0].path, PathBuf::from("Sources/B.md"));
        assert!(
            listed
                .iter()
                .any(|s| s.clipped.as_deref() == Some("20261201"))
        );

        let entry = |p: &str, t: &str| SourceEntry {
            path: p.into(),
            title: t.into(),
            clipped: None,
            url: None,
        };
        assert_eq!(cite_link(&entry("Sources/a]b.md", "x")), None);
        assert_eq!(cite_link(&entry("Sources/C# tips.md", "x")), None);
        assert_eq!(cite_link(&entry("Sources/a^b.md", "x")), None);
        assert_eq!(
            cite_link(&entry("Sources/Up.MD", "[[]]")).as_deref(),
            Some("[[Sources/Up|Up]]")
        );
    }

    #[test]
    fn a_bad_sources_folder_is_named_in_the_error() {
        for bad in ["/", "..", "/abs/Src", "Src/../.."] {
            let (mut k, _) = kernel(&[]);
            k.config.notes.sources_folder = bad.into();
            let err = k.save_clipping(&clipping("T"), None, now()).unwrap_err();
            assert!(err.to_string().contains("sources folder"), "{bad}: {err}");
        }
        let (mut k, _) = kernel(&[]);
        k.config.notes.sources_folder = "Research\\Sources/".into();
        let saved = k.save_clipping(&clipping("T"), None, now()).unwrap();
        assert_eq!(saved.path, PathBuf::from("Research/Sources/T.md"));
    }

    #[test]
    fn many_pages_share_a_title_and_unindexed_copies_are_found() {
        let (mut k, store) = kernel(&[]);
        for i in 0..120 {
            let url = format!("https://e.example/{i}");
            let saved = k
                .save_clipping(&clipping("Same"), Some(&url), now())
                .unwrap();
            assert!(!saved.existed);
        }
        assert!(
            k.index
                .find_note_ignoring_case(Path::new("Sources/Same 120.md"))
                .is_some()
        );

        // Written behind the index's back (a sync): clipping that page finds it.
        store
            .write_note(
                Path::new("Sources/T.md"),
                "---\nurl: 'https://e.example/a'\ntags: [source]\n---\n",
            )
            .unwrap();
        let again = k
            .save_clipping(&clipping("T"), Some("https://e.example/a/"), now())
            .unwrap();
        assert_eq!(
            again,
            SavedClip {
                path: "Sources/T.md".into(),
                existed: true
            }
        );
    }
}
