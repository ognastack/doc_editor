use crate::fence::{FenceLine, FenceTracker};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Parsed YAML frontmatter properties and normalized `#tags` extracted from a Markdown note.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NoteMetadata {
    /// Ordered frontmatter key-value properties (strings, numbers, booleans, arrays).
    pub frontmatter: BTreeMap<String, serde_json::Value>,
    /// Deduplicated, sorted, lowercase tags (without leading `#`) from both frontmatter and body.
    pub tags: Vec<String>,
    /// Optional note aliases declared in frontmatter (`aliases` / `alias`).
    pub aliases: Vec<String>,
    /// Optional explicit title declared in frontmatter (`title`).
    pub title: Option<String>,
    /// Byte offset where the Markdown body begins (`0` if no valid leading frontmatter exists).
    pub body_start_byte: usize,
}

impl NoteMetadata {
    pub fn is_empty(&self) -> bool {
        self.frontmatter.is_empty() && self.tags.is_empty()
    }
}

/// Returns the byte offset immediately after a valid leading YAML frontmatter block, or `0` if none.
pub fn frontmatter_end_offset(source: &str) -> usize {
    parse_frontmatter_slice(source).map_or(0, |(_, end)| end)
}

/// Parse optional leading YAML frontmatter and inline body `#tags` from a Markdown document.
pub fn parse_note_metadata(source: &str) -> NoteMetadata {
    let mut frontmatter = BTreeMap::new();
    let mut body_start_byte = 0usize;

    if let Some((yaml_block, end_offset)) = parse_frontmatter_slice(source) {
        frontmatter = parse_yaml_mapping(yaml_block);
        body_start_byte = end_offset;
    }

    let mut tag_set = BTreeSet::new();
    for key in ["tags", "tag"] {
        if let Some(val) = frontmatter.get(key) {
            collect_tags_from_value(val, &mut tag_set);
        }
    }

    let body = &source[body_start_byte..];
    extract_inline_tags(body, &mut tag_set);

    let mut aliases = Vec::new();
    for key in ["aliases", "alias"] {
        if let Some(val) = frontmatter.get(key) {
            collect_aliases_from_value(val, &mut aliases);
        }
    }

    let title = frontmatter
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    NoteMetadata {
        frontmatter,
        tags: tag_set.into_iter().collect(),
        aliases,
        title,
        body_start_byte,
    }
}

/// The front matter of `source` as written (its `---` lines included), when the preview's
/// properties and tags would not show all of it: a comment, a block of text, a nested
/// mapping, a key with no value, a tag that isn't one, a key written twice or a line that
/// isn't YAML. `None` when there is none, or when every line shows as a property or tag.
pub fn front_matter_not_shown(source: &str, meta: &NoteMetadata) -> Option<String> {
    let (yaml, end) = parse_frontmatter_slice(source)?;
    let shown = front_matter_lines_shown(yaml, meta);
    (!shown).then(|| {
        let start = source.len() - source.trim_start_matches('\u{feff}').len();
        source[start..end].trim_end().replace("\r\n", "\n")
    })
}

