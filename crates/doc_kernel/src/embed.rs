//! Embeds of notes in the preview: `![[Note]]`, `![[Note#Heading]]`, `![[Note#^id]]` on a
//! line of their own. The kernel finds the source note through the index, reads its text
//! (an open buffer's, unsaved edits included), cuts out the part and prepares it as a card,
//! with guards against cycles, depth and size. What a card read is kept as its document's
//! [`EmbedDep`]s, so the UI can tell when to prepare it again.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use doc_markdown::callout::footnote_defs;
use doc_markdown::embed::{PartError, Subpath, note_part};
use doc_markdown::fence::FenceTracker;
use doc_markdown::{
    EmbedDep, EmbedRequest, EmbedResolution, EmbedSegment, EmbedStatus, PreparedDocument,
    PreviewSegment, SOURCE_URL_KEY, prepare_embedded_part,
};
use doc_storage::{normalize_slash_path, note_title};

use crate::api::ApiError;
use crate::workspace::WorkspaceKernel;

/// How deep embeds inside embeds go: a note's embed is level 1.
pub const MAX_EMBED_DEPTH: usize = 3;
/// The most embeds one note (or one embedded part) draws as cards.
pub const MAX_EMBEDS_PER_NOTE: usize = 64;
/// The largest note an embed reads.
pub const MAX_EMBED_SOURCE_BYTES: u64 = 512 * 1024;
/// The most of a part a card shows; the rest is cut, with a note saying so.
pub const MAX_EMBED_PART_BYTES: usize = 64 * 1024;
/// A part longer than this shows its start, with "Show all" for the rest.
pub const EMBED_FOLD_LINES: usize = 30;
pub const EMBED_FOLD_BYTES: usize = 3000;
/// How much source text the kernel keeps between preparations.
const EMBED_CACHE_BYTES: usize = 8 * 1024 * 1024;

/// Source texts read for embeds, by note, with the content hash they were read at.
#[derive(Default)]
pub struct EmbedTextCache {
    texts: HashMap<PathBuf, ([u8; 32], Arc<str>)>,
    bytes: usize,
}

impl EmbedTextCache {
    pub fn clear(&mut self) {
        self.texts.clear();
        self.bytes = 0;
    }

    fn get(&self, rel: &Path, hash: [u8; 32]) -> Option<Arc<str>> {
        self.texts
            .get(rel)
            .filter(|(h, _)| *h == hash)
            .map(|(_, t)| t.clone())
    }

    fn put(&mut self, rel: &Path, hash: [u8; 32], text: Arc<str>) {
        if let Some((_, old)) = self.texts.remove(rel) {
            self.bytes -= old.len();
        }
        if self.bytes + text.len() > EMBED_CACHE_BYTES {
            self.clear();
        }
        self.bytes += text.len();
        self.texts.insert(rel.to_path_buf(), (hash, text));
    }
}

/// What is being drawn around an embed: each note and part, the host first.
pub type EmbedStack = [(PathBuf, Subpath)];

/// The words a link's subpath shows after the note's name: a heading path's.
fn subpath_label(subpath: &Subpath) -> Option<String> {
    match subpath {
        Subpath::Whole => None,
        Subpath::Heading(path) => Some(path.join(" › ")),
        // A block's ID is a name for links, not for people.
        Subpath::Block(_) => None,
    }
}

