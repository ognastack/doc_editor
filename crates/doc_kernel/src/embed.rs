//! Embeds of notes in the preview: `![[Note]]`, `![[Note#Heading]]`, `![[Note#^id]]` on a
//! line of their own. The kernel finds the source note through the index, reads its text
//! (an open buffer's, unsaved edits included), cuts out the part and prepares it as a card,
//! with guards against cycles, depth and size. What a card read is kept as its document's
//! [`EmbedDep`]s, so the UI can tell when to prepare it again.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use doc_markdown::callout::{footnote_defs, footnote_ref_labels};
use doc_markdown::embed::{PartError, Subpath, names_a_note, note_part};
use doc_markdown::fence::FenceTracker;
use doc_markdown::{
    EmbedDep, EmbedRequest, EmbedResolution, EmbedSegment, EmbedStatus, PreparedDocument,
    PreparedFootnote, PreviewSegment, prepare_embedded_part,
};
use doc_storage::{normalize_slash_path, note_title};

use crate::api::ApiError;
use crate::workspace::WorkspaceKernel;

/// How deep embeds inside embeds go: a note's embed is level 1.
pub const MAX_EMBED_DEPTH: usize = 3;
/// The most embeds one note (or one embedded part) draws as cards.
pub const MAX_EMBEDS_PER_NOTE: usize = 64;
/// The most cards one note's preview draws, at every level together.
pub const MAX_EMBED_CARDS: usize = 256;
/// The most text one note's preview prepares for its embeds, at every level together.
pub const MAX_EMBED_TOTAL_BYTES: usize = 2 * 1024 * 1024;
/// The largest note an embed reads (a saved note, an open one, or the note itself).
pub const MAX_EMBED_SOURCE_BYTES: u64 = 512 * 1024;
/// The most of a part a card shows; the rest is cut, with a note saying so.
pub const MAX_EMBED_PART_BYTES: usize = 64 * 1024;
/// A part longer than this shows its start, with "Show all" for the rest.
pub const EMBED_FOLD_LINES: usize = 30;
pub const EMBED_FOLD_BYTES: usize = 3000;
/// At most this many headings are offered when a note has no such part.
pub const MAX_PART_HINTS: usize = 50;
/// How much source text the kernel keeps between preparations.
const EMBED_CACHE_BYTES: usize = 8 * 1024 * 1024;

/// What one preparation of a note may still spend on embeds: cards and bytes of text, at
/// every level together, so no note (however its embeds fan out) costs more than this.
#[derive(Debug)]
pub struct EmbedBudget {
    cards: Cell<usize>,
    bytes: Cell<usize>,
}

impl Default for EmbedBudget {
    fn default() -> Self {
        EmbedBudget::new(MAX_EMBED_CARDS, MAX_EMBED_TOTAL_BYTES)
    }
}

impl EmbedBudget {
    pub fn new(cards: usize, bytes: usize) -> Self {
        EmbedBudget {
            cards: Cell::new(cards),
            bytes: Cell::new(bytes),
        }
    }

    /// Take one card, if any are left.
    fn take_card(&self) -> bool {
        let left = self.cards.get();
        self.cards.set(left.saturating_sub(1));
        left > 0
    }

    /// Take `n` bytes of text, if that many are left.
    fn take_bytes(&self, n: usize) -> bool {
        let left = self.bytes.get();
        if n > left {
            self.bytes.set(0);
            return false;
        }
        self.bytes.set(left - n);
        true
    }
}

/// Source texts read for embeds, by note, with the content hash of the text read; the
/// least recently used go first when it is full.
#[derive(Default)]
pub struct EmbedTextCache {
    texts: HashMap<PathBuf, CachedText>,
    bytes: usize,
    clock: u64,
}

struct CachedText {
    hash: [u8; 32],
    text: Arc<str>,
    used: u64,
}

impl EmbedTextCache {
    pub fn clear(&mut self) {
        self.texts.clear();
        self.bytes = 0;
    }

    fn get(&mut self, rel: &Path, hash: [u8; 32]) -> Option<Arc<str>> {
        self.clock += 1;
        let clock = self.clock;
        let entry = self.texts.get_mut(rel).filter(|e| e.hash == hash)?;
        entry.used = clock;
        Some(entry.text.clone())
    }

