//! The trust prompt in the Agent panel: what the vault's own agent config would make the
//! agent do (the commands it runs, its MCP servers, variables, widened permissions,
//! instruction files and skills) and, for changed config, what changed, before the agent
//! starts with it. The buttons and what they mean stay in view below, however long the list.
//!
//! Commands and paths are drawn exactly (hidden characters shown as markers) and wrapped,
//! never cut short. Values of variables and headers are masked in every text shown.

use doc_agent::transcript::reveal_hidden;
use doc_kernel::ChangeKind;
use doc_kernel::agent_config::{AgentConfigReview, GEMINI_ENV_STILL_READ, mask_secrets};
use doc_storage::agent_config::{AgentFamily, FileState};
use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};

use crate::state::AppState;
use crate::state::agent_config_trust::{ConfigTrustPrompt, family_title};
use crate::style::Styled;
use crate::theme::EditorTheme;
use crate::views::exact_text::exact_text;
use crate::views::review_window::{DiffLines, diff_rows};
use doc_theme::Space;

/// Most diff rows drawn for all the changes together, until "Show all".
const DIFF_ROWS: usize = 40;
/// Rows every changed file gets, however many files there are before it.
const FILE_ROWS: usize = 6;
/// Most lines of a file's text drawn until it is opened in full.
const RAW_LINES: usize = 40;
/// Most lines of a file's text drawn even opened (the rest is said, not drawn).
const OPEN_LINES: usize = 2000;

/// The key of the prompt's scrolling list, focused when it opens.
pub const PROMPT_KEY: &str = "agent-config-trust-scroll";

/// Start the agent (the setup page's and the status bar's Start); if the trust prompt opens
/// instead, it takes the keyboard focus.
pub(crate) fn start_agent(s: &mut AppState, tx: &mut Tx) {
    s.agent_start();
    if s.agent.config_trust.prompt.is_some() {
        tx.focus_when_shown(PROMPT_KEY, false);
    }
}

/// Whether anything the prompt shows has a hidden character in it.
fn has_hidden(review: &AgentConfigReview) -> bool {
    let s = &review.summary;
    let hidden = |t: &str| !reveal_hidden(t, false).marks.is_empty();
    review.snapshot.files.iter().any(|f| hidden(&f.rel))
        || review.changes.iter().any(|c| {
            c.diff
                .as_ref()
                .is_some_and(|d| d.old.iter().chain(&d.new).any(|l| hidden(l)))
        })
        || s.hooks
            .iter()
            .any(|h| hidden(&h.command) || h.matcher.as_deref().is_some_and(hidden))
        || s.helpers.iter().any(|h| hidden(&h.command))
        || s.mcp_servers.iter().any(|m| {
            hidden(&m.name)
                || m.command.as_deref().is_some_and(hidden)
                || m.args.iter().any(|a| hidden(a))
                || m.url.as_deref().is_some_and(hidden)
                || m.env_names.iter().chain(&m.header_names).any(|n| hidden(n))
        })
        || s.env_names.iter().any(|(_, n)| hidden(n))
        || s.permissions.iter().any(|p| hidden(&p.value))
}

