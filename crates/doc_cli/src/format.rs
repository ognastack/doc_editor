//! Answers as text for people and agents reading a terminal.

use std::io::Write;

use doc_api::{MethodSpec, RpcError, codes, untrusted};
use serde_json::Value;

/// `[web] ` for a list item from a note clipped from the web, else nothing.
fn web_mark(item: &Value) -> &'static str {
    if item["provenance"]["kind"].as_str() == Some("web") || item["web"].as_bool() == Some(true) {
        "[web] "
    } else {
        ""
    }
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// A hash's first 16 characters (cut by character: it comes from the editor, unchecked).
fn short_hash(v: &Value) -> String {
    s(v).chars().take(16).collect()
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// A command's help: usage, what it does, and its options.
pub fn help(m: &MethodSpec) -> String {
    let mut usage = format!("doc {}", m.command);
    for p in m.params.iter().filter(|p| p.positional) {
        usage.push_str(&format!(" <{}>", p.name));
    }
    if m.params.iter().any(|p| !p.positional) {
        usage.push_str(" [options]");
    }
    let mut out = format!("{usage}\n\n{}\n", m.summary);
    if !m.params.is_empty() {
        out.push('\n');
        for p in m.params {
            let name = if p.positional {
                format!("<{}>", p.name)
            } else {
                format!("--{}", p.name.replace('_', "-"))
            };
            let required = if p.required && !p.positional {
                " (required)"
            } else {
                ""
            };
            out.push_str(&format!("  {name:14} {}{required}\n", p.doc));
        }
    }
    if m.name == "note.read" {
        out.push_str(&format!(
            "  {:14} {}\n",
            "--raw",
            "the text exactly as it is, for writing it back (a note clipped from the web is \
             otherwise printed after a warning, between two fence lines; with --raw those go \
             to stderr)"
        ));
    }
    out.push_str(&format!(
        "\nMethod: {}{}",
        m.name,
        if m.writes() {
            " (changes the vault)"
        } else {
            ""
        }
    ));
    out
}

/// An error, with what the caller can do about it.
pub fn error(e: &RpcError) -> String {
    let mut out = format!("doc: {}", e.message);
    if let Some(data) = &e.data {
        match e.code {
            codes::AMBIGUOUS => {
                out.push_str("\n  name one of:");
                for m in list(data, "matches") {
                    out.push_str(&format!("\n    {}", s(m)));
                }
            }
            codes::CONFLICT => {
                out.push_str(&format!("\n  current hash: {}", s(&data["current_hash"])));
            }
            codes::FORBIDDEN => {
                let folders: Vec<&str> = list(data, "allowed_folders").map(s).collect();
                if data.get("allowed_folders").is_some() {
                    match folders.as_slice() {
                        [] => out.push_str("\n  allowed folders: none"),
                        some => out.push_str(&format!("\n  allowed folders: {}", some.join(", "))),
                    }
                }
                let notes: Vec<&str> = list(data, "notes").map(s).collect();
                if !notes.is_empty() {
                    out.push_str("\n  notes outside them:");
                    for n in notes {
                        out.push_str(&format!("\n    {n}"));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// `doc info`'s access line: the level, and where writes may go when folders limit them.
fn access_line(access: &str, write_folders: &Value) -> String {
    let Some(folders) = write_folders.as_array() else {
        return format!("access: {access}");
    };
    let folders: Vec<&str> = folders.iter().filter_map(Value::as_str).collect();
    match folders.as_slice() {
        [] => format!("access: {access} (writes nowhere: no folders allowed)"),
        some => format!("access: {access} (writes only in {})", some.join(", ")),
    }
}

fn issues(v: &Value) -> String {
    let mut out = String::new();
    for i in list(v, "link_issues").chain(list(v, "issues")) {
        let suggestions: Vec<&str> = list(i, "suggestions").map(s).collect();
        let problem = match s(&i["problem"]) {
            "ambiguous" => "is ambiguous",
            _ => "goes nowhere",
        };
        out.push_str(&format!(
            "warning: line {}: {} {problem}",
            i["line"],
            s(&i["link"])
        ));
        if !suggestions.is_empty() {
            out.push_str(&format!("; did you mean {}?", suggestions.join(" or ")));
        }
        out.push('\n');
    }
    out
}

fn note_lines(v: &Value, key: &str) {
    for n in list(v, key) {
        match n["link"].as_str() {
            Some(link) => println!("{}{}  {link}", web_mark(n), s(&n["path"])),
            None => println!("{}{}", web_mark(n), s(&n["path"])),
        }
    }
}

/// How an answer is printed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// `doc read --raw`: the note's text exactly as it is on stdout (the warning and fence
    /// for a web note go to stderr).
    pub raw: bool,
}

/// `text` safe to print to a terminal: control characters other than tab and newline
/// (escape sequences, carriage returns, C1 controls) become `�`. Notes rarely hold them;
/// a clipped page could, to rewrite what the terminal shows.
pub fn terminal_safe(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

/// Print a successful answer to `method`, as `opts` say.
pub fn print_with(method: &str, v: &Value, opts: Options) {
    match method {
        "vault.info" => {
            println!("vault:  {} ({} notes)", s(&v["name"]), v["notes"]);
            println!("folder: {}", s(&v["root"]));
            if let Some(active) = v["active"].as_str() {
                println!("active: {active}");
            }
            if let Some(access) = v["access"].as_str() {
                println!("{}", access_line(access, &v["write_folders"]));
            }
            if v["ask_before_changes"].as_bool() == Some(true) {
                println!("asks:   the user approves each change");
            }
            if let Some(n) = v["web_sources_read"].as_u64().filter(|n| *n > 0) {
                println!(
                    "web:    {n} note{} clipped from the web read in this session",
                    if n == 1 { "" } else { "s" }
                );
            }
        }
        "notes.list" => {
            note_lines(v, "notes");
            let shown = list(v, "notes").count();
            let total = v["total"].as_u64().unwrap_or(0);
            if total as usize > shown {
                eprintln!("({shown} of {total}; use --limit for more)");
            }
        }
        "search.titles" | "tags.notes" => note_lines(v, "notes"),
        "note.read" => {
            // A web note's text is fenced on stdout, after the warning; with --raw it goes
            // to stdout as it is (so it can be written back), and the fence to stderr.
            let content = s(&v["content"]);
            let sources = untrusted::web_sources(v);
            let fence = (!sources.is_empty()).then(|| untrusted::fence_lines(&sources, content));
            let shown = terminal_safe(content);
            let body = if opts.raw { content } else { shown.as_str() };
            let mut out = std::io::stdout().lock();
            match &fence {
                Some((header, begin, _)) if opts.raw => eprintln!("{header}\n{begin}"),
                Some((header, begin, _)) => {
                    let _ = writeln!(out, "{header}\n{begin}");
                }
                None => {}
            }
            let _ = write!(out, "{body}");
            if !body.ends_with('\n') && !body.is_empty() {
                let _ = writeln!(out);
            }
            match &fence {
                Some((_, _, end)) if opts.raw => {
                    let _ = out.flush();
                    eprintln!("{end}");
                }
                Some((_, _, end)) => {
                    let _ = writeln!(out, "{end}");
                }
                None => {}
            }
            let _ = out.flush();
            drop(out);
            let part = match v["part"]["start_line"].as_u64() {
                Some(a) => format!(
                    "  lines {a}-{}",
                    v["part"]["end_line"].as_u64().unwrap_or(a)
                ),
                None => String::new(),
            };
            // A part read has only the note's hash, which is no base to write the part with.
            let hash = match v.get("hash") {
                Some(h) => format!("hash {}", short_hash(h)),
                None => format!("note hash {}", short_hash(&v["note_hash"])),
            };
            eprintln!(
                "({}{part}  {hash}{})",
                s(&v["path"]),
                if v["unsaved"].as_bool() == Some(true) {
                    "  with unsaved edits"
                } else {
                    ""
                }
            );
        }
        "note.create" | "note.append" | "note.edit" | "note.write" => {
            let verb = if v["created"].as_bool() == Some(true) {
                "created"
            } else {
                "updated"
            };
            println!(
                "{verb} {}  {}  hash {}",
                s(&v["path"]),
                s(&v["link"]),
                short_hash(&v["hash"])
            );
            eprint!("{}", issues(v));
        }
        "note.rename" => {
            println!(
                "renamed {} → {}  {}",
                s(&v["from"]),
                s(&v["to"]),
                s(&v["link"])
            );
            let updated: Vec<&str> = list(v, "updated").map(s).collect();
            if !updated.is_empty() {
                println!("links updated in: {}", updated.join(", "));
            }
            for f in list(v, "failed") {
                eprintln!(
                    "warning: links in {} were not updated: {}",
                    s(&f["path"]),
                    s(&f["reason"])
                );
            }
        }
        "link.to" => println!("{}", s(&v["link"])),
        "link.resolve" => {
            println!("{}", v["path"].as_str().unwrap_or("(no note)"));
            if !v["issue"].is_null() {
                eprint!("{}", issues(&serde_json::json!({ "issues": [v["issue"]] })));
            }
        }
        "links.check" => {
            let text = issues(v);
            if text.is_empty() {
                println!("every link goes to one note");
            } else {
                print!("{text}");
            }
        }
        "links.out" => {
            for l in list(v, "links") {
                let target = match l["path"].as_str() {
                    Some(p) => p.to_owned(),
                    None => "(no note)".to_owned(),
                };
                println!(
                    "{:>4}  [[{}]] → {}{target}",
                    l["line"],
                    s(&l["target"]),
                    web_mark(l)
                );
            }
        }
        "links.back" => {
            for b in list(v, "backlinks") {
                println!(
                    "{}:{}  {}{}",
                    s(&b["path"]),
                    b["line"],
                    web_mark(b),
                    terminal_safe(s(&b["text"]).trim())
                );
            }
        }
        "graph.around" => {
            for n in list(v, "notes") {
                match n["path"].as_str() {
                    Some(p) => println!("{p}"),
                    None => println!("{} (no note yet)", s(&n["label"])),
                }
            }
            let links: Vec<_> = list(v, "links").collect();
            if !links.is_empty() {
                println!();
                for l in links {
                    println!("{} → {}", s(&l["from"]), s(&l["to"]));
                }
            }
        }
        "graph.path" => match v["path"].as_array() {
            Some(p) => println!("{}", p.iter().map(s).collect::<Vec<_>>().join(" → ")),
            None => println!("(not connected by links)"),
        },
        "search.text" => {
            for r in list(v, "results") {
                for m in list(r, "matches") {
                    println!(
                        "{}:{}  {}{}",
                        s(&r["path"]),
                        m["line"],
                        web_mark(r),
                        terminal_safe(s(&m["text"]).trim())
                    );
                }
            }
        }
        "tags.list" => {
            for t in list(v, "tags") {
                println!("#{}  {}", s(&t["tag"]), t["notes"]);
            }
        }
        "templates.list" => {
            for t in list(v, "templates") {
                println!("{}", s(t));
            }
        }
        "capture" => println!("captured in {}", s(&v["path"])),
        "editor.active" => match v["path"].as_str() {
            Some(p) => {
                println!("{p}:{}", v["line"]);
                let sel = terminal_safe(s(&v["selection"]));
                let sources = untrusted::web_sources(v);
                if sources.is_empty() {
                    if !sel.is_empty() {
                        println!("selected:\n{sel}");
                    }
                } else if sel.is_empty() {
                    println!("{}", untrusted::note_notice(&sources));
                } else {
                    println!("selected:\n{}", untrusted::fenced(&sources, &sel));
                }
            }
            None => println!("(no note open)"),
        },
        "editor.open" => println!("showing {}", s(&v["path"])),
        _ => println!("{}", serde_json::to_string_pretty(v).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_lists_the_allowed_folders_and_the_notes_outside() {
        let e = RpcError::new(codes::FORBIDDEN, "Agents can only change notes in Drafts.")
            .with_data(json!({"path": "Top.md", "allowed_folders": ["Drafts", "Research"]}));
        assert_eq!(
            error(&e),
            "doc: Agents can only change notes in Drafts.\n  allowed folders: Drafts, Research"
        );
        let e = RpcError::new(codes::FORBIDDEN, "Renaming would rewrite links.")
            .with_data(json!({"notes": ["Private/Diary.md"], "allowed_folders": []}));
        assert_eq!(
            error(&e),
            "doc: Renaming would rewrite links.\n  allowed folders: none\n  notes outside \
             them:\n    Private/Diary.md"
        );
        assert_eq!(
            access_line("read_write", &Value::Null),
            "access: read_write"
        );
        assert_eq!(
            access_line("read_write", &json!([])),
            "access: read_write (writes nowhere: no folders allowed)"
        );
        assert_eq!(
            access_line("read_only", &json!(["Drafts"])),
            "access: read_only (writes only in Drafts)"
        );
    }
    use serde_json::json;

    #[test]
    fn web_list_items_are_marked() {
        assert_eq!(web_mark(&json!({"path": "A.md"})), "");
        assert_eq!(
            web_mark(&json!({"path": "A.md", "provenance": {"kind": "vault"}})),
            ""
        );
        assert_eq!(
            web_mark(&json!({"path": "S/A.md", "provenance": {"kind": "web"}})),
            "[web] "
        );
        // Lists of notes (and link targets) carry a flag, as their text isn't there.
        assert_eq!(web_mark(&json!({"path": "S/A.md", "web": true})), "[web] ");
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        assert_eq!(
            terminal_safe("a\tb\nc\u{1b}]0;pwned\u{7}\r\u{9b}2J"),
            "a\tb\nc\u{FFFD}]0;pwned\u{FFFD}\u{FFFD}\u{FFFD}2J"
        );
    }

    #[test]
    fn hashes_are_shortened_by_character() {
        assert_eq!(
            short_hash(&json!("0123456789abcdef0123")),
            "0123456789abcdef"
        );
        assert_eq!(short_hash(&json!("ab")), "ab");
        assert_eq!(short_hash(&json!("ééééééééééééééééé")), "éééééééééééééééé");
    }
}
