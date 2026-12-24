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

#[derive(Debug, Clone, Copy)]
pub struct MethodSpec {
    /// The JSON-RPC method: `note.append`.
    pub name: &'static str,
    /// The CLI command: `doc append`.
    pub command: &'static str,
    pub summary: &'static str,
    /// Whether it changes the vault.
    pub writes: bool,
    pub params: &'static [ParamSpec],
}

impl MethodSpec {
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
const BASE_HASH: &str = "The hash from when you read the note; the change is refused if the \
     note changed since (read it again then).";

pub const METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "vault.info",
        command: "info",
        summary: "The open vault: name, folder, note count, and the note the user has open.",
        writes: false,
        params: &[],
    },
    MethodSpec {
        name: "notes.list",
        command: "list",
        summary: "Notes in the vault, optionally in a folder or with a tag.",
        writes: false,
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
             and properties.",
        writes: false,
        params: &[pos("note", Str, NOTE)],
    },
    MethodSpec {
        name: "note.create",
        command: "new",
        summary: "Create a note. Gives back its path and the link to it.",
        writes: true,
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
        writes: true,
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
        writes: true,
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
        writes: true,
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
        summary: "Rename or move a note, and update every link to it.",
        writes: true,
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
        writes: false,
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
        writes: false,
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
        writes: false,
        params: &[pos("text", Text, "Markdown text with [[links]].")],
    },
    MethodSpec {
        name: "links.out",
        command: "out",
        summary: "The links in a note: where each goes, or that it goes nowhere.",
        writes: false,
        params: &[pos("note", Str, NOTE)],
    },
    MethodSpec {
        name: "links.back",
        command: "back",
        summary: "The notes that link to a note (backlinks), with the line of each link.",
        writes: false,
        params: &[pos("note", Str, NOTE)],
    },
    MethodSpec {
        name: "graph.around",
        command: "around",
        summary: "The notes within a few links of a note, and the links between them.",
        writes: false,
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
        writes: false,
        params: &[pos("from", Str, NOTE), pos("to", Str, NOTE)],
    },
    MethodSpec {
        name: "search.text",
        command: "search",
        summary: "Full-text search: the lines that match, by note.",
        writes: false,
        params: &[
            pos("query", Str, "Words to find (all of them, any case)."),
            opt("limit", Integer, "At most this many notes (default 20)."),
        ],
    },
    MethodSpec {
        name: "search.titles",
        command: "find",
        summary: "Notes whose name or path fuzzily matches.",
        writes: false,
        params: &[
            pos("query", Str, "Part of a name, e.g. rend for Renderer."),
            opt("limit", Integer, "At most this many (default 10)."),
        ],
    },
    MethodSpec {
        name: "tags.list",
        command: "tags",
        summary: "Every tag in the vault, with how many notes have it.",
        writes: false,
        params: &[],
    },
    MethodSpec {
        name: "tags.notes",
        command: "tag",
        summary: "The notes with a tag.",
        writes: false,
        params: &[pos("tag", Str, "The tag, with or without #.")],
    },
    MethodSpec {
        name: "templates.list",
        command: "templates",
        summary: "The vault's note templates.",
        writes: false,
        params: &[],
    },
    MethodSpec {
        name: "capture",
        command: "capture",
        summary: "Quick capture: add a timestamped item to the inbox or today's daily note.",
        writes: true,
        params: &[pos("text", Text, "What to capture.")],
    },
    MethodSpec {
        name: "editor.active",
        command: "active",
        summary: "The note the user is looking at: its path, cursor line and selected text.",
        writes: false,
        params: &[],
    },
    MethodSpec {
        name: "editor.open",
        command: "open",
        summary: "Show a note to the user in the editor.",
        writes: false,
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
}