/// The prompt, in place of the conversation.
pub(crate) fn trust_body(s: &AppState, theme: &EditorTheme, p: &ConfigTrustPrompt) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let review = &p.review;
    let family = review.family;
    let summary = &review.summary;
    let title = if p.new {
        format!("This vault has its own settings for {}", family.name())
    } else if review.unpinnable_only() {
        format!(
            "This vault's settings for {} can't be fully checked",
            family.name()
        )
    } else {
        format!(
            "This vault's settings for {} changed since you trusted them",
            family.name()
        )
    };
    let mut content = col()
        .w_full()
        .padding(theme.t.agent.body_padding)
        .gap(theme.t.agent.body_gap)
        .child(
            text(title.clone())
                .font(k.ty.ui_medium)
                .color(c.text_base)
                .wrap()
                .key("agent-config-title"),
        )
        .child(
            text(
                "These files can make the agent run programs on your computer with your access, \
                 let it act without asking, and change its instructions. Only trust them if you \
                 trust where this vault came from.",
            )
            .font(k.ty.text_small)
            .color(c.text_muted)
            .wrap(),
        );
    if let Some(notice) = &p.notice {
        content = content.child(
            text(notice.clone())
                .font(k.ty.text_small)
                .color(c.warning.fg)
                .wrap()
                .key("agent-config-notice"),
        );
    }
    if review.unpinnable_only() {
        content = content.child(warning(
            theme,
            "Nothing changed that can be told, but a file can't be fully checked, so you'll be \
             asked each time the agent starts.",
        ));
    }
    if has_hidden(review) {
        content = content.child(
            warning(
                theme,
                "Some names or commands below have hidden characters, shown as ⟨U+…⟩ markers: \
                 they can make text read differently from what runs.",
            )
            .key("agent-config-hidden-warning"),
        );
    }
    if !summary.unparsed.is_empty() {
        let files: Vec<&str> = summary.unparsed.iter().map(|u| u.file.as_str()).collect();
        content = content.child(
            warning(
                theme,
                &format!(
                    "{} couldn't be checked: what it runs isn't listed. Read it below before \
                     trusting.",
                    files.join(", ")
                ),
            )
            .key("agent-config-unchecked-warning"),
        );
    }
    for (file, word) in &summary.unpinned_refs {
        content = content.child(warning(
            theme,
            &format!(
                "{file} runs {word}, which can't be pinned: it may change without you being \
                 asked again."
            ),
        ));
    }
    for m in summary.mcp_servers.iter().filter(|m| m.trusted) {
        content = content.child(warning(
            theme,
            &format!(
                "The MCP server {} in {} is marked trusted: its tools run without asking.",
                m.name, m.file
            ),
        ));
    }
    for f in &review.snapshot.files {
        if let Some(link) = f.link.as_ref().filter(|l| l.outside_vault) {
            content = content.child(warning(
                theme,
                &format!(
                    "{} is a link to {}, outside the vault: it can change without the vault \
                     changing, and its text isn't shown here.",
                    f.rel,
                    link.target.display()
                ),
            ));
        }
        if matches!(f.state, FileState::Unpinnable | FileState::Unreadable)
            && let Some(why) = &f.unpinnable_reason
        {
            content = content.child(warning(
                theme,
                &format!(
                    "{} can't be fully checked ({why}): you'll be asked each time the agent \
                     starts.",
                    f.rel
                ),
            ));
        }
    }

    // What changed comes first: it is what there is to decide on.
    if !p.new && !review.changes.is_empty() {
        content = content.child(changes(s, theme, p));
    }

    // What runs.
    // (MCP servers started as programs are listed in their own section.)
    if !summary.hooks.is_empty() || !summary.helpers.is_empty() {
        let mut sec = section(theme, "RUNS COMMANDS");
        for h in &summary.hooks {
            let when = match &h.matcher {
                Some(m) => format!("Hook · {} · {m}", h.event),
                None => format!("Hook · {}", h.event),
            };
            let new = review.is_new(&h.file, h, |b| &b.hooks);
            sec = sec.child(command_item(theme, &when, &h.command, &h.file, new));
        }
        for h in &summary.helpers {
            let new = review.is_new(&h.file, h, |b| &b.helpers);
            sec = sec.child(command_item(theme, &h.key, &h.command, &h.file, new));
        }
        if review.snapshot.files.iter().any(|f| f.cut) {
            sec = sec.child(muted(
                theme,
                "Commands are found in the whole of each file, even where its lines are shown \
                 cut short.",
            ));
        }
        content = content.child(sec);
    }
    if !summary.mcp_servers.is_empty() {
        let mut sec = section(theme, "MCP SERVERS");
        for m in &summary.mcp_servers {
            let what = match (&m.command, &m.url) {
                (Some(cmd), _) => std::iter::once(cmd.as_str())
                    .chain(m.args.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" "),
                (None, Some(url)) => url.clone(),
                (None, None) => "(no command or address)".to_owned(),
            };
            let new = review.is_new(&m.file, m, |b| &b.mcp_servers);
            let mut item = command_item(theme, &m.name, &what, &m.file, new);
            if !m.env_names.is_empty() {
                item = item.child(names_line(theme, "Variables", &m.env_names));
            }
            if !m.header_names.is_empty() {
                item = item.child(names_line(theme, "Headers", &m.header_names));
            }
            sec = sec.child(item);
        }
        content = content.child(sec);
    }
    if !summary.env_names.is_empty() {
        let mut sec = section(theme, "ENVIRONMENT VARIABLES");
        let mut files: Vec<&str> = summary.env_names.iter().map(|(f, _)| f.as_str()).collect();
        files.sort_unstable();
        files.dedup();
        let gemini_skip = family == AgentFamily::Gemini && p.skip.is_some();
        for file in files {
            let mut names = Vec::new();
            for (f, n) in summary.env_names.iter().filter(|(f, _)| f == file) {
                let mut shown = match summary.env_value(f, n) {
                    Some(v) => format!("{n}={v}"),
                    None => n.clone(),
                };
                if review.is_new(f, &(f.clone(), n.clone()), |b| &b.env_names) {
                    shown.push_str(" (new)");
                }
                if gemini_skip && GEMINI_ENV_STILL_READ.contains(&n.as_str()) {
                    shown.push_str(" (still applies if started without)");
                }
                names.push(shown);
            }
            sec = sec.child(
                exact_text(theme, &names.join(", "), false)
                    .font(k.ty.mono)
                    .color(c.text_base)
                    .wrap_anywhere(),
            );
            sec = sec.child(muted(
                theme,
                &format!("in {file} (secret values not shown)"),
            ));
        }
        content = content.child(sec);
    }
    if !summary.permissions.is_empty() {
        let mut sec = section(theme, "PERMISSIONS");
        for perm in &summary.permissions {
            let new = review.is_new(&perm.file, perm, |b| &b.permissions);
            sec = sec.child(command_item(theme, &perm.key, &perm.value, &perm.file, new));
        }
        content = content.child(sec);
    }
    if !summary.instruction_files.is_empty() || !summary.other_files.is_empty() {
        let mut sec = section(theme, "INSTRUCTIONS, SKILLS AND OTHER FILES");
        for rel in summary.instruction_files.iter().chain(&summary.other_files) {
            sec = sec.child(file_item(theme, p, rel));
        }
        if summary.more_files > 0 {
            sec = sec.child(muted(
                theme,
                &format!("and {} more files", summary.more_files),
            ));
        }
        content = content.child(sec);
    }
    if !summary.unparsed.is_empty() {
        let mut sec = section(theme, "COULDN'T BE CHECKED");
        for u in &summary.unparsed {
            let open = p.expanded.contains(&u.file);
            sec = sec
                .child(
                    exact_text(theme, &u.file, false)
                        .font(k.ty.mono)
                        .color(c.text_base)
                        .wrap_anywhere(),
                )
                .child(muted(theme, &u.error))
                .child(raw_text(
                    theme,
                    &u.raw,
                    &u.file,
                    open,
                    &format!("agent-config-raw-{}", u.file),
                ));
        }
        content = content.child(sec);
    }
    content = content.child(muted(
        theme,
        "Doc Editor remembers what you trust (not in the vault) until these files change.",
    ));
    col()
        .key("agent-config-trust")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key(PROMPT_KEY)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .focusable(true)
                .label(title)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(content),
        )
        .child(footer(theme, p, family))
}

