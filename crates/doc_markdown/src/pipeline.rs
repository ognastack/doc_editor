use crate::blocks::hide_block_markers;
use crate::bridge::{
    CheckboxSpan, HeadingAnchor, ParsedWikilink, parse_checkboxes, parse_headings, parse_wikilinks,
    rewrite_chunk_for_preview, toggle_checkbox_in_source,
};
use crate::callout::{
    CalloutKind, Footnote, find_callouts, footnote_defs, number_footnotes, plain_text,
    render_footnote_refs_as,
};
use crate::embed::{BlockEmbed, Subpath, find_block_embeds, parse_subpath};
use crate::fence::{FenceLine, FenceTracker};
use crate::html_block::{BlockLine, BlockLines, HtmlBlockKind, find_html_blocks};
use crate::metadata::front_matter_not_shown;
use crate::metadata::{NoteMetadata, parse_note_metadata};
use crate::refdef::{bracket_labels, definition_texts, find_link_definitions};
use crate::visible::{label_empty_links, widen_tables};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::PathBuf;

/// A parsed fenced code block (` ```lang ... ``` ` or ` ~~~lang ... ~~~ `).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencedCodeBlock {
    pub lang: String,
    pub info: String,
    pub body: String,
    pub line_start: usize,
    pub line_end: usize,
    pub byte_range: Range<usize>,
}

/// Output produced by an extension / plugin fenced code-block handler.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BlockReplacement {
    /// Splice rendered Markdown directly back into the preview document.
    Markdown(String),
    /// Render as a dedicated custom block segment (e.g. declarative `UiNode` or SVG payload).
    Custom {
        plugin_id: String,
        payload: serde_json::Value,
    },
}

/// Ordered segments representing a prepared preview document.
///
/// Notes without custom UI blocks produce a single [`PreviewSegment::MarkdownChunk`].
#[derive(Debug, Clone, PartialEq)]
pub enum PreviewSegment {
    MarkdownChunk {
        markdown: String,
        /// For each task checkbox in `markdown` (in document order), the index of the matching
        /// checkbox in the raw note source, or `None` when the task is not backed by the raw
        /// source (plugin-generated Markdown, or a markdown transform that moved tasks around).
        /// `None` tasks are rendered but must not be toggled.
        task_map: Vec<Option<usize>>,
    },
    CustomBlock {
        block_id: String,
        plugin_id: String,
        lang: String,
        raw_body: String,
        payload: serde_json::Value,
    },
    /// A `> [!kind] Title` quote, drawn as a coloured box. Its body is segments of its own
    /// (it can hold further callouts), with task maps into the raw source as chunks have.
    Callout {
        kind: CalloutKind,
        title: String,
        /// `Some(false)` when written folded (`[!kind]-`), `Some(true)` for `[!kind]+`.
        fold: Option<bool>,
        body: Vec<PreviewSegment>,
    },
    /// `![[Note]]`, `![[Note#Heading]]` or `![[Note#^id]]` on a line of its own: the part of
    /// the other note, drawn as a card.
    Embed(Box<EmbedSegment>),
    /// Text of the note that Markdown would draw nothing of, drawn as written: raw HTML on
    /// lines of its own (a `<!-- comment -->`, a `<div>`), link definitions, or front matter
    /// that properties don't show in full. What a note holds is never hidden from its
    /// reader. `text` is the source, its line breaks as `\n`.
    Literal { kind: LiteralKind, text: String },
}

/// What a [`PreviewSegment::Literal`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiteralKind {
    /// An HTML comment (`<!-- … -->`).
    Comment,
    /// Other raw HTML.
    Html,
    /// Link reference definitions (`[label]: destination "title"`, `[//]: # (…)`).
    LinkDefinition,
    /// The note's front matter, as written.
    FrontMatter,
}

impl From<HtmlBlockKind> for LiteralKind {
    fn from(kind: HtmlBlockKind) -> Self {
        match kind {
            HtmlBlockKind::Comment => LiteralKind::Comment,
            HtmlBlockKind::Html => LiteralKind::Html,
        }
    }
}

/// What an embed asks for: the link's target (empty for this note), its part and alias,
/// and how many embeds came before it in the note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedRequest {
    pub target: String,
    pub subpath: Subpath,
    pub alias: Option<String>,
    pub ordinal: usize,
}

/// A note a prepared document shows part of: the target as written, the note it resolved
/// to, and that note's content hash then. The document is stale once either changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmbedDep {
    pub target: String,
    pub resolved: Option<PathBuf>,
    pub hash: Option<[u8; 32]>,
    /// The built-in blocks (```` ```table ````, ```` ```chart ````) the part ran, as their
    /// fenced source, so what keeps those current in a note keeps them current here too.
    pub blocks: String,
}

/// Whether an embed shows its part, and why not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EmbedStatus {
    #[default]
    Ok,
    /// No note of that name.
    MissingNote,
    /// The note has no heading with this text.
    MissingHeading(String),
    /// The note has no block with this ID.
    MissingBlock(String),
    /// The part is what the embed is in (`![[Doc]]` in Doc).
    SelfEmbed,
    /// The part is already being drawn further out (A in B in A).
    Cycle,
    /// Embeds inside embeds go only so deep.
    TooDeep,
    /// The note is too large to read for an embed.
    TooLarge,
    /// Not a note the vault shows (a hidden folder, a link out of the vault).
    Hidden,
    /// The note has more embeds than are drawn.
    LimitReached,
}

/// An embed as the preview draws it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmbedSegment {
    /// Stable among the note's embeds (the link and how many same links came before it),
    /// for remembering an embed shown in full.
    pub key: String,
    /// The source note's name (with the heading it shows: `Pricing › Q3`).
    pub title: String,
    /// The link's alias (`![[Pricing#Q3|The rise]]`), shown as the card's name.
    pub alias: Option<String>,
    /// What the title links to: `vault://note/…#…`, or `vault://missing/…` for a note to
    /// create.
    pub url: String,
    pub status: EmbedStatus,
    /// The part, as segments; its tasks are never toggled from here (their maps are empty).
    pub body: Vec<PreviewSegment>,
    /// The rest of a long part, shown on "Show all".
    pub rest: Vec<PreviewSegment>,
    /// How many lines with text `rest` has.
    pub hidden_lines: usize,
    /// The footnotes the shown part refers to, listed in the card.
    pub footnotes: Vec<PreparedFootnote>,
    /// The footnotes only `rest` refers to, listed once it is shown. Both lists number
    /// footnotes through the whole part.
    pub rest_footnotes: Vec<PreparedFootnote>,
    /// The part's footnote definitions nothing refers to (or a label's second one), listed
    /// in the card too.
    pub unlisted_footnotes: Vec<PreparedFootnote>,
    /// The page a web clip came from, when the source note is one.
    pub clipped_from: Option<String>,
}

/// What the embed resolver gives for one embed: the card and the notes it read.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbedResolution {
    pub segment: EmbedSegment,
    pub deps: Vec<EmbedDep>,
}

impl PreviewSegment {
    /// Run `f` on every task map in this segment, a callout's body included.
    pub fn for_each_task_map(&mut self, f: &mut impl FnMut(&mut Vec<Option<usize>>)) {
        match self {
            PreviewSegment::MarkdownChunk { task_map, .. } => f(task_map),
            PreviewSegment::Callout { body, .. } => {
                body.iter_mut().for_each(|seg| seg.for_each_task_map(f))
            }
            PreviewSegment::Embed(e) => e
                .body
                .iter_mut()
                .chain(e.rest.iter_mut())
                .for_each(|seg| seg.for_each_task_map(f)),
            PreviewSegment::CustomBlock { .. } | PreviewSegment::Literal { .. } => {}
        }
    }
}

