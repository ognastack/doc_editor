//! Every method the API has, described once: the app dispatches on these names, the CLI builds
//! its commands and help from them, and the MCP server its tools.

/// What a parameter holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    String,
    /// A string that may be long or span lines (the CLI reads `-` from standard input).
    Text,
    Integer,
}

impl ParamKind {
    /// Its JSON Schema type.
    pub fn json_type(self) -> &'static str {
        match self {
            ParamKind::String | ParamKind::Text => "string",
            ParamKind::Integer => "integer",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ParamSpec {
    pub name: &'static str,
    pub kind: ParamKind,
    pub required: bool,
    /// Given in order without a `--name` on the command line.
    pub positional: bool,
    pub doc: &'static str,
}

/// What a method does to the vault, which decides whether the user's access setting for the
/// vault (off, read only, read and write) lets a caller use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodKind {
    /// Reads notes or what the user is looking at; changes nothing.
    Read,
    /// Changes notes: creates, edits, replaces, renames or adds to them, on disk or in the
    /// user's open tabs.
    Write,
    /// Changes only what the user sees (which note is shown, where the cursor is), never a
    /// file, so it is allowed wherever reading is.
    Ui,
}

#[derive(Debug, Clone, Copy)]
pub struct MethodSpec {
    /// The JSON-RPC method: `note.append`.
    pub name: &'static str,
    /// The CLI command: `doc append`.
    pub command: &'static str,
    pub summary: &'static str,
    /// Whether it reads, writes, or only moves the user's view.
    pub kind: MethodKind,
    pub params: &'static [ParamSpec],
}

impl MethodSpec {
    /// Whether it changes notes.
    pub fn writes(&self) -> bool {
        self.kind == MethodKind::Write
    }