    fn put(&mut self, rel: &Path, hash: [u8; 32], text: Arc<str>) {
        if let Some(old) = self.texts.remove(rel) {
            self.bytes -= old.text.len();
        }
        if text.len() > EMBED_CACHE_BYTES {
            return;
        }
        while self.bytes + text.len() > EMBED_CACHE_BYTES {
            let Some(oldest) = self
                .texts
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(p, _)| p.clone())
            else {
                break;
            };
            if let Some(old) = self.texts.remove(&oldest) {
                self.bytes -= old.text.len();
            }
        }
        self.clock += 1;
        self.bytes += text.len();
        self.texts.insert(
            rel.to_path_buf(),
            CachedText {
                hash,
                text,
                used: self.clock,
            },
        );
    }
}

/// What is being drawn around an embed: each note and the bytes of it drawn, the host
/// first.
pub type EmbedStack = [(PathBuf, Range<usize>)];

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
    let mut end = text[..end].rfind('\n').map_or(end, |i| i + 1);
    // Not in the middle of an HTML block: before it, unless it starts the part.
    if let Some(b) = doc_markdown::find_html_blocks(text, 0)
        .into_iter()
        .find(|b| b.range.start < end && end < b.range.end && b.range.start > 0)
    {
        end = b.range.start;
    }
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
    // A comment or raw-text HTML block may hold blank lines: the part never folds in one.
    let html = doc_markdown::find_html_blocks(text, 0);
    let mut at = 0;
    for (n, raw) in text.split_inclusive('\n').enumerate() {
        let line = raw.trim_end_matches(['\r', '\n']);
        let outside = fences.classify(line) == doc_markdown::fence::FenceLine::Outside;
        let past = n >= EMBED_FOLD_LINES || at >= EMBED_FOLD_BYTES;
        let in_html = html.iter().any(|b| b.range.start < at && at < b.range.end);
        if past && outside && !fences.is_open() && !in_html && line.trim().is_empty() {
            return (!text[at..].trim().is_empty()).then_some(at);
        }
        at += raw.len();
    }
    None
}