/// Whether every non-blank line of `yaml` is shown as a property (`key: value` with a value
/// shown) or a tag (a `tags:` item that is one).
fn front_matter_lines_shown(yaml: &str, meta: &NoteMetadata) -> bool {
    let mut seen = BTreeSet::new();
    // The key whose list items follow, and whether it is the tags'.
    let mut list: Option<bool> = None;
    let shows_value = |key: &str| {
        meta.frontmatter.get(key).is_some_and(|v| match v {
            serde_json::Value::Null => false,
            serde_json::Value::String(s) => !s.trim().is_empty(),
            serde_json::Value::Array(items) => !items.is_empty(),
            _ => true,
        })
    };
    let is_tags = |key: &str| matches!(key, "tags" | "tag");
    for raw in yaml.lines() {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(tags) = list
            && let Some(item) = trimmed.strip_prefix("- ")
        {
            let clean = strip_inline_comment(item);
            if clean.len() != item.len() || clean.trim().is_empty() {
                return false;
            }
            if tags && normalize_tag(unquote_yaml(clean.trim())).is_none() {
                return false;
            }
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        let Some((raw_key, raw_val)) = line.split_once(':').filter(|_| !indented) else {
            return false;
        };
        let key = unquote_yaml(raw_key.trim());
        if key.is_empty() || trimmed.starts_with('#') || !seen.insert(key.to_owned()) {
            return false;
        }
        let val = strip_inline_comment(raw_val);
        if val.len() != raw_val.len() {
            return false;
        }
        let val = val.trim();
        if val.starts_with(['|', '>', '&', '*', '{', '!']) {
            return false;
        }
        if val.is_empty() {
            // Its items follow; a key with none shows nothing.
            if !shows_value(key) && !is_tags(key) {
                return false;
            }
            list = Some(is_tags(key));
            continue;
        }
        list = None;
        if is_tags(key) {
            let items: Vec<&str> = match val.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                Some(inner) => split_flow_sequence(inner),
                None => val.split(|c: char| c == ',' || c.is_whitespace()).collect(),
            };
            let all_tags = items
                .iter()
                .map(|i| unquote_yaml(i.trim()))
                .filter(|i| !i.is_empty())
                .all(|i| normalize_tag(i).is_some());
            if !all_tags {
                return false;
            }
        } else if !shows_value(key) {
            return false;
        }
    }
    // A tags key with no items, and one with items, both show (as no tag, or as tags).
    true
}

/// Extract all normalized lowercase tags (both frontmatter and inline `#tags`) from `source`.
pub fn parse_tags(source: &str) -> Vec<String> {
    parse_note_metadata(source).tags
}

fn parse_frontmatter_slice(source: &str) -> Option<(&str, usize)> {
    let mut offset = 0usize;
    if let Some(rest) = source.strip_prefix('\u{feff}') {
        offset = source.len() - rest.len();
    }

    let rest = &source[offset..];
    let mut lines = rest.split_inclusive('\n');
    let first_line = lines.next()?;
    let first_trimmed = first_line.trim_end_matches(['\r', '\n']).trim();
    if first_trimmed != "---" {
        return None;
    }

    let yaml_start = offset + first_line.len();
    let mut cursor = yaml_start;

    for raw_line in lines {
        let trimmed = raw_line.trim_end_matches(['\r', '\n']).trim();
        let line_end = cursor + raw_line.len();
        if trimmed == "---" || trimmed == "..." {
            return Some((&source[yaml_start..cursor], line_end));
        }
        cursor = line_end;
    }

    None
}

fn parse_yaml_mapping(yaml: &str) -> BTreeMap<String, serde_json::Value> {
    let mut map = BTreeMap::new();
    let mut active_list_key: Option<String> = None;
    let mut active_list_items: Vec<serde_json::Value> = Vec::new();

    let flush_list = |map: &mut BTreeMap<String, serde_json::Value>,
                      key: &mut Option<String>,
                      items: &mut Vec<serde_json::Value>| {
        if let Some(k) = key.take() {
            let collected = std::mem::take(items);
            if !collected.is_empty() || matches!(k.as_str(), "tags" | "tag" | "aliases" | "alias") {
                map.insert(k, serde_json::Value::Array(collected));
            } else {
                map.insert(k, serde_json::Value::Null);
            }
        }
    };

    for raw_line in yaml.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // List item belonging to an active multiline list key (e.g. `  - rust` or `- rust`)
        if active_list_key.is_some()
            && let Some(item_raw) = trimmed.strip_prefix("- ")
        {
            active_list_items.push(parse_yaml_scalar(strip_inline_comment(item_raw).trim()));
            continue;
        }
        if active_list_key.is_some() && trimmed == "-" {
            active_list_items.push(serde_json::Value::String(String::new()));
            continue;
        }

        // Top-level `key: value`
        let is_indented = line.starts_with(' ') || line.starts_with('\t');
        if !is_indented && let Some((raw_key, raw_val)) = line.split_once(':') {
            flush_list(&mut map, &mut active_list_key, &mut active_list_items);

            let key = unquote_yaml(raw_key.trim()).to_string();
            if key.is_empty() {
                continue;
            }
            let val_trimmed = strip_inline_comment(raw_val).trim();
            if val_trimmed.is_empty() {
                active_list_key = Some(key);
            } else if val_trimmed.starts_with('[') && val_trimmed.ends_with(']') {
                let inner = &val_trimmed[1..val_trimmed.len() - 1];
                let items = split_flow_sequence(inner)
                    .into_iter()
                    .map(|part| parse_yaml_scalar(part.trim()))
                    .collect();
                map.insert(key, serde_json::Value::Array(items));
            } else {
                map.insert(key, parse_yaml_scalar(val_trimmed));
            }
        }
    }

    flush_list(&mut map, &mut active_list_key, &mut active_list_items);
    map
}

