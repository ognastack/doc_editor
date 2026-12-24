//! What the editor API (the `doc` CLI, its MCP server) can do to the vault, as plain kernel
//! operations: find a note by path or link, write the right `[[link]]` to it, check a text's
//! links, follow links, and change notes safely.
//!
//! Writes go where the user's typing goes: an open note is edited in its buffer (undoable,
//! autosaved), others on disk and re-indexed. Each write can carry the hash of the text it was
//! based on, and is refused when the note changed since. Every path is confined to the vault
//! by the same rules the coding agent gets (`agent_rel_path`).
//!
//! No protocol or I/O beyond the vault lives here; the UI layer maps requests onto these.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;
use doc_markdown::note_edit::{
    EditError, append_to_note, replace_exactly_once, retarget_wikilinks, wikilink_text,
};
use doc_markdown::parse_wikilinks;
use doc_storage::{StorageError, content_hash, is_markdown_path, normalize_slash_path, note_title};

use crate::agent_fs::AgentFsError;
use crate::workspace::WorkspaceKernel;

/// Why an API operation was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    NoVault,
    /// No note matches.
    NotFound(String),
    /// More than one note matches; name one of these.
    Ambiguous {
        query: String,
        matches: Vec<PathBuf>,
    },
    /// A note is already there.
    Exists(PathBuf),
    /// Not a path a note can have (outside the vault, hidden, not Markdown, empty).
    InvalidPath(String),
    /// The note changed since the hash the caller gave; here is its hash now.
    Conflict {
        path: PathBuf,
        current_hash: String,
    },
    /// The note has unsaved changes that clash with a change on disk; the user must resolve it.
    DiskConflict(PathBuf),
    /// The edit itself can't be applied (heading or text not found, …).
    Edit(EditError),
    Io(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::NoVault => write!(f, "no vault is open"),
            ApiError::NotFound(q) => write!(f, "no note matches \"{q}\""),
            ApiError::Ambiguous { query, matches } => {
                write!(f, "\"{query}\" matches several notes:")?;
                for m in matches {
                    write!(f, " {}", normalize_slash_path(m))?;
                }
                Ok(())
            }
            ApiError::Exists(p) => write!(f, "{} already exists", normalize_slash_path(p)),
            ApiError::InvalidPath(p) => write!(f, "not a note path in this vault: {p}"),
            ApiError::Conflict { path, current_hash } => write!(
                f,
                "{} changed since that version (its hash is now {current_hash}); read it again",
                normalize_slash_path(path)
            ),
            ApiError::DiskConflict(p) => write!(
                f,
                "{} has unsaved edits that clash with a change on disk; resolve it in the editor",
                normalize_slash_path(p)
            ),
            ApiError::Edit(e) => e.fmt(f),
            ApiError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<StorageError> for ApiError {
    fn from(e: StorageError) -> Self {
        match e {
            StorageError::NotFound(p) => ApiError::NotFound(normalize_slash_path(&p)),
            StorageError::AlreadyExists(p) => ApiError::Exists(p),
            StorageError::InvalidName(n) => ApiError::InvalidPath(n),
            other => ApiError::Io(other.to_string()),
        }
    }
}

impl From<AgentFsError> for ApiError {
    fn from(e: AgentFsError) -> Self {
        match e {
            AgentFsError::NoVault => ApiError::NoVault,
            AgentFsError::NotFound(p) => ApiError::NotFound(normalize_slash_path(&p)),
            AgentFsError::Conflict(p) => ApiError::DiskConflict(p),
            AgentFsError::NotAbsolute(p)
            | AgentFsError::OutsideVault(p)
            | AgentFsError::Hidden(p)
            | AgentFsError::NotText(p)
            | AgentFsError::Changed(p)
            | AgentFsError::Gone(p) => ApiError::InvalidPath(normalize_slash_path(&p)),
            AgentFsError::Io(e) => ApiError::Io(e),
        }
    }
}

impl From<EditError> for ApiError {
    fn from(e: EditError) -> Self {
        ApiError::Edit(e)
    }
}

/// A note text's version, as callers pass it back: lowercase hex of its BLAKE3 hash.
pub fn text_hash(text: &str) -> String {
    content_hash(text)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A shortened hash a caller may give instead of the whole one (at least this many digits).
pub const MIN_HASH_PREFIX: usize = 8;

/// What is wrong with a link in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkProblem {
    /// It points at no note (the editor shows it as "create this note").
    Unresolved,
    /// Several notes have this name; it goes to `resolved_to`, which may not be the one meant.
    Ambiguous {
        resolved_to: PathBuf,
        candidates: Vec<PathBuf>,
    },
}

/// A link in a text that doesn't clearly point at one note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkIssue {
    /// The link as written: `[[Editor list]]`.
    pub raw: String,
    pub target: String,
    pub line: usize,
    pub problem: LinkProblem,
    /// Links that may have been meant, written correctly.
    pub suggestions: Vec<String>,
}