fn section(theme: &EditorTheme, heading: &str) -> El {
    let k = &theme.kit;
    col()
        .key(format!("agent-config-section-{heading}"))
        .w_full()
        .gap(theme.sp(Space::S2))
        .child(
            text(heading.to_owned())
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .role("heading"),
        )
}

/// Secondary words: in the muted colour, which stays readable in light themes too.
fn muted(theme: &EditorTheme, words: &str) -> El {
    let k = &theme.kit;
    text(words.to_owned())
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
}

/// `label: a, b` with the names drawn exactly.
fn names_line(theme: &EditorTheme, label: &str, names: &[String]) -> El {
    let k = &theme.kit;
    exact_text(theme, &format!("{label}: {}", names.join(", ")), false)
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap_anywhere()
}

fn warning(theme: &EditorTheme, words: &str) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    col()
        .w_full()
        .boxed(&t.agent.note)
        .px(t.agent.note.padding_x)
        .py(t.agent.note.padding_y)
        .child(
            exact_text(theme, words, false)
                .font(k.ty.text_small)
                .color(k.c.warning.fg)
                .wrap_anywhere(),
        )
}

/// The "New" pill on an item that wasn't in what the user trusted.
fn new_pill(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    row()
        .pill_box(&theme.t.pill)
        .fill(k.c.warning.bg)
        .child(text("New").font(k.ty.small_medium).color(k.c.warning.fg))
}

/// A labelled command (or value), exactly as the file has it, and the file.
fn command_item(theme: &EditorTheme, label: &str, command: &str, file: &str, new: bool) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let mut head = row()
        .w_full()
        .gap(theme.sp(Space::S3))
        .center_y()
        .flex_wrap();
    if new {
        head = head.child(new_pill(theme));
    }
    head = head
        .child(
            exact_text(theme, label, false)
                .font(k.ty.small_medium)
                .color(c.text_muted)
                .shrink()
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .child(row().grow(1.0).min_w(0.0))
        .child(
            exact_text(theme, file, false)
                .font(k.ty.small)
                .color(c.text_muted)
                .shrink()
                .min_w(0.0)
                .wrap_anywhere(),
        );
    col()
        .w_full()
        .gap(theme.sp(Space::S1))
        .boxed(&t.agent.note)
        .px(t.agent.note.padding_x)
        .py(t.agent.note.padding_y)
        .child(head)
        .child(
            exact_text(theme, command, false)
                .font(k.ty.mono)
                .color(c.text_base)
                .wrap_anywhere(),
        )
}