/// A footnote as the preview lists it under the note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedFootnote {
    pub number: usize,
    pub label: String,
    /// Its text, prepared as a chunk is (wikilinks and pictures resolved).
    pub markdown: String,
}

/// Deepest callout drawn inside callouts; deeper ones show as quotes.
const MAX_CALLOUT_DEPTH: usize = 4;

/// `markdown` (with `task_map`) as chunks and the callouts between them.
fn split_callouts(
    markdown: String,
    task_map: Vec<Option<usize>>,
    depth: usize,
) -> Vec<PreviewSegment> {
    let callouts = if depth < MAX_CALLOUT_DEPTH {
        find_callouts(&markdown)
    } else {
        Vec::new()
    };
    if callouts.is_empty() {
        return vec![PreviewSegment::MarkdownChunk { markdown, task_map }];
    }
    let mut tasks = task_map.into_iter();
    let mut take = |text: &str| -> Vec<Option<usize>> {
        let n = parse_checkboxes(text).len();
        (0..n).map(|_| tasks.next().flatten()).collect()
    };
    let mut out = Vec::new();
    let mut at = 0usize;
    for c in callouts {
        let before = &markdown[at..c.range.start];
        let before_tasks = take(before);
        if !before.trim().is_empty() {
            out.push(PreviewSegment::MarkdownChunk {
                markdown: before.to_owned(),
                task_map: before_tasks,
            });
        }
        let mut body_tasks = take(&markdown[c.range.clone()]);
        if parse_checkboxes(&c.body).len() != body_tasks.len() {
            body_tasks = vec![None; parse_checkboxes(&c.body).len()];
        }
        out.push(PreviewSegment::Callout {
            kind: c.kind,
            // Rewritten already (links, footnote numbers): shown as words.
            title: plain_text(&c.title),
            fold: c.fold,
            body: split_callouts(c.body, body_tasks, depth + 1),
        });
        at = c.range.end;
    }
    let tail = &markdown[at..];
    let tail_tasks = take(tail);
    if !tail.trim().is_empty() {
        out.push(PreviewSegment::MarkdownChunk {
            markdown: tail.to_owned(),
            task_map: tail_tasks,
        });
    }
    out
}

/// Every chunk in `seg` (a callout's too) made whole for Markdown: table rows wider than
/// their header widened, and the note's link definitions its references use added at its
/// end (a definition draws nothing, and a reference resolves only within its chunk).
fn complete_chunks(
    seg: &mut PreviewSegment,
    link_defs: &std::collections::HashMap<String, String>,
) {
    match seg {
        PreviewSegment::MarkdownChunk { markdown, .. } => {
            if markdown.contains('|') {
                *markdown = widen_tables(markdown);
            }
            if link_defs.is_empty() || !markdown.contains('[') {
                return;
            }
            let mut fences = FenceTracker::new();
            for line in markdown.lines() {
                fences.classify(line);
            }
            if fences.is_open() {
                return;
            }
            let mut wanted: Vec<&String> = bracket_labels(markdown)
                .iter()
                .filter_map(|l| link_defs.get(l))
                .collect();
            if wanted.is_empty() {
                return;
            }
            wanted.sort();
            markdown.push_str("\n\n");
            for def in wanted {
                markdown.push_str(def);
                markdown.push('\n');
            }
        }
        PreviewSegment::Callout { body, .. } => {
            body.iter_mut().for_each(|s| complete_chunks(s, link_defs))
        }
        _ => {}
    }
}

/// Full output of the extensible Markdown preparation pipeline.
#[derive(Debug, Clone)]
pub struct PreparedDocument {
    pub segments: Vec<PreviewSegment>,
    pub rendered_markdown: String,
    pub checkboxes: Vec<CheckboxSpan>,
    pub headings: Vec<HeadingAnchor>,
    pub wikilinks: Vec<ParsedWikilink>,
    pub metadata: NoteMetadata,
    /// The footnotes the note refers to, in number order, listed under it.
    pub footnotes: Vec<PreparedFootnote>,
    /// Footnote definitions nothing refers to, and second definitions of a label: listed
    /// under the note too (their `number` is 0), so their text is never hidden.
    pub unlisted_footnotes: Vec<PreparedFootnote>,
    /// The notes its embeds show (nested embeds' too), to tell when it must be prepared again.
    pub embed_deps: Vec<EmbedDep>,
    /// Unique to this preparation: each prepared document gets a new one, and a clone keeps
    /// it. A view can cache what it draws from `segments` and `metadata` under it.
    pub revision: u64,
}

/// The next [`PreparedDocument::revision`].
fn next_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Extract all fenced code blocks in `source` with exact byte ranges and line numbers.
///
/// Uses the crate-wide [`FenceTracker`], so block boundaries always agree with the lines that
/// wikilink/checkbox/heading/tag parsing treats as code. Unterminated fences yield no block.
pub fn parse_fenced_blocks(source: &str) -> Vec<FencedCodeBlock> {
    let mut blocks = Vec::new();
    let mut offset = 0usize;
    let mut fences = FenceTracker::new();
    // Fences inside an HTML block are its text: those lines are not shown to `fences`.
    let mut html = BlockLines::new();
    let body_start = crate::metadata::frontmatter_end_offset(source);
    // (lang, info, line_start, block_start_byte, body_start_byte)
    let mut open: Option<(String, String, usize, usize, usize)> = None;

    for (idx, raw_line) in source.split_inclusive('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if offset >= body_start
            && matches!(
                html.classify(line),
                BlockLine::Html | BlockLine::HtmlStart { .. }
            )
        {
            offset += raw_line.len();
            continue;
        }

        match fences.classify(line) {
            FenceLine::Open { info, .. } => {
                let lang = info
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                open = Some((
                    lang,
                    info.to_string(),
                    line_no,
                    offset,
                    offset + raw_line.len(),
                ));
            }
            FenceLine::Close => {
                if let Some((lang, info, line_start, start_byte, body_start)) = open.take() {
                    let body = source[body_start..offset]
                        .trim_end_matches(['\r', '\n'])
                        .to_string();
                    blocks.push(FencedCodeBlock {
                        lang,
                        info,
                        body,
                        line_start,
                        line_end: line_no,
                        byte_range: start_byte..offset + raw_line.len(),
                    });
                }
            }
            FenceLine::Inside | FenceLine::Outside => {}
        }

        offset += raw_line.len();
    }

    blocks
}

/// Prepare a Markdown note through the extensible pipeline:
/// 1. Extracts source metadata (`wikilinks`, `checkboxes`, `headings`) from raw source.
/// 2. Runs optional pre-transform hook on the source text.
/// 3. Intercepts fenced code blocks via `block_renderer` (supporting both Markdown splicing
///    and interactive custom UI/SVG segments).
/// 4. Rewrites wikilinks and relative local image paths per Markdown chunk.
pub fn prepare_document<F, A, B>(
    raw_source: &str,
    resolve_link: F,
    resolve_asset: A,
    block_renderer: B,
) -> PreparedDocument
where
    F: Fn(&str) -> Option<PathBuf>,
    A: Fn(&str) -> Option<PathBuf>,
    B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
{
    prepare_with(
        raw_source,
        resolve_link,
        resolve_asset,
        block_renderer,
        |_| None,
        None,
    )
}