/// What a write did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteWrite {
    pub rel_path: PathBuf,
    /// The text before (`None` when the note was created).
    pub before: Option<String>,
    pub after: String,
    /// The hash of `after`, for the caller's next write.
    pub hash: String,
    /// The open tab it went to, if the note is open.
    pub buffer_index: Option<usize>,
    /// Links in the written text that don't clearly point at one note.
    pub link_issues: Vec<LinkIssue>,
}

/// What a rename did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteRename {
    pub from: PathBuf,
    pub to: PathBuf,
    /// The link to the note now.
    pub link: String,
    /// Each note whose links were rewritten, with its text before and after.
    pub updated: Vec<NoteWrite>,
}

/// The most notes a path search visits.
const PATH_SEARCH_LIMIT: usize = 50_000;

impl WorkspaceKernel {
    fn api_root(&self) -> Result<PathBuf, ApiError> {
        self.agent_vault_root().ok_or(ApiError::NoVault)
    }

    /// `rel` checked as a Markdown note path inside the vault (not hidden or ignored).
    fn api_note_path(&self, rel: &Path) -> Result<PathBuf, ApiError> {
        let root = self.api_root()?;
        let rel = self.agent_rel_path(&root.join(rel))?;
        if rel.as_os_str().is_empty() || !is_markdown_path(&rel) {
            return Err(ApiError::InvalidPath(normalize_slash_path(&rel)));
        }
        Ok(rel)
    }