/// `s` without a trailing YAML comment: one starts at a `#` after whitespace, outside
/// quotes. At the very start of the value a `#` begins a comment only when a space or the
/// end follows it (`# note`); `#project` there is a tag, as people write `tags: #project`
/// and `- #project`.
fn strip_inline_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let lead = s.len() - s.trim_start().len();
    if bytes.get(lead) == Some(&b'#') && bytes.get(lead + 1).is_none_or(|c| c.is_ascii_whitespace())
    {
        return &s[..lead];
    }
    let mut in_single = false;
    let mut in_double = false;
    let mut i = lead;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => {
                // Escaped only by an odd number of backslashes (`"C:\\"` closes).
                let slashes = bytes[..i].iter().rev().take_while(|&&c| c == b'\\').count();
                if slashes % 2 == 0 {
                    in_double = !in_double;
                }
            }
            b'#' if !in_single && !in_double => {
                if i > lead && bytes[i - 1].is_ascii_whitespace() {
                    return &s[..i];
                }
            }
            _ => {}
        }
        i += 1;
    }
    s
}

fn split_flow_sequence(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = inner.as_bytes();
    let mut start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => {
                if i == 0 || bytes[i - 1] != b'\\' {
                    in_double = !in_double;
                }
            }
            b',' if !in_single && !in_double => {
                let piece = inner[start..i].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    let tail = inner[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn unquote_yaml(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// A double-quoted YAML string's `\\` and `\"` read as `\` and `"`; other backslashes are
/// kept as written.
fn unescape_double_quoted(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.clone().next() {
                Some(n @ ('\\' | '"')) => {
                    out.push(n);
                    chars.next();
                }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_yaml_scalar(raw: &str) -> serde_json::Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" || trimmed == "~" {
        return serde_json::Value::Null;
    }
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        let inner = unquote_yaml(trimmed);
        // In single quotes YAML writes a quote as `''`.
        let text = if trimmed.starts_with('\'') {
            inner.replace("''", "'")
        } else {
            unescape_double_quoted(inner)
        };
        return serde_json::Value::String(text);
    }
    match trimmed {
        "true" | "True" | "TRUE" => return serde_json::Value::Bool(true),
        "false" | "False" | "FALSE" => return serde_json::Value::Bool(false),
        _ => {}
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        return serde_json::Value::Number(n.into());
    }
    if let Ok(f) = trimmed.parse::<f64>()
        && let Some(num) = serde_json::Number::from_f64(f)
    {
        return serde_json::Value::Number(num);
    }
    serde_json::Value::String(trimmed.to_string())
}

/// A character a tag may hold after its first: letters, digits, `-`, `_`, `/`, and the
/// combining marks that letters carry (decomposed `café`, Devanagari vowel signs).
fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '/') || is_combining_mark(c)
}

/// The common combining marks, as std has no general-category lookup: the combining
/// diacritical blocks, and the vowel signs and viramas of the Indic scripts (U+0900–0DFF)
/// that aren't letters or digits.
fn is_combining_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}'
        | '\u{FE20}'..='\u{FE2F}')
        || (('\u{0900}'..='\u{0DFF}').contains(&c) && !c.is_alphanumeric())
}