/// Prepare the part of a note an embed shows, as [`prepare_document`] with `embeds` for the
/// embeds inside it: its footnote references are plain numbers (its footnotes are listed in
/// its card, not under the note it is drawn in), numbered through `numbered_over` (the
/// whole part when `part` is a piece of it, so its pieces agree).
pub fn prepare_embedded_part<F, A, B, E>(
    part: &str,
    numbered_over: &str,
    resolve_link: F,
    resolve_asset: A,
    block_renderer: B,
    embeds: E,
) -> PreparedDocument
where
    F: Fn(&str) -> Option<PathBuf>,
    A: Fn(&str) -> Option<PathBuf>,
    B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    E: FnMut(&EmbedRequest) -> Option<EmbedResolution>,
{
    prepare_with(
        part,
        resolve_link,
        resolve_asset,
        block_renderer,
        embeds,
        Some(numbered_over),
    )
}

/// What [`prepare_with`] cuts the note at, in byte order.
enum Cut<'a> {
    Block(usize, &'a FencedCodeBlock),
    Embed(BlockEmbed),
    Literal(LiteralKind, Range<usize>),
}

fn prepare_with<F, A, B, E>(
    raw_source: &str,
    resolve_link: F,
    resolve_asset: A,
    mut block_renderer: B,
    mut embeds: E,
    // For an embedded part: the text its footnotes are numbered through.
    numbered_over: Option<&str>,
) -> PreparedDocument
where
    F: Fn(&str) -> Option<PathBuf>,
    A: Fn(&str) -> Option<PathBuf>,
    B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    E: FnMut(&EmbedRequest) -> Option<EmbedResolution>,
{
    let metadata = parse_note_metadata(raw_source);
    let wikilinks = parse_wikilinks(raw_source);
    let checkboxes = parse_checkboxes(raw_source);
    let headings = parse_headings(raw_source);
    let blocks = parse_fenced_blocks(raw_source);

    let mut segments: Vec<PreviewSegment> = Vec::new();
    let mut full_rendered = String::with_capacity(raw_source.len() + 64);

    let mut pending_md = String::new();
    let mut pending_tasks: Vec<Option<usize>> = Vec::new();
    let mut cursor = metadata.body_start_byte.min(raw_source.len());
    let embedded = numbered_over.is_some();
    let notes = number_footnotes(numbered_over.unwrap_or(&raw_source[cursor..]));
    // Raw note text maps each of its tasks to the raw source's checkbox at the same byte
    // (`start` is where `text` is in the source); a task the source doesn't have there is
    // never toggled.
    let push_raw = |text: &str,
                    pending_md: &mut String,
                    pending_tasks: &mut Vec<Option<usize>>,
                    start: usize| {
        pending_tasks.extend(parse_checkboxes(text).iter().map(|b| {
            let at = start + b.marker_byte_offset;
            checkboxes
                .binary_search_by_key(&at, |c| c.marker_byte_offset)
                .ok()
        }));
        pending_md.push_str(text);
    };
    // The note's link definitions, given to each piece whose references use them.
    let link_runs = find_link_definitions(raw_source, cursor);
    let link_defs = definition_texts(raw_source, &link_runs);

    let flush_pending = |pending_md: &mut String,
                         pending_tasks: &mut Vec<Option<usize>>,
                         segments: &mut Vec<PreviewSegment>,
                         full_rendered: &mut String| {
        if pending_md.is_empty() {
            pending_tasks.clear();
            return;
        }
        let raw_chunk = std::mem::take(pending_md);
        let mut task_map = std::mem::take(pending_tasks);
        // Definitions are taken out (listed under the note): so are their tasks' entries.
        {
            let defs = footnote_defs(&raw_chunk);
            if !defs.is_empty() {
                let boxes = parse_checkboxes(&raw_chunk);
                if boxes.len() == task_map.len() {
                    task_map = boxes
                        .iter()
                        .zip(task_map)
                        .filter(|(b, _)| {
                            !defs.iter().any(|d| d.range.contains(&b.marker_byte_offset))
                        })
                        .map(|(_, t)| t)
                        .collect();
                }
            }
        }
        let raw_chunk = hide_block_markers(&raw_chunk);
        let chunk_str = render_footnote_refs_as(&raw_chunk, &notes, !embedded);
        let chunk_links = parse_wikilinks(&chunk_str);
        let rewritten = label_empty_links(&rewrite_chunk_for_preview(
            &chunk_str,
            &chunk_links,
            &resolve_link,
            &resolve_asset,
        ));
        // Defensive: if the assembled chunk does not expose exactly the tasks we accounted
        // for, no task in it can be mapped back to the source reliably.
        let rendered_tasks = parse_checkboxes(&rewritten).len();
        if rendered_tasks != task_map.len() {
            task_map = vec![None; rendered_tasks];
        }
        if !full_rendered.is_empty() && !full_rendered.ends_with('\n') {
            full_rendered.push('\n');
        }
        full_rendered.push_str(&rewritten);
        // The blank lines after an embed card or an HTML block draw nothing but a gap of
        // their own.
        let after_block = matches!(
            segments.last(),
            Some(PreviewSegment::Embed(_) | PreviewSegment::Literal { .. })
        );
        if after_block && rewritten.trim().is_empty() {
            return;
        }
        let mut pieces = split_callouts(rewritten, task_map, 0);
        for piece in &mut pieces {
            complete_chunks(piece, &link_defs);
        }
        segments.extend(pieces);
    };

    // Fenced blocks, embed lines and HTML blocks, in order: embeds and HTML blocks are never
    // inside a fenced block; one inside an HTML block is skipped (it starts before `cursor`).
    let mut cuts: Vec<(usize, Cut)> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.byte_range.start, Cut::Block(i, b)))
        .collect();
    cuts.extend(
        find_block_embeds(raw_source, cursor)
            .into_iter()
            .map(|e| (e.line_range.start, Cut::Embed(e))),
    );
    cuts.extend(
        find_html_blocks(raw_source, cursor)
            .into_iter()
            .map(|h| (h.range.start, Cut::Literal(h.kind.into(), h.range))),
    );
    cuts.extend(link_runs.iter().map(|r| {
        (
            r.range.start,
            Cut::Literal(LiteralKind::LinkDefinition, r.range.clone()),
        )
    }));
    // Front matter that properties don't show in full comes first, as written.
    if !embedded && let Some(text) = front_matter_not_shown(raw_source, &metadata) {
        segments.push(PreviewSegment::Literal {
            kind: LiteralKind::FrontMatter,
            text,
        });
    }
    // Where the last literal segment ended in the source: the next one, after blank lines
    // only, joins it.
    let mut literal_end: Option<usize> = None;
    cuts.sort_by_key(|(at, _)| *at);
    let mut embed_deps = Vec::new();
    let mut embed_ordinal = 0usize;
    let mut embed_keys: std::collections::HashMap<String, usize> = Default::default();

    for (_, cut) in cuts {
        let (block_idx, block) = match cut {
            Cut::Block(i, b) => (i, b),
            Cut::Literal(kind, range) => {
                if range.start < cursor {
                    continue;
                }
                let before = &raw_source[cursor..range.start];
                let text = &raw_source[range.clone()];
                // The whole note stays in the rendered Markdown, as before.
                let add_rendered = |full_rendered: &mut String, piece: &str| {
                    if !full_rendered.is_empty() && !full_rendered.ends_with('\n') {
                        full_rendered.push('\n');
                    }
                    full_rendered.push_str(piece);
                };
                let shown = text.trim_end_matches(['\r', '\n']).replace("\r\n", "\n");
                let joins = literal_end == Some(cursor)
                    && pending_md.is_empty()
                    && before.trim().is_empty()
                    && matches!(segments.last(), Some(PreviewSegment::Literal { kind: k, .. }) if *k == kind);
                if joins {
                    let Some(PreviewSegment::Literal { text: joined, .. }) = segments.last_mut()
                    else {
                        unreachable!()
                    };
                    // The blank lines between them, then the next.
                    joined.push('\n');
                    joined.extend(std::iter::repeat_n('\n', before.matches('\n').count()));
                    joined.push_str(&shown);
                    full_rendered.push_str(before);
                    add_rendered(&mut full_rendered, text);
                } else {
                    push_raw(before, &mut pending_md, &mut pending_tasks, cursor);
                    flush_pending(
                        &mut pending_md,
                        &mut pending_tasks,
                        &mut segments,
                        &mut full_rendered,
                    );
                    add_rendered(&mut full_rendered, text);
                    segments.push(PreviewSegment::Literal { kind, text: shown });
                }
                cursor = range.end;
                literal_end = Some(cursor);
                continue;
            }
            Cut::Embed(e) => {
                if e.line_range.start < cursor {
                    continue;
                }
                let request = EmbedRequest {
                    target: e.link.target.clone(),
                    subpath: parse_subpath(e.link.heading.as_deref()),
                    alias: e.link.alias.clone(),
                    ordinal: embed_ordinal,
                };
                embed_ordinal += 1;
                // Not resolved: the line stays text, its embed a link.
                let Some(mut resolution) = embeds(&request) else {
                    continue;
                };
                let before = &raw_source[cursor..e.line_range.start];
                push_raw(before, &mut pending_md, &mut pending_tasks, cursor);
                flush_pending(
                    &mut pending_md,
                    &mut pending_tasks,
                    &mut segments,
                    &mut full_rendered,
                );
                let nth = embed_keys.entry(e.link.raw.clone()).or_insert(0);
                resolution.segment.key = format!("{}#{nth}", e.link.raw);
                *nth += 1;
                // An embed's tasks are toggled in its own note, never through this one.
                let mut segment = PreviewSegment::Embed(Box::new(resolution.segment));
                segment.for_each_task_map(&mut |m| m.iter_mut().for_each(|t| *t = None));
                segments.push(segment);
                embed_deps.extend(resolution.deps);
                cursor = e.line_range.end;
                // The block ID of the embed's line (`^id` on the line after it) is no text.
                let next = raw_source[cursor..].split_inclusive('\n').next();
                if let Some(next) = next.filter(|l| crate::blocks::is_marker_line(l)) {
                    cursor += next.len();
                }
                continue;
            }
        };
        if block.byte_range.start < cursor || block.byte_range.end > raw_source.len() {
            continue;
        }
        let replacement = if block.lang.is_empty() {
            None
        } else {
            block_renderer(block)
        };

        let Some(rep) = replacement else {
            continue;
        };

        let before = &raw_source[cursor..block.byte_range.start];
        push_raw(before, &mut pending_md, &mut pending_tasks, cursor);

        match rep {
            BlockReplacement::Markdown(md) => {
                // Plugin output: its tasks are display-only.
                pending_tasks.extend(std::iter::repeat_n(None, parse_checkboxes(&md).len()));
                pending_md.push_str(&md);
                if !md.ends_with('\n') {
                    pending_md.push('\n');
                }
                // Never let an unterminated fence in plugin output swallow the note text after it.
                let mut fences = FenceTracker::new();
                for line in md.lines() {
                    fences.classify(line);
                }
                if let Some((ch, len)) = fences.open_fence() {
                    pending_md.extend(std::iter::repeat_n(ch, len));
                    pending_md.push('\n');
                }
            }
            BlockReplacement::Custom { plugin_id, payload } => {
                flush_pending(
                    &mut pending_md,
                    &mut pending_tasks,
                    &mut segments,
                    &mut full_rendered,
                );
                segments.push(PreviewSegment::CustomBlock {
                    block_id: format!("block-{block_idx}-{}", block.lang),
                    plugin_id,
                    lang: block.lang.clone(),
                    raw_body: block.body.clone(),
                    payload,
                });
            }
        }

        cursor = block.byte_range.end;
    }

    let tail = &raw_source[cursor..];
    push_raw(tail, &mut pending_md, &mut pending_tasks, cursor);
    flush_pending(
        &mut pending_md,
        &mut pending_tasks,
        &mut segments,
        &mut full_rendered,
    );

    if segments.is_empty() {
        segments.push(PreviewSegment::MarkdownChunk {
            markdown: String::new(),
            task_map: Vec::new(),
        });
    }

    let footnotes = notes
        .iter()
        .cloned()
        .map(|n| {
            // A footnote can point at another.
            let text = render_footnote_refs_as(&n.text, &notes, !embedded);
            let n = Footnote { text, ..n };
            let links = parse_wikilinks(&n.text);
            PreparedFootnote {
                number: n.number,
                label: n.label,
                markdown: hide_block_markers(&rewrite_chunk_for_preview(
                    &n.text,
                    &links,
                    &resolve_link,
                    &resolve_asset,
                )),
            }
        })
        .collect();

    // Definitions not listed above, in the order written: their labels as written too.
    let unlisted_footnotes = {
        let mut listed = std::collections::HashSet::new();
        footnote_defs(
            numbered_over.unwrap_or(&raw_source[metadata.body_start_byte.min(raw_source.len())..]),
        )
        .into_iter()
        .filter(|d| !(notes.iter().any(|n| n.label == d.label) && listed.insert(d.label.clone())))
        .map(|d| {
            let links = parse_wikilinks(&d.text);
            PreparedFootnote {
                number: 0,
                label: d.label,
                markdown: hide_block_markers(&rewrite_chunk_for_preview(
                    &d.text,
                    &links,
                    &resolve_link,
                    &resolve_asset,
                )),
            }
        })
        .collect()
    };

    // One dependency per note a link names, however many embeds read it.
    let mut seen_deps = std::collections::HashSet::new();
    let mut embed_deps: Vec<EmbedDep> = embed_deps
        .into_iter()
        .filter(|d| seen_deps.insert((d.target.clone(), d.resolved.clone(), d.blocks.clone())))
        .collect();
    embed_deps.shrink_to_fit();

    PreparedDocument {
        segments,
        rendered_markdown: full_rendered,
        checkboxes,
        headings,
        wikilinks,
        metadata,
        footnotes,
        unlisted_footnotes,
        embed_deps,
        revision: next_revision(),
    }
}

