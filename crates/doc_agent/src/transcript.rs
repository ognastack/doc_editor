//! UI-agnostic conversation model built from ACP session updates.

use std::path::{Path, PathBuf};

use crate::acp;
use crate::changes::{LineStats, line_stats};
use crate::redact::redact;

/// Longest tool output kept in the transcript.
const MAX_TOOL_TEXT: usize = 2000;
/// Longest "thinking" text kept per bubble (the panel shows a short excerpt).
const MAX_THOUGHT_TEXT: usize = 4000;
/// Transcript entries kept; older ones are dropped (open permission prompts are always kept).
const MAX_ITEMS: usize = 500;
/// Longest summary of a permission request's raw input kept (pretty-printed JSON).
pub const MAX_RAW_INPUT: usize = 4000;
/// Longest text of a diff kept on a permission request, per side; a longer one is not kept
/// (its size still shows).
pub const MAX_PERMISSION_DIFF: usize = 64 * 1024;
/// Longest tool title kept on a permission request (characters).
pub const MAX_TITLE: usize = 200;
/// Longest answer name kept on a permission request (characters).
pub const MAX_CHOICE_NAME: usize = 60;
/// Most locations and diffs kept on a permission request.
const MAX_PERMISSION_ITEMS: usize = 20;

/// A file edit shown on a tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDiff {
    pub path: PathBuf,
    pub stats: LineStats,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolEntry {
    pub id: String,
    pub title: String,
    pub kind: acp::ToolKind,
    pub status: acp::ToolCallStatus,
    pub diffs: Vec<ToolDiff>,
    pub locations: Vec<PathBuf>,
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanItem {
    pub content: String,
    pub status: acp::PlanEntryStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionChoice {
    pub id: String,
    pub name: String,
    pub kind: acp::PermissionOptionKind,
}

/// A file change a permission request shows (the tool would make it if allowed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDiff {
    pub path: PathBuf,
    /// The texts, when small enough to keep ([`MAX_PERMISSION_DIFF`]); `old` is `None` for a
    /// new file, or one too large to keep (see `replaces`).
    pub old: Option<String>,
    pub new: Option<String>,
    /// Whether it replaces a file's text (`false`: it creates the file), kept or not.
    pub replaces: bool,
    pub stats: LineStats,
}

impl PermissionDiff {
    /// Whether a side was too large to keep, so the change can't be shown line by line.
    pub fn too_large(&self) -> bool {
        self.new.is_none() || (self.replaces && self.old.is_none())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionEntry {
    /// Unique per-card identifier in this transcript (monotonic, never reused).
    pub card_id: u64,
    pub request_id: acp::RequestId,
    /// The tool's title, cleaned of control and direction-changing characters.
    pub title: String,
    /// What kind of tool it is, if the agent said.
    pub kind: Option<acp::ToolKind>,
    /// The files it will act on.
    pub locations: Vec<PathBuf>,
    /// Its raw input, pretty-printed, cleaned and cut to [`MAX_RAW_INPUT`] bytes.
    pub raw_input: Option<String>,
    /// File changes it would make.
    pub diffs: Vec<PermissionDiff>,
    pub choices: Vec<PermissionChoice>,
    /// Label of the answer once given (e.g. "Allowed once", "Cancelled").
    pub resolved: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptItem {
    User { text: String, context: Vec<String> },
    Agent { text: String },
    Thought { text: String },
    Tool(ToolEntry),
    Plan(Vec<PlanItem>),
    Permission(PermissionEntry),
    Notice { text: String, is_error: bool },
}

/// The visible conversation for one agent session.
#[derive(Debug, Clone, Default)]
pub struct Transcript {
    pub items: Vec<TranscriptItem>,
    /// Values never shown: what the agent's tools were started with ([`Transcript::add_secret`]).
    secrets: Vec<String>,
    /// Monotonic counter for [`PermissionEntry::card_id`]; kept across [`Transcript::clear`].
    next_permission_id: u64,
}

/// Most secrets a transcript keeps (the latest).
const MAX_SECRETS: usize = 16;

fn scrub_tool(t: &mut ToolEntry, secrets: &[String]) {
    t.title = redact(std::mem::take(&mut t.title), secrets);
    if let Some(output) = &mut t.output {
        *output = redact(std::mem::take(output), secrets);
    }
}

/// `item`'s text, all of it the agent sent, without `secrets`.
fn scrub(item: &mut TranscriptItem, secrets: &[String]) {
    let r = |text: &mut String| {
        if !text.is_empty() {
            *text = redact(std::mem::take(text), secrets);
        }
    };
    match item {
        // What the user typed is theirs.
        TranscriptItem::User { .. } => {}
        TranscriptItem::Agent { text } | TranscriptItem::Thought { text } => r(text),
        TranscriptItem::Notice { text, .. } => r(text),
        TranscriptItem::Tool(t) => scrub_tool(t, secrets),
        TranscriptItem::Plan(items) => items.iter_mut().for_each(|i| r(&mut i.content)),
        TranscriptItem::Permission(p) => {
            r(&mut p.title);
            p.raw_input.iter_mut().for_each(r);
            for d in &mut p.diffs {
                d.old.iter_mut().for_each(r);
                d.new.iter_mut().for_each(r);
            }
            p.choices.iter_mut().for_each(|c| r(&mut c.name));
        }
    }
}

/// Render a content block as transcript text.
fn block_text(block: &acp::ContentBlock) -> String {
    match block {
        acp::ContentBlock::Text(t) => t.text.clone(),
        acp::ContentBlock::ResourceLink(link) => format!("[{}]({})", link.name, link.uri),
        acp::ContentBlock::Image(_) => "[image]".into(),
        acp::ContentBlock::Audio(_) => "[audio]".into(),
        acp::ContentBlock::Resource(_) => "[resource]".into(),
        _ => String::new(),
    }
}

fn truncate(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        text
    } else {
        let mut t: String = text.chars().take(max).collect();
        t.push('…');
        t
    }
}

/// Characters an agent's text could use to hide or disguise what it shows: control characters
/// (but line breaks and tabs), direction marks, overrides and isolates, line and paragraph
/// separators, zero-width and invisible marks (joiners, soft hyphen, fillers, invisible
/// operators), variation selectors, tag characters and other default-ignorable characters.
pub fn is_hiding_char(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(
            c,
            '\u{00ad}'
                | '\u{034f}'
                | '\u{061c}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{17b4}'
                | '\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

/// Invisible characters ordinary text uses: the joiners and the emoji and text presentation
/// selectors that make up emoji sequences (and some scripts' words). Prose keeps them.
pub fn is_text_joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
}

/// `text` with the characters [`is_hiding_char`] matches dropped, for prose (an agent's
/// message, a status line): line and paragraph separators become line breaks, and the
/// joiners of [`is_text_joiner`] are kept so emoji stay whole.
pub fn clean_agent_text(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\u{2028}' | '\u{2029}' => Some('\n'),
            c if is_text_joiner(c) => Some(c),
            c if is_hiding_char(c) => None,
            c => Some(c),
        })
        .collect()
}

/// Text with its hidden characters made visible, and where the markers are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Revealed {
    pub text: String,
    /// Byte ranges in `text` of the markers standing for hidden characters.
    pub marks: Vec<std::ops::Range<usize>>,
}

/// How a hidden character is shown: `⟨U+200B⟩`.
pub fn hidden_marker(c: char) -> String {
    format!("⟨U+{:04X}⟩", c as u32)
}

/// `text` with every character [`is_hiding_char`] matches shown as a marker (see
/// [`hidden_marker`]), for what must be seen exactly: diff rows, paths, a tool's title and
/// answers. With `keep_emoji`, a joiner of [`is_text_joiner`] between two visible
/// characters is kept, so emoji sequences still read as emoji.
pub fn reveal_hidden(text: &str, keep_emoji: bool) -> Revealed {
    let mut out = Revealed::default();
    if !text.chars().any(is_hiding_char) {
        out.text = text.to_owned();
        return out;
    }
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let visible = |j: Option<usize>| {
            j.and_then(|j| chars.get(j))
                .is_some_and(|c| !is_hiding_char(*c) && !c.is_whitespace())
        };
        let joined = keep_emoji
            && is_text_joiner(c)
            && visible(i.checked_sub(1))
            && (visible(Some(i + 1)) || matches!(c, '\u{fe0e}' | '\u{fe0f}'));
        if is_hiding_char(c) && !joined {
            let start = out.text.len();
            out.text.push_str(&hidden_marker(c));
            out.marks.push(start..out.text.len());
        } else {
            out.text.push(c);
        }
    }
    out
}