/// A listed file, with a button to read it here (the vault's agent files can't be opened in
/// the editor: notes never reach them).
fn file_item(theme: &EditorTheme, p: &ConfigTrustPrompt, rel: &str) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let open = p.expanded.contains(rel);
    let owned = rel.to_owned();
    let mut item = col().w_full().gap(theme.sp(Space::S1)).child(
        row()
            .w_full()
            .gap(theme.sp(Space::S3))
            .center_y()
            .child(
                exact_text(theme, rel, false)
                    .font(k.ty.mono)
                    .color(c.text_base)
                    .shrink()
                    .min_w(0.0)
                    .wrap_anywhere(),
            )
            .child(row().grow(1.0).min_w(0.0))
            .child(
                Button::new(if open { "Hide" } else { "Show" })
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .help(format!("Read {rel} here"))
                    .on_press(move |s: &mut AppState| s.agent_config_toggle_file(&owned))
                    .build(k)
                    .key(format!("agent-config-open-{rel}")),
            ),
    );
    if open {
        let shown = match p.review.snapshot.file(rel) {
            Some(f) if f.link.as_ref().is_some_and(|l| l.outside_vault) => {
                "(a link out of the vault: not shown)".to_owned()
            }
            Some(f) => match (&f.text, f.state) {
                (Some(t), FileState::Read) => mask_secrets(rel, f.class, t),
                (_, FileState::Binary) => "(not text)".to_owned(),
                _ => "(couldn't be read)".to_owned(),
            },
            None => String::new(),
        };
        item = item.child(raw_text(
            theme,
            &shown,
            rel,
            true,
            &format!("agent-config-file-{rel}"),
        ));
    }
    item
}

/// A file's text: its first [`RAW_LINES`] lines, or (`open`) up to [`OPEN_LINES`], with a
/// button to see all of it.
fn raw_text(theme: &EditorTheme, raw: &str, rel: &str, open: bool, key: &str) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let lines: Vec<&str> = raw.lines().collect();
    let limit = if open { OPEN_LINES } else { RAW_LINES };
    let shown = lines[..lines.len().min(limit)].join("\n");
    let mut out = col()
        .key(key.to_owned())
        .w_full()
        .surface(&t.agent.raw)
        .child(
            exact_text(theme, &shown, false)
                .font(k.ty.mono)
                .color(k.c.text_muted)
                .wrap_anywhere(),
        );
    if lines.len() > limit {
        out = out.child(muted(
            theme,
            &format!("… {} more lines", lines.len() - limit),
        ));
    }
    if lines.len() > RAW_LINES && !open {
        let owned = rel.to_owned();
        out = out.child(
            Button::new("Show all of it")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| s.agent_config_toggle_file(&owned))
                .build(k)
                .key(format!("{key}-all")),
        );
    }
    out
}