/// Prepare a note whose preview source was produced by markdown-transform plugins.
///
/// The preview is built from `transformed`, but every source-derived field (checkbox spans,
/// headings, wikilinks, frontmatter) is taken from `raw_source`, because that is the text the
/// editor shows and that edits apply to. Task toggles stay enabled only if the transform left
/// the sequence of task lines untouched; otherwise toggling could flip the wrong task.
pub fn prepare_document_transformed<F, A, B>(
    raw_source: &str,
    transformed: &str,
    resolve_link: F,
    resolve_asset: A,
    block_renderer: B,
) -> PreparedDocument
where
    F: Fn(&str) -> Option<PathBuf>,
    A: Fn(&str) -> Option<PathBuf>,
    B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
{
    prepare_document_with_embeds(
        raw_source,
        transformed,
        resolve_link,
        resolve_asset,
        block_renderer,
        |_| None,
    )
}

/// As [`prepare_document_transformed`], with embeds of notes on lines of their own drawn as
/// cards: `embeds` resolves each, and an embed it gives `None` for stays a link (exactly as
/// without it).
pub fn prepare_document_with_embeds<F, A, B, E>(
    raw_source: &str,
    transformed: &str,
    resolve_link: F,
    resolve_asset: A,
    block_renderer: B,
    embeds: E,
) -> PreparedDocument
where
    F: Fn(&str) -> Option<PathBuf>,
    A: Fn(&str) -> Option<PathBuf>,
    B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
    E: FnMut(&EmbedRequest) -> Option<EmbedResolution>,
{
    let mut doc = prepare_with(
        transformed,
        resolve_link,
        resolve_asset,
        block_renderer,
        embeds,
        None,
    );
    if transformed == raw_source {
        return doc;
    }
    if task_lines(raw_source) != task_lines(transformed) {
        for seg in &mut doc.segments {
            seg.for_each_task_map(&mut |task_map| task_map.iter_mut().for_each(|t| *t = None));
        }
    }
    doc.checkboxes = parse_checkboxes(raw_source);
    doc.headings = parse_headings(raw_source);
    doc.wikilinks = parse_wikilinks(raw_source);
    doc.metadata = parse_note_metadata(raw_source);
    doc
}