/// Whether `text` has characters [`reveal_hidden`] would show as markers.
pub fn has_hidden(text: &str) -> bool {
    text.chars().any(is_hiding_char)
}

/// `text` on one line with its hidden characters shown and cut to `max` characters
/// (with "…"): a tool's title or an answer's name.
pub fn one_line_revealed(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    truncate(reveal_hidden(flat.trim(), true).text, max)
}

/// A tool call's raw input as the permission card shows it: pretty-printed JSON, cleaned, at
/// most [`MAX_RAW_INPUT`] bytes (cut with "…").
pub fn raw_input_summary(input: &serde_json::Value) -> Option<String> {
    if input.is_null() || input.as_object().is_some_and(|o| o.is_empty()) {
        return None;
    }
    let pretty = serde_json::to_string_pretty(input).unwrap_or_default();
    // Shown exactly: what the tool would be given, hidden characters as markers.
    let mut text = reveal_hidden(&pretty, false).text;
    if text.len() > MAX_RAW_INPUT {
        cap_bytes(&mut text, MAX_RAW_INPUT);
        text.push('…');
    }
    Some(text)
}

/// Cut `text` to at most `max` bytes, at a character boundary.
fn cap_bytes(text: &mut String, max: usize) {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
}

fn tool_content(entry: &mut ToolEntry, content: &[acp::ToolCallContent]) {
    let mut diffs = Vec::new();
    let mut text = String::new();
    for c in content {
        match c {
            acp::ToolCallContent::Diff(d) => diffs.push(ToolDiff {
                path: d.path.clone(),
                stats: line_stats(d.old_text.as_deref().unwrap_or(""), &d.new_text),
            }),
            acp::ToolCallContent::Content(c) => {
                let t = block_text(&c.content);
                if !t.is_empty() {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&t);
                }
            }
            _ => {}
        }
    }
    entry.diffs = diffs;
    entry.output = (!text.is_empty()).then(|| truncate(text, MAX_TOOL_TEXT));
}