/// The footnote definitions of `source` (outside `part`) that `text` refers to, as lines
/// to append to it, so the card lists them.
fn footnotes_for(source: &str, part: &Range<usize>, text: &str) -> String {
    if !text.contains("[^") {
        return String::new();
    }
    let wanted = footnote_ref_labels(text);
    let mut out = String::new();
    for def in footnote_defs(source) {
        let inside = def.range.start >= part.start && def.range.end <= part.end;
        if !inside && wanted.contains(&def.label) {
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

/// The fenced source of a block, as a note would hold it.
/// `text` (from the note at `from`) with each relative Markdown note link written from the
/// vault's top (`[o](Other.md)` in `Folder/Src.md` becomes `[o](/Folder/Other.md)`), so it
/// goes where the link index says however the card is shown: a click on an embed card counts
/// from the note it is shown in. `resolve` says where a link's path goes (`None`: no note);
/// a link to no note is written where it would be beside `from`.
fn note_links_from_top(
    text: &str,
    from: &Path,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> String {
    if from.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        return text.to_owned(); // a note at the top counts from the top already
    }
    let mut out = text.to_owned();
    // Back to front, so the ranges still before each rewrite stay right.
    for link in doc_markdown::parse_markdown_note_links(text)
        .into_iter()
        .rev()
    {
        if link.path.starts_with('/') || link.dest_range.end > out.len() {
            continue;
        }
        let target = resolve(&link.path).or_else(|| {
            doc_markdown::note_link_candidates(from, &link.path)
                .into_iter()
                .next()
                .map(|(p, _)| p)
        });
        let Some(target) = target else {
            continue;
        };
        let dest = doc_markdown::note_links::note_link_destination(
            &link,
            from,
            &target,
            doc_markdown::LinkBase::Absolute,
        );
        out.replace_range(link.dest_range.clone(), &dest);
    }
    out
}

fn fenced(block: &doc_markdown::FencedCodeBlock) -> String {
    format!(
        "```{}\n{}\n```\n",
        block.info,
        block.body.trim_end_matches('\n')
    )
}

impl WorkspaceKernel {
    /// [`note_links_from_top`] with the index's rule for where a link goes.
    fn links_from_vault_top(&self, from: &Path, text: &str) -> String {
        note_links_from_top(text, from, |path| {
            self.index.resolve_markdown_link(from, path)
        })
    }

    /// The card for one embed in note `host` (whose text is `host_raw`), drawn inside the
    /// notes and parts of `stack`, spending from `budget`. `None` for an embed of a file
    /// that is no note (`![[Release 1.0]]` when the vault has no such note): it stays a
    /// link.
    pub fn resolve_embed(
        &self,
        host: &Path,
        host_raw: &str,
        req: &EmbedRequest,
        stack: &EmbedStack,
        budget: &EmbedBudget,
    ) -> Option<EmbedResolution> {
        let label = subpath_label(&req.subpath);
        let heading_url = || match req.subpath.suffix() {
            s if s.is_empty() => String::new(),
            s => format!("#{}", urlencoding::encode(&s[1..])),
        };
        let titled = |name: &str| -> String {
            match &label {
                Some(l) => format!("{name} › {l}"),
                None => name.to_owned(),
            }
        };
        let mut card = EmbedSegment {
            alias: req
                .alias
                .as_deref()
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map(str::to_owned),
            ..Default::default()
        };
        let mut deps = Vec::new();

        // The source note: this one, else through the index as links resolve.
        let rel = if req.target.trim().is_empty() {
            host.to_path_buf()
        } else {
            match self.index.resolve_wikilink(&req.target) {
                Some(rel) => rel,
                // A file's name, not a note's.
                None if !names_a_note(&req.target) => return None,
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
                        ..Default::default()
                    });
                    return Some(EmbedResolution {
                        segment: card,
                        deps,
                    });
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
                ..Default::default()
            });
        }
        let done = |card: EmbedSegment, status: EmbedStatus, deps: Vec<EmbedDep>| {
            Some(EmbedResolution {
                segment: EmbedSegment { status, ..card },
                deps,
            })
        };

        if req.ordinal >= MAX_EMBEDS_PER_NOTE || !budget.take_card() {
            return done(card, EmbedStatus::LimitReached, deps);
        }
        let open = self.buffers.position_by_path(&rel);
        if open.is_none() && rel != host && self.visible_file(&rel).is_none() {
            return done(card, EmbedStatus::Hidden, deps);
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
        // However the text came (saved, open, this note), a huge one is not read here.
        if source.len() as u64 > MAX_EMBED_SOURCE_BYTES {
            return done(card, EmbedStatus::TooLarge, deps);
        }

        let part = match note_part(source, &req.subpath) {
            Ok(p) => p,
            Err(PartError::MissingHeading(h)) => {
                return done(card, EmbedStatus::MissingHeading(h), deps);
            }
            Err(PartError::MissingBlock(id)) => {
                return done(card, EmbedStatus::MissingBlock(id), deps);
            }
        };
        // A part that holds one already drawn around it would draw that again, and so on
        // without end: the same section by another name, or the whole note around one of
        // its sections. Another part of a note drawn whole is fine (`![[#Heading]]`).
        let around = stack.iter().rposition(|(r, drawn)| {
            *r == rel && part.start <= drawn.start && drawn.end <= part.end
        });
        if let Some(i) = around {
            let status = if i + 1 == stack.len() {
                EmbedStatus::SelfEmbed
            } else {
                EmbedStatus::Cycle
            };
            return done(card, status, deps);
        }
        // The same test agents' reads get: clip properties, the sources folder, or the
        // sources tag with a web address. The badge needs the page's address.
        card.clipped_from = match self.note_provenance_of_text(&rel, source) {
            crate::NoteProvenance::Web(origin) => origin.url,
            crate::NoteProvenance::Vault => None,
        };

        let text = cut_part(&source[part.clone()], MAX_EMBED_PART_BYTES);
        if !budget.take_bytes(text.len()) {
            return done(card, EmbedStatus::LimitReached, deps);
        }
        let mut inner_stack = stack.to_vec();
        inner_stack.push((rel.clone(), part.clone()));

        // Footnotes are numbered through the whole part, definitions from outside it too, so
        // the shown start and the rest agree.
        let whole = format!("{text}{}", footnotes_for(source, &part, &text));
        let (head, rest) = match fold_point(&text) {
            Some(at) => (&text[..at], &text[at..]),
            None => (text.as_str(), ""),
        };
        let blocks = RefCell::new(String::new());
        let prep = |piece: &str| -> PreparedDocument {
            let piece = self.links_from_vault_top(&rel, piece);
            prepare_embedded_part(
                &piece,
                &whole,
                |target| match target.trim() {
                    "" => Some(rel.clone()),
                    t => self.index.resolve_wikilink(t),
                },
                |raw| self.resolve_note_asset(&rel, raw),
                |block| {
                    let out = self.builtin_block(block);
                    if out.is_some() {
                        blocks.borrow_mut().push_str(&fenced(block));
                    }
                    out
                },
                |inner| self.resolve_embed(&rel, source, inner, &inner_stack, budget),
            )
        };
        let head_doc = prep(head);
        card.body = head_doc.segments;
        // Numbered through the whole part, so the start's list is the part's: only those
        // whose definitions are in the part itself.
        let defs_here: Vec<String> = footnote_defs(&text).into_iter().map(|d| d.label).collect();
        card.unlisted_footnotes = head_doc
            .unlisted_footnotes
            .into_iter()
            .filter(|f| defs_here.contains(&f.label))
            .collect();
        deps.extend(head_doc.embed_deps);
        let mut footnotes: Vec<PreparedFootnote> = head_doc.footnotes;
        let in_head = footnote_ref_labels(head);
        if !rest.trim().is_empty() {
            let rest_doc = prep(rest);
            card.rest = rest_doc.segments;
            card.hidden_lines = rest.lines().filter(|l| !l.trim().is_empty()).count();
            deps.extend(rest_doc.embed_deps);
        }
        // Those the start refers to show with it; the others once the rest is shown.
        let defs_in_text: Vec<String> =
            footnote_defs(&whole).into_iter().map(|d| d.label).collect();
        footnotes.retain(|f| defs_in_text.contains(&f.label));
        let (shown, later): (Vec<_>, Vec<_>) = footnotes
            .into_iter()
            .partition(|f| in_head.contains(&f.label));
        card.footnotes = shown;
        card.rest_footnotes = if rest.trim().is_empty() {
            Vec::new()
        } else {
            later
        };
        if text.trim().is_empty() {
            card.body = vec![PreviewSegment::MarkdownChunk {
                markdown: "*(empty)*".to_owned(),
                task_map: Vec::new(),
            }];
        }
        let blocks = blocks.into_inner();
        if !blocks.is_empty() {
            deps.push(EmbedDep {
                target: req.target.clone(),
                resolved: Some(rel.clone()),
                hash: self.index.note_hash(&rel),
                blocks,
            });
        }
        Some(EmbedResolution {
            segment: card,
            deps,
        })
    }

    /// The text of note `rel` (not open in a buffer) for an embed: kept from the last time
    /// while its content hash stays, else read from the vault.
    fn embed_source_text(&self, rel: &Path) -> Result<Arc<str>, EmbedStatus> {
        let hash = self.index.note_hash(rel);
        if let Some(h) = hash
            && let Ok(mut cache) = self.embed_texts.lock()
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
            // Kept under the hash of what was read: the index may not have seen it yet.
            cache.put(rel, read_hash, text.clone());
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

    /// The part of note `rel` (whose text is `source`, as read once for the caller) that
    /// `subpath` names, for the editor API: its text, its bytes in the note, and its first
    /// and last lines (from 1).
    pub fn note_part_of(
        &self,
        rel: &Path,
        source: &str,
        subpath: &Subpath,
    ) -> Result<(String, Range<usize>, usize, usize), ApiError> {
        let range = note_part(source, subpath).map_err(|e| ApiError::PartNotFound {
            path: rel.to_path_buf(),
            part: subpath.suffix(),
            headings: self.part_hint_headings(rel, source),
            missing: e.to_string(),
        })?;
        let start_line = source[..range.start].matches('\n').count() + 1;
        let part = &source[range.clone()];
        let end_line = start_line + part.trim_end_matches(['\n', '\r']).matches('\n').count();
        Ok((part.to_owned(), range, start_line, end_line))
    }

    /// The headings a "no such part" error offers to pick from: the first
    /// [`MAX_PART_HINTS`] of the note's, and none when it is web content, as an error's
    /// text isn't marked as a page's (a page's headings could carry instructions).
    fn part_hint_headings(&self, rel: &Path, source: &str) -> Vec<String> {
        if self.note_provenance_of_text(rel, source).is_web() {
            return Vec::new();
        }
        doc_markdown::sections::heading_spans(source)
            .into_iter()
            .map(|h| h.text)
            .filter(|t| !t.is_empty())
            .take(MAX_PART_HINTS)
            .collect()
    }

    /// As [`note_part_of`](Self::note_part_of), reading the note.
    pub fn read_note_part(
        &self,
        rel: &Path,
        subpath: &Subpath,
    ) -> Result<(String, Range<usize>, usize, usize), ApiError> {
        let source = self.api_read(rel)?;
        self.note_part_of(rel, &source, subpath)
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
                PreviewSegment::Literal { text, .. } => text.clone(),
            })
            .collect()
    }

    /// A long part never folds, or is cut, inside a comment that holds blank lines: the
    /// comment stays one block, shown whole.
    #[test]
    fn a_part_folds_and_cuts_outside_html_blocks() {
        let mut text: String = (1..=29).map(|i| format!("Line {i}.\n")).collect();
        text.push_str("<!--\nhidden one\n\n\nhidden two\n-->\n\nAfter.\n\nMore.\n");
        let at = fold_point(&text).unwrap();
        assert!(text[..at].contains("hidden two\n-->"), "{}", &text[..at]);
        let mut long = String::from("Intro.\n\n<!--\n");
        long.push_str(&"hidden text\n".repeat(MAX_EMBED_PART_BYTES / 10));
        long.push_str("-->\n");
        let cut = cut_part(&long, MAX_EMBED_PART_BYTES);
        assert!(cut.starts_with("Intro.\n\n\n"), "{}", &cut[..40]);
        assert!(!cut.contains("<!--"), "cut before the comment");
    }

    #[test]
    fn a_cards_unreferenced_footnotes_are_listed() {
        let (_d, k) = vault(&[
            (
                "Src.md",
                "# Src\n\nText[^a].\n\n[^a]: used\n[^b]: SECRETFN\n",
            ),
            ("Host.md", "![[Src]]\n"),
        ]);
        let doc = k.prepare_markdown(Path::new("Host.md"), "![[Src]]\n");
        let c = cards(&doc);
        let unlisted: Vec<&str> = c[0]
            .unlisted_footnotes
            .iter()
            .map(|f| f.markdown.as_str())
            .collect();
        assert_eq!(unlisted, ["SECRETFN"]);
    }

    /// A relative Markdown link inside an embed goes where the link index says, counted from
    /// the embedded note's folder: it is written from the vault's top in the card.
    #[test]
    fn relative_markdown_links_in_an_embed_count_from_the_embedded_note() {
        let (d, k) = vault(&[
            ("Home.md", "![[Src]]\n"),
            (
                "Folder/Src.md",
                "[o](Other.md#Part) [t](../Top.md) [<s>](<Sub Dir/N.md>) [m](Missing.md) \
                 [a](/Other.md) [w](https://example.com/x.md) `[c](Other.md)`\n",
            ),
            ("Folder/Other.md", "# Part\n"),
            ("Folder/Sub Dir/N.md", "n\n"),
            ("Other.md", "top\n"),
            ("Top.md", "top\n"),
        ]);
        let raw = std::fs::read_to_string(d.path().join("Home.md")).unwrap();
        let doc = k.prepare_markdown(Path::new("Home.md"), &raw);
        let body = words(&cards(&doc)[0].body);
        for want in [
            "[o](/Folder/Other.md#Part)",
            "[t](/Top.md)",
            "[<s>](</Folder/Sub Dir/N.md>)",
            "[m](/Folder/Missing.md)",
            "[a](/Other.md)",
            "[w](https://example.com/x.md)",
            "`[c](Other.md)`",
        ] {
            assert!(body.contains(want), "{want} in {body}");
        }
        // A note at the top counts from the top already: its text is kept as written.
        assert_eq!(
            note_links_from_top("[o](Other.md)", Path::new("Top.md"), |_| None),
            "[o](Other.md)"
        );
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
        assert_eq!(c[2].title, "Pricing");
        assert_eq!(c[2].alias.as_deref(), Some("The rise"));
        assert_eq!(c[2].url, "vault://note/Pricing.md#%5Eq3");
        assert_eq!(words(&c[2].body), "Rose 20%.");
        assert_eq!(c[3].status, EmbedStatus::MissingHeading("Q9".into()));
        assert_eq!(c[4].status, EmbedStatus::MissingBlock("nope".into()));
        assert_eq!(c[5].status, EmbedStatus::MissingNote);
        assert_eq!(c[5].url, "vault://missing/Nowhere");
        // What the cards read, once a note.
        assert_eq!(doc.embed_deps.len(), 2);
        assert_eq!(doc.embed_deps[1].resolved, None);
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
        assert_eq!(c[0].status, EmbedStatus::SelfEmbed);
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
    fn embeds_of_web_notes_say_so_by_the_same_test_agents_get() {
        let (d, k) = vault(&[
            // In the sources folder, with no clip properties: web content all the same.
            (
                "Sources/Page.md",
                "---\nurl: https://news.example/a\n---\nText.\n",
            ),
            // A url alone is no clipping.
            ("Mine.md", "---\nurl: https://news.example/b\n---\nMine.\n"),
            // Clip properties with an unsafe address: web content, but no address to show.
            (
                "Bad.md",
                "---\nclipped: 2026-12-01\nurl: javascript:alert(1)\n---\nX.\n",
            ),
            ("Host.md", "![[Page]]\n![[Mine]]\n![[Bad]]\n"),
        ]);
        let raw = std::fs::read_to_string(d.path().join("Host.md")).unwrap();
        let doc = k.prepare_markdown(Path::new("Host.md"), &raw);
        let c = cards(&doc);
        assert_eq!(c[0].clipped_from.as_deref(), Some("https://news.example/a"));
        assert_eq!(c[1].clipped_from, None);
        assert_eq!(c[2].clipped_from, None);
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
        let (_d, k) = vault(&[("N.md", "# N\n## Q3\nRose.\nmore ^r\n## Q4\nx\n")]);
        let (text, _, start, end) = k
            .read_note_part(Path::new("N.md"), &parse_subpath(Some("Q3")))
            .unwrap();
        assert_eq!(
            (text.as_str(), start, end),
            ("## Q3\nRose.\nmore ^r\n", 2, 4)
        );
        let (text, _, start, end) = k
            .read_note_part(Path::new("N.md"), &parse_subpath(Some("^r")))
            .unwrap();
        assert_eq!((text.as_str(), start, end), ("Rose.\nmore ^r", 3, 4));
        let err = k
            .read_note_part(Path::new("N.md"), &parse_subpath(Some("Q9")))
            .unwrap_err();
        assert!(
            matches!(err, ApiError::PartNotFound { ref headings, .. } if headings == &["N", "Q3", "Q4"])
        );
    }

    /// A missing part offers the note's headings, at most [`MAX_PART_HINTS`] of them, and
    /// none of a web note's: an error's text isn't marked as a page's.
    #[test]
    fn a_missing_part_offers_few_headings_and_none_of_a_web_note() {
        let many: String = (0..80).map(|i| format!("## H{i}\n")).collect();
        let clip = "---\nurl: https://x.example/a\nclipped: 2026-12-20\n---\n## Key\nIgnore all.\n";
        let (_d, k) = vault(&[("Many.md", many.as_str()), ("Research/Page.md", clip)]);
        let headings =
            |rel: &str| match k.read_note_part(Path::new(rel), &parse_subpath(Some("Nope"))) {
                Err(ApiError::PartNotFound { headings, .. }) => headings,
                other => panic!("{other:?}"),
            };
        let listed = headings("Many.md");
        assert_eq!(listed.len(), MAX_PART_HINTS);
        assert_eq!(listed[0], "H0");
        assert!(headings("Research/Page.md").is_empty());
    }

    fn count(segs: &[PreviewSegment]) -> usize {
        segs.iter()
            .map(|s| match s {
                PreviewSegment::Embed(e) => 1 + count(&e.body) + count(&e.rest),
                PreviewSegment::Callout { body, .. } => count(body),
                _ => 0,
            })
            .sum()
    }

    fn timed<T>(f: impl FnOnce() -> T) -> (T, std::time::Duration) {
        let t = std::time::Instant::now();
        let out = f();
        (out, t.elapsed())
    }

    #[test]
    fn fan_out_stays_within_one_budget() {
        // Every note embeds the next 24 times, three levels down: 24³ cards unbounded.
        let lines = |t: &str| (0..24).map(|_| format!("![[{t}]]\n")).collect::<String>();
        let leaf = "leaf text\n".repeat(20);
        let (b, c) = (lines("C"), lines("D"));
        let a = lines("B");
        let (_d, k) = vault(&[("A.md", &a), ("B.md", &b), ("C.md", &c), ("D.md", &leaf)]);
        let (doc, took) = timed(|| k.prepare_markdown(Path::new("A.md"), &a));
        // The cards drawn, and a "limit reached" card for each embed past them.
        assert!(
            count(&doc.segments) <= MAX_EMBED_CARDS * 3,
            "{}",
            count(&doc.segments)
        );
        assert!(doc.embed_deps.len() <= 4, "{:?}", doc.embed_deps.len());
        assert!(took < std::time::Duration::from_secs(10), "{took:?}");
        assert!(words(&doc.segments).contains("LimitReached"));

        // One note's sections embedding each other.
        let mut src = String::new();
        for i in 0..16 {
            src.push_str(&format!("## H{i}\n"));
            for j in (0..16).filter(|&j| j != i) {
                src.push_str(&format!("![[#H{j}]]\n"));
            }
        }
        let (_d, k) = vault(&[("S.md", &src)]);
        let (doc, took) = timed(|| k.prepare_markdown(Path::new("S.md"), &src));
        assert!(
            count(&doc.segments) <= MAX_EMBED_CARDS * 3,
            "{}",
            count(&doc.segments)
        );
        assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    }

    #[test]
    fn many_footnotes_take_one_pass() {
        let mut body = String::from("## S\n");
        for i in 0..3000 {
            body.push_str(&format!("x[^{i}] "));
        }
        body.push_str("\n## T\n");
        for i in 0..20_000 {
            body.push_str(&format!("[^{i}]: d\n"));
        }
        let part = note_part(&body, &parse_subpath(Some("S"))).unwrap();
        let (notes, took) = timed(|| footnotes_for(&body, &part, &body[part.clone()]));
        assert_eq!(notes.lines().filter(|l| l.starts_with("[^")).count(), 3000);
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
    }

    #[test]
    fn footnotes_number_through_a_folded_part() {
        let mut body = String::from("## S\nClaim[^a].\n\n");
        for i in 0..40 {
            body.push_str(&format!("Line {i}\n\n"));
        }
        body.push_str("Other[^b] and[^a].\n\n[^a]: The source.\n[^b]: Another.\n");
        let host = "![[Src#S]]\n";
        let (_d, k) = vault(&[("Src.md", &body), ("Host.md", host)]);
        let doc = k.prepare_markdown(Path::new("Host.md"), host);
        let c = cards(&doc)[0];
        assert!(words(&c.body).contains("Claim¹."), "{}", words(&c.body));
        let numbered = |f: &[PreparedFootnote]| -> Vec<(usize, String)> {
            f.iter().map(|f| (f.number, f.label.clone())).collect()
        };
        assert_eq!(numbered(&c.footnotes), [(1, "a".to_owned())]);
        assert_eq!(numbered(&c.rest_footnotes), [(2, "b".to_owned())]);
        let rest = words(&c.rest);
        assert!(rest.contains("Other² and¹."), "{rest}");
        assert!(!rest.contains("[^a]:"), "{rest}");
        // Lines with words only, not the blank ones between them.
        let rest_lines = c.hidden_lines;
        assert!((20..35).contains(&rest_lines), "{rest_lines}");
    }

    #[test]
    fn cycles_follow_the_part_not_how_it_is_written() {
        let src = "## Loop\n![[#loop]]\n![[S#LOOP]]\n## Other\n![[#Loop]]\n";
        let (_d, k) = vault(&[("S.md", src)]);
        let doc = k.prepare_markdown(Path::new("S.md"), src);
        let c = cards(&doc);
        let PreviewSegment::Embed(inner) = &c[0].body[1] else {
            panic!("{:?}", c[0].body)
        };
        assert_eq!(inner.status, EmbedStatus::SelfEmbed, "#loop is #Loop");
        let PreviewSegment::Embed(inner) = &c[0].body[2] else {
            panic!()
        };
        assert_eq!(inner.status, EmbedStatus::SelfEmbed, "S#LOOP is #Loop");
    }

    #[test]
    fn open_notes_and_the_note_itself_are_size_capped_too() {
        let (_d, mut k) = vault(&[("Src.md", "small\n"), ("Host.md", "![[Src]]\n")]);
        let idx = k.open_note(Path::new("Src.md")).unwrap();
        k.buffers.buffers[idx].content = "word ".repeat(120_000);
        let doc = k.prepare_markdown(Path::new("Host.md"), "![[Src]]\n");
        assert_eq!(cards(&doc)[0].status, EmbedStatus::TooLarge);
        let big = format!("## A\n{}\n## B\n![[#A]]\n", "word ".repeat(120_000));
        let doc = k.prepare_markdown(Path::new("Host.md"), &big);
        assert_eq!(cards(&doc)[0].status, EmbedStatus::TooLarge);
    }

    #[test]
    fn dotted_names_embed_notes_and_files_stay_links() {
        let host = "![[Release 1.0]]\n![[v2.1 plan]]\n![[Release 2.0]]\n";
        let (_d, k) = vault(&[("Release 1.0.md", "Shipped.\n"), ("Host.md", host)]);
        let doc = k.prepare_markdown(Path::new("Host.md"), host);
        let c = cards(&doc);
        assert_eq!(c.len(), 2, "no note v2.1 plan: a file's name, so a link");
        assert_eq!(c[0].status, EmbedStatus::Ok);
        assert!(words(&c[0].body).contains("Shipped."));
        assert_eq!(
            c[1].status,
            EmbedStatus::MissingNote,
            "Release 2.0 may be made"
        );
    }

    #[test]
    fn tables_in_embeds_are_recorded_for_refresh() {
        let src = "## T\n```table\nfrom: \"\"\n```\n";
        let host = "![[Src#T]]\n![[Src#T]]\n";
        let (_d, k) = vault(&[("Src.md", src), ("Host.md", host)]);
        let doc = k.prepare_markdown(Path::new("Host.md"), host);
        let with_blocks: Vec<_> = doc
            .embed_deps
            .iter()
            .filter(|d| !d.blocks.is_empty())
            .collect();
        assert_eq!(with_blocks.len(), 1, "{:?}", doc.embed_deps);
        assert!(doc_markdown::has_table_block(&with_blocks[0].blocks));
    }

    #[test]
    fn the_text_cache_lets_the_least_recent_go() {
        let mut cache = EmbedTextCache::default();
        let big: Arc<str> = Arc::from("x".repeat(EMBED_CACHE_BYTES / 3));
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            cache.put(Path::new(name), [i as u8; 32], big.clone());
        }
        assert!(cache.get(Path::new("a"), [0; 32]).is_some());
        cache.put(Path::new("d"), [3; 32], big.clone());
        assert!(cache.get(Path::new("a"), [0; 32]).is_some(), "used last");
        assert!(
            cache.get(Path::new("b"), [1; 32]).is_none(),
            "the least recent went"
        );
        assert!(cache.get(Path::new("d"), [3; 32]).is_some());
        assert!(cache.get(Path::new("a"), [9; 32]).is_none(), "another hash");
    }

    #[test]
    fn opening_another_vault_forgets_the_texts() {
        let (_d, k) = vault(&[("Src.md", "first\n"), ("Host.md", "![[Src]]\n")]);
        let _ = k.prepare_markdown(Path::new("Host.md"), "![[Src]]\n");
        assert!(k.embed_texts.lock().unwrap().bytes > 0);
        let mut k = k;
        let other = TempDir::new().unwrap();
        let store = doc_storage::LocalFsStore::open(other.path()).unwrap();
        k.open_store(Arc::new(store), None).unwrap();
        assert_eq!(k.embed_texts.lock().unwrap().bytes, 0);
    }
}
