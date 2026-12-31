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
    /// Not a path a note can have (not Markdown, empty, a name a link can't take…).
    InvalidPath(String),
    /// A path outside the vault (`../x.md`, or through a link that leads out of it).
    OutsideVault(String),
    /// A hidden path (`.git/…`, `.doc-editor/…`), never a note.
    Hidden(String),
    /// Replacing a whole note needs the hash of the version it is based on.
    BaseHashRequired,
    /// The note changed since the hash the caller gave; here is its hash now.
    Conflict {
        path: PathBuf,
        current_hash: String,
    },
    /// The note has unsaved changes that clash with a change on disk; the user must resolve it.
    DiskConflict(PathBuf),
    /// The edit itself can't be applied (heading or text not found, …).
    Edit(EditError),
    /// The user lets agents write only in some folders, and the note is in none of them.
    NotAllowed {
        path: PathBuf,
        folders: Vec<String>,
    },
    /// A rename inside the allowed folders would rewrite links in these notes outside them.
    LinksOutside {
        notes: Vec<PathBuf>,
        folders: Vec<String>,
    },
    /// The note has no such heading or block (`Note#Heading`, `Note#^id`).
    PartNotFound {
        path: PathBuf,
        /// The part as asked for (`#Heading`, `#^id`).
        part: String,
        /// The note's headings, to pick from.
        headings: Vec<String>,
        /// What is missing, in words.
        missing: String,
    },
    /// The vault's access level doesn't allow it.
    Refused(crate::agent_access::AccessRefusal),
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
            ApiError::BaseHashRequired => write!(
                f,
                "replacing a whole note needs the hash of the version you read (base_hash)"
            ),
            ApiError::InvalidPath(p) | ApiError::OutsideVault(p) | ApiError::Hidden(p) => {
                write!(f, "not a note path in this vault: {p}")
            }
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
            ApiError::NotAllowed { path, folders } => {
                f.write_str(&crate::agent_access::not_allowed_message(path, folders))
            }
            ApiError::LinksOutside { notes, folders } => {
                f.write_str(&crate::agent_access::links_outside_message(notes, folders))
            }
            ApiError::PartNotFound {
                path,
                headings,
                missing,
                ..
            } => {
                write!(f, "{}: {missing}", normalize_slash_path(path))?;
                if !headings.is_empty() {
                    write!(f, "; its headings: {}", headings.join(", "))?;
                }
                Ok(())
            }
            ApiError::Refused(why) => why.fmt(f),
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
            StorageError::PathTraversal(p) => ApiError::OutsideVault(normalize_slash_path(&p)),
            StorageError::UnsavedChanges(mut paths) if paths.len() == 1 => {
                ApiError::DiskConflict(paths.remove(0))
            }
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
            AgentFsError::NotAllowed { path, folders } => ApiError::NotAllowed { path, folders },
            AgentFsError::Refused(why) => ApiError::Refused(why),
            AgentFsError::OutsideVault(p) => ApiError::OutsideVault(normalize_slash_path(&p)),
            AgentFsError::Hidden(p) => ApiError::Hidden(normalize_slash_path(&p)),
            AgentFsError::NotAbsolute(p)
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

/// What a capture through the API did: the note, whether it was created, and its text
/// before (`None` if it was created) and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteCapture {
    pub path: PathBuf,
    pub created: bool,
    pub before: Option<String>,
    pub after: String,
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
    /// Notes whose links could not be rewritten (the note was moved all the same), and why.
    pub failed: Vec<(PathBuf, String)>,
}

/// A change an API write would make, worked out without making it (for the user to approve
/// first, when the vault asks before each change).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedChange {
    /// The note at `rel_path` would go from `before` (`None`: it would be created) to `after`.
    Write {
        rel_path: PathBuf,
        before: Option<String>,
        after: String,
    },
    /// The note would move from `from` to `to`, and the links in `links_in` would be
    /// rewritten to follow it.
    Rename {
        from: PathBuf,
        to: PathBuf,
        links_in: Vec<PathBuf>,
    },
}

impl PlannedChange {
    /// Whether making it would change nothing.
    pub fn is_no_op(&self) -> bool {
        match self {
            PlannedChange::Write { before, after, .. } => before.as_deref() == Some(after),
            PlannedChange::Rename { from, to, .. } => from == to,
        }
    }

    /// The vault paths it would change: the note written; a rename's both ends and the
    /// notes whose links it rewrites.
    pub fn paths(&self) -> Vec<&Path> {
        match self {
            PlannedChange::Write { rel_path, .. } => vec![rel_path],
            PlannedChange::Rename { from, to, links_in } => {
                let mut all: Vec<&Path> = vec![from, to];
                all.extend(links_in.iter().map(PathBuf::as_path));
                all
            }
        }
    }

    /// Whether it would change a file that gives instructions to agents, by the names of
    /// [`Self::paths`] (see
    /// [`is_agent_instruction_file`](crate::agent_access::is_agent_instruction_file); the
    /// kernel's [`WorkspaceKernel::plan_touches_agent_instructions`] also follows symlinks).
    pub fn touches_agent_instructions(&self) -> bool {
        self.paths()
            .into_iter()
            .any(crate::agent_access::is_agent_instruction_file)
    }

    /// The instruction files among [`Self::paths`], by name.
    pub fn agent_instruction_paths(&self) -> Vec<&Path> {
        self.paths()
            .into_iter()
            .filter(|p| crate::agent_access::is_agent_instruction_file(p))
            .collect()
    }

    /// The note it is about (a rename's new path).
    pub fn note(&self) -> &Path {
        match self {
            PlannedChange::Write { rel_path, .. } => rel_path,
            PlannedChange::Rename { to, .. } => to,
        }
    }
}

impl WorkspaceKernel {
    /// Whether making `plan` would change a file that gives instructions to agents, by name
    /// or through a symlink (see [`Self::writes_agent_instructions`]).
    pub fn plan_touches_agent_instructions(&self, plan: &PlannedChange) -> bool {
        plan.paths()
            .into_iter()
            .any(|p| self.writes_agent_instructions(p))
    }
}

