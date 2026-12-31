//! The vault as a graph of connections: notes linking to notes (and to notes not written
//! yet), notes citing clipped sources, notes linking out to websites, and notes sharing
//! tags.
//!
//! Plain data with string ids and no positions: laying it out and drawing it is the UI's
//! business. Rebuild it when [`WorkspaceKernel::graph_generation`] changes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use doc_markdown::{SOURCE_URL_KEY, url_site};
use doc_storage::normalize_slash_path;

use crate::clip::property_text;
use crate::index::LinkKind;
use crate::workspace::WorkspaceKernel;

/// What a node stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GraphNodeKind {
    /// A note in the vault.
    Note,
    /// A note that is a clipped source (in the sources folder or carrying the sources tag).
    Source,
    /// A `[[link]]` to a note that doesn't exist yet.
    MissingNote,
    /// A website: every web link to one host, grouped.
    Site,
    /// One web address, shown when its site is expanded.
    WebLink,
    /// A `#tag`.
    Tag,
}

/// What an edge stands for. Edges point from the note that holds the link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GraphEdgeKind {
    /// A `[[link]]` or `![[embed]]` to a note (or a missing note).
    Link,
    /// A link to a source note.
    Cites,
    /// A web link: note → site or web link, source → its page's site, web link → its site.
    Web,
    /// A note → one of its tags.
    Tagged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNode {
    /// Stable across rebuilds: `note:Folder/Name.md`, `missing:name`, `site:example.com`,
    /// `url:https://…`, `tag:research`.
    pub id: String,
    pub kind: GraphNodeKind,
    /// What to write beside the node.
    pub label: String,
    /// The note, for notes and sources.
    pub path: Option<PathBuf>,
    /// The address, for web links and sources that have a `url:`.
    pub url: Option<String>,
    /// The link's target as written, for missing notes (what clicking creates).
    pub target: Option<String>,
    /// How many edges touch the node.
    pub degree: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
    pub kind: GraphEdgeKind,
}

/// Which kinds of node a graph shows. Notes are always shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphFilter {
    pub missing_notes: bool,
    pub sources: bool,
    pub web: bool,
    pub tags: bool,
    /// Notes with no edges (after the other filters).
    pub orphans: bool,
    /// Sites shown as their separate web links instead of one node.
    pub expanded_sites: BTreeSet<String>,
}

impl Default for GraphFilter {
    fn default() -> Self {
        Self {
            missing_notes: true,
            sources: true,
            web: true,
            tags: true,
            orphans: true,
            expanded_sites: BTreeSet::new(),
        }
    }
}

/// Nodes and edges, in a stable order (notes by path, then what they connect to as first
/// met). Edges are unique and never join a node to itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VaultGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    ids: HashMap<String, usize>,
}