/// What changed since the config was trusted, file by file: settings first, each file some
/// rows at least, then the rest of the budget in order.
fn changes(s: &AppState, theme: &EditorTheme, p: &ConfigTrustPrompt) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let mut sec = section(theme, "WHAT CHANGED");
    let sizes: Vec<usize> = p
        .diffs
        .iter()
        .map(|d| d.as_ref().map_or(0, |r| r.items.len()))
        .collect();
    let rows = rows_per_file(&sizes, if p.show_all { usize::MAX } else { DIFF_ROWS });
    let mut hidden = 0;
    for (i, change) in p.review.changes.iter().enumerate() {
        let (badge, fg, bg) = match change.kind {
            ChangeKind::Added => ("Added", c.success.fg, c.success.bg),
            ChangeKind::Removed => ("Removed", c.danger.fg, c.danger.bg),
            ChangeKind::Modified => ("Changed", c.warning.fg, c.warning.bg),
        };
        let mut file = col()
            .key(format!("agent-config-change-{i}"))
            .w_full()
            .boxed(&t.agent.diff)
            .pb(t.agent.diff.padding_y)
            .child(
                row()
                    .w_full()
                    .px(theme.sp(Space::S4))
                    .py(theme.sp(Space::S2))
                    .gap(theme.sp(Space::S3))
                    .center_y()
                    .child(
                        exact_text(theme, &change.rel, false)
                            .font(k.ty.mono)
                            .color(c.text_base)
                            .shrink()
                            .min_w(0.0)
                            .wrap_anywhere(),
                    )
                    .child(row().grow(1.0).min_w(0.0))
                    .child(
                        row()
                            .pill_box(&t.pill)
                            .fill(bg)
                            .child(text(badge).font(k.ty.small_medium).color(fg)),
                    ),
            );
        match p.diffs.get(i).and_then(Option::as_ref) {
            Some(diff) => {
                let shown = rows.get(i).copied().unwrap_or(0);
                let more = diff.items.len() - shown;
                hidden += more;
                if shown > 0 {
                    let lines = DiffLines {
                        id: format!("agent-config:{}", change.rel),
                        full: &s.review.full_lines,
                    };
                    let (added, removed) = diff.diff.stats();
                    file = file.child(
                        col()
                            .w_full()
                            .role("group")
                            .label(format!(
                                "Changes to {}: {added} lines added, {removed} removed",
                                change.rel
                            ))
                            .child(diff_rows(
                                theme,
                                &lines,
                                &diff.diff,
                                &diff.items[..shown],
                                None,
                                &|_| false,
                                &format!("agent-config-diff-{i}"),
                            )),
                    );
                }
                if more > 0 {
                    file = file
                        .child(muted(theme, &format!("{more} more lines")).px(theme.sp(Space::S4)));
                }
            }
            None => {
                let why = match change.kind {
                    ChangeKind::Removed => "Its earlier text wasn't kept.",
                    _ => {
                        "Its lines can't be shown: the earlier text wasn't kept, or it isn't \
                         text. What it runs is listed below; Show reads it whole."
                    }
                };
                file = file.child(muted(theme, why).px(theme.sp(Space::S4)));
            }
        }
        sec = sec.child(file);
    }
    if hidden > 0 || p.show_all {
        let label = if p.show_all {
            "Show fewer lines".to_owned()
        } else {
            format!("Show all ({hidden} more rows)")
        };
        sec = sec.child(
            Button::new(label)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.agent_config_toggle_show_all())
                .build(k)
                .key("agent-config-show-all"),
        );
    }
    sec
}

/// How many rows of each file's diff (`sizes`) to draw within `budget`: each file up to
/// [`FILE_ROWS`] first, then what is left, in order.
pub(crate) fn rows_per_file(sizes: &[usize], budget: usize) -> Vec<usize> {
    let mut rows: Vec<usize> = sizes.iter().map(|n| (*n).min(FILE_ROWS)).collect();
    let mut left = budget.saturating_sub(rows.iter().sum());
    for (r, n) in rows.iter_mut().zip(sizes) {
        let more = (n - *r).min(left);
        *r += more;
        left -= more;
    }
    rows
}

/// The buttons and what they mean, below the list (always in view).
fn footer(theme: &EditorTheme, p: &ConfigTrustPrompt, family: AgentFamily) -> El {
    let k = &theme.kit;
    let c = &k.c;
    // Changed settings aren't to be trusted by reflex: no button is the main one then.
    let trust_variant = if p.new {
        ButtonVariant::Contrast
    } else {
        ButtonVariant::Neutral
    };
    let mut buttons = row().w_full().gap(theme.sp(Space::S3)).flex_wrap().child(
        Button::new("Trust and start")
            .variant(trust_variant)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut AppState| s.agent_trust_config_and_start())
            .build(k)
            .key("agent-config-trust-start"),
    );
    if p.skip.is_some() {
        buttons = buttons.child(
            Button::new("Start without this vault's settings")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.agent_start_without_project_settings())
                .build(k)
                .key("agent-config-skip"),
        );
    }
    buttons = buttons.child(
        Button::new("Cancel")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help("Don't start the agent (Escape)")
            .on_press(|s: &mut AppState| s.agent_cancel_config_trust())
            .build(k)
            .key("agent-config-cancel"),
    );
    let out = col()
        .key("agent-config-footer")
        .w_full()
        .fill(theme.sidebar_bg)
        .rule(crate::style::edges::TOP, theme.hairline(), c.border_muted)
        .padding(theme.t.agent.body_padding)
        .gap(theme.t.agent.choices_gap)
        .child(buttons);
    let note = match &p.skip {
        Some(how) => {
            let mut note = format!(
                "Starting without them skips the commands, MCP servers and permissions listed \
                 above. {}",
                how.caveat
            );
            if family == AgentFamily::Gemini {
                note.push_str(" Gemini CLI's own trusted-folders setting applies on top.");
            }
            note
        }
        None => format!(
            "{} can't be started without these files. Open them to check them, remove them \
             from the vault, or trust them.",
            family_title(family)
        ),
    };
    out.child(muted(theme, &note).key("agent-config-skip-note"))
}
