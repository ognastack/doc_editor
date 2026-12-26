use crate::bridge::{
    CheckboxSpan, HeadingAnchor, ParsedWikilink, parse_checkboxes, parse_headings, parse_wikilinks,
    rewrite_chunk_for_preview, toggle_checkbox_in_source,
};
use crate::callout::{
    CalloutKind, Footnote, find_callouts, footnote_defs, number_footnotes, plain_text,
    render_footnote_refs,
};
use crate::fence::{FenceLine, FenceTracker};
use crate::metadata::{NoteMetadata, parse_note_metadata};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::{Path, PathBuf};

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
}

impl PreviewSegment {
    /// Run `f` on every task map in this segment, a callout's body included.
    pub fn for_each_task_map(&mut self, f: &mut impl FnMut(&mut Vec<Option<usize>>)) {
        match self {
            PreviewSegment::MarkdownChunk { task_map, .. } => f(task_map),
            PreviewSegment::Callout { body, .. } => {
                body.iter_mut().for_each(|seg| seg.for_each_task_map(f))
            }
            PreviewSegment::CustomBlock { .. } => {}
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
    // (lang, info, line_start, block_start_byte, body_start_byte)
    let mut open: Option<(String, String, usize, usize, usize)> = None;

    for (idx, raw_line) in source.split_inclusive('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim_end_matches(['\r', '\n']);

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
pub fn prepare_document<F, B>(
    raw_source: &str,
    note_dir: &Path,
    vault_root: &Path,
    resolve_link: F,
    mut block_renderer: B,
) -> PreparedDocument
where
    F: Fn(&str) -> Option<PathBuf>,
    B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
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
    let notes = number_footnotes(&raw_source[cursor..]);
    let mut seen_raw_checkboxes = if cursor > 0 {
        parse_checkboxes(&raw_source[..cursor]).len()
    } else {
        0
    };

    // Raw note text keeps a 1:1 mapping from its tasks to raw-source checkbox indices.
    let push_raw = |text: &str,
                    pending_md: &mut String,
                    pending_tasks: &mut Vec<Option<usize>>,
                    seen: &mut usize| {
        let n = parse_checkboxes(text).len();
        pending_tasks.extend((*seen..*seen + n).map(Some));
        *seen += n;
        pending_md.push_str(text);
    };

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
        if !notes.is_empty() {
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
        let chunk_str = render_footnote_refs(&raw_chunk, &notes);
        let chunk_links = parse_wikilinks(&chunk_str);
        let rewritten = rewrite_chunk_for_preview(
            &chunk_str,
            &chunk_links,
            note_dir,
            vault_root,
            &resolve_link,
        );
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
        segments.extend(split_callouts(rewritten, task_map, 0));
    };

    for (block_idx, block) in blocks.iter().enumerate() {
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
        push_raw(
            before,
            &mut pending_md,
            &mut pending_tasks,
            &mut seen_raw_checkboxes,
        );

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
    push_raw(
        tail,
        &mut pending_md,
        &mut pending_tasks,
        &mut seen_raw_checkboxes,
    );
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
            let text = render_footnote_refs(&n.text, &notes);
            let n = Footnote { text, ..n };
            let links = parse_wikilinks(&n.text);
            PreparedFootnote {
                number: n.number,
                label: n.label,
                markdown: rewrite_chunk_for_preview(
                    &n.text,
                    &links,
                    note_dir,
                    vault_root,
                    &resolve_link,
                ),
            }
        })
        .collect();

    PreparedDocument {
        segments,
        rendered_markdown: full_rendered,
        checkboxes,
        headings,
        wikilinks,
        metadata,
        footnotes,
        revision: next_revision(),
    }
}

/// Prepare a note whose preview source was produced by markdown-transform plugins.
///
/// The preview is built from `transformed`, but every source-derived field (checkbox spans,
/// headings, wikilinks, frontmatter) is taken from `raw_source`, because that is the text the
/// editor shows and that edits apply to. Task toggles stay enabled only if the transform left
/// the sequence of task lines untouched; otherwise toggling could flip the wrong task.
pub fn prepare_document_transformed<F, B>(
    raw_source: &str,
    transformed: &str,
    note_dir: &Path,
    vault_root: &Path,
    resolve_link: F,
    block_renderer: B,
) -> PreparedDocument
where
    F: Fn(&str) -> Option<PathBuf>,
    B: FnMut(&FencedCodeBlock) -> Option<BlockReplacement>,
{
    let mut doc = prepare_document(
        transformed,
        note_dir,
        vault_root,
        resolve_link,
        block_renderer,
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
        prepare_document(
            src,
            Path::new("/vault"),
            Path::new("/vault"),
            |_| None,
            |_| None,
        )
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
        let doc = prepare_document(src, Path::new("/v"), Path::new("/v"), |_| None, |_| None);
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
        let doc = prepare_document(src, Path::new("/v"), Path::new("/v"), |_| None, |_| None);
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
            Path::new("/vault"),
            Path::new("/vault"),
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
            Path::new("/vault"),
            Path::new("/vault"),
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
            Path::new("/vault"),
            Path::new("/vault"),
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
            prepare_document_transformed(
                raw,
                transformed,
                Path::new("/vault"),
                Path::new("/vault"),
                |_| None,
                |_| None,
            )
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