impl VaultGraph {
    /// The index of the node with `id`.
    pub fn node(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// The id of the note at `rel_path`.
    pub fn note_id(rel_path: &Path) -> String {
        format!("note:{}", normalize_slash_path(rel_path))
    }

    /// For each node, the nodes joined to it by an edge, either way, each once. Build it
    /// once per graph rather than calling [`Self::neighbours`] for every node.
    pub fn adjacency(&self) -> Vec<Vec<usize>> {
        let mut out: Vec<Vec<usize>> = vec![Vec::new(); self.nodes.len()];
        for e in &self.edges {
            out[e.from].push(e.to);
            out[e.to].push(e.from);
        }
        for list in &mut out {
            list.sort_unstable();
            list.dedup();
        }
        out
    }

    /// The nodes joined to `idx` by an edge, either way, each once. Walks every edge: for
    /// many nodes use [`Self::adjacency`].
    pub fn neighbours(&self, idx: usize) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .edges
            .iter()
            .filter_map(|e| {
                if e.from == idx {
                    Some(e.to)
                } else if e.to == idx {
                    Some(e.from)
                } else {
                    None
                }
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The part of the graph within `depth` edges of `center` (either way), with the edges
    /// among those nodes. Empty when `center` isn't in the graph.
    pub fn local(&self, center: &str, depth: usize) -> VaultGraph {
        self.local_around(center, depth, &[])
    }

    /// [`Self::local`], plus each node in `also` that is in it and that node's neighbours
    /// (a tag picked in the local graph shows all its notes). A kept web link always brings
    /// its site, so an expanded site can be grouped again from the local graph.
    pub fn local_around(&self, center: &str, depth: usize, also: &[&str]) -> VaultGraph {
        let Some(start) = self.node(center) else {
            return VaultGraph::default();
        };
        let adjacent = self.adjacency();
        let mut keep = vec![false; self.nodes.len()];
        keep[start] = true;
        let mut queue = VecDeque::from([(start, 0usize)]);
        while let Some((n, d)) = queue.pop_front() {
            if d == depth {
                continue;
            }
            for &m in &adjacent[n] {
                if !keep[m] {
                    keep[m] = true;
                    queue.push_back((m, d + 1));
                }
            }
        }
        for id in also {
            if let Some(n) = self.node(id).filter(|&n| keep[n]) {
                for &m in &adjacent[n] {
                    keep[m] = true;
                }
            }
        }
        for n in 0..self.nodes.len() {
            if keep[n] && self.nodes[n].kind == GraphNodeKind::WebLink {
                for &m in &adjacent[n] {
                    if self.nodes[m].kind == GraphNodeKind::Site {
                        keep[m] = true;
                    }
                }
            }
        }
        self.retain(&keep)
    }

    /// The nodes marked in `keep` and the edges among them, re-indexed.
    fn retain(&self, keep: &[bool]) -> VaultGraph {
        let mut new_index = vec![usize::MAX; self.nodes.len()];
        let mut out = VaultGraph::default();
        for (i, node) in self.nodes.iter().enumerate() {
            if keep[i] {
                new_index[i] = out.nodes.len();
                out.ids.insert(node.id.clone(), out.nodes.len());
                out.nodes.push(GraphNode {
                    degree: 0,
                    ..node.clone()
                });
            }
        }
        for e in &self.edges {
            if keep[e.from] && keep[e.to] {
                out.edges.push(GraphEdge {
                    from: new_index[e.from],
                    to: new_index[e.to],
                    kind: e.kind,
                });
            }
        }
        out.count_degrees();
        out
    }

    fn count_degrees(&mut self) {
        for n in &mut self.nodes {
            n.degree = 0;
        }
        for e in &self.edges {
            self.nodes[e.from].degree += 1;
            self.nodes[e.to].degree += 1;
        }
    }
}

/// Builds a [`VaultGraph`], de-duplicating nodes by id and edges by their ends and kind.
#[derive(Default)]
struct Builder {
    graph: VaultGraph,
    edges: BTreeSet<GraphEdge>,
}

impl Builder {
    fn node(&mut self, id: String, make: impl FnOnce(String) -> GraphNode) -> usize {
        if let Some(&i) = self.graph.ids.get(&id) {
            return i;
        }
        let i = self.graph.nodes.len();
        self.graph.ids.insert(id.clone(), i);
        self.graph.nodes.push(make(id));
        i
    }

    fn edge(&mut self, from: usize, to: usize, kind: GraphEdgeKind) {
        if from != to {
            self.edges.insert(GraphEdge { from, to, kind });
        }
    }

    /// A web address from `from`: to its site, or to the address itself (and on to its
    /// site) when that site is expanded.
    fn web(&mut self, from: usize, url: &str, text: Option<&str>, filter: &GraphFilter) {
        let Some(site) = url_site(url) else {
            return;
        };
        let site_idx = self.node(format!("site:{site}"), |id| GraphNode {
            id,
            kind: GraphNodeKind::Site,
            label: site.clone(),
            path: None,
            url: None,
            target: None,
            degree: 0,
        });
        if !filter.expanded_sites.contains(&site) {
            self.edge(from, site_idx, GraphEdgeKind::Web);
            return;
        }
        let url_idx = self.node(format!("url:{url}"), |id| GraphNode {
            id,
            kind: GraphNodeKind::WebLink,
            label: web_link_label(url, text),
            path: None,
            url: Some(url.to_owned()),
            target: None,
            degree: 0,
        });
        self.edge(from, url_idx, GraphEdgeKind::Web);
        self.edge(url_idx, site_idx, GraphEdgeKind::Web);
    }

    fn finish(mut self) -> VaultGraph {
        self.graph.edges = self.edges.into_iter().collect();
        self.graph.count_degrees();
        self.graph
    }
}

/// One id for every spelling of a link to the same missing note: `[[Foo]]`, `[[foo.md]]`,
/// `[[Foo.MD]]`, and `[x](Foo.md)` from a note at the top; `\` as `/`, as links resolve.
/// (`[[Folder/Foo]]` stays apart from `[[Foo]]`, as does `[x](Foo.md)` from `Folder/`,
/// which means `Folder/Foo.md`: they would create different notes.)
fn missing_note_key(target: &str) -> String {
    let key = target.trim().replace('\\', "/").to_lowercase();
    match key.strip_suffix(".md") {
        Some(stem) => stem.to_owned(),
        None => key,
    }
}

/// A web link's label: its text, else the address without its scheme, cut to 60 characters.
fn web_link_label(url: &str, text: Option<&str>) -> String {
    if let Some(t) = text.map(str::trim).filter(|t| !t.is_empty()) {
        return t.to_owned();
    }
    let bare = url.split_once("://").map_or(url, |(_, rest)| rest);
    let bare = bare.trim_end_matches('/');
    if bare.chars().count() > 60 {
        let cut: String = bare.chars().take(59).collect();
        format!("{cut}…")
    } else {
        bare.to_owned()
    }
}

impl WorkspaceKernel {
    /// Changes whenever [`Self::vault_graph`] may give something new: links, tags or
    /// properties edited, notes added, removed or renamed, another vault opened, or the
    /// sources folder or tag setting changed.
    pub fn graph_generation(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.index.links_generation().hash(&mut h);
        // Which notes are sources follows these settings, not the notes.
        self.config.notes.sources_folder.hash(&mut h);
        self.config.notes.sources_tag.hash(&mut h);
        h.finish()
    }

    /// The whole vault as a graph, showing what `filter` asks for.
    pub fn vault_graph(&self, filter: &GraphFilter) -> VaultGraph {
        let mut notes: Vec<_> = self.index.note_connections().collect();
        // Ties on case (`a.md`, `A.md`) broken by the exact path, so the order never
        // depends on the index's hash map.
        notes.sort_by_cached_key(|n| {
            let slash = normalize_slash_path(n.rel_path);
            (slash.to_lowercase(), slash)
        });

        let sources: HashSet<&Path> = notes
            .iter()
            .filter(|n| self.is_source(n.rel_path, n.tags))
            .map(|n| n.rel_path)
            .collect();
        let shown = |p: &Path| filter.sources || !sources.contains(p);

        let mut b = Builder::default();
        // Many notes link to the same few targets: resolve each once.
        let mut resolved: HashMap<String, Option<PathBuf>> = HashMap::new();
        // Every note first, so notes come before what they link to and keep their order.
        let mut note_idx: BTreeMap<&Path, usize> = BTreeMap::new();
        for n in notes.iter().filter(|n| shown(n.rel_path)) {
            let is_source = sources.contains(n.rel_path);
            let text = |key: &str| n.frontmatter.get(key).and_then(property_text);
            let label = if is_source {
                text("title").unwrap_or_else(|| n.title.to_owned())
            } else {
                n.title.to_owned()
            };
            let idx = b.node(VaultGraph::note_id(n.rel_path), |id| GraphNode {
                id,
                kind: if is_source {
                    GraphNodeKind::Source
                } else {
                    GraphNodeKind::Note
                },
                label,
                path: Some(n.rel_path.to_path_buf()),
                url: if is_source {
                    text(SOURCE_URL_KEY)
                } else {
                    None
                },
                target: None,
                degree: 0,
            });
            note_idx.insert(n.rel_path, idx);
        }

        for n in &notes {
            let Some(&from) = note_idx.get(n.rel_path) else {
                continue;
            };
            let embeds = n.embeds.iter().map(|t| (t.as_str(), LinkKind::Wiki, true));
            let links = n.link_targets().map(|(t, kind)| (t, kind, false));
            for (target, kind, is_embed) in links.chain(embeds) {
                let markdown_found;
                let found = match kind {
                    LinkKind::Wiki => resolved
                        .entry(target.to_owned())
                        .or_insert_with(|| self.index.resolve_wikilink(target)),
                    // A path, counted from the linking note's folder: not shared.
                    LinkKind::Markdown => {
                        markdown_found = self.index.resolve_markdown_link(n.rel_path, target);
                        &markdown_found
                    }
                };
                // A picture or other file embedded is neither a note nor a missing one; a
                // dotted name (`Release 1.0`) is a note when the vault has one.
                if is_embed && found.is_none() && !doc_markdown::embed::names_a_note(target) {
                    continue;
                }
                match found.clone() {
                    Some(path) => {
                        // A note hidden by the filter (a source) takes its links with it.
                        if let Some(&to) = note_idx.get(path.as_path()) {
                            let kind = if sources.contains(path.as_path()) {
                                GraphEdgeKind::Cites
                            } else {
                                GraphEdgeKind::Link
                            };
                            b.edge(from, to, kind);
                        }
                    }
                    None if filter.missing_notes => {
                        // A Markdown link's missing note is where clicking it would look
                        // first, as a vault path.
                        let target = match kind {
                            LinkKind::Wiki => target.trim().to_owned(),
                            LinkKind::Markdown => {
                                match doc_markdown::note_link_candidates(n.rel_path, target)
                                    .into_iter()
                                    .next()
                                {
                                    Some((p, _)) => normalize_slash_path(&p),
                                    None => continue,
                                }
                            }
                        };
                        let key = missing_note_key(&target);
                        let to = b.node(format!("missing:{key}"), |id| GraphNode {
                            id,
                            kind: GraphNodeKind::MissingNote,
                            label: target.clone(),
                            path: None,
                            url: None,
                            target: Some(target.clone()),
                            degree: 0,
                        });
                        b.edge(from, to, GraphEdgeKind::Link);
                    }
                    None => {}
                }
            }
            if filter.web {
                let node = &b.graph.nodes[from];
                if let Some((url, label)) = node.url.clone().zip(Some(node.label.clone())) {
                    b.web(from, &url, Some(&label), filter);
                }
                for link in n.web_links {
                    b.web(from, &link.url, link.text.as_deref(), filter);
                }
            }
            if filter.tags {
                let mut tags: Vec<&String> = n.tags.iter().collect();
                tags.sort();
                for tag in tags {
                    let to = b.node(format!("tag:{tag}"), |id| GraphNode {
                        id,
                        kind: GraphNodeKind::Tag,
                        label: format!("#{tag}"),
                        path: None,
                        url: None,
                        target: None,
                        degree: 0,
                    });
                    b.edge(from, to, GraphEdgeKind::Tagged);
                }
            }
        }

        let graph = b.finish();
        if filter.orphans {
            return graph;
        }
        let keep: Vec<bool> = graph.nodes.iter().map(|n| n.degree > 0).collect();
        graph.retain(&keep)
    }

    /// The open note's neighbourhood: everything within `depth` edges of `rel_path`, with
    /// what `filter` asks for. The note itself is always in it, even with no links.
    pub fn local_graph(&self, rel_path: &Path, depth: usize, filter: &GraphFilter) -> VaultGraph {
        self.local_graph_around(rel_path, depth, filter, &[])
    }

    /// [`Self::local_graph`] that also shows the neighbours of the nodes in `also`
    /// ([`VaultGraph::local_around`]).
    pub fn local_graph_around(
        &self,
        rel_path: &Path,
        depth: usize,
        filter: &GraphFilter,
        also: &[&str],
    ) -> VaultGraph {
        let all = self.vault_graph(&GraphFilter {
            orphans: true,
            ..filter.clone()
        });
        all.local_around(&VaultGraph::note_id(rel_path), depth, also)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use doc_storage::MemoryStore;

    use super::*;

    fn kernel(notes: &[(&str, &str)]) -> WorkspaceKernel {
        let store = Arc::new(MemoryStore::with_notes("V", notes.iter().copied()).unwrap());
        let mut kernel = WorkspaceKernel::default();
        kernel.open_store(store, None).unwrap();
        kernel
    }

    fn edges(g: &VaultGraph) -> Vec<(String, String, GraphEdgeKind)> {
        g.edges
            .iter()
            .map(|e| (g.nodes[e.from].id.clone(), g.nodes[e.to].id.clone(), e.kind))
            .collect()
    }

    fn ids(g: &VaultGraph) -> Vec<&str> {
        g.nodes.iter().map(|n| n.id.as_str()).collect()
    }

    fn e(from: &str, to: &str, kind: GraphEdgeKind) -> (String, String, GraphEdgeKind) {
        (from.into(), to.into(), kind)
    }

    fn sample() -> WorkspaceKernel {
        kernel(&[
            (
                "Market.md",
                "#research\nSee [[Acme]] and [[Rival]] (not written). \
                 Report: [Q3](https://www.acme.com/q3), also https://acme.com/blog \
                 and https://news.example/a. Cited [[Sources/Acme raises prices]].\n\
                 ![[chart.png]] ![[Acme]]",
            ),
            (
                "Acme.md",
                "---\ntags: [company]\n---\nBack to [[market]]. [[Acme]]",
            ),
            (
                "Sources/Acme raises prices.md",
                "---\ntitle: Acme raises prices\nurl: https://acme.com/news/1\n---\nText",
            ),
            ("Lonely.md", "Nothing here."),
        ])
    }

    #[test]
    fn notes_links_missing_notes_sources_sites_and_tags() {
        use GraphEdgeKind::*;
        let g = sample().vault_graph(&GraphFilter::default());
        assert_eq!(
            ids(&g),
            [
                "note:Acme.md",
                "note:Lonely.md",
                "note:Market.md",
                "note:Sources/Acme raises prices.md",
                "tag:company",
                "missing:rival",
                "site:acme.com",
                "site:news.example",
                "tag:research",
            ]
        );
        assert_eq!(
            edges(&g),
            [
                e("note:Acme.md", "note:Market.md", Link),
                e("note:Acme.md", "tag:company", Tagged),
                e("note:Market.md", "note:Acme.md", Link),
                e(
                    "note:Market.md",
                    "note:Sources/Acme raises prices.md",
                    Cites
                ),
                e("note:Market.md", "missing:rival", Link),
                e("note:Market.md", "site:acme.com", Web),
                e("note:Market.md", "site:news.example", Web),
                e("note:Market.md", "tag:research", Tagged),
                e("note:Sources/Acme raises prices.md", "site:acme.com", Web),
            ]
        );
        let source = &g.nodes[g.node("note:Sources/Acme raises prices.md").unwrap()];
        assert_eq!(source.kind, GraphNodeKind::Source);
        assert_eq!(source.url.as_deref(), Some("https://acme.com/news/1"));
        let missing = &g.nodes[g.node("missing:rival").unwrap()];
        assert_eq!(missing.target.as_deref(), Some("Rival"));
        assert_eq!(g.nodes[g.node("note:Market.md").unwrap()].degree, 7);
        assert_eq!(g.nodes[g.node("note:Lonely.md").unwrap()].degree, 0);
    }

    #[test]
    fn an_expanded_site_shows_its_addresses() {
        use GraphEdgeKind::*;
        let filter = GraphFilter {
            expanded_sites: BTreeSet::from(["acme.com".to_owned()]),
            missing_notes: false,
            tags: false,
            ..GraphFilter::default()
        };
        let g = sample().vault_graph(&filter);
        let web: Vec<_> = edges(&g).into_iter().filter(|x| x.2 == Web).collect();
        assert_eq!(
            web,
            [
                e("note:Market.md", "url:https://www.acme.com/q3", Web),
                e("note:Market.md", "url:https://acme.com/blog", Web),
                e("note:Market.md", "site:news.example", Web),
                e(
                    "note:Sources/Acme raises prices.md",
                    "url:https://acme.com/news/1",
                    Web
                ),
                e("url:https://www.acme.com/q3", "site:acme.com", Web),
                e("url:https://acme.com/blog", "site:acme.com", Web),
                e("url:https://acme.com/news/1", "site:acme.com", Web),
            ]
        );
        let q3 = &g.nodes[g.node("url:https://www.acme.com/q3").unwrap()];
        assert_eq!(q3.label, "Q3");
        assert_eq!(
            g.nodes[g.node("url:https://acme.com/blog").unwrap()].label,
            "acme.com/blog"
        );
    }

    #[test]
    fn filters_hide_kinds_and_orphans() {
        let filter = GraphFilter {
            missing_notes: false,
            sources: false,
            web: false,
            tags: false,
            orphans: false,
            ..GraphFilter::default()
        };
        let g = sample().vault_graph(&filter);
        assert_eq!(ids(&g), ["note:Acme.md", "note:Market.md"]);
        assert_eq!(g.edges.len(), 2);
    }

    #[test]
    fn the_local_graph_reaches_out_by_depth() {
        let k = sample();
        let filter = GraphFilter::default();
        let one = k.local_graph(Path::new("Acme.md"), 1, &filter);
        assert_eq!(ids(&one), ["note:Acme.md", "note:Market.md", "tag:company"]);
        let two = k.local_graph(Path::new("Acme.md"), 2, &filter);
        assert_eq!(two.nodes.len(), 8, "{:?}", ids(&two));
        assert!(two.node("note:Lonely.md").is_none());
        // A note with no links is its own graph.
        let lonely = k.local_graph(
            Path::new("Lonely.md"),
            2,
            &GraphFilter {
                orphans: false,
                ..filter
            },
        );
        assert_eq!(ids(&lonely), ["note:Lonely.md"]);
        assert!(
            k.local_graph(Path::new("Nope.md"), 1, &GraphFilter::default())
                .nodes
                .is_empty()
        );
    }

    #[test]
    fn missing_note_spellings_and_embeds() {
        let k = kernel(&[(
            "A.md",
            "[[Foo]] [[foo.md]] [[Foo.MD]] [[Folder/Foo]] [[Folder\\Foo]] \
             ![[Draft]] ![[pic.png]] ![[Folder/scan.PDF]]",
        )]);
        let g = k.vault_graph(&GraphFilter::default());
        assert_eq!(
            ids(&g),
            [
                "note:A.md",
                "missing:foo",
                "missing:folder/foo",
                "missing:draft"
            ]
        );
        assert_eq!(g.nodes[1].label, "Foo");
    }

    #[test]
    fn both_link_styles_to_one_missing_note_give_one_node() {
        let k = kernel(&[
            ("A.md", "[[Othr]] [x](Othr.md) [y](othr.MD)"),
            ("Sub/B.md", "[[Othr]] [z](../Othr.md) [w](Othr.md)"),
        ]);
        let g = k.vault_graph(&GraphFilter::default());
        // `[w](Othr.md)` from `Sub/` means `Sub/Othr.md`, another note.
        assert_eq!(
            ids(&g),
            [
                "note:A.md",
                "note:Sub/B.md",
                "missing:othr",
                "missing:sub/othr"
            ]
        );
    }

    #[test]
    fn case_only_twins_keep_one_order() {
        let first =
            ids(&kernel(&[("a.md", "[[x1]]"), ("A.md", "[[x2]]")])
                .vault_graph(&GraphFilter::default()))
            .join(",");
        for _ in 0..20 {
            let k = kernel(&[("a.md", "[[x1]]"), ("A.md", "[[x2]]")]);
            assert_eq!(
                ids(&k.vault_graph(&GraphFilter::default())).join(","),
                first
            );
        }
    }

    #[test]
    fn the_generation_moves_with_settings_and_vaults() {
        let mut k = sample();
        let g0 = k.graph_generation();
        k.config.notes.sources_folder = "Other".into();
        assert_ne!(k.graph_generation(), g0, "sources folder");
        let a = sample().graph_generation();
        let b = sample().graph_generation();
        assert_ne!(a, b, "a vault opened again starts afresh");
        // A link's text is part of what an expanded site shows.
        let mut k = kernel(&[("A.md", "[Q3](https://a.com/x)")]);
        let g = k.graph_generation();
        k.index
            .upsert_note("A.md".into(), "[Q4 report](https://a.com/x)");
        assert_ne!(k.graph_generation(), g, "a link's text");
    }

    #[test]
    fn the_generation_moves_with_connections_not_prose() {
        let mut k = sample();
        let g0 = k.graph_generation();
        k.index
            .upsert_note("Lonely.md".into(), "Nothing here, still.\n\nMore words.");
        assert_eq!(k.graph_generation(), g0, "prose only");
        k.index.upsert_note("Lonely.md".into(), "Now [[Acme]].");
        let g1 = k.graph_generation();
        assert_ne!(g1, g0, "a link");
        k.index
            .upsert_note("Lonely.md".into(), "Moved down\n\nNow [[Acme]].");
        assert_eq!(k.graph_generation(), g1, "a link moved");
        k.index
            .upsert_note("Lonely.md".into(), "Now [[Acme]] https://x.org");
        let g2 = k.graph_generation();
        assert_ne!(g2, g1, "a web link");
        k.index
            .upsert_note("Lonely.md".into(), "#tagged Now [[Acme]] https://x.org");
        assert_ne!(k.graph_generation(), g2, "a tag");
        let g3 = k.graph_generation();
        k.index.upsert_note("New.md".into(), "");
        assert_ne!(k.graph_generation(), g3, "a new note");
    }

    #[test]
    fn a_thousand_note_vault_builds_quickly() {
        let notes: Vec<(String, String)> = (0..1000)
            .map(|i| {
                (
                    format!("group_{:02}/Note_{i:04}.md", i / 50),
                    format!(
                        "#topic{} Links to [[Note_{:04}]], [[Note_{:04}]] and [[Draft {}]].\n\
                         See https://site{}.example/page/{i} and [ref](https://shared.example/{i}).\n",
                        i % 20,
                        (i + 1) % 1000,
                        i % 10,
                        i % 30,
                        i % 40,
                    ),
                )
            })
            .collect();
        let k = kernel(
            &notes
                .iter()
                .map(|(p, c)| (p.as_str(), c.as_str()))
                .collect::<Vec<_>>(),
        );
        let start = std::time::Instant::now();
        let g = k.vault_graph(&GraphFilter::default());
        let took = start.elapsed();
        // 1000 notes, 30 missing drafts, 41 sites, 20 tags.
        assert_eq!(g.nodes.len(), 1000 + 30 + 41 + 20);
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        eprintln!("1000-note graph: {took:?}, {} edges", g.edges.len());
    }

    #[test]
    fn a_local_graph_keeps_expanded_sites_and_picked_tags_neighbours() {
        let kernel = kernel(&[
            ("Hub.md", "#t https://site.example/a https://site.example/b"),
            ("Other.md", "#t"),
            ("Third.md", "#t"),
        ]);
        let mut filter = GraphFilter {
            tags: true,
            web: true,
            ..GraphFilter::default()
        };
        filter.expanded_sites.insert("site.example".into());
        let g = kernel.local_graph(Path::new("Hub.md"), 1, &filter);
        assert!(
            g.node("site:site.example").is_some(),
            "the site stays to group it again"
        );
        assert!(g.node("url:https://site.example/a").is_some());
        assert!(g.node("note:Other.md").is_none());
        let g = kernel.local_graph_around(Path::new("Hub.md"), 1, &filter, &["tag:t"]);
        assert!(g.node("note:Other.md").is_some() && g.node("note:Third.md").is_some());
    }
}