    /// The MCP tool's name: `note_append`.
    pub fn tool_name(&self) -> String {
        self.name.replace('.', "_")
    }
}

const fn pos(name: &'static str, kind: ParamKind, doc: &'static str) -> ParamSpec {
    ParamSpec {
        name,
        kind,
        required: true,
        positional: true,
        doc,
    }
}

const fn opt(name: &'static str, kind: ParamKind, doc: &'static str) -> ParamSpec {
    ParamSpec {
        name,
        kind,
        required: false,
        positional: false,
        doc,
    }
}

use ParamKind::{Integer, String as Str, Text};

const NOTE: &str =
    "A note: its vault path (Research/Editors.md, .md optional) or its link name (Editors).";
const NOTE_PART: &str = "A note (its vault path or link name), optionally with #Heading, \
     #Heading#Subheading or #^block-id for only that part.";
const BASE_HASH: &str = "The hash from when you read the note; the change is refused if the \
     note changed since (read it again then).";

/// Every method. Each has a [`MethodKind`]; the choices that need a word:
/// - `vault.info`, `editor.active`: `Read`. They change nothing, but they tell what the user
///   has open (and `editor.active` the selected text), so they need read access.
/// - `editor.open`: `Ui`. It shows a note in a tab and moves the cursor, which changes no file
///   and nothing the note says; a read-only caller may point the user at a note. Opening a
///   note runs the user's plugins' on-open hooks, which may do what those plugins do; the
///   editor answers at most one a frame, and none for the note already in front.
/// - `capture`: `Write`. It adds to the inbox or today's daily note (and may create it).
/// - `note.rename`: `Write`. It moves the note and rewrites the links to it in other notes.
/// - `links.check`, `link.resolve`, `link.to`, `graph.*`, `search.*`, `tags.*`,
///   `templates.list`, `notes.list`, `note.read`: `Read`; none of them touches a file.
pub const METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "vault.info",
        command: "info",
        summary: "The open vault: name, folder, note count, and the note the user has open.",
        kind: MethodKind::Read,
        params: &[],
    },
    MethodSpec {
        name: "notes.list",
        command: "list",
        summary: "Notes in the vault, optionally in a folder or with a tag.",
        kind: MethodKind::Read,
        params: &[
            opt("folder", Str, "Only notes in this folder (and below)."),
            opt("tag", Str, "Only notes with this tag (without #)."),
            opt("limit", Integer, "At most this many (default 200)."),
        ],
    },
    MethodSpec {
        name: "note.read",
        command: "read",
        summary: "A note's text (with the user's unsaved edits), its hash for later edits, tags \
             and properties, and the notes it embeds as cards (an embed on a line of its \
             own; listed, not expanded). Note#Heading or \
             Note#^block reads only that section or block, with its lines in `part`, and no \
             `hash` (writing the part back as the note would cut the note down to it): \
             `note_hash` is the whole note's, for appending under a heading.",
        kind: MethodKind::Read,
        params: &[pos("note", Str, NOTE_PART)],
    },
    MethodSpec {
        name: "note.create",
        command: "new",
        summary: "Create a note. Gives back its path and the link to it.",
        kind: MethodKind::Write,
        params: &[
            pos(
                "name",
                Str,
                "The note's name (its title and file name), e.g. Pricing summary.",
            ),
            opt(
                "folder",
                Str,
                "The folder to create it in (default: the vault's top).",
            ),
            opt(
                "template",
                Str,
                "A template note to start from (a note name or path).",
            ),
            opt(
                "content",
                Text,
                "The note's text (default: a heading with its name).",
            ),
        ],
    },
    MethodSpec {
        name: "note.append",
        command: "append",
        summary: "Add text at the end of a note, or at the end of one of its sections.",
        kind: MethodKind::Write,
        params: &[
            pos("note", Str, NOTE),
            pos("text", Text, "The lines to add."),
            opt(
                "heading",
                Str,
                "Add at the end of the section under this heading (e.g. Sources).",
            ),
            opt("base_hash", Str, BASE_HASH),
        ],
    },
    MethodSpec {
        name: "note.edit",
        command: "edit",
        summary: "Replace one exact passage of a note (it must appear exactly once).",
        kind: MethodKind::Write,
        params: &[
            pos("note", Str, NOTE),
            pos("old", Text, "The text to replace, exactly as in the note."),
            pos("new", Text, "What to put instead."),
            opt("base_hash", Str, BASE_HASH),
        ],
    },
    MethodSpec {
        name: "note.write",
        command: "write",
        summary: "Replace a note's whole text. Needs the hash from reading it.",
        kind: MethodKind::Write,
        params: &[
            pos("note", Str, NOTE),
            pos("content", Text, "The note's new text."),
            ParamSpec {
                required: true,
                ..opt("base_hash", Str, BASE_HASH)
            },
        ],
    },
    MethodSpec {
        name: "note.rename",
        command: "rename",
        summary: "Rename or move a note, and update every link to it ([[links]] and \
             [text](Other.md) links, and the note's own relative links when it moves).",
        kind: MethodKind::Write,
        params: &[
            pos("note", Str, NOTE),
            pos(
                "to",
                Str,
                "The new name (same folder) or vault path (Archive/Old ideas).",
            ),
        ],
    },
    MethodSpec {
        name: "link.to",
        command: "link",
        summary: "The correct [[link]] to a note, to paste into text.",
        kind: MethodKind::Read,
        params: &[
            pos("note", Str, NOTE),
            opt("heading", Str, "Link to this heading in the note."),
            opt("alias", Str, "The text the link shows."),
        ],
    },
    MethodSpec {
        name: "link.resolve",
        command: "resolve",
        summary: "Which note a [[link]] target goes to.",
        kind: MethodKind::Read,
        params: &[pos(
            "target",
            Str,
            "What is inside the [[ ]], e.g. Editors or Design/Renderer.",
        )],
    },
    MethodSpec {
        name: "links.check",
        command: "check",
        summary: "Links in a text that go nowhere or to one of several notes, with the links \
             probably meant.",
        kind: MethodKind::Read,
        params: &[
            pos(
                "text",
                Text,
                "Markdown text with [[links]] or [text](Other.md) links.",
            ),
            opt(
                "note",
                Str,
                "The note the text is in: [text](../Other.md) links count from its folder \
                 (default: the vault's top).",
            ),
        ],
    },
    MethodSpec {
        name: "links.out",
        command: "out",
        summary: "The links in a note ([[links]] and [text](Other.md) links): where each goes, \
             or that it goes nowhere.",
        kind: MethodKind::Read,
        params: &[pos("note", Str, NOTE)],
    },
    MethodSpec {
        name: "links.back",
        command: "back",
        summary: "The notes that link to a note (backlinks), with the line of each link.",
        kind: MethodKind::Read,
        params: &[pos("note", Str, NOTE)],
    },
    MethodSpec {
        name: "graph.around",
        command: "around",
        summary: "The notes within a few links of a note, and the links between them.",
        kind: MethodKind::Read,
        params: &[
            pos("note", Str, NOTE),
            opt(
                "depth",
                Integer,
                "How many links away (default 1, at most 3).",
            ),
        ],
    },
    MethodSpec {
        name: "graph.path",
        command: "path",
        summary: "The shortest chain of links between two notes (following links either way).",
        kind: MethodKind::Read,
        params: &[pos("from", Str, NOTE), pos("to", Str, NOTE)],
    },
    MethodSpec {
        name: "search.text",
        command: "search",
        summary: "Full-text search: the lines that match, by note.",
        kind: MethodKind::Read,
        params: &[
            pos("query", Str, "Words to find (all of them, any case)."),
            opt("limit", Integer, "At most this many notes (default 20)."),
        ],
    },
    MethodSpec {
        name: "search.titles",
        command: "find",
        summary: "Notes whose name or path fuzzily matches.",
        kind: MethodKind::Read,
        params: &[
            pos("query", Str, "Part of a name, e.g. rend for Renderer."),
            opt("limit", Integer, "At most this many (default 10)."),
        ],
    },
    MethodSpec {
        name: "tags.list",
        command: "tags",
        summary: "Every tag in the vault, with how many notes have it.",
        kind: MethodKind::Read,
        params: &[],
    },
    MethodSpec {
        name: "tags.notes",
        command: "tag",
        summary: "The notes with a tag.",
        kind: MethodKind::Read,
        params: &[pos("tag", Str, "The tag, with or without #.")],
    },
    MethodSpec {
        name: "templates.list",
        command: "templates",
        summary: "The vault's note templates.",
        kind: MethodKind::Read,
        params: &[],
    },
    MethodSpec {
        name: "capture",
        command: "capture",
        summary: "Quick capture: add a timestamped item to the inbox or today's daily note.",
        kind: MethodKind::Write,
        params: &[pos("text", Text, "What to capture.")],
    },
    MethodSpec {
        name: "editor.active",
        command: "active",
        summary: "The note the user is looking at: its path, cursor line and selected text.",
        kind: MethodKind::Read,
        params: &[],
    },
    MethodSpec {
        name: "editor.open",
        command: "open",
        summary: "Show a note to the user in the editor.",
        kind: MethodKind::Ui,
        params: &[
            pos("note", Str, NOTE),
            opt("line", Integer, "Put the cursor on this line (from 1)."),
        ],
    },
];

