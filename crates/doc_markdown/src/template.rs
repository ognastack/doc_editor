//! Note templates: placeholder substitution for "New Note from Template…" and the daily note.
//!
//! Placeholders follow Obsidian's core Templates plugin, so existing templates keep working:
//!
//! - `{{title}}`: the new note's title (its file name without `.md`).
//! - `{{date}}` / `{{time}}`: today as `YYYY-MM-DD` / now as `HH:mm`.
//! - `{{date:FORMAT}}` / `{{time:FORMAT}}`: with a Moment.js-style format such as
//!   `dddd, MMMM D YYYY` (see [`format_moment`]).
//! - `{{cursor}}`: where the cursor goes once the note opens (removed from the text).
//!
//! Unknown placeholders are left as they are. A template may also say where its notes go,
//! with a `template-folder:` line in its front matter; that line is not copied into notes.

use chrono::{Datelike, NaiveDateTime, Timelike};

/// Front-matter key naming the folder notes made from a template go into.
pub const TEMPLATE_FOLDER_KEY: &str = "template-folder";

/// What a template is filled in with.
#[derive(Debug, Clone)]
pub struct TemplateContext {
    pub title: String,
    pub now: NaiveDateTime,
}

/// A template filled in for a new note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTemplate {
    pub text: String,
    /// Byte offset of `{{cursor}}` in `text`, if the template has one.
    pub cursor: Option<usize>,
    /// The template's `template-folder:`, if it names one.
    pub folder: Option<String>,
}

/// Fill in `template` for a new note.
pub fn render_template(template: &str, cx: &TemplateContext) -> RenderedTemplate {
    let (body, folder) = take_template_folder(template);
    let mut text = String::with_capacity(body.len());
    let mut cursor = None;
    let mut rest = body.as_str();
    while let Some(mut start) = rest.find("{{") {
        // In a run of braces the last two open the placeholder; the others are text
        // (`{{{title}}}` → `{Title}`).
        while rest[start + 2..].starts_with('{') {
            start += 1;
        }
        text.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            text.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let inner = &after[..end];
        match expand(inner.trim(), cx) {
            Some(Expansion::Text(value)) => text.push_str(&value),
            Some(Expansion::Cursor) => {
                cursor.get_or_insert(text.len());
            }
            None => {
                text.push_str("{{");
                text.push_str(inner);
                text.push_str("}}");
            }
        }
        rest = &after[end + 2..];
    }
    text.push_str(rest);
    RenderedTemplate {
        text,
        cursor,
        folder,
    }
}

enum Expansion {
    Text(String),
    Cursor,
}

fn expand(name: &str, cx: &TemplateContext) -> Option<Expansion> {
    let (key, format) = match name.split_once(':') {
        Some((key, format)) => (key.trim(), Some(format.trim())),
        None => (name, None),
    };
    let text = match (key.to_ascii_lowercase().as_str(), format) {
        ("title", None) => cx.title.clone(),
        ("cursor", None) => return Some(Expansion::Cursor),
        ("date", None) => format_moment(&cx.now, "YYYY-MM-DD"),
        ("time", None) => format_moment(&cx.now, "HH:mm"),
        ("date" | "time", Some(format)) if !format.is_empty() => format_moment(&cx.now, format),
        _ => return None,
    };
    Some(Expansion::Text(text))
}

