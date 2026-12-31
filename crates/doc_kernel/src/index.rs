use doc_markdown::{
    LinkBase, note_link_candidates, parse_external_links, parse_markdown_note_links,
    parse_note_metadata, parse_wikilinks,
};
use doc_storage::{Result, VaultStore, normalize_slash_path, note_title};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How a link between notes is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LinkKind {
    /// `[[Other]]`: found by name, anywhere in the vault.
    #[default]
    Wiki,
    /// `[text](Other.md)`: a path, beside the linking note first, then from the vault's top
    /// (see [`doc_markdown::note_link_candidates`]).
    Markdown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingLink {
    /// What the link names: a wikilink's target, or a Markdown link's path (decoded).
    pub raw_target: String,
    pub kind: LinkKind,
    pub alias: Option<String>,
    pub heading: Option<String>,
    pub resolved_path: Option<PathBuf>,
    pub line: usize,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacklinkEntry {
    pub source_path: PathBuf,
    pub source_title: String,
    pub line: usize,
    pub snippet: String,
    pub raw_link: String,
}

#[derive(Debug, Clone)]
struct NoteEntry {
    rel_path: PathBuf,
    slash_lower: String,
    stem_lower: String,
    title: String,
    raw_links: Vec<RawLinkRef>,
    /// Targets of `![[embeds]]` (notes or attachments; only notes count as connections).
    embeds: Vec<String>,
    /// Links out to the web, in order.
    web_links: Vec<WebLinkRef>,
    /// Targets in `VaultIndex::backlinks` that currently hold entries emitted by this note.
    resolved_targets: HashSet<PathBuf>,
    /// Normalized lowercase `#tags` (both YAML frontmatter & inline body tags).
    tags: HashSet<String>,
    /// Parsed YAML frontmatter properties for this note.
    frontmatter: BTreeMap<String, serde_json::Value>,
    /// When the note last changed: its file time when the index was built, then the time of
    /// the last upsert that changed its text.
    modified: Option<SystemTime>,
    /// How many words the note has.
    words: usize,
    /// Hash of the indexed text: tells a real change from a re-read, and recognises the
    /// note under a new name.
    content_hash: [u8; 32],
}

/// A link from a note to a web page (see [`doc_markdown::parse_external_links`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebLinkRef {
    pub url: String,
    /// The link's text, when it has one.
    pub text: Option<String>,
    pub line: usize,
}

/// Everything one indexed note connects to, as written (wikilink targets are not resolved).
#[derive(Debug, Clone, Copy)]
pub struct NoteConnections<'a> {
    pub rel_path: &'a Path,
    pub title: &'a str,
    pub tags: &'a HashSet<String>,
    pub frontmatter: &'a BTreeMap<String, serde_json::Value>,
    links: &'a [RawLinkRef],
    pub embeds: &'a [String],
    pub web_links: &'a [WebLinkRef],
}

impl<'a> NoteConnections<'a> {
    /// The targets of the note's links to notes (not embeds), as written, each with how it
    /// is written: a `[[link]]`'s target, or a Markdown link's decoded path.
    pub fn link_targets(&self) -> impl Iterator<Item = (&'a str, LinkKind)> + 'a {
        self.links.iter().map(|l| (l.target.as_str(), l.kind))
    }
}

#[derive(Debug, Clone)]
struct RawLinkRef {
    /// A wikilink's target, or a Markdown link's decoded path.
    target: String,
    kind: LinkKind,
    /// Where it starts in the note's text (orders the two kinds as written).
    start: usize,
    alias: Option<String>,
    heading: Option<String>,
    line: usize,
    snippet: String,
    raw: String,
}

/// Incremental Obsidian-style link, backlink, and tag graph index.
///
/// Editing an existing note updates backlinks in `O(links_in_note)` by diffing only the edited
/// note's outgoing edges, instead of rescanning the entire vault on every keystroke.
#[derive(Debug, Default, Clone)]
pub struct VaultIndex {
    notes: HashMap<PathBuf, NoteEntry>,
    /// Exact lowercase slash-path -> canonical `rel_path` (O(1) resolution).
    by_slash_lower: HashMap<String, PathBuf>,
    /// Lowercase stem -> sorted candidate paths (shortest first) (O(1) stem resolution).
    by_stem_lower: HashMap<String, Vec<PathBuf>>,
    /// Reverse backlinks index: `target_rel_path` -> sorted incoming [`BacklinkEntry`] list.
    backlinks: HashMap<PathBuf, Vec<BacklinkEntry>>,
    /// Reverse tag index: lowercase tag -> set of notes containing that tag.
    by_tag: HashMap<String, HashSet<PathBuf>>,
    /// Goes up whenever a note is added, removed or renamed, or its properties or tags change;
    /// see [`VaultIndex::properties_generation`].
    properties_generation: u64,
    /// Goes up when a note's `modified` time moves to another minute; see
    /// [`VaultIndex::modified_generation`].
    modified_generation: u64,
    /// Goes up when what notes connect to changes; see [`VaultIndex::links_generation`].
    links_generation: u64,
    /// Goes up on any change to the notes at all; see [`VaultIndex::generation`].
    generation: u64,
}

/// A note as a list of recent notes shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentNote {
    pub rel_path: PathBuf,
    /// File stem.
    pub title: String,
    pub modified: Option<SystemTime>,
    pub words: usize,
}

/// What a property table can see of one indexed note.
#[derive(Debug, Clone, Copy)]
pub struct NoteProperties<'a> {
    pub rel_path: &'a Path,
    /// File stem.
    pub title: &'a str,
    /// Lowercase, without `#`; from front matter and the body.
    pub tags: &'a HashSet<String>,
    pub frontmatter: &'a BTreeMap<String, serde_json::Value>,
    pub modified: Option<SystemTime>,
}