/// `text` cut to at most `max` bytes at a line break, any open code fence closed, with a
/// line saying the rest is in the note.
fn cut_part(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let end = text[..end].rfind('\n').map_or(end, |i| i + 1);
    let mut out = text[..end].to_owned();
    let mut fences = FenceTracker::new();
    for line in out.lines() {
        fences.classify(line);
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if let Some((ch, len)) = fences.open_fence() {
        out.extend(std::iter::repeat_n(ch, len));
        out.push('\n');
    }
    out.push_str("\n*Cut here: open the note for the rest.*\n");
    out
}

/// Where a long part folds: the start of the first blank line, outside code, past
/// [`EMBED_FOLD_LINES`] lines or [`EMBED_FOLD_BYTES`] bytes. `None` for a short part or one
/// with no such place.
fn fold_point(text: &str) -> Option<usize> {
    let mut fences = FenceTracker::new();
    let mut at = 0;
    for (n, raw) in text.split_inclusive('\n').enumerate() {
        let line = raw.trim_end_matches(['\r', '\n']);
        let outside = fences.classify(line) == doc_markdown::fence::FenceLine::Outside;
        let past = n >= EMBED_FOLD_LINES || at >= EMBED_FOLD_BYTES;
        if past && outside && !fences.is_open() && line.trim().is_empty() {
            return (!text[at..].trim().is_empty()).then_some(at);
        }
        at += raw.len();
    }
    None
}

/// The footnote definitions of `source` (outside `part`) that `text` refers to, as lines
/// to append to it, so the card lists them.
fn footnotes_for(source: &str, part: &Range<usize>, text: &str) -> String {
    let mut out = String::new();
    for def in footnote_defs(source) {
        let inside = def.range.start >= part.start && def.range.end <= part.end;
        if !inside && text.contains(&format!("[^{}]", def.label)) {
            if out.is_empty() {
                out.push('\n');
            }
            out.push_str(&source[def.range.clone()]);
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

/// The page a web clip came from: its `url:`, when its front matter marks it a clipping.
fn clipped_from(source: &str) -> Option<String> {
    let meta = doc_markdown::parse_note_metadata(source);
    let fm = &meta.frontmatter;
    if !fm.contains_key("clip") && !fm.contains_key("clipped") {
        return None;
    }
    fm.get(SOURCE_URL_KEY)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|u| doc_markdown::is_safe_external_url(u))
        .map(str::to_owned)
}

impl WorkspaceKernel {
    /// The card for one embed in note `host` (whose text is `host_raw`), drawn inside the
    /// notes and parts of `stack`.
    pub fn resolve_embed(
        &self,
        host: &Path,
        host_raw: &str,
        req: &EmbedRequest,
        stack: &EmbedStack,
    ) -> EmbedResolution {
        let label = subpath_label(&req.subpath);
        let heading_url = || match req.subpath.suffix() {
            s if s.is_empty() => String::new(),
            s => format!("#{}", urlencoding::encode(&s[1..])),
        };
        let mut card = EmbedSegment {
            key: String::new(),
            title: String::new(),
            url: String::new(),
            status: EmbedStatus::Ok,
            body: Vec::new(),
            rest: Vec::new(),
            hidden_lines: 0,
            footnotes: Vec::new(),
            clipped_from: None,
        };
        let titled = |name: &str| -> String {
            match (
                req.alias.as_deref().filter(|a| !a.trim().is_empty()),
                &label,
            ) {
                (Some(alias), _) => alias.trim().to_owned(),
                (None, Some(l)) => format!("{name} › {l}"),
                (None, None) => name.to_owned(),
            }
        };
        let mut deps = Vec::new();

        // The source note: this one, else through the index as links resolve.
        let rel = if req.target.trim().is_empty() {
            host.to_path_buf()
        } else {
            match self.index.resolve_wikilink(&req.target) {
                Some(rel) => rel,
                None => {
                    let target = req.target.trim();
                    card.title = titled(target.rsplit('/').next().unwrap_or(target));
                    card.url = format!(
                        "vault://missing/{}{}",
                        urlencoding::encode(target),
                        heading_url()
                    );
                    card.status = EmbedStatus::MissingNote;
                    deps.push(EmbedDep {
                        target: req.target.clone(),
                        resolved: None,
                        hash: None,
                    });
                    return EmbedResolution {
                        segment: card,
                        deps,
                    };
                }
            }
        };
        card.title = titled(&note_title(&rel));
        card.url = format!(
            "vault://note/{}{}",
            urlencoding::encode(&normalize_slash_path(&rel)),
            heading_url()
        );
        if !req.target.trim().is_empty() {
            deps.push(EmbedDep {
                target: req.target.clone(),
                resolved: Some(rel.clone()),
                hash: self.index.note_hash(&rel),
            });
        }
        let done = |card: EmbedSegment, status: EmbedStatus, deps: Vec<EmbedDep>| EmbedResolution {
            segment: EmbedSegment { status, ..card },
            deps,
        };

        if req.ordinal >= MAX_EMBEDS_PER_NOTE {
            return done(card, EmbedStatus::LimitReached, deps);
        }
        let open = self.buffers.position_by_path(&rel);
        if open.is_none() && rel != host && self.visible_file(&rel).is_none() {
            return done(card, EmbedStatus::Hidden, deps);
        }
        // The same part again around it, or the whole of a note drawn around it, would never
        // end. Another part of a note drawn whole is fine (`![[#Heading]]` in its own note).
        if stack
            .iter()
            .any(|(r, s)| *r == rel && (*s == req.subpath || req.subpath == Subpath::Whole))
        {
            return done(card, EmbedStatus::Cycle, deps);
        }
        if stack.len() > MAX_EMBED_DEPTH {
            return done(card, EmbedStatus::TooDeep, deps);
        }

        let source: Arc<str> = if rel == host {
            Arc::from(host_raw)
        } else if let Some(i) = open {
            Arc::from(self.buffers.buffers[i].content.as_str())
        } else {
            match self.embed_source_text(&rel) {
                Ok(t) => t,
                Err(status) => return done(card, status, deps),
            }
        };
        let source: &str = &source;
        card.clipped_from = clipped_from(source);

        let part = match note_part(source, &req.subpath) {
            Ok(p) => p,
            Err(PartError::MissingHeading(h)) => {
                return done(card, EmbedStatus::MissingHeading(h), deps);
            }
            Err(PartError::MissingBlock(id)) => {
                return done(card, EmbedStatus::MissingBlock(id), deps);
            }
        };
        let text = cut_part(&source[part.clone()], MAX_EMBED_PART_BYTES);
        let mut inner_stack = stack.to_vec();
        inner_stack.push((rel.clone(), req.subpath.clone()));

        let (head, rest) = match fold_point(&text) {
            Some(at) => (&text[..at], &text[at..]),
            None => (text.as_str(), ""),
        };
        let prep = |piece: &str| -> PreparedDocument {
            let with_notes = format!("{piece}{}", footnotes_for(source, &part, piece));
            prepare_embedded_part(
                &with_notes,
                |target| match target.trim() {
                    "" => Some(rel.clone()),
                    t => self.index.resolve_wikilink(t),
                },
                |raw| self.resolve_note_asset(&rel, raw),
                |block| self.builtin_block(block),
                |inner| Some(self.resolve_embed(&rel, source, inner, &inner_stack)),
            )
        };
        let head_doc = prep(head);
        card.body = head_doc.segments;
        card.footnotes = head_doc.footnotes;
        deps.extend(head_doc.embed_deps);
        if !rest.trim().is_empty() {
            let rest_doc = prep(rest);
            card.rest = rest_doc.segments;
            card.hidden_lines = rest.trim_end().lines().count();
            for f in rest_doc.footnotes {
                if !card.footnotes.iter().any(|h| h.label == f.label) {
                    card.footnotes.push(f);
                }
            }
            deps.extend(rest_doc.embed_deps);
        }
        if text.trim().is_empty() {
            card.body = vec![PreviewSegment::MarkdownChunk {
                markdown: "*(empty)*".to_owned(),
                task_map: Vec::new(),
            }];
        }
        EmbedResolution {
            segment: card,
            deps,
        }
    }

    /// The text of note `rel` (not open in a buffer) for an embed: kept from the last time
    /// while its content hash stays, else read from the vault.
    fn embed_source_text(&self, rel: &Path) -> Result<Arc<str>, EmbedStatus> {
        let hash = self.index.note_hash(rel);
        if let Some(h) = hash
            && let Ok(cache) = self.embed_texts.lock()
            && let Some(t) = cache.get(rel, h)
        {
            return Ok(t);
        }
        let store = self.store.as_ref().ok_or(EmbedStatus::MissingNote)?;
        let info = store.file_info(rel).ok_or(EmbedStatus::Hidden)?;
        if info.size > MAX_EMBED_SOURCE_BYTES {
            return Err(EmbedStatus::TooLarge);
        }
        let (text, read_hash) = store.read_note(rel).map_err(|_| EmbedStatus::Hidden)?;
        let text: Arc<str> = Arc::from(text);
        if let Ok(mut cache) = self.embed_texts.lock() {
            cache.put(rel, hash.unwrap_or(read_hash), text.clone());
        }
        Ok(text)
    }

    /// The note and part a caller means: `Note`, `Note#Heading`, `Note#A#B`, `Note#^id`, or
    /// any of them as a link (`[[Note#^id|alias]]`). A name with `#` in it is tried whole
    /// first (a note may be called `C# tips`).
    pub fn resolve_note_part_ref(&self, note: &str) -> Result<(PathBuf, Subpath), ApiError> {
        let q = note.trim();
        let linked = q.strip_prefix("[[").and_then(|s| s.strip_suffix("]]"));
        let q = match linked {
            Some(inner) => inner.split('|').next().unwrap_or("").trim(),
            None => q,
        };
        if linked.is_none() || !q.contains('#') {
            match self.resolve_note_ref(q) {
                Err(ApiError::NotFound(_)) if q.contains('#') => {}
                found => return found.map(|rel| (rel, Subpath::Whole)),
            }
        }
        let (name, part) = q.split_once('#').unwrap_or((q, ""));
        let subpath = doc_markdown::embed::parse_subpath(Some(part));
        if name.trim().is_empty() {
            return Err(ApiError::NotFound(note.trim().to_owned()));
        }
        Ok((self.resolve_note_ref(name)?, subpath))
    }

    /// The part of note `rel` that `subpath` names, for the editor API: its text, its bytes
    /// in the note, and its first and last lines (from 1).
    pub fn read_note_part(
        &self,
        rel: &Path,
        subpath: &Subpath,
    ) -> Result<(String, Range<usize>, usize, usize), ApiError> {
        let source = self.api_read(rel)?;
        let range = note_part(&source, subpath).map_err(|e| ApiError::PartNotFound {
            path: rel.to_path_buf(),
            part: subpath.suffix(),
            headings: doc_markdown::sections::heading_spans(&source)
                .into_iter()
                .map(|h| h.text)
                .filter(|t| !t.is_empty())
                .collect(),
            missing: e.to_string(),
        })?;
        let start_line = source[..range.start].matches('\n').count() + 1;
        let part = &source[range.clone()];
        let end_line = start_line + part.trim_end_matches(['\n', '\r']).matches('\n').count();
        Ok((part.to_owned(), range, start_line, end_line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_markdown::embed::parse_subpath;
    use tempfile::TempDir;

    fn vault(files: &[(&str, &str)]) -> (TempDir, WorkspaceKernel) {
        let dir = TempDir::new().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let mut k = WorkspaceKernel::default();
        let store = doc_storage::LocalFsStore::open(dir.path()).unwrap();
        k.open_store(Arc::new(store), None).unwrap();
        (dir, k)
    }

    fn cards(doc: &PreparedDocument) -> Vec<&EmbedSegment> {
        doc.segments
            .iter()
            .filter_map(|s| match s {
                PreviewSegment::Embed(e) => Some(&**e),
                _ => None,
            })
            .collect()
    }

    fn words(segs: &[PreviewSegment]) -> String {
        segs.iter()
            .map(|s| match s {
                PreviewSegment::MarkdownChunk { markdown, .. } => markdown.clone(),
                PreviewSegment::Embed(e) => format!("[card {} {:?}]", e.title, e.status),
                PreviewSegment::Callout { body, .. } => words(body),
                PreviewSegment::CustomBlock { .. } => String::new(),
            })
            .collect()
    }

    #[test]
    fn embeds_show_a_note_a_section_or_a_block() {
        let (_d, k) = vault(&[
            (
                "Pricing.md",
                "---\ntags: [x]\n---\n# Pricing\n## Q3\nRose 20%. ^q3\n\n## Q4\nFlat.\n",
            ),
            (
                "Host.md",
                "![[Pricing]]\n![[Pricing#Q3]]\n![[Pricing#^q3|The rise]]\n![[Pricing#Q9]]\n![[Pricing#^nope]]\n![[Nowhere]]\n",
            ),
        ]);
        let raw = std::fs::read_to_string(_d.path().join("Host.md")).unwrap();
        let doc = k.prepare_markdown(Path::new("Host.md"), &raw);
        let c = cards(&doc);
        assert_eq!(c.len(), 6);
        assert_eq!(c[0].title, "Pricing");
        assert!(words(&c[0].body).contains("# Pricing"));
        assert!(!words(&c[0].body).contains("tags"), "no front matter");
        assert_eq!(c[1].title, "Pricing › Q3");
        assert_eq!(c[1].url, "vault://note/Pricing.md#Q3");
        assert_eq!(words(&c[1].body), "## Q3\nRose 20%.\n\n");
        assert_eq!(c[2].title, "The rise");
        assert_eq!(c[2].url, "vault://note/Pricing.md#%5Eq3");
        assert_eq!(words(&c[2].body), "Rose 20%.");
        assert_eq!(c[3].status, EmbedStatus::MissingHeading("Q9".into()));
        assert_eq!(c[4].status, EmbedStatus::MissingBlock("nope".into()));
        assert_eq!(c[5].status, EmbedStatus::MissingNote);
        assert_eq!(c[5].url, "vault://missing/Nowhere");
        // Every card but the self ones records what it read.
        assert_eq!(doc.embed_deps.len(), 6);
        assert_eq!(doc.embed_deps[5].resolved, None);
    }

    #[test]
    fn cycles_and_depth_are_refused() {
        let (d, k) = vault(&[
            ("A.md", "# A\n![[B]]\n"),
            ("B.md", "# B\n![[A]]\n"),
            ("Self.md", "# Self\n## Part\nhere\n![[Self]]\n![[#Part]]\n"),
            ("L1.md", "one\n![[L2]]\n"),
            ("L2.md", "two\n![[L3]]\n"),
            ("L3.md", "three\n![[L4]]\n"),
            ("L4.md", "four\n"),
        ]);
        let read = |n: &str| std::fs::read_to_string(d.path().join(n)).unwrap();
        let doc = k.prepare_markdown(Path::new("A.md"), &read("A.md"));
        let b = cards(&doc)[0];
        assert_eq!(b.status, EmbedStatus::Ok);
        assert!(
            words(&b.body).contains("[card A Cycle]"),
            "{}",
            words(&b.body)
        );

        let doc = k.prepare_markdown(Path::new("Self.md"), &read("Self.md"));
        let c = cards(&doc);
        assert_eq!(c[0].status, EmbedStatus::Cycle);
        assert_eq!(c[1].status, EmbedStatus::Ok, "another part of itself works");
        assert!(words(&c[1].body).contains("here"));

        let doc = k.prepare_markdown(Path::new("L1.md"), &read("L1.md"));
        let l2 = cards(&doc)[0];
        let PreviewSegment::Embed(l3) = &l2.body[1] else {
            panic!("{:?}", l2.body)
        };
        let PreviewSegment::Embed(l4) = &l3.body[1] else {
            panic!("{:?}", l3.body)
        };
        assert_eq!(l4.status, EmbedStatus::Ok, "three levels");
        assert!(words(&l4.body).contains("four"));
    }

    #[test]
    fn too_deep_past_three_levels() {
        let (d, k) = vault(&[
            ("L1.md", "![[L2]]\n"),
            ("L2.md", "![[L3]]\n"),
            ("L3.md", "![[L4]]\n"),
            ("L4.md", "![[L5]]\n"),
            ("L5.md", "five\n"),
        ]);
        let raw = std::fs::read_to_string(d.path().join("L1.md")).unwrap();
        let doc = k.prepare_markdown(Path::new("L1.md"), &raw);
        let mut card = cards(&doc)[0].clone();
        for _ in 0..2 {
            let PreviewSegment::Embed(inner) = &card.body[0] else {
                panic!()
            };
            card = (**inner).clone();
        }
        let PreviewSegment::Embed(l5) = &card.body[0] else {
            panic!()
        };
        assert_eq!(l5.status, EmbedStatus::TooDeep);
    }

    #[test]
    fn open_buffers_hidden_files_and_large_notes() {
        let big = "word ".repeat(120_000);
        let (d, mut k) = vault(&[
            ("Src.md", "saved text ^b1\n"),
            (".hidden/Secret.md", "secret\n"),
            ("Big.md", &big),
            ("Host.md", "![[Src#^b1]]\n![[Big]]\n![[.hidden/Secret]]\n"),
        ]);
        let idx = k.open_note(Path::new("Src.md")).unwrap();
        k.buffers.buffers[idx].content = "unsaved text ^b1\n".into();
        let raw = std::fs::read_to_string(d.path().join("Host.md")).unwrap();
        let doc = k.prepare_markdown(Path::new("Host.md"), &raw);
        let c = cards(&doc);
        assert_eq!(words(&c[0].body), "unsaved text");
        assert_eq!(c[1].status, EmbedStatus::TooLarge);
        // Not indexed, so not a note at all; or hidden if it were.
        assert!(matches!(
            c[2].status,
            EmbedStatus::MissingNote | EmbedStatus::Hidden
        ));
    }

    #[test]
    fn long_parts_fold_and_clips_say_where_from() {
        let long: String = (1..=50).map(|i| format!("Line {i}\n\n")).collect();
        let (d, k) = vault(&[
            ("Long.md", &long),
            (
                "Clip.md",
                "---\nurl: https://example.com/post\nclipped: 2026-12-01\n---\nQuoted.[^1]\n\n[^1]: From the post.\n",
            ),
            ("Host.md", "![[Long]]\n![[Clip]]\n"),
        ]);
        let raw = std::fs::read_to_string(d.path().join("Host.md")).unwrap();
        let doc = k.prepare_markdown(Path::new("Host.md"), &raw);
        let c = cards(&doc);
        assert!(words(&c[0].body).contains("Line 15"));
        assert!(!words(&c[0].body).contains("Line 40"));
        assert!(words(&c[0].rest).contains("Line 40"));
        assert!(c[0].hidden_lines > 0);
        assert_eq!(
            c[1].clipped_from.as_deref(),
            Some("https://example.com/post")
        );
        assert_eq!(c[1].footnotes.len(), 1);
        assert!(words(&c[1].body).contains("Quoted.¹"));
    }

    #[test]
    fn footnotes_outside_a_section_come_with_it() {
        let src = "## A\nClaim[^n].\n## B\nOther\n\n[^n]: Source.\n";
        let part = note_part(src, &parse_subpath(Some("A"))).unwrap();
        assert_eq!(
            footnotes_for(src, &part, &src[part.clone()]),
            "\n[^n]: Source.\n"
        );
    }

    #[test]
    fn long_parts_are_cut_with_fences_closed() {
        let text = format!("```\n{}", "x\n".repeat(100));
        let cut = cut_part(&text, 50);
        assert!(cut.len() < 120);
        assert!(cut.contains("\n```\n"), "{cut}");
        assert!(cut.ends_with("open the note for the rest.*\n"));
    }

    #[test]
    fn api_refs_name_a_note_and_a_part() {
        let (_d, k) = vault(&[("N.md", "# N\n"), ("C# tips.md", "x\n")]);
        let p = |r: &str| k.resolve_note_part_ref(r).unwrap();
        assert_eq!(p("N"), (PathBuf::from("N.md"), Subpath::Whole));
        assert_eq!(
            p("N#^ab"),
            (PathBuf::from("N.md"), Subpath::Block("ab".into()))
        );
        assert_eq!(
            p("[[N#A#B|alias]]"),
            (
                PathBuf::from("N.md"),
                Subpath::Heading(vec!["A".into(), "B".into()])
            )
        );
        assert_eq!(p("C# tips"), (PathBuf::from("C# tips.md"), Subpath::Whole));
        assert!(matches!(
            k.resolve_note_part_ref("Nope#x"),
            Err(ApiError::NotFound(_))
        ));
    }

    #[test]
    fn api_parts_have_their_lines() {
        let (_d, k) = vault(&[("N.md", "# N\n## Q3\nRose. ^r\nmore\n## Q4\nx\n")]);
        let (text, _, start, end) = k
            .read_note_part(Path::new("N.md"), &parse_subpath(Some("Q3")))
            .unwrap();
        assert_eq!(
            (text.as_str(), start, end),
            ("## Q3\nRose. ^r\nmore\n", 2, 4)
        );
        let (text, _, start, end) = k
            .read_note_part(Path::new("N.md"), &parse_subpath(Some("^r")))
            .unwrap();
        assert_eq!((text.as_str(), start, end), ("Rose. ^r\nmore", 3, 4));
        let err = k
            .read_note_part(Path::new("N.md"), &parse_subpath(Some("Q9")))
            .unwrap_err();
        assert!(
            matches!(err, ApiError::PartNotFound { ref headings, .. } if headings == &["N", "Q3", "Q4"])
        );
    }
}