/// Remove the `template-folder:` line from the template's front matter (and the front matter
/// itself if nothing else is left in it). Returns the rest of the template and the folder.
fn take_template_folder(template: &str) -> (String, Option<String>) {
    let end = crate::frontmatter_end_offset(template);
    if end == 0 {
        return (template.to_owned(), None);
    }
    let block = &template[..end];
    let mut folder = None;
    let mut kept: Vec<&str> = Vec::new();
    for line in block.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(value) = trimmed
            .strip_prefix(TEMPLATE_FOLDER_KEY)
            .and_then(|r| r.trim_start().strip_prefix(':'))
        {
            let value = value.trim().trim_matches(['"', '\'']).trim_matches('/');
            if !value.is_empty() {
                folder = Some(value.to_owned());
            }
            continue;
        }
        kept.push(line);
    }
    if folder.is_none() {
        return (template.to_owned(), None);
    }
    let rest = &template[end..];
    // Only the `---` fences left: drop the block, and the blank line that followed it.
    let only_fences = kept
        .iter()
        .all(|l| l.trim().is_empty() || l.trim() == "---" || l.trim() == "...");
    if only_fences {
        let rest = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'));
        return (rest.unwrap_or(&template[end..]).to_owned(), folder);
    }
    (format!("{}{rest}", kept.concat()), folder)
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// Format `at` with a Moment.js-style format, the one Obsidian uses.
///
/// Supported tokens: `YYYY` `YY` (year), `MMMM` `MMM` `MM` `M` (month), `DD` `D` `Do` (day),
/// `dddd` `ddd` (weekday), `HH` `H` `hh` `h` (hour), `mm` `m` (minute), `ss` `s` (second),
/// `A` `a` (AM/PM), `W` `WW` (ISO week). Text in `[brackets]` is copied as is; any other
/// character is copied too.
pub fn format_moment(at: &NaiveDateTime, format: &str) -> String {
    const TOKENS: [&str; 24] = [
        "YYYY", "MMMM", "dddd", "MMM", "ddd", "YY", "MM", "DD", "Do", "HH", "hh", "mm", "ss", "WW",
        "M", "D", "H", "h", "m", "s", "A", "a", "W", "[",
    ];
    let mut out = String::new();
    let mut rest = format;
    'outer: while !rest.is_empty() {
        for token in TOKENS {
            if !rest.starts_with(token) {
                continue;
            }
            if token == "[" {
                match rest[1..].find(']') {
                    Some(close) => {
                        out.push_str(&rest[1..1 + close]);
                        rest = &rest[close + 2..];
                    }
                    None => {
                        out.push_str(&rest[1..]);
                        rest = "";
                    }
                }
                continue 'outer;
            }
            out.push_str(&format_token(at, token));
            rest = &rest[token.len()..];
            continue 'outer;
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

fn format_token(at: &NaiveDateTime, token: &str) -> String {
    let hour12 = match at.hour() % 12 {
        0 => 12,
        h => h,
    };
    let month = MONTHS[at.month0() as usize];
    let weekday = WEEKDAYS[at.weekday().num_days_from_monday() as usize];
    match token {
        "YYYY" => format!("{:04}", at.year()),
        "YY" => format!("{:02}", at.year().rem_euclid(100)),
        "MMMM" => month.to_owned(),
        "MMM" => month[..3].to_owned(),
        "MM" => format!("{:02}", at.month()),
        "M" => at.month().to_string(),
        "DD" => format!("{:02}", at.day()),
        "D" => at.day().to_string(),
        "Do" => format!("{}{}", at.day(), ordinal_suffix(at.day())),
        "dddd" => weekday.to_owned(),
        "ddd" => weekday[..3].to_owned(),
        "HH" => format!("{:02}", at.hour()),
        "H" => at.hour().to_string(),
        "hh" => format!("{hour12:02}"),
        "h" => hour12.to_string(),
        "mm" => format!("{:02}", at.minute()),
        "m" => at.minute().to_string(),
        "ss" => format!("{:02}", at.second()),
        "s" => at.second().to_string(),
        "A" => if at.hour() < 12 { "AM" } else { "PM" }.to_owned(),
        "a" => if at.hour() < 12 { "am" } else { "pm" }.to_owned(),
        "WW" => format!("{:02}", at.iso_week().week()),
        "W" => at.iso_week().week().to_string(),
        _ => token.to_owned(),
    }
}

fn ordinal_suffix(day: u32) -> &'static str {
    match (day % 10, day % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn cx() -> TemplateContext {
        TemplateContext {
            title: "Acme Corp".into(),
            now: NaiveDate::from_ymd_opt(2026, 12, 3)
                .unwrap()
                .and_hms_opt(9, 5, 7)
                .unwrap(),
        }
    }

    #[test]
    fn fills_in_title_date_and_time() {
        let out = render_template("# {{title}}\nCreated {{date}} at {{ time }}", &cx());
        assert_eq!(out.text, "# Acme Corp\nCreated 2026-12-03 at 09:05");
        assert_eq!(out.cursor, None);
        assert_eq!(out.folder, None);
    }

    #[test]
    fn extra_braces_around_a_placeholder_stay_text() {
        assert_eq!(render_template("{{{title}}}", &cx()).text, "{Acme Corp}");
        assert_eq!(
            render_template("{{{{title}}}}", &cx()).text,
            "{{Acme Corp}}"
        );
        assert_eq!(render_template("{{nope}} {{", &cx()).text, "{{nope}} {{");
    }

    #[test]
    fn custom_formats_follow_moment() {
        let out = render_template(
            "{{date:dddd, MMMM Do YYYY}} | {{time:h:mm A}} | {{date:[Week] W, YY/M/D}}",
            &cx(),
        );
        assert_eq!(
            out.text,
            "Thursday, December 3rd 2026 | 9:05 AM | Week 49, 26/12/3"
        );
        assert_eq!(
            format_moment(&cx().now, "ddd MMM DD HH:mm:ss"),
            "Thu Dec 03 09:05:07"
        );
        assert_eq!(format_moment(&cx().now, "[unclosed"), "unclosed");
    }

    #[test]
    fn cursor_is_removed_and_located() {
        let out = render_template("# {{title}}\n\n{{cursor}}\n\n{{cursor}}end", &cx());
        assert_eq!(out.text, "# Acme Corp\n\n\n\nend");
        assert_eq!(out.cursor, Some("# Acme Corp\n\n".len()));
    }

    #[test]
    fn unknown_and_unclosed_placeholders_are_kept() {
        let out = render_template("{{nope}} {{date:}} {{title", &cx());
        assert_eq!(out.text, "{{nope}} {{date:}} {{title");
    }

    #[test]
    fn template_folder_is_taken_out_of_the_front_matter() {
        let out = render_template(
            "---\ntemplate-folder: Competitors/\ntags: [competitor]\n---\n# {{title}}\n",
            &cx(),
        );
        assert_eq!(out.folder.as_deref(), Some("Competitors"));
        assert_eq!(out.text, "---\ntags: [competitor]\n---\n# Acme Corp\n");

        // Nothing else in the front matter: the block goes, with the blank line after it.
        let out = render_template(
            "---\ntemplate-folder: \"Meetings\"\n---\n\n# {{title}}",
            &cx(),
        );
        assert_eq!(out.folder.as_deref(), Some("Meetings"));
        assert_eq!(out.text, "# Acme Corp");

        // Without the key, front matter is copied untouched.
        let out = render_template("---\nstatus: draft\n---\nBody", &cx());
        assert_eq!(out.text, "---\nstatus: draft\n---\nBody");
        assert_eq!(out.folder, None);
    }
}