/// The method called `name`.
pub fn method(name: &str) -> Option<&'static MethodSpec> {
    METHODS.iter().find(|m| m.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_and_commands_are_unique_and_positionals_come_first() {
        let names: HashSet<_> = METHODS.iter().map(|m| m.name).collect();
        let commands: HashSet<_> = METHODS.iter().map(|m| m.command).collect();
        assert_eq!(names.len(), METHODS.len());
        assert_eq!(commands.len(), METHODS.len());
        for m in METHODS {
            let first_named = m.params.iter().position(|p| !p.positional);
            if let Some(i) = first_named {
                assert!(m.params[i..].iter().all(|p| !p.positional), "{}", m.name);
            }
            assert!(
                m.tool_name()
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            );
        }
    }

    /// Every method that changes a file is `Write`, so read-only access refuses it. A new
    /// method must be added to one of these lists, which makes its author decide.
    #[test]
    fn every_method_is_categorised_and_every_file_change_is_a_write() {
        const WRITES: &[&str] = &[
            "note.create",
            "note.append",
            "note.edit",
            "note.write",
            "note.rename",
            "capture",
        ];
        const UI: &[&str] = &["editor.open"];
        const READS: &[&str] = &[
            "vault.info",
            "notes.list",
            "note.read",
            "link.to",
            "link.resolve",
            "links.check",
            "links.out",
            "links.back",
            "graph.around",
            "graph.path",
            "search.text",
            "search.titles",
            "tags.list",
            "tags.notes",
            "templates.list",
            "editor.active",
        ];
        for m in METHODS {
            let expected = if WRITES.contains(&m.name) {
                MethodKind::Write
            } else if UI.contains(&m.name) {
                MethodKind::Ui
            } else if READS.contains(&m.name) {
                MethodKind::Read
            } else {
                panic!(
                    "{} is in no list: decide whether it reads or writes",
                    m.name
                );
            };
            assert_eq!(m.kind, expected, "{}", m.name);
            assert_eq!(m.writes(), expected == MethodKind::Write);
        }
        assert_eq!(WRITES.len() + UI.len() + READS.len(), METHODS.len());
    }
}