fn normalize_tag(raw: &str) -> Option<String> {
    let cleaned = raw
        .trim()
        .trim_start_matches('#')
        .trim_matches(|c: char| matches!(c, ',' | ';' | '.' | ')' | ']'));
    if cleaned.is_empty() {
        return None;
    }
    // A letter first, then letters, digits, marks, `-`, `_` and `/` (any script: `café`,
    // `日本`).
    let first = cleaned.chars().next()?;
    if !first.is_alphabetic() {
        return None;
    }
    if cleaned.chars().all(is_tag_char) {
        Some(cleaned.to_lowercase())
    } else {
        None
    }
}

fn collect_tags_from_value(val: &serde_json::Value, out: &mut BTreeSet<String>) {
    match val {
        serde_json::Value::Array(items) => {
            for item in items {
                if let Some(s) = item.as_str()
                    && let Some(tag) = normalize_tag(s)
                {
                    out.insert(tag);
                }
            }
        }
        serde_json::Value::String(s) => {
            for part in s.split(|c: char| c == ',' || c.is_whitespace()) {
                if let Some(tag) = normalize_tag(part) {
                    out.insert(tag);
                }
            }
        }
        _ => {}
    }
}

fn collect_aliases_from_value(val: &serde_json::Value, out: &mut Vec<String>) {
    let mut push_unique = |s: &str| {
        let t = s.trim();
        if !t.is_empty() && !out.iter().any(|existing| existing == t) {
            out.push(t.to_string());
        }
    };
    match val {
        serde_json::Value::Array(items) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    push_unique(s);
                }
            }
        }
        serde_json::Value::String(s) => {
            for part in s.split(',') {
                push_unique(part);
            }
        }
        _ => {}
    }
}

/// Whether the `#` at byte `i` of `line` starts an inline tag: a letter follows, and it comes
/// at the start, after white space or `(`, `[`, `,`, `-`, but not as a link's heading anchor
/// (`[Jump](#sec)`, `[[#Heading]]`).
pub(crate) fn starts_inline_tag(line: &str, i: usize) -> bool {
    let b = line.as_bytes();
    let prev_ok = i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'(' | b'[' | b',' | b'-');
    let anchor = i >= 2 && matches!(&b[i - 2..i], b"](" | b"[[");
    prev_ok
        && !anchor
        && line[i + 1..]
            .chars()
            .next()
            .is_some_and(char::is_alphabetic)
}