/// A rename's checks done and its link updates gathered, before anything moves.
struct RenamePlan {
    from: PathBuf,
    to: PathBuf,
    case_only: bool,
    new_stem: String,
    retarget: Vec<(PathBuf, Vec<(Range<usize>, PathBuf)>)>,
}

/// Where a new note goes and what it holds, worked out before it is created.
struct CreatePlan {
    wanted: PathBuf,
    /// Its text (from the template, rendered for `now`, or as given).
    text: String,
}

/// The most notes a path search visits.
const PATH_SEARCH_LIMIT: usize = 50_000;
/// The most link problems reported for one text.
const MAX_LINK_ISSUES: usize = 200;
/// The most link problems that get suggestions (each compares a name with every note).
const MAX_SUGGESTED: usize = 20;
/// Longer link targets get no suggestions.
const MAX_SUGGESTED_TARGET: usize = 200;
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
        let matches = self.index.notes_matching(q);
        if matches.len() > 1 {
            return Err(ApiError::Ambiguous {
                query: q.to_owned(),
                matches,
            });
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
            if issues.len() >= MAX_LINK_ISSUES {
                break;
            }
            let ext = Path::new(target).extension().and_then(|e| e.to_str());
            // Files a `[[link]]` may point at that aren't notes, so aren't checked.
            if ext.is_some_and(doc_markdown::embed::is_attachment_extension) {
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
                    let candidates = self.index.notes_matching(target);
                    if exact || candidates.len() <= 1 {
                        continue;
                    }
                    LinkProblem::Ambiguous {
                        resolved_to: resolved,
                        candidates,
                    }
                }
            };
            let suggestions = match &problem {
                LinkProblem::Unresolved
                    if issues.len() >= MAX_SUGGESTED || target.len() > MAX_SUGGESTED_TARGET =>
                {
                    Vec::new()
                }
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
        let want_len = want.chars().count();
        let budget = (want_len / 3).max(2);
        let mut scored: Vec<(usize, PathBuf)> = self
            .index
            .all_notes()
            .into_iter()
            .filter_map(|p| {
                let stem = note_title(&p).to_lowercase();
                let related = stem.contains(&want) || want.contains(&stem);
                // Names whose lengths differ by more than the budget can't be within it.
                if !related && stem.chars().count().abs_diff(want_len) > budget {
                    return None;
                }
                let distance = edit_distance(&want, &stem);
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
        required: bool,
    ) -> Result<(), ApiError> {
        let Some(base) = base_hash.map(str::trim).filter(|b| !b.is_empty()) else {
            return if required {
                Err(ApiError::BaseHashRequired)
            } else {
                Ok(())
            };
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

    /// `rel` (a note path from [`Self::api_note_path`]) checked against the vault's allowed
    /// folders.
    fn api_check_write(&self, rel: &Path) -> Result<(), ApiError> {
        Ok(self.check_agent_write(rel)?)
    }

    /// Put `content` in the note at `rel` (which must exist), as an edit to its open buffer or
    /// a write to disk. Not checked against the allowed folders here: the public operations
    /// check the notes they change (`rel`, as [`Self::api_note_path`] resolved it, which
    /// resolving again leaves as it is), and a rename refuses link updates outside them.
    fn api_put(&mut self, rel: &Path, content: String) -> Result<NoteWrite, ApiError> {
        let root = self.api_root()?;
        let rel = self.agent_rel_path(&root.join(rel))?;
        let write = self.write_agent_text(rel, &content)?;
        Ok(NoteWrite {
            rel_path: write.rel_path,
            before: write.before,
            hash: text_hash(&content),
            buffer_index: write.buffer_index,
            link_issues: self.lint_links(&content),
            after: content,
        })
    }

    /// Replace a note's whole text. `base_hash` (from a read) is required: it guards against
    /// overwriting a change made since.
    pub fn api_write(
        &mut self,
        note: &str,
        content: &str,
        base_hash: Option<&str>,
    ) -> Result<NoteWrite, ApiError> {
        let (rel, _, next) = self.plan_write(note, content, base_hash)?;
        self.api_put(&rel, next)
    }

    /// Add `text` at the end of a note, or at the end of its section under `heading`.
    pub fn api_append(
        &mut self,
        note: &str,
        text: &str,
        heading: Option<&str>,
        base_hash: Option<&str>,
    ) -> Result<NoteWrite, ApiError> {
        let (rel, _, next) = self.plan_append(note, text, heading, base_hash)?;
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
        let (rel, _, next) = self.plan_edit(note, old, new, base_hash)?;
        self.api_put(&rel, next)
    }

    /// The note `note` names, checked for writing, and its text now (checked against
    /// `base_hash`).
    fn note_to_change(
        &self,
        note: &str,
        base_hash: Option<&str>,
        base_required: bool,
    ) -> Result<(PathBuf, String), ApiError> {
        let rel = self.api_note_path(&self.resolve_note_ref(note)?)?;
        self.api_check_write(&rel)?;
        let current = self.api_read(&rel)?;
        self.check_base(&rel, &current, base_hash, base_required)?;
        Ok((rel, current))
    }

    /// What [`Self::api_write`] would do: the note, its text now, and its text after.
    fn plan_write(
        &self,
        note: &str,
        content: &str,
        base_hash: Option<&str>,
    ) -> Result<(PathBuf, String, String), ApiError> {
        let (rel, current) = self.note_to_change(note, base_hash, true)?;
        Ok((rel, current, content.to_owned()))
    }

    /// What [`Self::api_append`] would do.
    fn plan_append(
        &self,
        note: &str,
        text: &str,
        heading: Option<&str>,
        base_hash: Option<&str>,
    ) -> Result<(PathBuf, String, String), ApiError> {
        let (rel, current) = self.note_to_change(note, base_hash, false)?;
        let next = append_to_note(&current, text, heading)?;
        Ok((rel, current, next))
    }

    /// What [`Self::api_edit`] would do.
    fn plan_edit(
        &self,
        note: &str,
        old: &str,
        new: &str,
        base_hash: Option<&str>,
    ) -> Result<(PathBuf, String, String), ApiError> {
        let (rel, current) = self.note_to_change(note, base_hash, false)?;
        let next = replace_exactly_once(&current, old, new)?;
        Ok((rel, current, next))
    }

    /// [`Self::api_write`] worked out, not made: refused for the same reasons.
    pub fn preview_write(
        &self,
        note: &str,
        content: &str,
        base_hash: Option<&str>,
    ) -> Result<PlannedChange, ApiError> {
        let (rel_path, before, after) = self.plan_write(note, content, base_hash)?;
        Ok(PlannedChange::Write {
            rel_path,
            before: Some(before),
            after,
        })
    }

    /// [`Self::api_append`] worked out, not made.
    pub fn preview_append(
        &self,
        note: &str,
        text: &str,
        heading: Option<&str>,
        base_hash: Option<&str>,
    ) -> Result<PlannedChange, ApiError> {
        let (rel_path, before, after) = self.plan_append(note, text, heading, base_hash)?;
        Ok(PlannedChange::Write {
            rel_path,
            before: Some(before),
            after,
        })
    }

    /// [`Self::api_edit`] worked out, not made.
    pub fn preview_edit(
        &self,
        note: &str,
        old: &str,
        new: &str,
        base_hash: Option<&str>,
    ) -> Result<PlannedChange, ApiError> {
        let (rel_path, before, after) = self.plan_edit(note, old, new, base_hash)?;
        Ok(PlannedChange::Write {
            rel_path,
            before: Some(before),
            after,
        })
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
        // Created exactly where, and with exactly the text, the plan (and its preview) says:
        // the checks were made on that path.
        let plan = self.plan_create(name, folder, template, content, now)?;
        let path = self.create_note(&plan.wanted, &plan.text)?;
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

    /// [`Self::api_create`] worked out, not made: where the note would go and its text.
    pub fn preview_create(
        &self,
        name: &str,
        folder: Option<&str>,
        template: Option<&str>,
        content: Option<&str>,
        now: NaiveDateTime,
    ) -> Result<PlannedChange, ApiError> {
        let plan = self.plan_create(name, folder, template, content, now)?;
        Ok(PlannedChange::Write {
            rel_path: plan.wanted,
            before: None,
            after: plan.text,
        })
    }

    fn plan_create(
        &self,
        name: &str,
        folder: Option<&str>,
        template: Option<&str>,
        content: Option<&str>,
        now: NaiveDateTime,
    ) -> Result<CreatePlan, ApiError> {
        self.api_root()?;
        let name = name.trim();
        if name.is_empty() || name.contains(['[', ']', '|', '#', '^']) {
            return Err(ApiError::InvalidPath(name.to_owned()));
        }
        let folder = folder.map(str::trim).filter(|f| !f.is_empty());
        if folder.is_some_and(|f| f.starts_with(['/', '\\']) || Path::new(f).is_absolute()) {
            return Err(ApiError::InvalidPath(folder.unwrap_or_default().to_owned()));
        }
        let dir = folder
            .map(|f| f.trim_end_matches('/'))
            .filter(|f| !f.is_empty())
            .map(PathBuf::from);
        let template = template.map(|t| self.resolve_note_ref(t)).transpose()?;
        // A template may put its notes in its own folder; check where the note will really go.
        let place = match template.as_deref().and_then(|t| self.template_folder(t)) {
            Some(f) if crate::notes::is_root_folder(&f) => PathBuf::new(),
            Some(f) => PathBuf::from(f.trim()),
            None => dir.clone().unwrap_or_default(),
        };
        let wanted = Self::note_path(&place.join(name))?;
        let wanted = self.api_note_path(&wanted)?;
        self.api_check_write(&wanted)?;
        if let Some(existing) = self.index.find_note_ignoring_case(&wanted) {
            return Err(ApiError::Exists(existing));
        }
        // A file the index doesn't have yet (a sync client just wrote it) is there too.
        if self
            .store
            .as_ref()
            .is_some_and(|store| store.read_note(&wanted).is_ok())
        {
            return Err(ApiError::Exists(wanted));
        }
        let text = match &template {
            Some(template) => self.render_template_for(template, name, now)?.text,
            None => match content {
                Some(c) => c.to_owned(),
                None => format!("# {}\n", note_title(&wanted)),
            },
        };
        Ok(CreatePlan { wanted, text })
    }

    /// Quick capture for an API caller: [`Self::append_capture`], refused when the capture note
    /// is outside the vault's allowed folders.
    pub fn api_capture(&mut self, text: &str, now: NaiveDateTime) -> Result<NoteCapture, ApiError> {
        let path = self.capture_note_path(now)?;
        if self.agent_writes_limited() {
            let rel = self.api_note_path(&path)?;
            self.api_check_write(&rel)?;
        }
        let before = self
            .existing_note(&path)
            .and_then(|p| self.current_text(&p).ok());
        let outcome = self.append_capture(text, now)?;
        // (`preview_capture` works the same out without writing.)
        let after = self.current_text(&outcome.path).unwrap_or_default();
        Ok(NoteCapture {
            before: if outcome.created { None } else { before },
            path: outcome.path,
            created: outcome.created,
            after,
        })
    }

    /// [`Self::api_capture`] worked out, not made: the capture note and its text after (a
    /// note that doesn't exist yet shows as created).
    pub fn preview_capture(
        &self,
        text: &str,
        now: NaiveDateTime,
    ) -> Result<PlannedChange, ApiError> {
        let path = self.capture_note_path(now)?;
        if self.agent_writes_limited() {
            let rel = self.api_note_path(&path)?;
            self.api_check_write(&rel)?;
        }
        let (before, after) = self.capture_texts(text, now)?;
        Ok(PlannedChange::Write {
            rel_path: path,
            before,
            after,
        })
    }

    /// Move a note to `to` (a vault path; a bare name keeps the folder) and rewrite every
    /// `[[link]]` that pointed at it, keeping each link's heading and alias. Links to other
    /// notes that the new name would take over are rewritten to keep pointing where they did.
    ///
    /// Everything that could refuse the rename is checked before the file moves; once it has
    /// moved, a note whose links can't be rewritten is reported in `failed`, not as an error.
    pub fn api_rename(&mut self, note: &str, to: &str) -> Result<NoteRename, ApiError> {
        let RenamePlan {
            from,
            to,
            case_only,
            new_stem,
            retarget,
        } = self.plan_rename(note, to)?;
        if to == from {
            return Ok(NoteRename {
                link: self.note_link(&from, None, None)?,
                to: from.clone(),
                from,
                updated: Vec::new(),
                failed: Vec::new(),
            });
        }
        let to = if case_only {
            let temp = (1..)
                .map(|n| from.with_file_name(format!("{new_stem} (renaming {n}).md")))
                .find(|p| self.index.find_note_ignoring_case(p).is_none())
                .expect("some name is free");
            let temp = self.rename_entry(&from, &temp)?;
            match self.rename_entry(&temp, &to) {
                Ok(to) => to,
                Err(e) => {
                    let _ = self.rename_entry(&temp, &from);
                    return Err(e.into());
                }
            }
        } else {
            self.rename_entry(&from, &to)?
        };
        let Some(target) = self.index.link_target_for(&to) else {
            // No link can name it there (`x.md.md` beside `x.md`, …): put it back.
            let _ = self.rename_entry(&to, &from);
            return Err(ApiError::InvalidPath(normalize_slash_path(&to)));
        };

        let mut updated = Vec::new();
        let mut failed = Vec::new();
        for (source, links) in retarget {
            let source = if source == from { to.clone() } else { source };
            let Ok(text) = self.current_text(&source) else {
                continue;
            };
            let Some(next) = retargeted_text(&self.index, &text, &links, &from, &to) else {
                continue;
            };
            match self.api_put(&source, next) {
                Ok(w) => updated.push(w),
                Err(e) => failed.push((source, e.to_string())),
            }
        }
        Ok(NoteRename {
            link: wikilink_text(&target, None, None).unwrap_or_default(),
            from,
            to,
            updated,
            failed,
        })
    }

    /// [`Self::api_rename`] worked out, not made: where the note would go, and the notes
    /// whose links would be rewritten (the moved note itself left out).
    pub fn preview_rename(&self, note: &str, to: &str) -> Result<PlannedChange, ApiError> {
        let plan = self.plan_rename(note, to)?;
        let mut links_in = Vec::new();
        if plan.to != plan.from && !plan.retarget.is_empty() {
            let mut moved = self.index.clone();
            moved.rename_prefix(&plan.from, &plan.to);
            for (source, links) in &plan.retarget {
                if *source == plan.from {
                    continue;
                }
                let changes = self.current_text(source).is_ok_and(|text| {
                    retargeted_text(&moved, &text, links, &plan.from, &plan.to).is_some()
                });
                if changes {
                    links_in.push(source.clone());
                }
            }
        }
        Ok(PlannedChange::Rename {
            from: plan.from,
            to: plan.to,
            links_in,
        })
    }

    /// Everything that could refuse a rename, checked, and its link updates gathered.
    fn plan_rename(&self, note: &str, to: &str) -> Result<RenamePlan, ApiError> {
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
        let requested = Self::note_path(&to)?;
        let confined = self.api_note_path(&requested)?;
        // Both ends inside the allowed folders: moving a note out of them is changing a note
        // outside them, and moving one in would let an agent take any note. (The end checked
        // again below is the one the move really uses.)
        self.api_check_write(&from)?;
        self.api_check_write(&confined)?;
        let lower = |p: &Path| normalize_slash_path(p).to_lowercase();
        // Only the case changes: on a case-insensitive disk `to` *is* `from`, so it moves
        // through a temporary name.
        let case_only = lower(&requested) == lower(&from) && requested != from;
        // The folder keeps its name on disk where it is the same folder (`NOTES/` for
        // `notes/` on macOS and Windows): only the note's own name changes case.
        let requested = match (requested.parent(), from.parent(), requested.file_name()) {
            (Some(rp), Some(fp), Some(name)) if case_only && rp != fp && self.same_dir(rp, fp) => {
                fp.join(name)
            }
            _ => requested,
        };
        let to = if case_only { requested } else { confined };
        self.api_check_write(&to)?;
        if to == from {
            return Ok(RenamePlan {
                to: from.clone(),
                from,
                case_only,
                new_stem: String::new(),
                retarget: Vec::new(),
            });
        }
        if !case_only && let Some(existing) = self.index.find_note_ignoring_case(&to) {
            return Err(ApiError::Exists(existing));
        }

        // Before the move: each link to the note, and each link to a note with the new name
        // (which the moved note might take over), with the note it means.
        let new_stem = note_title(&to);
        let mut watched: BTreeSet<PathBuf> = self
            .index
            .notes_with_stem(&new_stem)
            .iter()
            .cloned()
            .collect();
        watched.insert(from.clone());
        let mut sources: BTreeSet<PathBuf> = watched
            .iter()
            .flat_map(|w| self.index.backlinks_for(w))
            .map(|b| b.source_path)
            .collect();
        // Backlinks leave out embeds (`![[Note]]`), which must follow the note too.
        sources.extend(
            self.index
                .note_connections()
                .filter(|c| {
                    c.embeds.iter().any(|t| {
                        self.index
                            .resolve_wikilink(t)
                            .is_some_and(|m| watched.contains(&m))
                    })
                })
                .map(|c| c.rel_path.to_path_buf()),
        );
        sources.insert(from.clone());
        let mut retarget: Vec<(PathBuf, Vec<(Range<usize>, PathBuf)>)> = Vec::new();
        for source in &sources {
            let Ok(text) = self.current_text(source) else {
                continue;
            };
            let links: Vec<_> = parse_wikilinks(&text)
                .into_iter()
                .filter(|l| !l.target.trim().is_empty())
                .filter_map(|l| {
                    let meant = self.index.resolve_wikilink(&l.target)?;
                    watched.contains(&meant).then_some((l.byte_range, meant))
                })
                .collect();
            if links.is_empty() {
                continue;
            }
            // A note that can't take the edit would leave its links broken: refuse now.
            if let Some(idx) = self.buffers.position_by_path(source)
                && self.buffers.buffers[idx].conflict_on_disk
                && links.iter().any(|(_, m)| *m == from)
            {
                return Err(ApiError::DiskConflict(source.clone()));
            }
            retarget.push((source.clone(), links));
        }
        self.refuse_link_updates_outside(&from, &to, &retarget)?;
        Ok(RenamePlan {
            from,
            to,
            case_only,
            new_stem,
            retarget,
        })
    }

    /// When writes are limited to the allowed folders: refuse a rename of `from` to `to`
    /// whose link updates (`retarget`, gathered before the move) would change a note outside
    /// them. Links pointing at the moved note count, and so do links the new name would take
    /// over (`[[Stem]]` elsewhere, kept pointing where it did). Which notes really change is
    /// worked out on a copy of the index with the move made, so a rename that leaves every
    /// outside note as it is goes ahead.
    fn refuse_link_updates_outside(
        &self,
        from: &Path,
        to: &Path,
        retarget: &[(PathBuf, Vec<(Range<usize>, PathBuf)>)],
    ) -> Result<(), ApiError> {
        if !self.agent_writes_limited() {
            return Ok(());
        }
        let outside: Vec<&(PathBuf, Vec<(Range<usize>, PathBuf)>)> = retarget
            .iter()
            .filter(|(source, _)| source != from && self.check_agent_write(source).is_err())
            .collect();
        if outside.is_empty() {
            return Ok(());
        }
        let mut moved = self.index.clone();
        moved.rename_prefix(from, to);
        let notes: Vec<PathBuf> = outside
            .into_iter()
            .filter(|(source, links)| {
                self.current_text(source)
                    .is_ok_and(|text| retargeted_text(&moved, &text, links, from, to).is_some())
            })
            .map(|(source, _)| source.clone())
            .collect();
        if notes.is_empty() {
            return Ok(());
        }
        Err(ApiError::LinksOutside {
            notes,
            folders: self.agent_write_folder_names(),
        })
    }

    /// Whether two vault folders are one folder on disk (names differing only in case on a
    /// file system that ignores case). `false` when unsure.
    fn same_dir(&self, a: &Path, b: &Path) -> bool {
        let Some(store) = self.store.as_ref() else {
            return false;
        };
        let Some(root) = store.root_path() else {
            return false;
        };
        let abs = |p: &Path| -> Option<PathBuf> {
            if p.as_os_str().is_empty() {
                Some(root.to_path_buf())
            } else {
                store.resolve_safe(p).ok()
            }
        };
        let (Some(a), Some(b)) = (abs(a), abs(b)) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            match (std::fs::metadata(a), std::fs::metadata(b)) {
                (Ok(ma), Ok(mb)) => ma.is_dir() && ma.dev() == mb.dev() && ma.ino() == mb.ino(),
                _ => false,
            }
        }
        #[cfg(not(unix))]
        {
            match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
                (Ok(x), Ok(y)) => x == y,
                _ => false,
            }
        }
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

/// `text` with its `links` (byte range, the note each meant before `from` moved to `to`)
/// rewritten to keep meaning that note, resolved against `index` (with the move made); `None`
/// if nothing in it changes.
fn retargeted_text(
    index: &crate::index::VaultIndex,
    text: &str,
    links: &[(Range<usize>, PathBuf)],
    from: &Path,
    to: &Path,
) -> Option<String> {
    let mut targets: HashMap<PathBuf, Option<String>> = HashMap::new();
    for (_, meant) in links {
        let meant = if meant == from { to } else { meant };
        if !targets.contains_key(meant) {
            targets.insert(meant.to_path_buf(), index.link_target_for(meant));
        }
    }
    let (next, n) = retarget_wikilinks(text, |l| {
        let (_, meant) = links.iter().find(|(r, _)| *r == l.byte_range)?;
        let meant = if meant == from { to } else { meant };
        // Still pointing where it meant to (a case-only rename, an untouched note).
        if index.resolve_wikilink(&l.target).as_deref() == Some(meant) {
            return None;
        }
        targets.get(meant).cloned().flatten()
    });
    (n > 0 && next != text).then_some(next)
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
        // A whole-note write needs a real hash: none, or blank, is refused.
        for blank in [None, Some(""), Some("   ")] {
            assert_eq!(
                k.api_write("Note.md", "new\n", blank).unwrap_err(),
                ApiError::BaseHashRequired
            );
        }
        let w = k.api_write("Note.md", "new\n", Some(&w.hash)).unwrap();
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

    /// Each write's preview is what the write then does, and changes nothing itself.
    #[test]
    fn previews_match_the_writes_and_change_nothing() {
        let (dir, mut k) = kernel_with(&[
            ("Log.md", "# Log\n"),
            ("Ideas.md", "Self: [[Ideas]]\n"),
            ("A.md", "[[Ideas]] and [[Other]]\n"),
            ("Templates/Meeting.md", "# {{title}}\n\nAgenda\n"),
            ("Other.md", ""),
        ]);
        let read = |rel: &str| fs::read_to_string(dir.path().join(rel)).ok();
        let write_of = |w: &NoteWrite| PlannedChange::Write {
            rel_path: w.rel_path.clone(),
            before: w.before.clone(),
            after: w.after.clone(),
        };

        let preview = k.preview_append("Log", "- one", None, None).unwrap();
        assert_eq!(read("Log.md").as_deref(), Some("# Log\n"));
        assert_eq!(
            preview,
            write_of(&k.api_append("Log", "- one", None, None).unwrap())
        );

        let preview = k.preview_edit("Log", "one", "two", None).unwrap();
        assert_eq!(
            preview,
            write_of(&k.api_edit("Log", "one", "two", None).unwrap())
        );

        let hash = text_hash(&k.api_read(&p("Log.md")).unwrap());
        let preview = k.preview_write("Log", "new\n", Some(&hash)).unwrap();
        assert!(!preview.is_no_op());
        assert_eq!(
            preview,
            write_of(&k.api_write("Log", "new\n", Some(&hash)).unwrap())
        );
        assert!(matches!(
            k.preview_write("Log", "x", Some(&hash)),
            Err(ApiError::Conflict { .. })
        ));
        assert!(matches!(
            k.preview_edit("Log", "absent", "x", None),
            Err(ApiError::Edit(_))
        ));

        let preview = k
            .preview_create("Standup", None, Some("Meeting"), None, now())
            .unwrap();
        assert!(read("Standup.md").is_none());
        let created = k
            .api_create("Standup", None, Some("Meeting"), None, now())
            .unwrap();
        assert_eq!(preview, write_of(&created));
        assert!(matches!(
            k.preview_create("Standup", None, None, None, now()),
            Err(ApiError::Exists(_))
        ));

        let preview = k.preview_capture("call Ann", now()).unwrap();
        let PlannedChange::Write {
            rel_path, after, ..
        } = &preview
        else {
            panic!("{preview:?}");
        };
        assert!(read(&normalize_slash_path(rel_path)).is_none());
        k.api_capture("call Ann", now()).unwrap();
        assert_eq!(
            read(&normalize_slash_path(rel_path)).as_deref(),
            Some(after.as_str())
        );
        let preview = k.preview_capture("again", now()).unwrap();
        let PlannedChange::Write {
            rel_path, after, ..
        } = preview
        else {
            panic!();
        };
        let outcome = k.api_capture("again", now()).unwrap();
        assert_eq!((outcome.path, outcome.after), (rel_path, after));

        let preview = k.preview_rename("Ideas", "Archive/Old ideas").unwrap();
        assert_eq!(
            preview,
            PlannedChange::Rename {
                from: p("Ideas.md"),
                to: p("Archive/Old ideas.md"),
                links_in: vec![p("A.md")],
            }
        );
        assert!(read("Ideas.md").is_some(), "nothing moved");
        let r = k.api_rename("Ideas", "Archive/Old ideas").unwrap();
        assert_eq!(r.to, p("Archive/Old ideas.md"));
        assert!(
            k.preview_rename("Old ideas", "Old ideas")
                .unwrap()
                .is_no_op()
        );
    }

    #[test]
    fn planned_changes_know_when_they_touch_agent_instructions() {
        let write = |rel: &str| PlannedChange::Write {
            rel_path: p(rel),
            before: None,
            after: "x".into(),
        };
        assert!(write("CLAUDE.md").touches_agent_instructions());
        assert!(write("skills/x/SKILL.md").touches_agent_instructions());
        assert!(!write("Notes/Plan.md").touches_agent_instructions());
        let rename = |from: &str, to: &str, links_in: &[&str]| PlannedChange::Rename {
            from: p(from),
            to: p(to),
            links_in: links_in.iter().map(|l| p(l)).collect(),
        };
        assert!(rename("Plan.md", "GEMINI.md", &[]).touches_agent_instructions());
        assert!(rename("AGENTS.md", "Old.md", &[]).touches_agent_instructions());
        assert!(rename("Plan.md", "Ideas.md", &["A.md", "CLAUDE.md"]).touches_agent_instructions());
        assert!(!rename("Plan.md", "Ideas.md", &["A.md"]).touches_agent_instructions());
    }

    /// What a preview shows is where (and what) the write then makes, in the cases where the
    /// two used to take different paths.
    #[test]
    fn previews_and_writes_agree_on_template_folders_and_unindexed_files() {
        let (dir, mut k) = kernel_with(&[(
            "Templates/Meeting.md",
            "---\ntemplate-folder: \" Meetings \"\n---\n# {{title}}\n",
        )]);
        let preview = k
            .preview_create("Standup", None, Some("Meeting"), None, now())
            .unwrap();
        let created = k
            .api_create("Standup", None, Some("Meeting"), None, now())
            .unwrap();
        assert_eq!(preview.note(), created.rel_path.as_path());

        // The inbox is on disk but not indexed yet (a sync client just wrote it).
        k.config.notes.inbox_note = p("Inbox.md");
        fs::write(dir.path().join("Inbox.md"), "# Inbox\n- earlier\n").unwrap();
        let preview = k.preview_capture("call Ann", now()).unwrap();
        let PlannedChange::Write { before, after, .. } = &preview else {
            panic!("{preview:?}");
        };
        assert_eq!(before.as_deref(), Some("# Inbox\n- earlier\n"));
        let outcome = k.api_capture("call Ann", now()).unwrap();
        assert_eq!(&outcome.after, after);

        // A note file the index doesn't have yet isn't proposed as new.
        fs::write(dir.path().join("Fresh.md"), "x\n").unwrap();
        assert!(matches!(
            k.preview_create("Fresh", None, None, None, now()),
            Err(ApiError::Exists(_))
        ));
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
    fn a_rename_that_cannot_finish_leaves_everything_as_it_was() {
        // In a folder a link can't name, a shared name has no link: refused before moving.
        let (dir, mut k) = kernel_with(&[
            ("C#/Old.md", ""),
            ("Elsewhere/New.md", ""),
            ("A.md", "[[Old]]\n"),
        ]);
        assert!(matches!(
            k.api_rename("Old", "New"),
            Err(ApiError::InvalidPath(_))
        ));
        assert!(dir.path().join("C#/Old.md").exists());
        assert!(!dir.path().join("C#/New.md").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("A.md")).unwrap(),
            "[[Old]]\n"
        );
        // A unique name is fine there: the link only needs the name.
        let r = k.api_rename("Old", "Fresh").unwrap();
        assert_eq!(r.link, "[[Fresh]]");
        assert_eq!(
            fs::read_to_string(dir.path().join("A.md")).unwrap(),
            "[[Fresh]]\n"
        );
        assert_eq!(
            k.note_link(&p("C#/Fresh.md"), None, None).unwrap(),
            "[[Fresh]]"
        );

        // A linking note in conflict with the disk can't take the edit: refused before moving.
        let (dir, mut k) = kernel_with(&[("Old.md", ""), ("B.md", "[[Old]]\n")]);
        let idx = k.open_note(&p("B.md")).unwrap();
        k.buffers.buffers[idx].conflict_on_disk = true;
        assert_eq!(
            k.api_rename("Old", "New").unwrap_err(),
            ApiError::DiskConflict(p("B.md"))
        );
        assert!(dir.path().join("Old.md").exists());
    }

    #[test]
    fn a_rename_does_not_take_over_other_notes_links() {
        let (dir, mut k) = kernel_with(&[
            ("Deep/Foo.md", ""),
            ("X/Old.md", ""),
            ("A.md", "[[Foo]] [[Old#A#B]] [[Foo|f]]\n"),
        ]);
        let r = k.api_rename("Old", "Foo").unwrap();
        assert_eq!(r.to, p("X/Foo.md"));
        assert!(r.failed.is_empty());
        let text = fs::read_to_string(dir.path().join("A.md")).unwrap();
        assert_eq!(text, "[[Deep/Foo]] [[X/Foo#A#B]] [[Deep/Foo|f]]\n");
        for l in parse_wikilinks(&text) {
            assert!(k.index.resolve_wikilink(&l.target).is_some());
        }
        assert_eq!(k.index.resolve_wikilink("Deep/Foo"), Some(p("Deep/Foo.md")));
    }

    #[test]
    fn a_rename_rewrites_embeds_in_notes_with_no_other_link() {
        let (dir, mut k) = kernel_with(&[("Ideas.md", "# Ideas\n"), ("B.md", "![[Ideas]]\n")]);
        let r = k.api_rename("Ideas", "Archive/Old").unwrap();
        assert_eq!(r.to, p("Archive/Old.md"));
        assert_eq!(
            fs::read_to_string(dir.path().join("B.md")).unwrap(),
            "![[Old]]\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_case_only_rename_keeps_the_folder_as_it_is_on_disk() {
        let (dir, mut k) = kernel_with(&[("notes/old.md", "")]);
        // On a disk that ignores case (macOS, Windows) `NOTES` already is `notes`; elsewhere a
        // link to it stands in for that.
        if !dir.path().join("NOTES").exists() {
            std::os::unix::fs::symlink(dir.path().join("notes"), dir.path().join("NOTES")).unwrap();
        }
        let r = k.api_rename("notes/old.md", "NOTES/Old.md").unwrap();
        assert_eq!(r.to, p("notes/Old.md"));
        assert!(dir.path().join("notes/Old.md").exists());
        assert!(k.index.contains_note(&p("notes/Old.md")));
    }

    #[test]
    fn a_rename_can_change_only_the_case() {
        let (dir, mut k) = kernel_with(&[("notes/old.md", ""), ("A.md", "[[old]]\n")]);
        let r = k.api_rename("old", "Old").unwrap();
        assert_eq!(r.to, p("notes/Old.md"));
        let names: Vec<_> = fs::read_dir(dir.path().join("notes"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, ["Old.md"]);
        // `[[old]]` still finds it; nothing needed rewriting.
        assert_eq!(
            fs::read_to_string(dir.path().join("A.md")).unwrap(),
            "[[old]]\n"
        );
    }

    #[test]
    fn paths_and_suffixes_shared_by_notes_are_ambiguous() {
        let (_dir, k) = kernel_with(&[("x/a/Foo.md", ""), ("y/a/Foo.md", ""), ("Rel 1.3.md", "")]);
        assert!(matches!(
            k.resolve_note_ref("a/Foo"),
            Err(ApiError::Ambiguous { .. })
        ));
        assert!(matches!(
            k.resolve_note_ref("foo.MD"),
            Err(ApiError::Ambiguous { .. })
        ));
        assert_eq!(k.resolve_note_ref("x/a/Foo").unwrap(), p("x/a/Foo.md"));
        let issues =
            k.lint_links("[[a/Foo]] [[Foo.MD]] [[x/a/Foo]] [[pic.png]] ![[Rel 1.3]] ![[Rel 1.4]]");
        let raws: Vec<_> = issues.iter().map(|i| i.raw.as_str()).collect();
        assert_eq!(raws, ["[[a/Foo]]", "[[Foo.MD]]", "![[Rel 1.4]]"]);
    }

    #[test]
    fn many_broken_links_are_checked_quickly() {
        let files: Vec<(String, String)> = (0..2000)
            .map(|i| (format!("n/Note {i}.md"), String::new()))
            .collect();
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let (_dir, k) = kernel_with(&refs);
        let text: String = (0..1000)
            .map(|i| format!("[[Missing thing {i}]]\n"))
            .collect();
        let start = std::time::Instant::now();
        let issues = k.lint_links(&text);
        assert_eq!(issues.len(), MAX_LINK_ISSUES);
        assert!(issues[MAX_SUGGESTED].suggestions.is_empty());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_template_folder_is_where_existing_notes_are_looked_for() {
        let (_dir, mut k) = kernel_with(&[
            ("Competitors/Acme.md", ""),
            (
                "Templates/Comp.md",
                "---\ntemplate-folder: Competitors\n---\n# {{title}}\n",
            ),
        ]);
        assert!(matches!(
            k.api_create("acme", None, Some("Comp"), None, now()),
            Err(ApiError::Exists(_))
        ));
        assert!(matches!(
            k.api_create("x", Some("/tmp"), None, None, now()),
            Err(ApiError::InvalidPath(_))
        ));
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

    #[test]
    fn allowed_folders_limit_every_api_write() {
        let (dir, mut k) =
            kernel_with(&[("Drafts/A.md", "# A\n"), ("Notes/B.md", "# B\nsee [[A]]\n")]);
        let root = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_agent_write_folders_for(&root, vec!["Drafts".into()]);
        let refused = |r: Result<NoteWrite, ApiError>| matches!(r, Err(ApiError::NotAllowed { ref folders, .. }) if folders == &["Drafts".to_owned()]);
        assert!(k.api_append("A", "- ok", None, None).is_ok());
        assert!(refused(k.api_append("B", "- no", None, None)));
        assert!(refused(k.api_edit("B", "# B", "# C", None)));
        let hash = text_hash(&k.api_read(&p("Notes/B.md")).unwrap());
        assert!(refused(k.api_write("B", "x", Some(&hash))));
        assert!(
            k.api_create("New", Some("Drafts/Sub"), None, None, now())
                .is_ok()
        );
        assert!(refused(k.api_create(
            "New",
            Some("Notes"),
            None,
            None,
            now()
        )));
        assert!(refused(k.api_create("Top", None, None, None, now())));
        assert!(
            k.api_create("x", Some("Drafts/../Notes"), None, None, now())
                .is_err()
        );
        // A rename needs both ends inside.
        assert!(matches!(
            k.api_rename("B", "Drafts/B"),
            Err(ApiError::NotAllowed { .. })
        ));
        assert!(matches!(
            k.api_rename("A", "Notes/A"),
            Err(ApiError::NotAllowed { .. })
        ));
        // Inside, but a note outside links to it: its link would be rewritten, so refused.
        match k.api_rename("A", "Drafts/Renamed") {
            Err(ApiError::LinksOutside { notes, folders }) => {
                assert_eq!(notes, [p("Notes/B.md")]);
                assert_eq!(folders, ["Drafts".to_owned()]);
            }
            other => panic!("{other:?}"),
        }
        assert!(dir.path().join("Drafts/A.md").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("Notes/B.md")).unwrap(),
            "# B\nsee [[A]]\n"
        );
        assert!(!dir.path().join("Notes/New.md").exists());
        assert!(!dir.path().join("Top.md").exists());
        // Capture goes to the inbox, at the top: outside.
        assert!(matches!(
            k.api_capture("idea", now()),
            Err(ApiError::NotAllowed { .. })
        ));
        k.config.notes.inbox_note = p("Drafts/Inbox.md");
        assert!(k.api_capture("idea", now()).is_ok());
    }

    #[test]
    fn a_rename_that_touches_no_outside_note_goes_ahead() {
        let (dir, mut k) = kernel_with(&[
            ("Drafts/A.md", "# A\n"),
            ("Drafts/Index.md", "see [[A]]\n"),
            ("Notes/B.md", "# B\nsee [[Other]]\n"),
            ("Notes/Other.md", "# Other\n"),
        ]);
        let root = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_agent_write_folders_for(&root, vec!["Drafts".into()]);
        let r = k.api_rename("A", "Drafts/Final").unwrap();
        assert_eq!(r.to, p("Drafts/Final.md"));
        assert_eq!(r.updated.len(), 1);
        assert_eq!(
            fs::read_to_string(dir.path().join("Drafts/Index.md")).unwrap(),
            "see [[Final]]\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("Notes/B.md")).unwrap(),
            "# B\nsee [[Other]]\n"
        );
    }

    /// Reviewers' repro: renaming `Drafts/X` to `Drafts/Secret` would rewrite `[[Secret]]` in
    /// `Private/Diary` (to keep it pointing at `Private/Secret`), a note that never linked to X.
    #[test]
    fn a_rename_that_takes_over_a_name_used_outside_is_refused() {
        let (dir, mut k) = kernel_with(&[
            ("Drafts/X.md", "# X\n"),
            ("Private/Secret.md", "# Secret\n"),
            ("Private/Diary.md", "see [[Secret]]\n"),
        ]);
        let root = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_agent_write_folders_for(&root, vec!["Drafts".into()]);
        let err = k.api_rename("X", "Drafts/Secret").unwrap_err();
        match &err {
            ApiError::LinksOutside { notes, .. } => assert_eq!(notes, &[p("Private/Diary.md")]),
            other => panic!("{other:?}"),
        }
        assert!(err.to_string().contains("Private/Diary.md"), "{err}");
        assert_eq!(
            fs::read_to_string(dir.path().join("Private/Diary.md")).unwrap(),
            "see [[Secret]]\n"
        );
        assert!(dir.path().join("Drafts/X.md").exists());
        // Anywhere: the same rename goes ahead and keeps the diary's link where it was.
        k.config
            .set_agent_write_scope_for(&root, doc_storage::config::WriteScope::Anywhere);
        k.api_rename("X", "Drafts/Secret").unwrap();
        assert_ne!(
            fs::read_to_string(dir.path().join("Private/Diary.md")).unwrap(),
            "see [[Secret]]\n"
        );
    }

    /// Reviewer's repro: a case-only rename on a disk that keeps case moves the note to
    /// `drafts/`, another folder: the end checked is the one used.
    #[test]
    fn a_case_only_rename_out_of_the_folders_is_refused() {
        let (dir, mut k) = kernel_with(&[("Drafts/Plan.md", "# Plan\n")]);
        let root = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_agent_write_folders_for(&root, vec!["Drafts".into()]);
        let result = k.api_rename("Drafts/Plan", "drafts/plan");
        let case_sensitive = !dir.path().join("drafts/Plan.md").exists();
        if case_sensitive {
            assert!(
                matches!(result, Err(ApiError::NotAllowed { .. })),
                "{result:?}"
            );
            assert!(dir.path().join("Drafts/Plan.md").exists());
            assert!(!dir.path().join("drafts").exists());
        } else {
            // One folder on this disk: only the note's name changes case, inside Drafts.
            assert_eq!(result.unwrap().to, p("Drafts/plan.md"));
        }
    }

    #[test]
    fn capture_to_a_daily_note_outside_the_folders_is_refused() {
        let (dir, mut k) = kernel_with(&[("Drafts/A.md", "# A\n")]);
        let root = k.vault_root().unwrap().to_path_buf();
        k.config
            .set_agent_write_folders_for(&root, vec!["Drafts".into()]);
        k.config.notes.capture_target = doc_storage::config::CaptureTarget::DailyNote;
        assert!(matches!(
            k.api_capture("idea", now()),
            Err(ApiError::NotAllowed { .. })
        ));
        let daily = k.capture_note_path(now()).unwrap();
        assert!(!dir.path().join(&daily).exists());
    }
}