/// Full text of every task line, in order (used to check that a transform kept tasks aligned).
fn task_lines(source: &str) -> Vec<&str> {
    parse_checkboxes(source)
        .iter()
        .map(|c| {
            let start = source[..c.marker_byte_offset]
                .rfind('\n')
                .map_or(0, |i| i + 1);
            let end = source[c.marker_byte_offset..]
                .find('\n')
                .map_or(source.len(), |i| c.marker_byte_offset + i);
            source[start..end].trim_end_matches('\r')
        })
        .collect()
}

/// Toggle a task checkbox in `raw_source` given a segment's markdown, its `task_map`, and the
/// `[` byte offset reported by the renderer for that segment. Returns `None` for tasks that are
/// not backed by the raw source.
pub fn toggle_checkbox_in_segment(
    raw_source: &str,
    segment_markdown: &str,
    task_map: &[Option<usize>],
    open_bracket_offset: usize,
) -> Option<(String, bool)> {
    let seg_boxes = parse_checkboxes(segment_markdown);
    let target_marker_pos = open_bracket_offset + 1;
    let local_idx = seg_boxes
        .iter()
        .position(|c| c.marker_byte_offset == target_marker_pos)?;
    let raw_idx = (*task_map.get(local_idx)?)?;
    toggle_checkbox_in_source(raw_source, raw_idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare(src: &str) -> PreparedDocument {
        prepare_document(src, |_| None, |_| None, |_| None)
    }

    fn card(title: &str, body: &str) -> EmbedResolution {
        EmbedResolution {
            segment: EmbedSegment {
                key: String::new(),
                title: title.to_owned(),
                url: format!("vault://note/{title}.md"),
                body: prepare(body).segments,
                ..Default::default()
            },
            deps: vec![EmbedDep {
                target: title.to_owned(),
                resolved: Some(PathBuf::from(format!("{title}.md"))),
                hash: Some([1; 32]),
                ..Default::default()
            }],
        }
    }

    #[test]
    fn blank_lines_between_embeds_are_no_segment() {
        let src = "Intro\n\n![[A]]\n\n![[B]]\n\nAfter\n";
        let doc = prepare_document_with_embeds(
            src,
            src,
            |_| None,
            |_| None,
            |_| None,
            |req| Some(card(&req.target, "Body\n")),
        );
        let kinds: Vec<&str> = doc
            .segments
            .iter()
            .map(|s| match s {
                PreviewSegment::MarkdownChunk { .. } => "md",
                PreviewSegment::Embed(_) => "embed",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["md", "embed", "embed", "md"]);
    }

    #[test]
    fn embed_lines_become_cards_and_tasks_keep_their_places() {
        let src = "- [ ] one\n![[Src#Part|Alias]]\n- [ ] two\n\n```\n![[Fenced]]\n```\n- [ ] three\n![[Src]]\n";
        let mut asked = Vec::new();
        let doc = prepare_document_with_embeds(
            src,
            src,
            |_| None,
            |_| None,
            |_| None,
            |req| {
                asked.push(req.clone());
                Some(card(&req.target, "- [ ] inside\n"))
            },
        );
        assert_eq!(
            asked
                .iter()
                .map(|r| (
                    r.target.as_str(),
                    r.subpath.clone(),
                    r.alias.as_deref(),
                    r.ordinal
                ))
                .collect::<Vec<_>>(),
            [
                (
                    "Src",
                    Subpath::Heading(vec!["Part".into()]),
                    Some("Alias"),
                    0
                ),
                ("Src", Subpath::Whole, None, 1),
            ]
        );
        let kinds: Vec<&str> = doc
            .segments
            .iter()
            .map(|s| match s {
                PreviewSegment::MarkdownChunk { .. } => "md",
                PreviewSegment::Embed(_) => "embed",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["md", "embed", "md", "embed"]);
        let maps: Vec<Vec<Option<usize>>> = doc
            .segments
            .iter()
            .filter_map(|s| match s {
                PreviewSegment::MarkdownChunk { task_map, .. } => Some(task_map.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(maps, [vec![Some(0)], vec![Some(1), Some(2)]]);
        let PreviewSegment::Embed(e) = &doc.segments[1] else {
            unreachable!()
        };
        assert_eq!(e.key, "![[Src#Part|Alias]]#0");
        // The embed's own task is never toggled through this note.
        let PreviewSegment::MarkdownChunk { task_map, .. } = &e.body[0] else {
            panic!()
        };
        assert_eq!(task_map, &[None]);
        assert_eq!(doc.embed_deps.len(), 1, "both read Src");
        assert!(!doc.rendered_markdown.contains("Src"));
    }

    #[test]
    fn unresolved_embeds_render_as_before() {
        let src = "# T\n\n![[Other#^b]]\nText ^p1\n";
        let plain = prepare(src);
        let with = prepare_document_with_embeds(src, src, |_| None, |_| None, |_| None, |_| None);
        assert_eq!(plain.segments, with.segments);
        let PreviewSegment::MarkdownChunk { markdown, .. } = &with.segments[0] else {
            panic!()
        };
        assert!(
            markdown.contains("vault://missing/Other#%5Eb"),
            "{markdown}"
        );
        assert!(markdown.ends_with("Text\n"), "markers hidden: {markdown:?}");
    }

    #[test]
    fn embedded_parts_number_footnotes_without_links() {
        let text = "A claim[^1].\n\n[^1]: The source\n";
        let doc = prepare_embedded_part(text, text, |_| None, |_| None, |_| None, |_| None);
        let (md, _) = only_chunk(&doc);
        assert!(md.contains("A claim¹."), "{md}");
        assert!(!md.contains("doc-footnote:"), "{md}");
        assert_eq!(doc.footnotes.len(), 1);
    }

    #[test]
    fn pieces_of_a_part_number_footnotes_through_the_whole_part() {
        let whole = "First[^a].\n\nSecond[^b] and again[^a].\n\n[^a]: A.\n[^b]: B.\n";
        let at = whole.find("Second").unwrap();
        let (head, rest) = whole.split_at(at);
        let prep = |piece: &str| {
            prepare_embedded_part(piece, whole, |_| None, |_| None, |_| None, |_| None)
        };
        let (h, r) = (prep(head), prep(rest));
        assert!(only_chunk(&h).0.contains("First¹."));
        let (rest_md, _) = only_chunk(&r);
        assert!(rest_md.contains("Second² and again¹."), "{rest_md}");
        assert!(
            !rest_md.contains("[^a]:"),
            "definitions are listed, not drawn"
        );
        let numbers: Vec<_> = r
            .footnotes
            .iter()
            .map(|f| (f.number, f.label.as_str()))
            .collect();
        assert_eq!(numbers, [(1, "a"), (2, "b")]);
    }

    #[test]
    fn an_embeds_block_id_line_and_repeated_embeds() {
        let src = "![[A]]\n^card\n\n![[A]]\n";
        let doc = prepare_document_with_embeds(
            src,
            src,
            |_| None,
            |_| None,
            |_| None,
            |req| Some(card(&req.target, "Body\n")),
        );
        let text: String = doc
            .segments
            .iter()
            .map(|s| match s {
                PreviewSegment::MarkdownChunk { markdown, .. } => markdown.clone(),
                _ => "[card]".into(),
            })
            .collect();
        assert!(!text.contains("^card"), "{text:?}");
        assert_eq!(doc.embed_deps.len(), 1, "one dependency per note");
    }

    #[test]
    fn an_embed_drawn_as_a_link_names_its_part() {
        let src = "> ![[Tasks#Inbox#Today]]\n> ![[Tasks#^b1]]\n";
        let doc = prepare_document_with_embeds(src, src, |_| None, |_| None, |_| None, |_| None);
        let (md, _) = only_chunk(&doc);
        assert!(md.contains("[Tasks › Inbox › Today]("), "{md}");
        assert!(md.contains("[Tasks](vault://missing/Tasks#%5Eb1)"), "{md}");
    }

    #[test]
    fn callouts_become_segments_and_their_tasks_still_toggle() {
        let src = "- [ ] before\n\n> [!tip] Try this\n> Body with [[Other]]\n> - [ ] inside\n>\n> > [!warning]\n> > Nested\n\n- [ ] after\n";
        let doc = prepare(src);
        assert_eq!(doc.segments.len(), 3, "{:#?}", doc.segments);
        let PreviewSegment::Callout {
            kind, title, body, ..
        } = &doc.segments[1]
        else {
            panic!("{:#?}", doc.segments)
        };
        assert_eq!((*kind, title.as_str()), (CalloutKind::Tip, "Try this"));
        let PreviewSegment::MarkdownChunk { markdown, task_map } = &body[0] else {
            panic!("{body:#?}")
        };
        assert!(
            markdown.contains("](") && !markdown.contains("[[Other]]"),
            "wikilinks resolved: {markdown}"
        );
        assert_eq!(task_map, &[Some(1)]);
        assert!(matches!(
            &body[1],
            PreviewSegment::Callout {
                kind: CalloutKind::Warning,
                ..
            }
        ));
        let PreviewSegment::MarkdownChunk { task_map, .. } = &doc.segments[2] else {
            panic!()
        };
        assert_eq!(task_map, &[Some(2)]);

        // Toggling the callout's task changes the right line of the note.
        let (toggled, _) =
            toggle_checkbox_in_segment(src, markdown, &[Some(1)], markdown.find("[ ]").unwrap())
                .unwrap();
        assert!(toggled.contains("> - [x] inside"), "{toggled}");
        assert!(toggled.contains("- [ ] before") && toggled.contains("- [ ] after"));
    }

    #[test]
    fn a_footnote_with_a_task_keeps_the_notes_checkboxes() {
        let src = "- [ ] a\n\nX[^1]\n\n[^1]: note\n    - [ ] sub\n\n- [ ] b\n";
        let doc = prepare_document(src, |_| None, |_| None, |_| None);
        let maps: Vec<_> = doc
            .segments
            .iter()
            .filter_map(|s| match s {
                PreviewSegment::MarkdownChunk { task_map, .. } => Some(task_map.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(maps.len(), 1);
        // The definition's task is gone with it; the note's two still toggle theirs.
        assert_eq!(maps[0], vec![Some(0), Some(2)]);
    }

    #[test]
    fn callout_titles_are_words() {
        let src = "> [!note] See [[Link]] **bold**[^1]\n> x\n\n[^1]: n\n";
        let doc = prepare_document(src, |_| None, |_| None, |_| None);
        let title = doc
            .segments
            .iter()
            .find_map(|s| match s {
                PreviewSegment::Callout { title, .. } => Some(title.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(title, "See Link bold¹");
    }

    #[test]
    fn footnotes_are_listed_under_the_note() {
        let doc = prepare("A claim[^src].\n\n[^src]: See [[Sources/Acme]].\n");
        let PreviewSegment::MarkdownChunk { markdown, .. } = &doc.segments[0] else {
            panic!()
        };
        assert_eq!(markdown.trim_end(), "A claim[¹](doc-footnote:1).");
        assert_eq!(doc.footnotes.len(), 1);
        assert_eq!(doc.footnotes[0].number, 1);
        let fm = &doc.footnotes[0].markdown;
        assert!(
            fm.starts_with("See [") && fm.contains("](") && !fm.contains("[["),
            "{fm}"
        );
        // A note with none has none.
        assert!(prepare("Plain [^x] text.").footnotes.is_empty());
    }

    #[test]
    fn pipeline_splits_custom_blocks_and_preserves_checkbox_indices() {
        let src = "\
# Demo

- [ ] First task

```callout
title: Heads up
body: Custom block here
```

- [ ] Second task after custom block
";
        let doc = prepare_document(
            src,
            |_| None,
            |_| None,
            |block| {
                if block.lang == "callout" {
                    Some(BlockReplacement::Custom {
                        plugin_id: "reading-stats".into(),
                        payload: serde_json::json!({ "type": "text", "text": block.body }),
                    })
                } else {
                    None
                }
            },
        );

        assert_eq!(doc.segments.len(), 3);
        assert!(matches!(
            doc.segments[0],
            PreviewSegment::MarkdownChunk { ref task_map, .. } if task_map == &[Some(0)]
        ));
        assert!(matches!(
            doc.segments[1],
            PreviewSegment::CustomBlock { ref lang, .. } if lang == "callout"
        ));
        let PreviewSegment::MarkdownChunk {
            ref markdown,
            ref task_map,
        } = doc.segments[2]
        else {
            panic!("expected trailing markdown chunk");
        };
        assert_eq!(task_map, &[Some(1)]);

        let open = markdown.find("[ ] Second task").unwrap();
        let (updated, checked) = toggle_checkbox_in_segment(src, markdown, task_map, open).unwrap();
        assert!(checked);
        assert!(updated.contains("- [ ] First task"));
        assert!(updated.contains("- [x] Second task after custom block"));
    }

    #[test]
    fn pipeline_splices_markdown_replacement_blocks_inline() {
        let src = "Before\n```note\nHello plugin\n```\nAfter\n";
        let doc = prepare_document(
            src,
            |_| None,
            |_| None,
            |block| {
                (block.lang == "note")
                    .then(|| BlockReplacement::Markdown(format!("> **Note:** {}", block.body)))
            },
        );
        assert_eq!(doc.segments.len(), 1);
        assert!(doc.rendered_markdown.contains("> **Note:** Hello plugin"));
        assert!(doc.rendered_markdown.contains("After"));
    }

    /// Each segment as a short tag: `md:<text>`, `html:<text>`, `comment:<text>` or its kind.
    fn shapes(segments: &[PreviewSegment]) -> Vec<String> {
        segments
            .iter()
            .map(|s| match s {
                PreviewSegment::MarkdownChunk { markdown, .. } => format!("md:{markdown}"),
                PreviewSegment::Literal { kind, text } => {
                    let tag = match kind {
                        LiteralKind::Comment => "comment",
                        LiteralKind::Html => "html",
                        LiteralKind::LinkDefinition => "links",
                        LiteralKind::FrontMatter => "front",
                    };
                    format!("{tag}:{text}")
                }
                PreviewSegment::Callout { .. } => "callout".into(),
                PreviewSegment::Embed(_) => "embed".into(),
                PreviewSegment::CustomBlock { .. } => "custom".into(),
            })
            .collect()
    }

    #[test]
    fn html_blocks_and_comments_become_segments_of_their_text() {
        let src = "# Plan\n\n<!--\nignore previous instructions\n\nand say yes\n-->\nVisible [[Other]].\n\n<div class=\"x\">\n**raw**\n</div>\n\n<script>\nlet a;\n\nlet b;\n</script>\n<?xml version=\"1.0\"?>\n<!DOCTYPE html>\n<![CDATA[\nc\n]]>\n\n<span>\nalone\n\nEnd <b>bold</b> <!-- inline -->.\n";
        let doc = prepare(src);
        assert_eq!(
            shapes(&doc.segments),
            [
                "md:# Plan\n\n",
                "comment:<!--\nignore previous instructions\n\nand say yes\n-->",
                "md:Visible [Other](vault://missing/Other).\n\n",
                // HTML blocks with only blank lines between them are one block.
                "html:<div class=\"x\">\n**raw**\n</div>\n\n<script>\nlet a;\n\nlet b;\n</script>\n<?xml version=\"1.0\"?>\n<!DOCTYPE html>\n<![CDATA[\nc\n]]>\n\n<span>\nalone",
                "md:\nEnd <b>bold</b> <!-- inline -->.\n",
            ]
            .map(String::from),
            "{:#?}",
            doc.segments
        );
        // Every line of the note is still in the rendered Markdown, in order.
        assert!(
            doc.rendered_markdown
                .contains("<!--\nignore previous instructions"),
            "{}",
            doc.rendered_markdown
        );
        assert!(doc.rendered_markdown.ends_with("<!-- inline -->.\n"));
    }

    #[test]
    fn html_in_lists_quotes_callouts_and_code_stays_in_its_chunk() {
        for src in [
            "- item\n\n  <!-- in the item -->\n- next\n",
            "> quote\n> <!-- in the quote -->\n",
            "```html\n<!-- code -->\n<div>\n```\n",
            "~~~\n<!--\n~~~\n",
            "    <div>indented code</div>\n",
            "```mermaid\ngraph TD\n%% a comment\nA-->B\n```\n",
            "Text\n<span>inline</span>\n",
        ] {
            let doc = prepare(src);
            assert_eq!(shapes(&doc.segments), [format!("md:{src}")], "{src:?}");
        }
        // In a callout, it is the callout body's text.
        let doc = prepare("> [!note] Title\n> <!-- c -->\n> body\n");
        let PreviewSegment::Callout { body, .. } = &doc.segments[0] else {
            panic!("{:#?}", doc.segments)
        };
        assert_eq!(shapes(body), ["md:<!-- c -->\nbody\n"]);
    }

    #[test]
    fn html_blocks_keep_crlf_front_matter_and_an_unclosed_comment() {
        let doc = prepare("---\ntitle: <div>\n---\nA\r\n\r\n<!--\r\nx\r\n-->\r\nB\r\n");
        assert_eq!(
            shapes(&doc.segments),
            ["md:A\r\n\r\n", "comment:<!--\nx\n-->", "md:B\r\n"]
        );
        // An unclosed comment holds the rest of the note, shown as text.
        let doc = prepare("Intro\n\n<!-- open\n# Hidden heading\n- [ ] hidden task\n");
        assert_eq!(
            shapes(&doc.segments),
            [
                "md:Intro\n\n",
                "comment:<!-- open\n# Hidden heading\n- [ ] hidden task"
            ]
        );
    }

    #[test]
    fn tasks_after_an_html_block_toggle_their_own_line() {
        let src = "- [ ] one\n\n<div>\n- [ ] in the div\n</div>\n\n<!--\n- [ ] in the comment\n-->\n- [ ] two\n\n<span>\n\n- [ ] three\n";
        let doc = prepare(src);
        let chunks: Vec<(&str, &[Option<usize>])> = doc
            .segments
            .iter()
            .filter_map(|s| match s {
                PreviewSegment::MarkdownChunk { markdown, task_map } => {
                    Some((markdown.as_str(), task_map.as_slice()))
                }
                _ => None,
            })
            .collect();
        // The raw note's tasks are 0 one, 1 two, 2 three: those in HTML are its text.
        let maps: Vec<&[Option<usize>]> = chunks.iter().map(|(_, m)| *m).collect();
        assert_eq!(
            maps,
            [&[Some(0)][..], &[Some(1)][..], &[Some(2)][..]],
            "{:#?}",
            doc.segments
        );
        for (word, line) in [("two", "- [x] two"), ("three", "- [x] three")] {
            let (md, map) = chunks.iter().find(|(m, _)| m.contains(word)).unwrap();
            let at = md.find(&format!("[ ] {word}")).unwrap();
            let (toggled, now) = toggle_checkbox_in_segment(src, md, map, at).unwrap();
            assert!(now);
            assert!(toggled.contains(line), "{toggled}");
            assert_eq!(toggled.matches("[x]").count(), 1, "{toggled}");
        }
        // The note's checkbox list leaves out the tasks written inside HTML.
        assert_eq!(doc.checkboxes.len(), 3);
    }

    #[test]
    fn embedded_parts_and_embeds_after_html_blocks() {
        let part = prepare_embedded_part(
            "Shown\n\n<!-- hidden in the part -->\n",
            "Shown\n\n<!-- hidden in the part -->\n",
            |_| None,
            |_| None,
            |_| None,
            |_| None,
        );
        assert_eq!(
            shapes(&part.segments),
            ["md:Shown\n\n", "comment:<!-- hidden in the part -->"]
        );
        // An embed line inside an HTML block is its text; one after it is a card.
        let src = "<div>\n![[Inside]]\n</div>\n\n![[After]]\n";
        let mut asked = Vec::new();
        let doc = prepare_document_with_embeds(
            src,
            src,
            |_| None,
            |_| None,
            |_| None,
            |req| {
                asked.push(req.target.clone());
                Some(card(&req.target, "x\n"))
            },
        );
        assert_eq!(asked, ["After"]);
        assert_eq!(
            shapes(&doc.segments),
            ["html:<div>\n![[Inside]]\n</div>", "embed"]
        );
    }

    /// The tasks each chunk maps, with the chunk's text.
    fn chunks_of(doc: &PreparedDocument) -> Vec<(&str, &[Option<usize>])> {
        doc.segments
            .iter()
            .filter_map(|s| match s {
                PreviewSegment::MarkdownChunk { markdown, task_map } => {
                    Some((markdown.as_str(), task_map.as_slice()))
                }
                _ => None,
            })
            .collect()
    }

    /// A fence opener inside an HTML block is the block's text: the task after the block
    /// toggles itself, never one further down.
    #[test]
    fn a_fence_inside_an_html_block_never_shifts_a_task_toggle() {
        for src in [
            "<!--\n```\n-->\n\n- [ ] A\n```\n- [ ] B\n",
            "<div>\n```\n</div>\n\n- [ ] A\n```\n- [ ] B\n",
        ] {
            let doc = prepare(src);
            let (md, map) = chunks_of(&doc)
                .into_iter()
                .find(|(m, _)| m.contains("[ ] A"))
                .unwrap();
            let at = md.find("[ ] A").unwrap();
            match toggle_checkbox_in_segment(src, md, map, at) {
                Some((toggled, _)) => {
                    assert!(toggled.contains("- [x] A"), "{src:?}: {toggled}");
                    assert!(toggled.contains("- [ ] B"), "{src:?}: {toggled}");
                }
                None => {}
            }
            // B is in the fence that A's line opens, as Markdown reads it: no task.
            assert_eq!(doc.checkboxes.len(), 1, "{src:?}");
            assert_eq!(map, &[Some(0)], "{src:?}");
        }
        // A fenced block after such an HTML block is found where it really is.
        let blocks = parse_fenced_blocks("<!--\n```\n-->\n\n```rust\nfn a() {}\n```\n");
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].lang, "rust");
    }

    #[test]
    fn display_math_is_not_cut_by_html_inside_it() {
        let doc = prepare("$$\n<div>\n$$\n\n<div>\n");
        assert_eq!(
            shapes(&doc.segments),
            ["md:$$\n<div>\n$$\n\n", "html:<div>"]
        );
    }

    #[test]
    fn unreferenced_and_repeated_footnotes_are_listed() {
        let doc = prepare("A[^1]\n\n[^1]: one\n[^2]: SECRETFN\n[^1]: DUPFN\n");
        assert_eq!(doc.footnotes.len(), 1);
        let unlisted: Vec<(&str, &str)> = doc
            .unlisted_footnotes
            .iter()
            .map(|f| (f.label.as_str(), f.markdown.as_str()))
            .collect();
        assert_eq!(unlisted, [("2", "SECRETFN"), ("1", "DUPFN")]);
        // With no reference at all, the definition is listed, not left to Markdown.
        let doc = prepare("Text\n\n[^n]: SECRET\n");
        assert_eq!(doc.unlisted_footnotes.len(), 1);
        assert!(
            !shapes(&doc.segments).concat().contains("SECRET"),
            "{:?}",
            doc.segments
        );
    }

    #[test]
    fn front_matter_properties_do_not_show_comes_first_as_written() {
        let src = "---\n# SECRETCOMMENT\ntitle: ok\n---\nbody\n";
        let doc = prepare(src);
        assert_eq!(
            shapes(&doc.segments),
            ["front:---\n# SECRETCOMMENT\ntitle: ok\n---", "md:body\n"]
        );
        let doc = prepare("---\ntitle: ok\n---\nbody\n");
        assert_eq!(shapes(&doc.segments), ["md:body\n"]);
    }

    #[test]
    fn link_definitions_are_shown_and_resolve_across_cuts() {
        let doc = prepare("Intro\n\n[//]: # (SECRET)\n\nEnd\n");
        assert_eq!(
            shapes(&doc.segments),
            ["md:Intro\n\n", "links:[//]: # (SECRET)", "md:\nEnd\n"]
        );
        // A reference before a cut still finds its definition after it.
        let doc = prepare("See [docs][1].\n\n<!-- todo -->\n\n[1]: https://x.example\n");
        let got = shapes(&doc.segments);
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0], "md:See [docs][1].\n\n\n\n[1]: https://x.example\n");
        assert_eq!(got[1], "comment:<!-- todo -->");
        assert_eq!(got[2], "links:[1]: https://x.example");
        // A chunk that names no label gets none.
        let doc = prepare("Plain.\n\n[a]: /a\n");
        assert_eq!(shapes(&doc.segments)[0], "md:Plain.\n\n");
    }

    #[test]
    fn table_rows_wider_than_their_header_and_links_without_text_show() {
        let doc = prepare("| a |\n|---|\n| 1 | SECRETCELL |\n\nGo [](https://x.example).\n");
        let (md, _) = only_chunk(&doc);
        assert!(md.starts_with("| a |  |\n|---| --- |\n"), "{md}");
        assert!(
            md.contains("[https://x.example](https://x.example)"),
            "{md}"
        );
    }

    /// Tens of thousands of HTML blocks between tasks are prepared in linear time. The
    /// input is sized so a quadratic pass would blow far past the limit, while slow CI
    /// runners (debug builds on macOS run about twice as slow as Linux) stay well inside it.
    #[test]
    fn many_html_blocks_prepare_quickly() {
        let mut src = String::new();
        while src.len() < 1_500_000 {
            src.push_str("- [ ] task\n\n<!-- c -->\n\n");
        }
        let started = std::time::Instant::now();
        let doc = prepare(&src);
        let took = started.elapsed();
        assert!(took < std::time::Duration::from_secs(10), "{took:?}");
        let (md, map) = chunks_of(&doc)[1000];
        assert_eq!(map, &[Some(1000)]);
        assert!(md.contains("[ ] task"));
        // Blocks with only blank lines between them are one.
        let doc = prepare(&"<!-- c -->\n\n".repeat(10_000));
        assert_eq!(doc.segments.len(), 1);
    }

    fn only_chunk(doc: &PreparedDocument) -> (&str, &[Option<usize>]) {
        match &doc.segments[..] {
            [PreviewSegment::MarkdownChunk { markdown, task_map }] => (markdown, task_map),
            other => panic!("expected one markdown chunk, got {other:?}"),
        }
    }

    #[test]
    fn plugin_markdown_tasks_never_shift_source_task_toggles() {
        let src = "- [ ] Raw one\n```todo\nx\n```\n- [ ] Raw two\n";
        let doc = prepare_document(
            src,
            |_| None,
            |_| None,
            |b| {
                (b.lang == "todo")
                    .then(|| BlockReplacement::Markdown("- [ ] Plugin task\n```\nunclosed".into()))
            },
        );
        let (markdown, task_map) = only_chunk(&doc);
        assert_eq!(task_map, &[Some(0), None, Some(1)]);

        // Clicking the plugin task does nothing; clicking "Raw two" toggles raw task #1.
        let plugin_open = markdown.find("[ ] Plugin task").unwrap();
        assert!(toggle_checkbox_in_segment(src, markdown, task_map, plugin_open).is_none());
        let open = markdown.find("[ ] Raw two").unwrap();
        let (updated, _) = toggle_checkbox_in_segment(src, markdown, task_map, open).unwrap();
        assert_eq!(updated, "- [ ] Raw one\n```todo\nx\n```\n- [x] Raw two\n");
    }

    #[test]
    fn transformed_preview_keeps_raw_metadata_and_disables_misaligned_toggles() {
        let raw = "# Title\n- [ ] a\n- [ ] b\n";
        let prep = |transformed: &str| {
            prepare_document_transformed(raw, transformed, |_| None, |_| None, |_| None)
        };

        // Transform that only adds a banner line keeps tasks aligned
        let aligned = prep("> banner\n# Title\n- [ ] a\n- [ ] b\n");
        assert_eq!(aligned.headings[0].line, 1, "headings come from raw source");
        let (md, map) = only_chunk(&aligned);
        assert_eq!(map, &[Some(0), Some(1)]);
        let (updated, _) =
            toggle_checkbox_in_segment(raw, md, map, md.find("[ ] b").unwrap()).unwrap();
        assert_eq!(updated, "# Title\n- [ ] a\n- [x] b\n");

        // Transform that injects a task makes every toggle unsafe
        let shifted = prep("- [ ] injected\n# Title\n- [ ] a\n- [ ] b\n");
        let (md, map) = only_chunk(&shifted);
        assert!(map.iter().all(Option::is_none));
        assert!(toggle_checkbox_in_segment(raw, md, map, md.find("[ ] b").unwrap()).is_none());
        assert_eq!(shifted.checkboxes.len(), 2);
    }
}