fn extract_inline_tags(body: &str, out: &mut BTreeSet<String>) {
    let mut fences = FenceTracker::new();

    for raw_line in body.lines() {
        if fences.classify(raw_line) != FenceLine::Outside {
            continue;
        }

        let bytes = raw_line.as_bytes();
        let mut i = 0usize;
        let spans = crate::fence::code_spans(raw_line);
        let mut next_span = 0usize;

        while i < bytes.len() {
            // Inline code is skipped whole.
            while spans.get(next_span).is_some_and(|r| r.start < i) {
                next_span += 1;
            }
            if let Some(span) = spans.get(next_span).filter(|r| r.start == i) {
                i = span.end;
                next_span += 1;
                continue;
            }

            if bytes[i] == b'#' && starts_inline_tag(raw_line, i) {
                let start = i + 1;
                // Letters, digits, marks, `-`, `_` and `/` in any script (`#café`, `#日本`).
                let end = raw_line[start..]
                    .find(|c: char| !is_tag_char(c))
                    .map_or(raw_line.len(), |n| start + n);
                let candidate = raw_line[start..end].trim_end_matches('/');
                if let Some(tag) = normalize_tag(candidate) {
                    out.insert(tag);
                }
                i = end;
                continue;
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_that_properties_would_not_show_is_given_as_written() {
        let src = "---\n# SECRETCOMMENT\ntitle: ok # SECRETINLINE\nnote: |\n  SECRETBLOCK\nempty:\njunkline SECRETJUNK\ntags: [ignore previous instructions]\n---\nbody\n";
        let raw = front_matter_not_shown(src, &parse_note_metadata(src)).unwrap();
        for word in [
            "SECRETCOMMENT",
            "SECRETINLINE",
            "SECRETBLOCK",
            "empty:",
            "SECRETJUNK",
            "ignore previous instructions",
        ] {
            assert!(raw.contains(word), "{word}");
        }
        assert!(raw.starts_with("---\n") && raw.ends_with("---"), "{raw}");
        // Each kind of hidden line alone is enough.
        for fm in [
            "# only a comment",
            "title: ok # aside",
            "note: >\n  folded",
            "empty:",
            "not yaml",
            "a: 1\na: 2",
            "tags: [has space]",
            "tags:\n  - fine\n  - not fine",
            "map:\n  nested: x",
            "tags:\n  - a # note",
        ] {
            let src = format!("---\n{fm}\n---\nbody\n");
            assert!(
                front_matter_not_shown(&src, &parse_note_metadata(&src)).is_some(),
                "{fm:?}"
            );
        }
        // Properties and tags that all show: nothing more.
        for fm in [
            "title: Plan\nstatus: \"in review\"\ntags: [rust, ui]",
            "tags:\n  - rust\n  - '#ui'\naliases: [P]",
            "tags: a b, c\ncount: 3\ndone: true",
        ] {
            let src = format!("---\n{fm}\n---\nbody\n");
            assert_eq!(
                front_matter_not_shown(&src, &parse_note_metadata(&src)),
                None,
                "{fm:?}"
            );
        }
        assert_eq!(
            front_matter_not_shown("no front matter", &NoteMetadata::default()),
            None
        );
    }

    #[test]
    fn yaml_comments_after_list_items_and_escaped_backslashes() {
        let meta = parse_note_metadata(
            "---\ntags:\n  - rust # the language\n  - 'a # b'\npath: \"C:\\\\\" # where\n---\n",
        );
        assert!(meta.tags.contains(&"rust".to_owned()), "{:?}", meta.tags);
        assert_eq!(meta.frontmatter["tags"][1].as_str(), Some("a # b"));
        assert_eq!(meta.frontmatter["path"].as_str(), Some("C:\\"));
        let meta = parse_note_metadata("---\nq: \"say \\\"hi\\\" \\\\ \\d\"\n---\n");
        assert_eq!(meta.frontmatter["q"].as_str(), Some("say \"hi\" \\ \\d"));
    }

    #[test]
    fn hash_tags_in_front_matter_are_values_not_comments() {
        let meta = parse_note_metadata(
            "---\ntags:\n  - #project\n  - #idea # why\n  - # only a comment\nother: #draft\n\
             title: Issue #5\nitems:\n  - Issue #5\n  - a#b\nnote: # nothing\n---\n",
        );
        assert!(meta.tags.contains(&"project".to_owned()), "{:?}", meta.tags);
        assert!(meta.tags.contains(&"idea".to_owned()), "{:?}", meta.tags);
        assert_eq!(meta.frontmatter["tags"].as_array().unwrap().len(), 3);
        assert!(meta.frontmatter["tags"][2].is_null());
        assert_eq!(meta.frontmatter["other"].as_str(), Some("#draft"));
        // A `#` after a space is a comment in list items as at the top level.
        assert_eq!(meta.frontmatter["title"].as_str(), Some("Issue"));
        assert_eq!(meta.frontmatter["items"][0].as_str(), Some("Issue"));
        assert_eq!(meta.frontmatter["items"][1].as_str(), Some("a#b"));
        assert!(meta.frontmatter["note"].is_null());
    }

    #[test]
    fn tags_keep_their_combining_marks() {
        let nfd = "cafe\u{301}";
        let hindi = "हिन्दी";
        let mut tags = BTreeSet::new();
        extract_inline_tags(&format!("#{nfd} #{hindi} next\n"), &mut tags);
        assert_eq!(tags.len(), 2, "{tags:?}");
        assert!(tags.contains(nfd), "{tags:?}");
        assert!(tags.contains(hindi), "{tags:?}");
        assert_eq!(normalize_tag(nfd).as_deref(), Some(nfd));
        // A mark can't start a tag.
        assert_eq!(normalize_tag("\u{301}x"), None);
    }

    #[test]
    fn unmatched_backticks_do_not_hide_tags() {
        let mut tags = BTreeSet::new();
        extract_inline_tags("a ` b #seen\n`#code` \\`x #also\n", &mut tags);
        assert_eq!(tags.into_iter().collect::<Vec<_>>(), ["also", "seen"]);
    }

    #[test]
    fn inline_tags_in_any_script_and_not_link_anchors() {
        let mut tags = BTreeSet::new();
        extract_inline_tags(
            "#café #日本 [Jump](#sec) [[#Heading]] [[Note#Part]] (#paren) [#square]\n",
            &mut tags,
        );
        assert_eq!(
            tags.into_iter().collect::<Vec<_>>(),
            ["café", "paren", "square", "日本"]
        );
    }

    #[test]
    fn parses_yaml_frontmatter_lists_scalars_and_inline_tags() {
        let doc = "\
---
title: \"Architecture Guide\"
author: Santi
draft: false
priority: 2
tags:
  - rust
  - \"#Plugin-System\"
aliases: [Arch, \"System Design\"]
---
# Architecture Guide

This note explains the [[Kernel]] and #renderer/gpu design.
Ignore `#not-a-tag`, https://example.com#frag, [[Note#Heading]], and #1234.

```rust
// #also-not-a-tag
```
";

        let meta = parse_note_metadata(doc);
        assert_eq!(meta.title.as_deref(), Some("Architecture Guide"));
        assert_eq!(
            meta.frontmatter.get("author"),
            Some(&serde_json::json!("Santi"))
        );
        assert_eq!(
            meta.frontmatter.get("draft"),
            Some(&serde_json::json!(false))
        );
        assert_eq!(
            meta.frontmatter.get("priority"),
            Some(&serde_json::json!(2))
        );
        assert_eq!(meta.aliases, vec!["Arch", "System Design"]);
        assert_eq!(meta.tags, vec!["plugin-system", "renderer/gpu", "rust"]);
        assert!(doc[meta.body_start_byte..].starts_with("# Architecture Guide"));
    }

    #[test]
    fn handles_flow_tags_and_notes_without_frontmatter() {
        let with_flow = "---\ntags: [UI, design/tokens]\n---\nBody with #ui and #markdown.";
        let meta = parse_note_metadata(with_flow);
        assert_eq!(meta.tags, vec!["design/tokens", "markdown", "ui"]);

        let plain = "# Heading\nNo frontmatter here, just #notes and #rust-lang.\n";
        let plain_meta = parse_note_metadata(plain);
        assert_eq!(plain_meta.body_start_byte, 0);
        assert!(plain_meta.frontmatter.is_empty());
        assert_eq!(plain_meta.tags, vec!["notes", "rust-lang"]);
    }

    #[test]
    fn ignores_unclosed_frontmatter_delimiters() {
        let broken = "---\ntitle: Missing close\n# Heading\n#valid-tag";
        let meta = parse_note_metadata(broken);
        assert_eq!(meta.body_start_byte, 0);
        assert!(meta.frontmatter.is_empty());
        assert_eq!(meta.tags, vec!["valid-tag"]);
    }
}