impl Transcript {
    /// Start a new conversation: no items, and no secrets (the tokens they were are taken
    /// back with the session; the next session adds its own).
    pub fn clear(&mut self) {
        self.items.clear();
        self.secrets.clear();
    }

    pub fn push_user(&mut self, text: impl Into<String>, context: Vec<String>) {
        self.items.push(TranscriptItem::User {
            text: text.into(),
            context,
        });
    }

    pub fn notice(&mut self, text: impl Into<String>, is_error: bool) {
        self.items.push(TranscriptItem::Notice {
            text: text.into(),
            is_error,
        });
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut ToolEntry> {
        self.items.iter_mut().rev().find_map(|item| match item {
            TranscriptItem::Tool(t) if t.id == id => Some(t),
            _ => None,
        })
    }

    /// Never show `secret` (in any ASCII case), even split over the chunks of a message, from
    /// now on: the transcript's text the agent sends is redacted once joined.
    pub fn add_secret(&mut self, secret: impl Into<String>) {
        let secret = secret.into();
        if secret.is_empty() || self.secrets.contains(&secret) {
            return;
        }
        if self.secrets.len() == MAX_SECRETS {
            self.secrets.remove(0);
        }
        self.secrets.push(secret);
    }

    /// The streamed text of the last item (a message or a thought), which chunks extend.
    fn streamed_text(&mut self) -> Option<&mut String> {
        match self.items.last_mut()? {
            TranscriptItem::Agent { text } | TranscriptItem::Thought { text } => Some(text),
            _ => None,
        }
    }

    /// Redact the last item and the tool call `tool` (what an update changed). When the last
    /// item is the streamed text it was, `extended_from` bytes long before, only what was
    /// added is looked at, with enough before it to find a secret split over the join: the
    /// text before that has no secret left, so a long message costs as much as its chunks.
    fn scrub_changed(&mut self, tool: Option<&str>, extended_from: Option<usize>) {
        if self.secrets.is_empty() {
            return;
        }
        let secrets = std::mem::take(&mut self.secrets);
        let longest = secrets.iter().map(String::len).max().unwrap_or(0);
        match (extended_from, self.streamed_text()) {
            (Some(from), Some(text)) if from <= text.len() => {
                let mut start = from.saturating_sub(longest.saturating_sub(1));
                while !text.is_char_boundary(start) {
                    start -= 1;
                }
                let tail = text.split_off(start);
                text.push_str(&redact(tail, &secrets));
            }
            _ => {
                if let Some(last) = self.items.last_mut() {
                    scrub(last, &secrets);
                }
            }
        }
        if let Some(id) = tool
            && let Some(entry) = self.tool_mut(id)
        {
            scrub_tool(entry, &secrets);
        }
        self.secrets = secrets;
    }

    /// Fold one streamed session update into the transcript.
    pub fn apply_update(&mut self, update: acp::SessionUpdate) {
        let tool = match &update {
            acp::SessionUpdate::ToolCall(call) => Some(call.tool_call_id.to_string()),
            acp::SessionUpdate::ToolCallUpdate(u) => Some(u.tool_call_id.to_string()),
            _ => None,
        };
        // A chunk that extends the message or thought being streamed: its length before.
        let chunk = matches!(
            (&update, self.items.last()),
            (
                acp::SessionUpdate::AgentMessageChunk(_),
                Some(TranscriptItem::Agent { .. })
            ) | (
                acp::SessionUpdate::AgentThoughtChunk(_),
                Some(TranscriptItem::Thought { .. })
            )
        );
        let extended_from = if chunk {
            self.streamed_text().map(|t| t.len())
        } else {
            None
        };
        self.apply(update);
        self.scrub_changed(tool.as_deref(), extended_from);
        self.trim();
    }

    fn apply(&mut self, update: acp::SessionUpdate) {
        match update {
            acp::SessionUpdate::AgentMessageChunk(chunk) => {
                let text = block_text(&chunk.content);
                if let Some(TranscriptItem::Agent { text: last }) = self.items.last_mut() {
                    last.push_str(&text);
                } else if !text.is_empty() {
                    self.items.push(TranscriptItem::Agent { text });
                }
            }
            acp::SessionUpdate::AgentThoughtChunk(chunk) => {
                let text = block_text(&chunk.content);
                if let Some(TranscriptItem::Thought { text: last }) = self.items.last_mut() {
                    if last.len() < MAX_THOUGHT_TEXT {
                        last.push_str(&text);
                        cap_bytes(last, MAX_THOUGHT_TEXT);
                    }
                } else if !text.is_empty() {
                    let mut text = text;
                    cap_bytes(&mut text, MAX_THOUGHT_TEXT);
                    self.items.push(TranscriptItem::Thought { text });
                }
            }
            acp::SessionUpdate::ToolCall(call) => {
                let id = call.tool_call_id.to_string();
                let mut entry = ToolEntry {
                    id: id.clone(),
                    title: call.title.clone(),
                    kind: call.kind,
                    status: call.status,
                    diffs: Vec::new(),
                    locations: call.locations.iter().map(|l| l.path.clone()).collect(),
                    output: None,
                };
                tool_content(&mut entry, &call.content);
                match self.tool_mut(&id) {
                    Some(existing) => *existing = entry,
                    None => self.items.push(TranscriptItem::Tool(entry)),
                }
            }
            acp::SessionUpdate::ToolCallUpdate(update) => {
                let id = update.tool_call_id.to_string();
                if self.tool_mut(&id).is_none() {
                    self.items.push(TranscriptItem::Tool(ToolEntry {
                        id: id.clone(),
                        title: update
                            .fields
                            .title
                            .clone()
                            .unwrap_or_else(|| "Tool call".into()),
                        kind: acp::ToolKind::default(),
                        status: acp::ToolCallStatus::default(),
                        diffs: Vec::new(),
                        locations: Vec::new(),
                        output: None,
                    }));
                }
                let Some(entry) = self.tool_mut(&id) else {
                    return;
                };
                let f = update.fields;
                if let Some(title) = f.title {
                    entry.title = title;
                }
                if let Some(kind) = f.kind {
                    entry.kind = kind;
                }
                if let Some(status) = f.status {
                    entry.status = status;
                }
                if let Some(locations) = f.locations {
                    entry.locations = locations.into_iter().map(|l| l.path).collect();
                }
                if let Some(content) = f.content {
                    tool_content(entry, &content);
                }
            }
            acp::SessionUpdate::Plan(plan) => {
                let items = plan
                    .entries
                    .into_iter()
                    .map(|e| PlanItem {
                        content: e.content,
                        status: e.status,
                    })
                    .collect();
                // Update this turn's plan only (stop at the user message that started the turn).
                if let Some(TranscriptItem::Plan(existing)) = self
                    .items
                    .iter_mut()
                    .rev()
                    .take_while(|i| !matches!(i, TranscriptItem::User { .. }))
                    .find(|i| matches!(i, TranscriptItem::Plan(_)))
                {
                    *existing = items;
                } else {
                    self.items.push(TranscriptItem::Plan(items));
                }
            }
            // Echoed user messages, mode/command/usage updates: not shown.
            _ => {}
        }
    }

    /// Keep the transcript bounded: drop the oldest entries, never an open permission prompt.
    fn trim(&mut self) {
        let mut excess = self.items.len().saturating_sub(MAX_ITEMS);
        if excess == 0 {
            return;
        }
        self.items.retain(|item| {
            let open_prompt = matches!(item, TranscriptItem::Permission(p) if p.resolved.is_none());
            if excess > 0 && !open_prompt {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }

    /// Show a permission request as an actionable card, returning its unique [`PermissionEntry::card_id`].
    pub fn push_permission(
        &mut self,
        request_id: acp::RequestId,
        req: &acp::RequestPermissionRequest,
    ) -> u64 {
        self.next_permission_id += 1;
        let card_id = self.next_permission_id;
        let tool_id = req.tool_call.tool_call_id.to_string();
        let fields = &req.tool_call.fields;
        // What the request leaves out, the tool call it is about may have said already.
        let known = self.tool_mut(&tool_id).cloned();
        let title = fields
            .title
            .clone()
            .or_else(|| known.as_ref().map(|t| t.title.clone()))
            .map(|t| one_line_revealed(&t, MAX_TITLE))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "The agent wants to run a tool".into());
        let kind = fields.kind.or_else(|| known.as_ref().map(|t| t.kind));
        let locations = match &fields.locations {
            Some(locations) => locations.iter().map(|l| l.path.clone()).collect(),
            None => known
                .as_ref()
                .map(|t| t.locations.clone())
                .unwrap_or_default(),
        }
        .into_iter()
        .take(MAX_PERMISSION_ITEMS)
        .collect();
        let raw_input = fields.raw_input.as_ref().and_then(raw_input_summary);
        let keep = |t: &str| (t.len() <= MAX_PERMISSION_DIFF).then(|| t.to_owned());
        let diffs = fields
            .content
            .iter()
            .flatten()
            .filter_map(|c| match c {
                acp::ToolCallContent::Diff(d) => Some(PermissionDiff {
                    path: d.path.clone(),
                    old: d.old_text.as_deref().and_then(keep),
                    new: keep(&d.new_text),
                    replaces: d.old_text.is_some(),
                    stats: line_stats(d.old_text.as_deref().unwrap_or(""), &d.new_text),
                }),
                _ => None,
            })
            .take(MAX_PERMISSION_ITEMS)
            .collect();
        let choices = req
            .options
            .iter()
            .map(|o| PermissionChoice {
                id: o.option_id.to_string(),
                name: one_line_revealed(&o.name, MAX_CHOICE_NAME),
                kind: o.kind,
            })
            .collect();
        self.items.push(TranscriptItem::Permission(PermissionEntry {
            card_id,
            request_id,
            title,
            kind,
            locations,
            raw_input,
            diffs,
            choices,
            resolved: None,
        }));
        self.scrub_changed(None, None);
        self.trim();
        card_id
    }

    /// Mark a permission request answered. Returns `false` if it was unknown or already answered.
    pub fn resolve_permission(
        &mut self,
        request_id: &acp::RequestId,
        label: impl Into<String>,
    ) -> bool {
        for item in &mut self.items {
            if let TranscriptItem::Permission(p) = item
                && &p.request_id == request_id
                && p.resolved.is_none()
            {
                p.resolved = Some(label.into());
                return true;
            }
        }
        false
    }

    /// Permission requests still waiting for an answer.
    pub fn pending_permissions(&self) -> Vec<acp::RequestId> {
        self.items
            .iter()
            .filter_map(|item| match item {
                TranscriptItem::Permission(p) if p.resolved.is_none() => Some(p.request_id.clone()),
                _ => None,
            })
            .collect()
    }
}

/// `file://` URI for an absolute path (each component percent-encoded). Handles Unix paths,
/// Windows drive paths (`file:///C:/…`) and UNC shares (`file://server/share/…`).
pub fn file_uri(path: &Path) -> String {
    file_uri_for(&path.to_string_lossy(), cfg!(windows))
}

/// [`file_uri`] for a path written out, on Windows (`windows`) or not.
fn file_uri_for(path: &str, windows: bool) -> String {
    let raw = if windows {
        // Canonical Windows paths are verbatim (`\\?\C:\…`, `\\?\UNC\server\…`): the prefix
        // isn't part of the location.
        let plain = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
        };
        plain.replace('\\', "/")
    } else {
        // On Unix a backslash is an ordinary file-name character (percent-encoded below).
        path.to_string()
    };
    let (mut uri, rest) = if let Some(unc) = raw.strip_prefix("//") {
        (String::from("file://"), unc.to_string())
    } else if raw.starts_with('/') {
        (String::from("file://"), raw)
    } else {
        (String::from("file:///"), raw)
    };
    for (i, segment) in rest.split('/').enumerate() {
        if i > 0 {
            uri.push('/');
        }
        for b in segment.bytes() {
            let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b':');
            if keep {
                uri.push(b as char);
            } else {
                uri.push_str(&format!("%{b:02X}"));
            }
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_chunk(t: &str) -> acp::ContentChunk {
        acp::ContentChunk::new(acp::ContentBlock::Text(acp::TextContent::new(t)))
    }

    /// A long message streamed in many chunks costs as much as its chunks, with every secret
    /// kept: each is still found split over a join, at the end as in the middle.
    #[test]
    fn a_long_message_is_redacted_as_it_streams() {
        let secrets: Vec<String> = (0..MAX_SECRETS)
            .map(|i| format!("{i:02}secret{}", "x".repeat(30)))
            .collect();
        let mut tr = Transcript::default();
        for secret in &secrets {
            tr.add_secret(secret.clone());
        }
        // 10,000 chunks of 100 bytes: 1 MB, with a secret split over a join every 1000.
        let chunk = "a".repeat(100);
        let started = std::time::Instant::now();
        let mut expected = String::new();
        for i in 0..10_000 {
            let mut text = chunk.clone();
            if i % 1000 == 999 {
                let secret = &secrets[(i / 1000) % MAX_SECRETS];
                let (a, b) = secret.split_at(7);
                text.push_str(a);
                tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk(&text)));
                expected.push_str(&text[..100]);
                expected.push_str("[redacted]");
                text = b.to_owned();
            } else {
                expected.push_str(&text);
            }
            tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk(&text)));
        }
        let elapsed = started.elapsed();
        let TranscriptItem::Agent { text } = &tr.items[0] else {
            panic!("{:?}", tr.items[0]);
        };
        assert_eq!(tr.items.len(), 1);
        assert_eq!(text.len(), expected.len());
        assert!(
            *text == expected,
            "every secret, and nothing else, is taken out"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(15),
            "took {elapsed:?}: redaction should be linear"
        );
    }

    /// A new conversation forgets the secrets of the session before (its token is taken
    /// back); the next session adds its own.
    #[test]
    fn a_new_conversation_forgets_old_secrets() {
        let mut tr = Transcript::default();
        tr.add_secret("old-token-0123456789");
        tr.clear();
        tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk(
            "old-token-0123456789",
        )));
        assert_eq!(
            tr.items[0],
            TranscriptItem::Agent {
                text: "old-token-0123456789".into()
            }
        );
    }

    /// A secret split over a message's chunks, in capitals, is taken out once they join; and
    /// so in thoughts, tool calls and permission cards.
    #[test]
    fn a_secret_split_over_chunks_is_taken_out_once_joined() {
        let token = "f00dfeedf00dfeedf00dfeedf00dfeed";
        let mut tr = Transcript::default();
        tr.add_secret(token);
        tr.add_secret("");
        let upper = token.to_uppercase();
        let parts = [
            "My token is ",
            &upper[..5],
            &upper[5..17],
            &upper[17..30],
            &upper[30..],
            "!",
        ];
        for part in parts {
            tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk(part)));
        }
        assert_eq!(
            tr.items[0],
            TranscriptItem::Agent {
                text: "My token is [redacted]!".into()
            }
        );
        for part in [&token[..10], &token[10..]] {
            tr.apply_update(acp::SessionUpdate::AgentThoughtChunk(text_chunk(part)));
        }
        assert_eq!(
            tr.items[1],
            TranscriptItem::Thought {
                text: "[redacted]".into()
            }
        );
        tr.apply_update(acp::SessionUpdate::ToolCall(acp::ToolCall::new(
            "t1",
            format!("Run with {upper}"),
        )));
        tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk("ok")));
        tr.apply_update(acp::SessionUpdate::ToolCallUpdate(
            acp::ToolCallUpdate::new(
                "t1",
                acp::ToolCallUpdateFields::new()
                    .content(vec![acp::ToolCallContent::from(format!("echo {token}"))]),
            ),
        ));
        let tool = tr.tool_mut("t1").unwrap().clone();
        assert_eq!(tool.title, "Run with [redacted]");
        assert_eq!(tool.output.as_deref(), Some("echo [redacted]"));
        let req = acp::RequestPermissionRequest::new(
            "s",
            acp::ToolCallUpdate::new(
                "t2",
                acp::ToolCallUpdateFields::new()
                    .title(format!("Use {upper}"))
                    .raw_input(serde_json::json!({ "token": upper })),
            ),
            vec![],
        );
        tr.push_permission(acp::RequestId::Number(1), &req);
        let shown = format!("{:?}", tr.items);
        assert!(!shown.to_lowercase().contains("f00dfeed"), "{shown}");
        assert!(shown.contains("Use [redacted]"), "{shown}");
    }

    #[test]
    fn chunks_merge_and_tool_updates_fold_into_one_entry() {
        let mut tr = Transcript::default();
        tr.push_user("hi", vec!["Note.md".into()]);
        tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk("Hel")));
        tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk("lo")));
        assert_eq!(
            tr.items[1],
            TranscriptItem::Agent {
                text: "Hello".into()
            }
        );

        tr.apply_update(acp::SessionUpdate::ToolCall(
            acp::ToolCall::new("t1", "Edit Note.md").kind(acp::ToolKind::Edit),
        ));
        tr.apply_update(acp::SessionUpdate::ToolCallUpdate(
            acp::ToolCallUpdate::new(
                "t1",
                acp::ToolCallUpdateFields::new()
                    .status(acp::ToolCallStatus::Completed)
                    .content(vec![acp::ToolCallContent::Diff(
                        acp::Diff::new("/v/Note.md", "a\nB\n").old_text("a\nb\n".to_string()),
                    )]),
            ),
        ));
        let TranscriptItem::Tool(t) = &tr.items[2] else {
            panic!("expected tool entry");
        };
        assert_eq!(t.title, "Edit Note.md");
        assert_eq!(t.status, acp::ToolCallStatus::Completed);
        assert_eq!(
            t.diffs[0].stats,
            LineStats {
                added: 1,
                removed: 1
            }
        );

        // A new message after a tool call starts a new agent bubble
        tr.apply_update(acp::SessionUpdate::AgentMessageChunk(text_chunk("Done")));
        assert_eq!(tr.items.len(), 4);
    }

    #[test]
    fn permission_cards_resolve_once() {
        let mut tr = Transcript::default();
        let req = acp::RequestPermissionRequest::new(
            "s",
            acp::ToolCallUpdate::new(
                "t1",
                acp::ToolCallUpdateFields::new().title("Write Plan.md".to_string()),
            ),
            vec![
                acp::PermissionOption::new("allow", "Allow", acp::PermissionOptionKind::AllowOnce),
                acp::PermissionOption::new("deny", "Reject", acp::PermissionOptionKind::RejectOnce),
            ],
        );
        let id = acp::RequestId::Number(7);
        let c1 = tr.push_permission(id.clone(), &req);
        assert_eq!(tr.pending_permissions(), vec![id.clone()]);
        assert!(tr.resolve_permission(&id, "Allowed"));
        assert!(!tr.resolve_permission(&id, "Again"));
        assert!(tr.pending_permissions().is_empty());
        let c2 = tr.push_permission(id.clone(), &req);
        assert!(c2 > c1);
        tr.clear();
        let c3 = tr.push_permission(id, &req);
        assert!(c3 > c2);
    }

    #[test]
    fn permission_cards_show_what_the_tool_will_do_cleaned() {
        let mut tr = Transcript::default();
        // The tool call came first, with its kind and the file it acts on.
        tr.apply_update(acp::SessionUpdate::ToolCall(
            acp::ToolCall::new("t1", "Edit")
                .kind(acp::ToolKind::Edit)
                .locations(vec![acp::ToolCallLocation::new("/v/Plan.md")]),
        ));
        let req = acp::RequestPermissionRequest::new(
            "s",
            acp::ToolCallUpdate::new(
                "t1",
                acp::ToolCallUpdateFields::new()
                    .title("Edit \u{202e}dm.nalP\u{202c}\nnow".to_string())
                    .raw_input(serde_json::json!({
                        "path": "/v/Plan.md",
                        "note": "hidden\u{200b}mark\u{1b}[31m",
                        "big": "x".repeat(MAX_RAW_INPUT * 2),
                    }))
                    .content(vec![acp::ToolCallContent::Diff(
                        acp::Diff::new("/v/Plan.md", "a\nB\n").old_text("a\nb\n".to_string()),
                    )]),
            ),
            vec![acp::PermissionOption::new(
                "allow",
                "Allow",
                acp::PermissionOptionKind::AllowOnce,
            )],
        );
        tr.push_permission(acp::RequestId::Number(1), &req);
        let Some(TranscriptItem::Permission(p)) = tr.items.last() else {
            panic!("no card");
        };
        // The disguise is shown, not dropped: the user sees something is hidden there.
        assert_eq!(p.title, "Edit ⟨U+202E⟩dm.nalP⟨U+202C⟩ now");
        assert_eq!(p.kind, Some(acp::ToolKind::Edit));
        assert_eq!(p.locations, vec![PathBuf::from("/v/Plan.md")]);
        let raw = p.raw_input.as_deref().unwrap();
        // JSON escapes control characters, so they show as text; the zero-width one is marked.
        assert!(raw.contains(r"hidden⟨U+200B⟩mark\u001b[31m"), "{raw}");
        assert!(!raw.contains('\u{1b}') && !raw.contains('\u{200b}'));
        assert!(raw.len() <= MAX_RAW_INPUT + '…'.len_utf8() && raw.ends_with('…'));
        assert_eq!(p.diffs.len(), 1);
        assert_eq!(p.diffs[0].old.as_deref(), Some("a\nb\n"));
        assert_eq!(
            p.diffs[0].stats,
            LineStats {
                added: 1,
                removed: 1
            }
        );
        assert_eq!(raw_input_summary(&serde_json::json!({})), None);
    }

    #[test]
    fn hidden_characters_are_shown_as_markers_and_emoji_stay_whole() {
        // Prose keeps emoji sequences and drops what hides.
        let family = "👨\u{200d}👩\u{200d}👧 ok\u{fe0f}";
        assert_eq!(clean_agent_text(family), family);
        assert_eq!(clean_agent_text("a\u{2028}b\u{ad}c\u{e0041}d"), "a\nbcd");
        // Exact views show every hiding character, the widened set included.
        for c in [
            '\u{ad}',
            '\u{2028}',
            '\u{2029}',
            '\u{e0041}',
            '\u{fe00}',
            '\u{180e}',
            '\u{3164}',
            '\u{2061}',
            '\u{202e}',
            '\u{200b}',
            '\u{feff}',
        ] {
            let r = reveal_hidden(&format!("a{c}b"), false);
            assert_eq!(r.text, format!("a{}b", hidden_marker(c)), "{c:?}");
            assert_eq!(&r.text[r.marks[0].clone()], hidden_marker(c));
        }
        // With emoji kept, a joiner inside a sequence stays, one at a word's edge doesn't.
        let r = reveal_hidden(family, true);
        assert_eq!(r.text, family);
        let r = reveal_hidden("pay\u{200d} 10", true);
        assert_eq!(r.text, "pay⟨U+200D⟩ 10");
        assert!(reveal_hidden("plain", true).marks.is_empty());
    }

    #[test]
    fn a_large_replaced_file_is_not_shown_as_new_and_titles_are_capped() {
        let mut tr = Transcript::default();
        let big = "line\n".repeat(MAX_PERMISSION_DIFF);
        let req = acp::RequestPermissionRequest::new(
            "s",
            acp::ToolCallUpdate::new(
                "t1",
                acp::ToolCallUpdateFields::new()
                    .title("t".repeat(MAX_TITLE * 3))
                    .content(vec![acp::ToolCallContent::Diff(
                        acp::Diff::new("/v/Plan.md", "short\n").old_text(big),
                    )]),
            ),
            vec![acp::PermissionOption::new(
                "allow",
                "A".repeat(500),
                acp::PermissionOptionKind::AllowOnce,
            )],
        );
        tr.push_permission(acp::RequestId::Number(1), &req);
        let Some(TranscriptItem::Permission(p)) = tr.items.last() else {
            panic!("no card");
        };
        let d = &p.diffs[0];
        assert!(d.replaces && d.old.is_none() && d.too_large());
        assert_eq!(d.stats.removed, MAX_PERMISSION_DIFF);
        assert!(p.title.chars().count() <= MAX_TITLE + 1);
        assert!(p.choices[0].name.chars().count() <= MAX_CHOICE_NAME + 1);
    }

    #[test]
    fn thinking_text_stays_bounded() {
        let thought = |t: &str| acp::SessionUpdate::AgentThoughtChunk(text_chunk(t));
        let mut tr = Transcript::default();
        // A first chunk bigger than the cap, of two-byte characters.
        tr.apply_update(thought(&"é".repeat(MAX_THOUGHT_TEXT)));
        tr.apply_update(thought("more"));
        let TranscriptItem::Thought { text } = &tr.items[0] else {
            panic!("expected a thought");
        };
        assert!(text.len() <= MAX_THOUGHT_TEXT);
        assert!(text.starts_with('é'));
    }

    #[test]
    fn file_uris_are_percent_encoded() {
        assert_eq!(
            file_uri(Path::new("/Users/me/My Vault/Ünïcode note.md")),
            "file:///Users/me/My%20Vault/%C3%9Cn%C3%AFcode%20note.md"
        );
        assert_eq!(
            file_uri_for("C:\\Vault\\a b.md", true),
            "file:///C:/Vault/a%20b.md"
        );
        assert_eq!(
            file_uri_for("\\\\server\\share\\a b.md", true),
            "file://server/share/a%20b.md"
        );
        // Canonical (verbatim) Windows paths, as the vault root is on Windows.
        assert_eq!(
            file_uri_for(r"\\?\C:\Vault\a.md", true),
            "file:///C:/Vault/a.md"
        );
        assert_eq!(
            file_uri_for(r"\\?\UNC\server\share\a.md", true),
            "file://server/share/a.md"
        );
        // A Unix file name may contain a backslash.
        assert_eq!(
            file_uri_for("/notes/a\\b.md", false),
            "file:///notes/a%5Cb.md"
        );
    }

    #[test]
    fn plans_are_scoped_to_their_turn_and_the_transcript_stays_bounded() {
        let plan = |s: &str| {
            acp::SessionUpdate::Plan(acp::Plan::new(vec![acp::PlanEntry::new(
                s,
                acp::PlanEntryPriority::Medium,
                acp::PlanEntryStatus::Pending,
            )]))
        };
        let mut tr = Transcript::default();
        tr.push_user("turn 1", vec![]);
        tr.apply_update(plan("one"));
        tr.apply_update(plan("one, revised"));
        tr.push_user("turn 2", vec![]);
        tr.apply_update(plan("two"));
        let plans: Vec<_> = tr
            .items
            .iter()
            .filter_map(|i| match i {
                TranscriptItem::Plan(p) => Some(p[0].content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(plans, vec!["one, revised", "two"]);

        for i in 0..(MAX_ITEMS + 50) {
            tr.notice(format!("n{i}"), false);
            tr.apply_update(acp::SessionUpdate::AgentThoughtChunk(text_chunk(
                &"x".repeat(100),
            )));
        }
        assert!(tr.items.len() <= MAX_ITEMS);
        for item in &tr.items {
            if let TranscriptItem::Thought { text } = item {
                assert!(text.len() <= MAX_THOUGHT_TEXT + 100);
            }
        }
    }
}
