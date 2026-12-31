pub mod block_format;
pub mod blocks;
pub mod bridge;
pub mod callout;
pub mod chart;
pub mod clip;
pub mod diagram;
pub mod diff;
pub mod drawing;
pub mod editor_ops;
pub mod embed;
pub mod fence;
pub mod html_block;
pub mod line_stats;
pub mod links;
pub mod metadata;
pub mod note_edit;
pub mod note_links;
pub mod paste;
pub mod pipeline;
pub mod query;
pub mod refdef;
pub mod sections;
pub mod table_edit;
pub mod template;
pub mod visible;

pub use bridge::{
    CheckboxSpan, HeadingAnchor, ParsedWikilink, PreparedMarkdown, VaultLinkAction,
    find_heading_line, is_safe_external_url, parse_checkboxes, parse_headings, parse_vault_url,
    parse_wikilinks, prepare_for_preview, scroll_fraction_to_source_line, slugify_heading,
    source_line_to_scroll_fraction, toggle_checkbox_from_prepared_offset,
    toggle_checkbox_in_source,
};
pub use clip::{
    CLIP_KIND_EXCERPT, CLIP_KIND_KEY, CLIPPED_KEY, ClipError, ClipMarks, ClipSource, Clipping,
    MAX_CLIP_DEPTH, MAX_CLIP_HTML, SOURCE_URL_KEY, clean_tag, clip_file_stem, clip_marks,
    clip_page, clip_selection, is_invisible_char, source_note, source_tag, text_to_html,
};
pub use html_block::{HtmlBlock, HtmlBlockKind, find_html_blocks};
pub use line_stats::line_stats;
pub use links::{ExternalLink, parse_external_links, url_site};
pub use metadata::{
    NoteMetadata, front_matter_not_shown, frontmatter_end_offset, parse_note_metadata, parse_tags,
};
pub use note_links::{
    LinkBase, MarkdownNoteLink, note_link_candidates, note_link_destination,
    parse_markdown_note_links,
};
pub use pipeline::{
    BlockReplacement, EmbedDep, EmbedRequest, EmbedResolution, EmbedSegment, EmbedStatus,
    FencedCodeBlock, LiteralKind, PreparedDocument, PreparedFootnote, PreviewSegment,
    parse_fenced_blocks, prepare_document, prepare_document_transformed,
    prepare_document_with_embeds, prepare_embedded_part, toggle_checkbox_in_segment,
};
pub use query::{
    BUILTIN_COLUMNS, Condition, DEFAULT_ROW_LIMIT, Op, QueryError, SortKey, Source,
    TABLE_BLOCK_LANG, TABLE_BLOCK_SNIPPET, TableQuery, compare_text, has_table_block,
    insert_table_block, note_link_cell, parse_table_query, query_error_markdown, table_blocks_use,
    table_cell, table_markdown, value_text,
};
pub use template::{
    RenderedTemplate, TEMPLATE_FOLDER_KEY, TemplateContext, format_moment, render_template,
};