impl VaultIndex {
    pub fn build_from_store(store: &dyn VaultStore) -> Result<Self> {
        let mut index = Self::default();
        let files = store.list_markdown_files()?;
        for rel_path in files {
            if let Ok((content, _)) = store.read_note(&rel_path) {
                let modified = store.modified_time(&rel_path);
                index.insert_note_raw(rel_path.clone(), &content);
                if let Some(entry) = index.notes.get_mut(&rel_path) {
                    entry.modified = modified;
                }
            }
        }
        index.rebuild_lookup_maps();
        index.rebuild_all_backlinks();
        index.properties_generation = next_generation();
        index.generation = next_generation();
        index.links_generation = next_generation();
        Ok(index)
    }

    /// Incrementally upsert a note's wikilinks, backlinks, and tags.
    ///
    /// - **Existing note (hot typing path):** `O(edges_of_note)` — diffs only this note's
    ///   outgoing backlinks and tags without touching any other note in the vault.
    /// - **Newly added note:** Updates lookup maps and re-resolves backlinks so previously
    ///   unresolved links pointing to this new note become live immediately.
    pub fn upsert_note(&mut self, rel_path: PathBuf, content: &str) {
        let existed = self.notes.contains_key(&rel_path);
        let links_before = self.notes.get(&rel_path).map(connection_signature);
        let before = self
            .notes
            .get(&rel_path)
            .map(|n| (n.tags.clone(), n.frontmatter.clone()));
        let old_time = self
            .notes
            .get(&rel_path)
            .map(|n| (n.content_hash, n.modified));
        if existed {
            self.remove_note_edges(&rel_path);
            self.remove_note_tags(&rel_path);
            self.insert_note_raw(rel_path.clone(), content);
            self.apply_note_edges(&rel_path);
            self.apply_note_tags(&rel_path);
        } else {
            self.insert_note_raw(rel_path.clone(), content);
            self.apply_note_tags(&rel_path);
            self.rebuild_lookup_maps();
            self.rebuild_all_backlinks();
        }
        let after = self.notes.get(&rel_path).map(|n| (&n.tags, &n.frontmatter));
        if before.as_ref().map(|(t, f)| (t, f)) != after {
            self.properties_generation = next_generation();
            self.generation = next_generation();
            self.links_generation = next_generation();
        }
        if links_before != self.notes.get(&rel_path).map(connection_signature) {
            self.links_generation = next_generation();
        }
        if let Some(entry) = self.notes.get_mut(&rel_path) {
            match old_time {
                // Read again unchanged (opening a note, a self-write): the time stays.
                Some((hash, time)) if hash == entry.content_hash => entry.modified = time,
                _ => {
                    self.generation = next_generation();
                    let now = SystemTime::now();
                    let minute = |t: Option<SystemTime>| {
                        t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs() / 60)
                    };
                    if minute(old_time.and_then(|(_, t)| t)) != minute(Some(now)) {
                        self.modified_generation = next_generation();
                    }
                    entry.modified = Some(now);
                }
            }
        }
    }

    pub fn remove_note(&mut self, rel_path: &Path) {
        if self.notes.contains_key(rel_path) {
            self.remove_note_tags(rel_path);
            self.notes.remove(rel_path);
            self.rebuild_lookup_maps();
            self.rebuild_all_backlinks();
            self.properties_generation = next_generation();
            self.generation = next_generation();
            self.links_generation = next_generation();
        }
    }

    pub fn rename_note(&mut self, old_path: &Path, new_path: PathBuf) {
        if let Some(mut entry) = self.notes.remove(old_path) {
            self.remove_note_tags(old_path);
            entry.slash_lower = normalize_slash_path(&new_path).to_lowercase();
            entry.title = note_title(&new_path);
            entry.stem_lower = entry.title.to_lowercase();
            entry.rel_path = new_path.clone();
            self.notes.insert(new_path.clone(), entry);
            self.apply_note_tags(&new_path);
            self.rebuild_lookup_maps();
            self.rebuild_all_backlinks();
            self.properties_generation = next_generation();
            self.generation = next_generation();
            self.links_generation = next_generation();
        }
    }

    /// Rename a note **or folder**: every indexed note at or below `old_path` is re-keyed under
    /// `new_path`. Returns the `(old, new)` note paths that moved.
    pub fn rename_prefix(&mut self, old_path: &Path, new_path: &Path) -> Vec<(PathBuf, PathBuf)> {
        if self.notes.contains_key(old_path) {
            self.rename_note(old_path, new_path.to_path_buf());
            return vec![(old_path.to_path_buf(), new_path.to_path_buf())];
        }
        let moved: Vec<(PathBuf, PathBuf)> = self
            .notes
            .keys()
            .filter_map(|p| {
                p.strip_prefix(old_path)
                    .ok()
                    .map(|rest| (p.clone(), new_path.join(rest)))
            })
            .collect();
        if moved.is_empty() {
            return moved;
        }
        for (old, new) in &moved {
            self.remove_note_tags(old);
            if let Some(mut entry) = self.notes.remove(old) {
                entry.slash_lower = normalize_slash_path(new).to_lowercase();
                entry.title = note_title(new);
                entry.stem_lower = entry.title.to_lowercase();
                entry.rel_path = new.clone();
                self.notes.insert(new.clone(), entry);
            }
            self.apply_note_tags(new);
        }
        self.rebuild_lookup_maps();
        self.rebuild_all_backlinks();
        self.properties_generation = next_generation();
        self.generation = next_generation();
        self.links_generation = next_generation();
        moved
    }

    /// Remove a note **or folder** (every indexed note at or below `path`). Returns removed paths.
    pub fn remove_prefix(&mut self, path: &Path) -> Vec<PathBuf> {
        self.remove_where(|p| p.starts_with(path))
    }

    /// Remove every indexed note `gone` accepts, rebuilding the links once. Returns them.
    pub fn remove_where(&mut self, mut gone: impl FnMut(&Path) -> bool) -> Vec<PathBuf> {
        let removed: Vec<PathBuf> = self.notes.keys().filter(|p| gone(p)).cloned().collect();
        if removed.is_empty() {
            return removed;
        }
        for p in &removed {
            self.remove_note_tags(p);
            self.notes.remove(p);
        }
        self.rebuild_lookup_maps();
        self.rebuild_all_backlinks();
        self.properties_generation = next_generation();
        self.generation = next_generation();
        self.links_generation = next_generation();
        removed
    }

    pub fn all_notes(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self.notes.keys().cloned().collect();
        paths.sort_by(|a, b| {
            normalize_slash_path(a)
                .to_lowercase()
                .cmp(&normalize_slash_path(b).to_lowercase())
        });
        paths
    }

    /// Every indexed note's properties, in no particular order.
    pub fn note_properties(&self) -> impl Iterator<Item = NoteProperties<'_>> {
        self.notes.values().map(|n| NoteProperties {
            rel_path: &n.rel_path,
            title: &n.title,
            tags: &n.tags,
            frontmatter: &n.frontmatter,
            modified: n.modified,
        })
    }

    /// A counter that changes on any change to the notes: one added, removed or renamed, its
    /// text edited, or its time set. What sums up the whole vault (a dashboard's numbers) is
    /// worked out again only when it moves.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Sets when the note at `rel_path` last changed, as a file's time read again from disk
    /// would (and as scenes pin it, so what they draw doesn't depend on when the vault was
    /// copied). Does nothing for a note that isn't indexed.
    pub fn set_note_modified(&mut self, rel_path: &Path, modified: Option<SystemTime>) {
        if let Some(entry) = self.notes.get_mut(rel_path)
            && entry.modified != modified
        {
            entry.modified = modified;
            self.modified_generation = next_generation();
            self.generation = next_generation();
        }
    }

    /// When each note last changed, for those whose time is known, in no particular order.
    pub fn modified_times(&self) -> impl Iterator<Item = SystemTime> + '_ {
        self.notes.values().filter_map(|n| n.modified)
    }

    /// A counter that changes when a note's `modified` time moves to a new minute (the
    /// precision the `modified` column shows), so tables using it redraw at most once a minute
    /// per note while it is being typed in.
    pub fn modified_generation(&self) -> u64 {
        self.modified_generation
    }

    /// A counter that changes whenever what a property table could show changes: a note added,
    /// removed or renamed, or a note's properties or tags edited. Editing only a note's text
    /// leaves it alone, so typing doesn't re-run every table.
    pub fn properties_generation(&self) -> u64 {
        self.properties_generation
    }

    /// A counter that changes whenever what notes connect to may have changed: a note added,
    /// removed or renamed, or a note's links, embeds, web links, tags or properties edited.
    /// Editing only a note's prose leaves it alone, so a graph needn't be rebuilt per key.
    pub fn links_generation(&self) -> u64 {
        self.links_generation
    }

    /// Every indexed note's connections, in no particular order.
    pub fn note_connections(&self) -> impl Iterator<Item = NoteConnections<'_>> {
        self.notes.values().map(|n| NoteConnections {
            rel_path: &n.rel_path,
            title: &n.title,
            tags: &n.tags,
            frontmatter: &n.frontmatter,
            links: &n.raw_links,
            embeds: &n.embeds,
            web_links: &n.web_links,
        })
    }

    /// The web links in the note at `rel_path`, in order.
    pub fn web_links_for(&self, rel_path: &Path) -> &[WebLinkRef] {
        self.notes.get(rel_path).map_or(&[], |n| &n.web_links)
    }

    /// The indexed note at `rel_path` ignoring case (`inbox.md` for `Inbox.md`), the exact
    /// path first.
    pub fn find_note_ignoring_case(&self, rel_path: &Path) -> Option<PathBuf> {
        if self.notes.contains_key(rel_path) {
            return Some(rel_path.to_path_buf());
        }
        self.by_slash_lower
            .get(&normalize_slash_path(rel_path).to_lowercase())
            .cloned()
    }

    pub fn contains_note(&self, rel_path: &Path) -> bool {
        self.notes.contains_key(rel_path)
    }

    /// Hash of the text last indexed for `rel_path`.
    pub fn note_hash(&self, rel_path: &Path) -> Option<[u8; 32]> {
        self.notes.get(rel_path).map(|n| n.content_hash)
    }

    /// Hashes of the note at `rel_path`, or of every note below it if it is a folder.
    pub fn note_hashes_under(&self, rel_path: &Path) -> Vec<[u8; 32]> {
        if let Some(hash) = self.note_hash(rel_path) {
            return vec![hash];
        }
        self.notes
            .values()
            .filter(|n| n.rel_path.starts_with(rel_path))
            .map(|n| n.content_hash)
            .collect()
    }

    pub fn note_count(&self) -> usize {
        self.notes.len()
    }

    /// How many links between notes resolve: every backlink, counted once.
    pub fn link_count(&self) -> usize {
        self.backlinks.values().map(Vec::len).sum()
    }

    /// How many words the vault's notes have in all.
    pub fn total_words(&self) -> usize {
        self.notes.values().map(|n| n.words).sum()
    }

    /// The `limit` notes changed last, newest first. Notes with the same time (or none) are in
    /// path order, so a list taken twice reads the same. Picks the `limit` first without
    /// sorting the whole vault.
    pub fn recent_notes(&self, limit: usize) -> Vec<RecentNote> {
        let order = |a: &&NoteEntry, b: &&NoteEntry| {
            b.modified
                .cmp(&a.modified)
                .then_with(|| a.slash_lower.cmp(&b.slash_lower))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        };
        let mut notes: Vec<&NoteEntry> = self.notes.values().collect();
        if limit == 0 {
            return Vec::new();
        }
        if notes.len() > limit {
            notes.select_nth_unstable_by(limit - 1, order);
            notes.truncate(limit);
        }
        notes.sort_by(order);
        notes
            .into_iter()
            .map(|n| RecentNote {
                rel_path: n.rel_path.clone(),
                title: n.title.clone(),
                modified: n.modified,
                words: n.words,
            })
            .collect()
    }

    pub fn notes_with_tag(&self, tag: &str) -> Vec<PathBuf> {
        let normalized = tag.trim().trim_start_matches('#').to_lowercase();
        let mut out: Vec<PathBuf> = self
            .by_tag
            .get(&normalized)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default();
        out.sort_by(|a, b| {
            normalize_slash_path(a)
                .to_lowercase()
                .cmp(&normalize_slash_path(b).to_lowercase())
        });
        out
    }

    /// Every tag and the notes that have it (not those of tags nested in it), in no order.
    pub fn tag_sets(&self) -> impl Iterator<Item = (&str, &HashSet<PathBuf>)> {
        self.by_tag
            .iter()
            .filter(|(_, set)| !set.is_empty())
            .map(|(t, set)| (t.as_str(), set))
    }

    /// Notes with `tag` or a tag nested in it (`project` holds `project/alpha`), in path
    /// order, each once.
    pub fn notes_under_tag(&self, tag: &str) -> Vec<PathBuf> {
        let normalized = tag.trim().trim_start_matches('#').to_lowercase();
        let mut seen: HashSet<&PathBuf> = HashSet::new();
        for (t, set) in &self.by_tag {
            if *t == normalized
                || t.strip_prefix(normalized.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            {
                seen.extend(set.iter());
            }
        }
        let mut out: Vec<PathBuf> = seen.into_iter().cloned().collect();
        out.sort_by_cached_key(|p| normalize_slash_path(p).to_lowercase());
        out
    }

    pub fn tags_for(&self, rel_path: &Path) -> Vec<String> {
        let mut out: Vec<String> = self
            .notes
            .get(rel_path)
            .map(|n| n.tags.iter().cloned().collect())
            .unwrap_or_default();
        out.sort();
        out
    }

    pub fn all_tags(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = self
            .by_tag
            .iter()
            .filter(|(_, set)| !set.is_empty())
            .map(|(tag, set)| (tag.clone(), set.len()))
            .collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }

    pub fn frontmatter_for(&self, rel_path: &Path) -> BTreeMap<String, serde_json::Value> {
        self.notes
            .get(rel_path)
            .map(|n| n.frontmatter.clone())
            .unwrap_or_default()
    }

    /// Obsidian-style wikilink resolution:
    /// 1. Exact relative path match (O(1))
    /// 2. Suffix path match (when target contains `/`)
    /// 3. Shortest unique filename stem match (O(1))
    pub fn resolve_wikilink(&self, target: &str) -> Option<PathBuf> {
        let cleaned = target.trim().replace('\\', "/");
        if cleaned.is_empty() {
            return None;
        }
        let lower = cleaned.to_lowercase();
        let lower_md = if lower.ends_with(".md") {
            lower.clone()
        } else {
            format!("{lower}.md")
        };

        // 1. O(1) exact relative path lookup
        // Notes may also be `.markdown` files.
        let lower_markdown = format!("{lower}.markdown");
        if let Some(p) = self
            .by_slash_lower
            .get(&lower)
            .or_else(|| self.by_slash_lower.get(&lower_md))
            .or_else(|| self.by_slash_lower.get(&lower_markdown))
        {
            return Some(p.clone());
        }

        // 2. Suffix path match (e.g. `Design/Renderer` matching `Docs/Design/Renderer.md`)
        if lower.contains('/') {
            let suffix = format!("/{lower_md}");
            let suffix_markdown = format!("/{lower_markdown}");
            let mut best: Option<(&str, &PathBuf)> = None;
            for (slash_lower, path) in &self.by_slash_lower {
                if slash_lower.ends_with(&suffix) || slash_lower.ends_with(&suffix_markdown) {
                    let replace = match best {
                        None => true,
                        Some((b_slash, _)) => {
                            slash_lower.len() < b_slash.len()
                                || (slash_lower.len() == b_slash.len()
                                    && slash_lower.as_str() < b_slash)
                        }
                    };
                    if replace {
                        best = Some((slash_lower.as_str(), path));
                    }
                }
            }
            if let Some((_, p)) = best {
                return Some(p.clone());
            }
        }

        // 3. O(1) stem lookup (candidates are pre-sorted shortest-path first)
        let stem_target = lower.strip_suffix(".md").unwrap_or(&lower);
        self.by_stem_lower
            .get(stem_target)
            .and_then(|list| list.first())
            .cloned()
    }

    /// The note a standard Markdown link with (decoded) `path` in the note at `source` goes
    /// to: the first of [`doc_markdown::note_link_candidates`] that is a note (exact path
    /// first, then ignoring case). Clicking the link follows the same rule.
    pub fn resolve_markdown_link(&self, source: &Path, path: &str) -> Option<PathBuf> {
        self.resolve_markdown_link_base(source, path)
            .map(|(p, _)| p)
    }

    /// [`Self::resolve_markdown_link`], with what the path was counted from.
    pub fn resolve_markdown_link_base(
        &self,
        source: &Path,
        path: &str,
    ) -> Option<(PathBuf, LinkBase)> {
        note_link_candidates(source, path)
            .into_iter()
            .find_map(|(c, base)| self.find_note_ignoring_case(&c).map(|p| (p, base)))
    }

    /// Where the link `target` of `kind` in the note at `source` goes.
    pub fn resolve_link(&self, source: &Path, target: &str, kind: LinkKind) -> Option<PathBuf> {
        match kind {
            LinkKind::Wiki => self.resolve_wikilink(target),
            LinkKind::Markdown => self.resolve_markdown_link(source, target),
        }
    }

    /// Notes whose file name (without `.md`) is `stem`, ignoring case; shortest path first.
    pub fn notes_with_stem(&self, stem: &str) -> &[PathBuf] {
        self.by_stem_lower
            .get(&stem.trim().to_lowercase())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// What to write inside `[[…]]` to link to `rel_path`: its name when no other note has
    /// it, else the shortest end of its path that only it has, else its whole path (without
    /// `.md`). Checked to resolve back to the note. `None` if it isn't an indexed note, or
    /// every way to name it holds a character a link can't (`[ ] | # ^`).
    pub fn link_target_for(&self, rel_path: &Path) -> Option<String> {
        let note = self.notes.get(rel_path)?;
        let slash = normalize_slash_path(&note.rel_path);
        let without_md = [".md", ".markdown"]
            .into_iter()
            .find_map(|ext| {
                let cut = slash.len().checked_sub(ext.len())?;
                (slash.is_char_boundary(cut) && slash[cut..].eq_ignore_ascii_case(ext))
                    .then(|| &slash[..cut])
            })
            .unwrap_or(slash.as_str());
        if without_md.is_empty() {
            return None;
        }
        let linkable = |c: &str| !c.contains(['[', ']', '|', '#', '^']);
        let parts: Vec<&str> = without_md.split('/').collect();
        for k in 1..=parts.len() {
            let candidate = parts[parts.len() - k..].join("/");
            if !linkable(&candidate) {
                continue;
            }
            let unique = if k == 1 {
                self.notes_with_stem(&candidate).len() == 1
            } else {
                let base = candidate.to_lowercase();
                let names = [format!("{base}.md"), format!("{base}.markdown")];
                self.notes
                    .values()
                    .filter(|n| {
                        names.iter().any(|name| {
                            n.slash_lower == *name || n.slash_lower.ends_with(&format!("/{name}"))
                        })
                    })
                    .count()
                    == 1
            };
            if unique && self.resolve_wikilink(&candidate).as_deref() == Some(rel_path) {
                return Some(candidate);
            }
        }
        // Last, the whole path, without `.md` or (for `x.md.md`) with it.
        [without_md, slash.as_str()]
            .into_iter()
            .find(|c| linkable(c) && self.resolve_wikilink(c).as_deref() == Some(rel_path))
            .map(str::to_owned)
    }

    /// Every note a link target could mean: those with its name, for a bare name, or whose path
    /// ends with it, for a path (`a/Foo`). Ignores case and a `.md` suffix.
    pub fn notes_matching(&self, target: &str) -> Vec<PathBuf> {
        let cleaned = target.trim().replace('\\', "/");
        let lower = cleaned.to_lowercase();
        let bare = lower.strip_suffix(".md").unwrap_or(&lower);
        if bare.is_empty() {
            return Vec::new();
        }
        if !bare.contains('/') {
            let mut found = self.notes_with_stem(bare).to_vec();
            // `x.md` may also name `x.md.md`.
            if bare.len() != lower.len() {
                found.extend(self.notes_with_stem(&lower).iter().cloned());
            }
            return found;
        }
        let path = format!("{bare}.md");
        let suffix = format!("/{path}");
        let mut found: Vec<PathBuf> = self
            .by_slash_lower
            .iter()
            .filter(|(slash, _)| **slash == path || slash.ends_with(&suffix))
            .map(|(_, p)| p.clone())
            .collect();
        found.sort_by_key(|p| (p.as_os_str().len(), p.clone()));
        found
    }

    pub fn backlinks_for(&self, rel_path: &Path) -> Vec<BacklinkEntry> {
        self.backlinks.get(rel_path).cloned().unwrap_or_default()
    }

    pub fn backlink_count(&self, rel_path: &Path) -> usize {
        self.backlinks.get(rel_path).map(Vec::len).unwrap_or(0)
    }

    pub fn outgoing_for(&self, rel_path: &Path) -> Vec<OutgoingLink> {
        let Some(entry) = self.notes.get(rel_path) else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for link in &entry.raw_links {
            let resolved = self.resolve_link(rel_path, &link.target, link.kind);
            // The kind counts: `[[Other.md]]` and `[x](Other.md)` on one line of a note in a
            // folder can go to different notes (by name, and beside the note).
            let dedup_key = (
                link.kind,
                link.target.to_lowercase(),
                link.heading.as_deref().unwrap_or("").to_lowercase(),
                link.line,
            );
            if seen.insert(dedup_key) {
                out.push(OutgoingLink {
                    raw_target: link.target.clone(),
                    kind: link.kind,
                    alias: link.alias.clone(),
                    heading: link.heading.clone(),
                    resolved_path: resolved,
                    line: link.line,
                    snippet: link.snippet.clone(),
                });
            }
        }
        out
    }

    fn insert_note_raw(&mut self, rel_path: PathBuf, content: &str) {
        let lines: Vec<&str> = content.lines().collect();
        let parsed = parse_wikilinks(content);
        let embeds = parsed
            .iter()
            .filter(|wl| wl.is_embed && !wl.target.is_empty())
            .map(|wl| wl.target.clone())
            .collect();
        let web_links = parse_external_links(content)
            .into_iter()
            .map(|l| WebLinkRef {
                url: l.url,
                text: l.text,
                line: l.line,
            })
            .collect();
        let snippet = |line: usize| {
            lines
                .get(line.saturating_sub(1))
                .map(|l| l.trim().to_string())
                .unwrap_or_default()
        };
        let mut raw_links: Vec<RawLinkRef> = parsed
            .into_iter()
            .filter(|wl| !wl.is_embed && !wl.target.is_empty())
            .map(|wl| RawLinkRef {
                snippet: snippet(wl.line),
                target: wl.target,
                kind: LinkKind::Wiki,
                start: wl.byte_range.start,
                alias: wl.alias,
                heading: wl.heading,
                line: wl.line,
                raw: wl.raw,
            })
            .collect();
        raw_links.extend(
            parse_markdown_note_links(content)
                .into_iter()
                .map(|ml| RawLinkRef {
                    snippet: snippet(ml.line),
                    target: ml.path,
                    kind: LinkKind::Markdown,
                    start: ml.byte_range.start,
                    alias: ml.text.filter(|t| !t.is_empty()),
                    heading: ml.fragment,
                    line: ml.line,
                    raw: ml.raw,
                }),
        );
        // In the order they are written.
        raw_links.sort_by_key(|l| l.start);

        let metadata = parse_note_metadata(content);
        let tags: HashSet<String> = metadata.tags.into_iter().collect();

        let title = note_title(&rel_path);
        let entry = NoteEntry {
            slash_lower: normalize_slash_path(&rel_path).to_lowercase(),
            stem_lower: title.to_lowercase(),
            title,
            rel_path: rel_path.clone(),
            raw_links,
            embeds,
            web_links,
            resolved_targets: HashSet::new(),
            tags,
            frontmatter: metadata.frontmatter,
            modified: None,
            words: doc_storage::word_and_char_count(content).0,
            content_hash: doc_storage::content_hash(content),
        };
        self.notes.insert(rel_path, entry);
    }

    fn rebuild_lookup_maps(&mut self) {
        self.by_slash_lower.clear();
        self.by_stem_lower.clear();
        for entry in self.notes.values() {
            // Case-only duplicates (`Foo.md` vs `foo.md` on case-sensitive filesystems): keep the
            // smallest exact path so resolution never depends on HashMap iteration order.
            self.by_slash_lower
                .entry(entry.slash_lower.clone())
                .and_modify(|existing| {
                    if entry.rel_path < *existing {
                        *existing = entry.rel_path.clone();
                    }
                })
                .or_insert_with(|| entry.rel_path.clone());
            self.by_stem_lower
                .entry(entry.stem_lower.clone())
                .or_default()
                .push(entry.rel_path.clone());
        }
        for candidates in self.by_stem_lower.values_mut() {
            candidates.sort_by_cached_key(|p| {
                let slash = normalize_slash_path(p);
                (slash.len(), slash.to_lowercase(), slash)
            });
        }
    }

    fn remove_note_edges(&mut self, source_path: &Path) {
        let Some(old_targets) = self
            .notes
            .get_mut(source_path)
            .map(|e| std::mem::take(&mut e.resolved_targets))
        else {
            return;
        };
        for target in old_targets {
            if let Some(list) = self.backlinks.get_mut(&target) {
                list.retain(|bl| bl.source_path != source_path);
                if list.is_empty() {
                    self.backlinks.remove(&target);
                }
            }
        }
    }

    fn apply_note_edges(&mut self, source_path: &Path) {
        self.apply_note_edges_inner(source_path, true);
    }

    /// Emit this note's resolved outgoing edges into `backlinks`.
    ///
    /// With `keep_sorted`, each entry is inserted at its sorted position (`O(log n)` compare +
    /// shift) — the hot typing path. Bulk rebuilds pass `false` and sort every list once at the end.
    fn apply_note_edges_inner(&mut self, source_path: &Path, keep_sorted: bool) {
        let Some((title, raw_links)) = self
            .notes
            .get(source_path)
            .map(|e| (e.title.clone(), e.raw_links.clone()))
        else {
            return;
        };

        let mut new_targets = HashSet::new();
        for link in raw_links {
            if let Some(target_path) = self.resolve_link(source_path, &link.target, link.kind) {
                if target_path == source_path {
                    continue;
                }
                new_targets.insert(target_path.clone());
                let entry = BacklinkEntry {
                    source_path: source_path.to_path_buf(),
                    source_title: title.clone(),
                    line: link.line,
                    snippet: link.snippet,
                    raw_link: link.raw,
                };
                let list = self.backlinks.entry(target_path).or_default();
                if keep_sorted {
                    let pos = list.partition_point(|e| backlink_order(e, &entry).is_lt());
                    list.insert(pos, entry);
                } else {
                    list.push(entry);
                }
            }
        }

        if let Some(entry) = self.notes.get_mut(source_path) {
            entry.resolved_targets = new_targets;
        }
    }

    fn remove_note_tags(&mut self, rel_path: &Path) {
        let Some(old_tags) = self.notes.get(rel_path).map(|e| e.tags.clone()) else {
            return;
        };
        for tag in old_tags {
            if let Some(set) = self.by_tag.get_mut(&tag) {
                set.remove(rel_path);
                if set.is_empty() {
                    self.by_tag.remove(&tag);
                }
            }
        }
    }

    fn apply_note_tags(&mut self, rel_path: &Path) {
        let Some(tags) = self.notes.get(rel_path).map(|e| e.tags.clone()) else {
            return;
        };
        for tag in tags {
            self.by_tag
                .entry(tag)
                .or_default()
                .insert(rel_path.to_path_buf());
        }
    }

    fn rebuild_all_backlinks(&mut self) {
        self.backlinks.clear();
        self.by_tag.clear();
        let all_paths: Vec<PathBuf> = self.notes.keys().cloned().collect();
        for p in &all_paths {
            if let Some(e) = self.notes.get_mut(p) {
                e.resolved_targets.clear();
            }
        }
        for p in all_paths {
            self.apply_note_edges_inner(&p, false);
            self.apply_note_tags(&p);
        }
        for list in self.backlinks.values_mut() {
            list.sort_by(backlink_order);
        }
    }
}

/// Case-insensitive comparison without allocating lowercase copies.
fn cmp_ci(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// Total, deterministic backlink order: title (case-insensitive), line, then exact source path.
fn backlink_order(a: &BacklinkEntry, b: &BacklinkEntry) -> Ordering {
    cmp_ci(&a.source_title, &b.source_title)
        .then_with(|| a.line.cmp(&b.line))
        .then_with(|| a.source_path.cmp(&b.source_path))
}

/// The next value for an index's generation counters. One counter for the whole app, so a
/// value is never handed out twice: an index built for another vault (or the same vault
/// again) never repeats a value a view may have cached against.
fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What a note connects to, without positions (typing a line above a link moves the link
/// but connects nothing new), as a hash.
fn connection_signature(n: &NoteEntry) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for l in &n.raw_links {
        l.target.hash(&mut h);
        l.kind.hash(&mut h);
    }
    0u8.hash(&mut h);
    n.embeds.hash(&mut h);
    for l in &n.web_links {
        l.url.hash(&mut h);
        l.text.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_storage::MemoryStore;
    use std::time::{Duration, Instant};

    #[test]
    fn outgoing_links_keep_both_kinds_on_one_line() {
        let store = MemoryStore::with_notes(
            "Test",
            [
                ("Dir/a.md", "[[Other.md]] [x](Other.md) [[Other.md]]"),
                ("Dir/Other.md", "beside"),
                ("Deep/Other.md", "by name"),
            ],
        )
        .unwrap();
        let index = VaultIndex::build_from_store(&store).unwrap();
        let out = index.outgoing_for(Path::new("Dir/a.md"));
        let kinds: Vec<LinkKind> = out.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, vec![LinkKind::Wiki, LinkKind::Markdown], "{out:?}");
        assert_eq!(
            out[1].resolved_path.as_deref(),
            Some(Path::new("Dir/Other.md"))
        );
    }

    #[test]
    fn counts_words_and_lists_the_notes_changed_last() {
        let store = MemoryStore::with_notes(
            "Test",
            [
                ("b.md", "one two three"),
                ("a.md", "four five"),
                ("Dir/c.md", "six"),
            ],
        )
        .unwrap();
        let mut index = VaultIndex::build_from_store(&store).unwrap();
        assert_eq!(index.total_words(), 6);
        // Unchanged since they were read: in path order.
        let titles = |i: &VaultIndex| {
            i.recent_notes(10)
                .into_iter()
                .map(|n| n.title)
                .collect::<Vec<_>>()
        };
        let first = titles(&index);
        assert_eq!(first.len(), 3);
        assert_eq!(titles(&index), first, "the same every time");
        index.upsert_note("a.md".into(), "four five and more words");
        assert_eq!(index.total_words(), 9);
        let recent = index.recent_notes(2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].title, "a", "edited last, first");
        assert_eq!(recent[0].words, 5);
        assert!(recent[0].modified.is_some());
        index.remove_note(Path::new("b.md"));
        assert_eq!(index.total_words(), 6);
    }

    /// Notes are ordered by their whole time, not the minute: one changed seconds after
    /// another comes first, whatever their paths.
    #[test]
    fn recent_notes_order_by_the_second_and_then_by_path() {
        let store = MemoryStore::with_notes(
            "Test",
            [("a.md", "a"), ("b.md", "b"), ("c.md", "c"), ("d.md", "d")],
        )
        .unwrap();
        let mut index = VaultIndex::build_from_store(&store).unwrap();
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let generation = index.generation();
        index.set_note_modified(Path::new("a.md"), Some(base));
        index.set_note_modified(Path::new("b.md"), Some(base + Duration::from_secs(5)));
        index.set_note_modified(Path::new("c.md"), Some(base));
        index.set_note_modified(Path::new("d.md"), None);
        assert_ne!(index.generation(), generation, "setting a time is a change");
        let titles = |index: &VaultIndex, limit| {
            index
                .recent_notes(limit)
                .into_iter()
                .map(|n| n.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(&index, 10), ["b", "a", "c", "d"]);
        assert_eq!(
            titles(&index, 2),
            ["b", "a"],
            "the first two of the same order"
        );
        assert_eq!(titles(&index, 0), Vec::<String>::new());
        assert_eq!(index.modified_times().count(), 3);
        // The same time again changes nothing.
        let generation = index.generation();
        index.set_note_modified(Path::new("a.md"), Some(base));
        assert_eq!(index.generation(), generation);
        // An edit moves the generation and puts the note first.
        index.upsert_note("c.md".into(), "c changed");
        assert_ne!(index.generation(), generation);
        assert_eq!(titles(&index, 1), ["c"]);
    }

    #[test]
    fn markdown_extension_notes_resolve_by_path_and_get_short_links() {
        let store = MemoryStore::with_notes(
            "Test",
            [
                ("Docs/Design/Renderer.markdown", "# R"),
                ("Other/Renderer.md", ""),
            ],
        )
        .unwrap();
        let index = VaultIndex::build_from_store(&store).unwrap();
        let note = PathBuf::from("Docs/Design/Renderer.markdown");
        assert_eq!(
            index.resolve_wikilink("Docs/Design/Renderer"),
            Some(note.clone())
        );
        assert_eq!(
            index.resolve_wikilink("Design/Renderer"),
            Some(note.clone())
        );
        assert_eq!(
            index.link_target_for(&note).as_deref(),
            Some("Design/Renderer")
        );
    }

    #[test]
    fn notes_under_a_tag_include_nested_tags_once() {
        let store = MemoryStore::with_notes(
            "Test",
            [
                ("A.md", "#project"),
                ("B.md", "#project #project/alpha"),
                ("C.md", "---\ntags: [project/alpha/v2]\n---\n"),
                ("D.md", "#project-x #projects"),
            ],
        )
        .unwrap();
        let index = VaultIndex::build_from_store(&store).unwrap();
        let names = |tag: &str| -> Vec<String> {
            index
                .notes_under_tag(tag)
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(names("#Project"), ["A.md", "B.md", "C.md"]);
        assert_eq!(names("project/alpha"), ["B.md", "C.md"]);
        assert!(names("proj").is_empty());
    }

    #[test]
    fn builds_and_updates_wikilinks_and_backlinks() {
        let store = MemoryStore::with_notes(
            "Test",
            [
                (
                    "Welcome.md",
                    "# Welcome\nSee [[Architecture]] and [[Missing]] and [[Design/Renderer|GPU]]. #rust #architecture",
                ),
                (
                    "Architecture.md",
                    "# Arch\nBack to [[Welcome]] and [[Renderer]]. #architecture",
                ),
                (
                    "Design/Renderer.md",
                    "# Renderer\nMentioned by [[Welcome]].",
                ),
            ],
        )
        .unwrap();

        let mut index = VaultIndex::build_from_store(&store).unwrap();
        assert_eq!(index.note_count(), 3);
        assert_eq!(
            index.resolve_wikilink("renderer"),
            Some(PathBuf::from("Design/Renderer.md"))
        );
        assert_eq!(index.resolve_wikilink("Missing"), None);
        assert_eq!(index.notes_with_tag("architecture").len(), 2);

        let renderer_backlinks = index.backlinks_for(Path::new("Design/Renderer.md"));
        assert_eq!(renderer_backlinks.len(), 2);
        assert_eq!(renderer_backlinks[0].source_title, "Architecture");
        assert_eq!(renderer_backlinks[1].source_title, "Welcome");

        // Incremental edit on existing note removes old link and adds a new one accurately
        index.upsert_note(
            PathBuf::from("Architecture.md"),
            "# Arch\nOnly links to [[Welcome]] now. #updated",
        );
        assert_eq!(
            index.backlinks_for(Path::new("Design/Renderer.md")).len(),
            1
        );
        assert_eq!(index.notes_with_tag("architecture").len(), 1);
        assert_eq!(index.notes_with_tag("updated").len(), 1);

        // Creating the missing note resolves previously unresolved links automatically
        index.upsert_note(PathBuf::from("Missing.md"), "# Now exists");
        assert_eq!(index.backlinks_for(Path::new("Missing.md")).len(), 1);
        assert_eq!(
            index.backlinks_for(Path::new("Missing.md"))[0].source_title,
            "Welcome"
        );
    }

    #[test]
    fn hub_backlinks_stay_sorted_and_resolution_is_deterministic() {
        let mut notes = vec![("Hub.md".to_string(), "# Hub".to_string())];
        for i in (0..300usize).rev() {
            notes.push((format!("n/Note{i:03}.md"), format!("see [[Hub]] #{i}")));
        }
        // Case-only duplicates
        notes.push(("dup/Foo.md".into(), "x".into()));
        notes.push(("dup/foo.md".into(), "y".into()));
        let store = MemoryStore::with_notes("Hub", notes).unwrap();
        let mut index = VaultIndex::build_from_store(&store).unwrap();

        let titles = |idx: &VaultIndex| -> Vec<String> {
            idx.backlinks_for(Path::new("Hub.md"))
                .into_iter()
                .map(|b| b.source_title)
                .collect()
        };
        let mut expected = titles(&index);
        expected.sort_by_key(|t| t.to_lowercase());
        assert_eq!(titles(&index), expected);
        assert_eq!(expected.len(), 300);

        // Incremental edits keep the list sorted without a full re-sort
        index.upsert_note(PathBuf::from("n/Note150.md"), "line\nmoved [[Hub]]");
        index.upsert_note(PathBuf::from("n/Aaa.md"), "[[Hub]]");
        let after = titles(&index);
        assert_eq!(after.first().map(String::as_str), Some("Aaa"));
        let mut sorted = after.clone();
        sorted.sort_by_key(|t| t.to_lowercase());
        assert_eq!(after, sorted);

        for _ in 0..5 {
            let rebuilt = VaultIndex::build_from_store(&store).unwrap();
            assert_eq!(
                rebuilt.resolve_wikilink("dup/foo"),
                Some(PathBuf::from("dup/Foo.md"))
            );
            assert_eq!(
                rebuilt.resolve_wikilink("foo"),
                Some(PathBuf::from("dup/Foo.md"))
            );
        }
    }

    #[test]
    fn incremental_edits_stay_sub_millisecond_on_large_vault() {
        let mut notes = Vec::with_capacity(2000);
        for i in 0..2000usize {
            let next = (i + 1) % 2000;
            notes.push((
                format!("folder_{:02}/Note_{i:04}.md", i / 100),
                format!("# Note {i}\nLinks to [[Note_{next:04}]] and [[Note_0000]].\n"),
            ));
        }
        let store = MemoryStore::with_notes("LargeVault", notes).unwrap();
        let mut index = VaultIndex::build_from_store(&store).unwrap();
        assert_eq!(index.note_count(), 2000);

        let t0 = Instant::now();
        for k in 0..100usize {
            let target = (k * 7) % 2000;
            index.upsert_note(
                PathBuf::from("folder_00/Note_0001.md"),
                &format!("# Note 1 edit {k}\nLinks to [[Note_{target:04}]].\n"),
            );
        }
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(250),
            "100 incremental edits on 2000-note vault took too long: {elapsed:?}"
        );
        // Verify edge accuracy after 100 rapid incremental edits
        assert_eq!(
            index
                .outgoing_for(Path::new("folder_00/Note_0001.md"))
                .len(),
            1
        );
    }
}