    /// The note a caller means: a vault path (`Research/Editors.md`, `.md` optional, any case)
    /// or a link target (`Editors`, `Research/Editors`, `[[Editors]]`), resolved as the
    /// editor resolves `[[links]]`. A bare name several notes share is `Ambiguous`.
    pub fn resolve_note_ref(&self, note: &str) -> Result<PathBuf, ApiError> {
        self.api_root()?;
        let mut q = note.trim();
        if let Some(inner) = q.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) {
            q = inner.split(['|', '#']).next().unwrap_or("").trim();
        }
        let q = q.trim_start_matches("./");
        if q.is_empty() {
            return Err(ApiError::NotFound(note.to_owned()));
        }
        let as_path = PathBuf::from(q.replace('\\', "/"));
        for candidate in [
            as_path.clone(),
            Self::note_path(&as_path).unwrap_or_default(),
        ] {
            if let Some(found) = self.index.find_note_ignoring_case(&candidate) {
                return Ok(found);
            }
        }
        if !q.contains('/') {
            let stem = q.strip_suffix(".md").unwrap_or(q);
            let matches = self.index.notes_with_stem(stem);
            if matches.len() > 1 {
                return Err(ApiError::Ambiguous {
                    query: q.to_owned(),
                    matches: matches.to_vec(),
                });
            }
        }
        self.index
            .resolve_wikilink(q)
            .ok_or_else(|| ApiError::NotFound(q.to_owned()))
    }

    /// The correct link to `rel_path`: its name when no other note shares it, else the
    /// shortest part of its path that only it has; with `#heading` and `|alias` when given.
    pub fn note_link(
        &self,
        rel_path: &Path,
        heading: Option<&str>,
        alias: Option<&str>,
    ) -> Result<String, ApiError> {
        let target = self
            .index
            .link_target_for(rel_path)
            .ok_or_else(|| ApiError::InvalidPath(normalize_slash_path(rel_path)))?;
        wikilink_text(&target, heading, alias)
            .ok_or_else(|| ApiError::InvalidPath(normalize_slash_path(rel_path)))
    }

    /// The `[[links]]` in `content` that point at no note, or at one of several with the same
    /// name, with the links that may have been meant. Embeds of files that aren't notes
    /// (images, PDFs) and links to a heading in the same note are not checked.
    pub fn lint_links(&self, content: &str) -> Vec<LinkIssue> {
        let mut issues = Vec::new();
        for link in parse_wikilinks(content) {
            let target = link.target.trim();
            if target.is_empty() {
                continue;
            }
            let ext = Path::new(target).extension().and_then(|e| e.to_str());
            if link.is_embed && ext.is_some_and(|e| !e.eq_ignore_ascii_case("md")) {
                continue;
            }
            let problem = match self.index.resolve_wikilink(target) {
                None => LinkProblem::Unresolved,
                Some(resolved) => {
                    let exact = self
                        .index
                        .find_note_ignoring_case(
                            &Self::note_path(Path::new(target)).unwrap_or_default(),
                        )
                        .is_some();
                    let stem = target.strip_suffix(".md").unwrap_or(target);
                    let candidates = self.index.notes_with_stem(stem);
                    if target.contains('/') || exact || candidates.len() <= 1 {
                        continue;
                    }
                    LinkProblem::Ambiguous {
                        resolved_to: resolved,
                        candidates: candidates.to_vec(),
                    }
                }
            };
            let suggestions = match &problem {
                LinkProblem::Unresolved => self.similar_notes(target, 3),
                LinkProblem::Ambiguous { candidates, .. } => candidates.clone(),
            }
            .iter()
            .filter_map(|p| {
                self.note_link(p, link.heading.as_deref(), link.alias.as_deref())
                    .ok()
            })
            .collect();
            issues.push(LinkIssue {
                raw: link.raw.clone(),
                target: target.to_owned(),
                line: link.line,
                problem,
                suggestions,
            });
        }
        issues
    }

    /// Notes whose name is close to `name`: containing it, contained in it, or a few edits
    /// away; closest first.
    fn similar_notes(&self, name: &str, limit: usize) -> Vec<PathBuf> {
        let want = name
            .rsplit('/')
            .next()
            .unwrap_or(name)
            .trim_end_matches(".md")
            .to_lowercase();
        if want.is_empty() {
            return Vec::new();
        }
        let budget = (want.chars().count() / 3).max(2);
        let mut scored: Vec<(usize, PathBuf)> = self
            .index
            .all_notes()
            .into_iter()
            .filter_map(|p| {
                let stem = note_title(&p).to_lowercase();
                let distance = edit_distance(&want, &stem);
                let related = stem.contains(&want) || want.contains(&stem);
                (distance <= budget || related).then_some((distance, p))
            })
            .collect();
        scored.sort();
        scored.into_iter().take(limit).map(|(_, p)| p).collect()
    }

    /// The text of a note now: its open buffer, unsaved edits included, else the file.
    pub fn api_read(&self, rel_path: &Path) -> Result<String, ApiError> {
        if !self.index.contains_note(rel_path) && self.buffers.position_by_path(rel_path).is_none()
        {
            return Err(ApiError::NotFound(normalize_slash_path(rel_path)));
        }
        Ok(self.current_text(rel_path)?)
    }

    fn check_base(
        &self,
        rel: &Path,
        current: &str,
        base_hash: Option<&str>,
    ) -> Result<(), ApiError> {
        let Some(base) = base_hash.map(str::trim).filter(|b| !b.is_empty()) else {
            return Ok(());
        };
        let now = text_hash(current);
        let base = base.to_ascii_lowercase();
        if base.len() < MIN_HASH_PREFIX || !now.starts_with(&base) {
            return Err(ApiError::Conflict {
                path: rel.to_path_buf(),
                current_hash: now,
            });
        }
        Ok(())
    }

    /// Put `content` in the note at `rel` (which must exist), as an edit to its open buffer or
    /// a write to disk.
    fn api_put(&mut self, rel: &Path, content: String) -> Result<NoteWrite, ApiError> {
        let root = self.api_root()?;
        let write = self.agent_write(&root.join(rel), &content)?;
        Ok(NoteWrite {
            rel_path: write.rel_path,
            before: write.before,
            hash: text_hash(&content),
            buffer_index: write.buffer_index,
            link_issues: self.lint_links(&content),
            after: content,
        })
    }

    /// Replace a note's whole text. `base_hash` (from a read) guards against overwriting a
    /// change made since.
    pub fn api_write(
        &mut self,
        note: &str,
        content: &str,
        base_hash: Option<&str>,
    ) -> Result<NoteWrite, ApiError> {
        let rel = self.api_note_path(&self.resolve_note_ref(note)?)?;
        let current = self.api_read(&rel)?;
        self.check_base(&rel, &current, base_hash)?;
        self.api_put(&rel, content.to_owned())
    }

    /// Add `text` at the end of a note, or at the end of its section under `heading`.
    pub fn api_append(
        &mut self,
        note: &str,
        text: &str,
        heading: Option<&str>,
        base_hash: Option<&str>,
    ) -> Result<NoteWrite, ApiError> {
        let rel = self.api_note_path(&self.resolve_note_ref(note)?)?;
        let current = self.api_read(&rel)?;
        self.check_base(&rel, &current, base_hash)?;
        let next = append_to_note(&current, text, heading)?;
        self.api_put(&rel, next)
    }

    /// Replace the one place `old` appears in a note with `new`.
    pub fn api_edit(
        &mut self,
        note: &str,
        old: &str,
        new: &str,
        base_hash: Option<&str>,
    ) -> Result<NoteWrite, ApiError> {
        let rel = self.api_note_path(&self.resolve_note_ref(note)?)?;
        let current = self.api_read(&rel)?;
        self.check_base(&rel, &current, base_hash)?;
        let next = replace_exactly_once(&current, old, new)?;
        self.api_put(&rel, next)
    }

    /// Create a note named `name` (it may include folders) in `folder`, from `template` (a
    /// note ref) or with `content` (a `# name` heading when neither is given). Refused if a
    /// note is already there.
    pub fn api_create(
        &mut self,
        name: &str,
        folder: Option<&str>,
        template: Option<&str>,
        content: Option<&str>,
        now: NaiveDateTime,
    ) -> Result<NoteWrite, ApiError> {
        self.api_root()?;
        let name = name.trim();
        if name.is_empty() || name.contains(['[', ']', '|', '#', '^']) {
            return Err(ApiError::InvalidPath(name.to_owned()));
        }
        let dir = folder
            .map(|f| f.trim().trim_matches('/'))
            .filter(|f| !f.is_empty())
            .map(PathBuf::from);
        let wanted = Self::note_path(&dir.clone().unwrap_or_default().join(name))?;
        let wanted = self.api_note_path(&wanted)?;
        if let Some(existing) = self.index.find_note_ignoring_case(&wanted) {
            return Err(ApiError::Exists(existing));
        }
        let path = match template {
            Some(t) => {
                let template = self.resolve_note_ref(t)?;
                self.create_note_from_template(&template, name, dir.as_deref(), now)?
                    .path
            }
            None => {
                let text = match content {
                    Some(c) => c.to_owned(),
                    None => format!("# {}\n", note_title(&wanted)),
                };
                self.create_note(&wanted, &text)?
            }
        };
        let after = self.api_read(&path)?;
        Ok(NoteWrite {
            hash: text_hash(&after),
            link_issues: self.lint_links(&after),
            buffer_index: self.buffers.position_by_path(&path),
            rel_path: path,
            before: None,
            after,
        })
    }

    /// Move a note to `to` (a vault path; a bare name keeps the folder) and rewrite every
    /// `[[link]]` that pointed at it, keeping each link's heading and alias.
    pub fn api_rename(&mut self, note: &str, to: &str) -> Result<NoteRename, ApiError> {
        let from = self.api_note_path(&self.resolve_note_ref(note)?)?;
        let to = to.trim();
        if to.is_empty() || to.contains(['[', ']', '|', '#', '^']) {
            return Err(ApiError::InvalidPath(to.to_owned()));
        }
        let to = Path::new(to);
        let to = if to.parent().is_none_or(|p| p.as_os_str().is_empty()) {
            from.parent().unwrap_or(Path::new("")).join(to)
        } else {
            to.to_path_buf()
        };
        let to = self.api_note_path(&Self::note_path(&to)?)?;
        if let Some(existing) = self.index.find_note_ignoring_case(&to)
            && existing != from
        {
            return Err(ApiError::Exists(existing));
        }

        // Which links point at the note, found before the move changes what names resolve to.
        let mut sources: BTreeSet<PathBuf> = self
            .index
            .backlinks_for(&from)
            .into_iter()
            .map(|b| b.source_path)
            .collect();
        sources.insert(from.clone());
        let mut retarget: HashMap<PathBuf, Vec<Range<usize>>> = HashMap::new();
        for source in &sources {
            let Ok(text) = self.current_text(source) else {
                continue;
            };
            let ranges: Vec<_> = parse_wikilinks(&text)
                .into_iter()
                .filter(|l| {
                    !l.target.trim().is_empty()
                        && self.index.resolve_wikilink(&l.target).as_deref() == Some(from.as_path())
                })
                .map(|l| l.byte_range)
                .collect();
            if !ranges.is_empty() {
                retarget.insert(source.clone(), ranges);
            }
        }

        let to = self.rename_entry(&from, &to)?;
        let target = self
            .index
            .link_target_for(&to)
            .ok_or_else(|| ApiError::InvalidPath(normalize_slash_path(&to)))?;

        let mut updated = Vec::new();
        let mut sources: Vec<_> = retarget.into_iter().collect();
        sources.sort_by(|a, b| a.0.cmp(&b.0));
        for (source, ranges) in sources {
            let source = if source == from { to.clone() } else { source };
            let Ok(text) = self.current_text(&source) else {
                continue;
            };
            let (next, n) = retarget_wikilinks(&text, |l| {
                ranges.contains(&l.byte_range).then(|| target.clone())
            });
            if n > 0 && next != text {
                updated.push(self.api_put(&source, next)?);
            }
        }
        Ok(NoteRename {
            link: self.note_link(&to, None, None)?,
            from,
            to,
            updated,
        })
    }

    /// The shortest chain of links between two notes, following links either way
    /// (`from`, …, `to`), or `None` when they aren't connected.
    pub fn link_path(&self, from: &Path, to: &Path) -> Option<Vec<PathBuf>> {
        if from == to {
            return Some(vec![from.to_path_buf()]);
        }
        let mut came_from: HashMap<PathBuf, PathBuf> = HashMap::new();
        let mut queue = VecDeque::from([from.to_path_buf()]);
        came_from.insert(from.to_path_buf(), from.to_path_buf());
        while let Some(note) = queue.pop_front() {
            if came_from.len() > PATH_SEARCH_LIMIT {
                return None;
            }
            let next = self
                .index
                .outgoing_for(&note)
                .into_iter()
                .filter_map(|l| l.resolved_path)
                .chain(
                    self.index
                        .backlinks_for(&note)
                        .into_iter()
                        .map(|b| b.source_path),
                );
            for n in next {
                if came_from.contains_key(&n) {
                    continue;
                }
                came_from.insert(n.clone(), note.clone());
                if n == to {
                    let mut path = vec![n];
                    while let Some(prev) = came_from.get(path.last()?) {
                        if prev == path.last()? {
                            break;
                        }
                        path.push(prev.clone());
                    }
                    path.reverse();
                    return Some(path);
                }
                queue.push_back(n);
            }
        }
        None
    }
}

/// Levenshtein distance over characters.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut row = vec![0; b.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            row[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(row[j] + 1);
        }
        std::mem::swap(&mut prev, &mut row);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn kernel_with(files: &[(&str, &str)]) -> (TempDir, WorkspaceKernel) {
        let dir = TempDir::new().unwrap();
        for (rel, content) in files {
            let p = dir.path().join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();
        (dir, k)
    }

    fn now() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 24)
            .unwrap()
            .and_hms_opt(9, 30, 0)
            .unwrap()
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn notes_are_found_by_path_or_link() {
        let (_d, k) = kernel_with(&[
            ("Research/Editors.md", ""),
            ("Design/Renderer.md", ""),
            ("Old/Renderer.md", ""),
        ]);
        assert_eq!(
            k.resolve_note_ref("Research/Editors.md").unwrap(),
            p("Research/Editors.md")
        );
        assert_eq!(
            k.resolve_note_ref("research/editors").unwrap(),
            p("Research/Editors.md")
        );
        assert_eq!(
            k.resolve_note_ref("Editors").unwrap(),
            p("Research/Editors.md")
        );
        assert_eq!(
            k.resolve_note_ref("[[Editors|x]]").unwrap(),
            p("Research/Editors.md")
        );
        assert_eq!(
            k.resolve_note_ref("Design/Renderer").unwrap(),
            p("Design/Renderer.md")
        );
        assert!(matches!(
            k.resolve_note_ref("Renderer"),
            Err(ApiError::Ambiguous { matches, .. }) if matches.len() == 2
        ));
        assert_eq!(
            k.resolve_note_ref("Nothing"),
            Err(ApiError::NotFound("Nothing".into()))
        );
    }

    #[test]
    fn links_use_the_shortest_name_that_is_only_this_note() {
        let (_d, k) = kernel_with(&[
            ("Research/Editors.md", ""),
            ("Design/Renderer.md", ""),
            ("Old/Design/Renderer.md", ""),
            ("Old/Renderer notes.md", ""),
        ]);
        assert_eq!(
            k.note_link(&p("Research/Editors.md"), None, None).unwrap(),
            "[[Editors]]"
        );
        assert_eq!(
            k.note_link(&p("Design/Renderer.md"), Some("GPU"), Some("renderer"))
                .unwrap(),
            "[[Design/Renderer#GPU|renderer]]"
        );
        assert_eq!(
            k.note_link(&p("Old/Design/Renderer.md"), None, None)
                .unwrap(),
            "[[Old/Design/Renderer]]"
        );
        // Every link written resolves back to its note.
        for note in k.index.all_notes() {
            let link = k.note_link(&note, None, None).unwrap();
            let target = link.trim_start_matches("[[").trim_end_matches("]]");
            assert_eq!(k.index.resolve_wikilink(target), Some(note));
        }
    }

    #[test]
    fn links_that_miss_or_are_ambiguous_are_reported_with_suggestions() {
        let (_d, k) = kernel_with(&[
            ("Research/Editors.md", ""),
            ("Design/Renderer.md", ""),
            ("Old/Renderer.md", ""),
        ]);
        let text = "See [[Editor]], [[Renderer]], [[Design/Renderer]], [[Editors]], ![[pic.png]], [[#Top]].";
        let issues = k.lint_links(text);
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert_eq!(issues[0].target, "Editor");
        assert_eq!(issues[0].problem, LinkProblem::Unresolved);
        assert_eq!(issues[0].suggestions, ["[[Editors]]"]);
        assert_eq!(issues[1].target, "Renderer");
        assert!(matches!(issues[1].problem, LinkProblem::Ambiguous { .. }));
        let mut suggested = issues[1].suggestions.clone();
        suggested.sort();
        assert_eq!(suggested, ["[[Design/Renderer]]", "[[Old/Renderer]]"]);
    }

    #[test]
    fn writes_check_the_version_they_were_based_on() {
        let (dir, mut k) = kernel_with(&[("Note.md", "# Note\n\n## Log\n- one\n")]);
        let text = k.api_read(&p("Note.md")).unwrap();
        let hash = text_hash(&text);
        let w = k
            .api_append("Note", "- two [[Missing]]", Some("Log"), Some(&hash[..12]))
            .unwrap();
        assert_eq!(w.after, "# Note\n\n## Log\n- one\n- two [[Missing]]\n");
        assert_eq!(
            fs::read_to_string(dir.path().join("Note.md")).unwrap(),
            w.after
        );
        assert_eq!(w.link_issues.len(), 1);
        // The old hash is stale now.
        assert!(matches!(
            k.api_edit("Note", "one", "1", Some(&hash)),
            Err(ApiError::Conflict { .. })
        ));
        let w = k.api_edit("Note", "one", "1", Some(&w.hash)).unwrap();
        assert!(w.after.contains("- 1\n"));
        assert!(matches!(
            k.api_edit("Note", "nothing", "x", None),
            Err(ApiError::Edit(EditError::TextNotFound))
        ));
        let w = k.api_write("Note.md", "new\n", None).unwrap();
        assert_eq!(
            w.before.as_deref(),
            Some("# Note\n\n## Log\n- 1\n- two [[Missing]]\n")
        );
    }

    #[test]
    fn writes_to_an_open_note_edit_its_buffer() {
        let (dir, mut k) = kernel_with(&[("Note.md", "saved\n")]);
        let idx = k.open_note(&p("Note.md")).unwrap();
        k.replace_buffer_content(idx, "typed, unsaved\n".into());
        let w = k.api_append("Note", "more", None, None).unwrap();
        assert_eq!(w.buffer_index, Some(idx));
        assert_eq!(w.after, "typed, unsaved\nmore\n");
        assert_eq!(k.buffers.buffers[idx].content, w.after);
        assert_eq!(
            fs::read_to_string(dir.path().join("Note.md")).unwrap(),
            "saved\n",
            "the disk waits for autosave"
        );
    }

    #[test]
    fn notes_are_created_once_inside_the_vault() {
        let (_d, mut k) = kernel_with(&[("Templates/Brief.md", "# {{title}}\n\n## Sources\n")]);
        let w = k
            .api_create("Pricing", Some("Research"), Some("Brief"), None, now())
            .unwrap();
        assert_eq!(w.rel_path, p("Research/Pricing.md"));
        assert_eq!(w.after, "# Pricing\n\n## Sources\n");
        assert!(matches!(
            k.api_create("pricing", Some("Research"), None, None, now()),
            Err(ApiError::Exists(_))
        ));
        let w = k.api_create("Plain", None, None, None, now()).unwrap();
        assert_eq!(w.after, "# Plain\n");
        for bad in ["../Escape", ".git/x", "a|b"] {
            assert!(
                k.api_create(bad, None, None, None, now()).is_err(),
                "{bad} should be refused"
            );
        }
        assert!(k.api_write("../outside.md", "x", None).is_err());
    }

    #[test]
    fn renaming_rewrites_the_links_to_the_note() {
        let (dir, mut k) = kernel_with(&[
            ("Ideas.md", "Self: [[Ideas#Top]]\n"),
            (
                "A.md",
                "[[Ideas]] and [[ideas|my ideas]] and ![[Ideas]] and [[Other]]\n",
            ),
            ("Sub/B.md", "see [[Ideas#Part|part]]\n"),
            ("Other.md", ""),
        ]);
        let r = k.api_rename("Ideas", "Archive/Old ideas").unwrap();
        assert_eq!(r.to, p("Archive/Old ideas.md"));
        assert_eq!(r.link, "[[Old ideas]]");
        let read = |rel: &str| fs::read_to_string(dir.path().join(rel)).unwrap();
        assert_eq!(
            read("A.md"),
            "[[Old ideas]] and [[Old ideas|my ideas]] and ![[Old ideas]] and [[Other]]\n"
        );
        assert_eq!(read("Sub/B.md"), "see [[Old ideas#Part|part]]\n");
        assert_eq!(read("Archive/Old ideas.md"), "Self: [[Old ideas#Top]]\n");
        assert_eq!(r.updated.len(), 3);
        // A bare name keeps the folder.
        let r = k.api_rename("Old ideas", "Ideas v2").unwrap();
        assert_eq!(r.to, p("Archive/Ideas v2.md"));
        assert!(matches!(
            k.api_rename("Ideas v2", "Sub/b"),
            Err(ApiError::Exists(_))
        ));
        assert!(k.api_rename("Ideas v2", "../Out").is_err());
    }

    #[test]
    fn the_shortest_link_path_follows_links_either_way() {
        let (_d, k) = kernel_with(&[
            ("A.md", "[[B]]"),
            ("B.md", ""),
            ("C.md", "[[B]] [[D]]"),
            ("D.md", ""),
            ("Lonely.md", ""),
        ]);
        assert_eq!(
            k.link_path(&p("A.md"), &p("D.md")).unwrap(),
            [p("A.md"), p("B.md"), p("C.md"), p("D.md")]
        );
        assert_eq!(k.link_path(&p("A.md"), &p("Lonely.md")), None);
    }

    #[test]
    fn edit_distance_counts_edits() {
        assert_eq!(edit_distance("editor", "editors"), 1);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("", "abc"), 3);
    }
}
