//! The trust prompt in the Agent panel: what the vault's own agent config would make the
//! agent do (the commands it runs, its MCP servers, variables' names, widened permissions,
//! instruction files) and, for changed config, what changed, before the agent starts with it.
//!
//! Commands and paths are drawn exactly (hidden characters shown as markers) and wrapped,
//! never cut short.

use doc_kernel::ChangeKind;
use doc_storage::agent_config::{AgentFamily, FileState};
use rune::{El, ScrollSpec, col, row, text};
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
/// Most lines of a file's raw text drawn.
const RAW_LINES: usize = 40;

/// The prompt, in place of the conversation.
pub(crate) fn trust_body(s: &AppState, theme: &EditorTheme, p: &ConfigTrustPrompt) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let review = &p.review;
    let family = review.family;
    let summary = &review.summary;
    let title = if p.new {
        format!("This vault has its own settings for {}", family.name())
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
            text(title)
                .font(k.ty.ui_medium)
                .color(c.text_base)
                .wrap()
                .key("agent-config-title"),
        )
        .child(
            text(
                "Starting the agent runs the commands they name, as you. They can also change \
                 what it may do without asking, and what it is told to do.",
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
    for f in &review.snapshot.files {
        if let Some(link) = f.link.as_ref().filter(|l| l.outside_vault) {
            content = content.child(warning(
                theme,
                &format!(
                    "{} is a link to {}, outside the vault: it can change without the vault \
                     changing.",
                    f.rel,
                    link.target.display()
                ),
            ));
        }
        if f.state == FileState::Unpinnable {
            content = content.child(warning(
                theme,
                &format!(
                    "{} can't be pinned ({}): you'll be asked each time the agent starts.",
                    f.rel,
                    f.unpinnable_reason
                        .as_deref()
                        .unwrap_or("it can't be read whole")
                ),
            ));
        }
    }

    // What changed comes first: it is what there is to decide on.
    if !p.new && !review.changes.is_empty() {
        content = content.child(changes(s, theme, p));
    }

    // What runs.
    if summary.runs_commands() || !summary.helpers.is_empty() {
        let mut sec = section(theme, "RUNS COMMANDS");
        for h in &summary.hooks {
            let when = match &h.matcher {
                Some(m) => format!("Hook · {} · {m}", h.event),
                None => format!("Hook · {}", h.event),
            };
            sec = sec.child(command_item(theme, &when, &h.command, &h.file));
        }
        for h in &summary.helpers {
            sec = sec.child(command_item(theme, &h.key, &h.command, &h.file));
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
            let mut item = command_item(theme, &m.name, &what, &m.file);
            if !m.env_names.is_empty() {
                item = item.child(faint(
                    theme,
                    &format!("Variables: {}", m.env_names.join(", ")),
                ));
            }
            if !m.header_names.is_empty() {
                item = item.child(faint(
                    theme,
                    &format!("Headers: {}", m.header_names.join(", ")),
                ));
            }
            sec = sec.child(item);
        }
        content = content.child(sec);
    }
    if !summary.env_names.is_empty() {
        let mut sec = section(theme, "ENVIRONMENT VARIABLES");
        let mut files: Vec<&str> = summary.env_names.iter().map(|(f, _)| f.as_str()).collect();
        files.dedup();
        for file in files {
            let names: Vec<&str> = summary
                .env_names
                .iter()
                .filter(|(f, _)| f == file)
                .map(|(_, n)| n.as_str())
                .collect();
            sec = sec.child(
                exact_text(theme, &names.join(", "), false)
                    .font(k.ty.mono)
                    .color(c.text_base)
                    .wrap_anywhere(),
            );
            sec = sec.child(faint(theme, &format!("in {file} (values not shown)")));
        }
        content = content.child(sec);
    }
    if !summary.permissions.is_empty() {
        let mut sec = section(theme, "PERMISSIONS");
        for perm in &summary.permissions {
            sec = sec.child(command_item(theme, &perm.key, &perm.value, &perm.file));
        }
        content = content.child(sec);
    }
    if !summary.instruction_files.is_empty() || !summary.other_files.is_empty() {
        let mut sec = section(theme, "INSTRUCTIONS, SKILLS AND OTHER FILES");
        for rel in summary.instruction_files.iter().chain(&summary.other_files) {
            sec = sec.child(
                exact_text(theme, rel, false)
                    .font(k.ty.mono)
                    .color(c.text_base)
                    .wrap_anywhere(),
            );
        }
        if summary.more_files > 0 {
            sec = sec.child(faint(
                theme,
                &format!("and {} more files", summary.more_files),
            ));
        }
        content = content.child(sec);
    }
    if !summary.unparsed.is_empty() {
        let mut sec = section(theme, "COULDN'T BE READ AS JSON");
        for u in &summary.unparsed {
            sec = sec
                .child(
                    exact_text(theme, &u.file, false)
                        .font(k.ty.mono)
                        .color(c.text_base)
                        .wrap_anywhere(),
                )
                .child(faint(theme, &u.error))
                .child(raw_text(
                    theme,
                    &u.raw,
                    &format!("agent-config-raw-{}", u.file),
                ));
        }
        content = content.child(sec);
    }
    content = content.child(buttons(theme, p, family));
    col()
        .key("agent-config-trust")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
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
                .color(k.c.text_faint),
        )
}

fn faint(theme: &EditorTheme, words: &str) -> El {
    let k = &theme.kit;
    text(words.to_owned())
        .font(k.ty.small)
        .color(k.c.text_faint)
        .wrap()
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

/// A labelled command (or value), exactly as the file has it, and the file.
fn command_item(theme: &EditorTheme, label: &str, command: &str, file: &str) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    col()
        .w_full()
        .gap(theme.sp(Space::S1))
        .boxed(&t.agent.note)
        .px(t.agent.note.padding_x)
        .py(t.agent.note.padding_y)
        .child(
            row()
                .w_full()
                .gap(theme.sp(Space::S3))
                .justify_between()
                .flex_wrap()
                .child(
                    exact_text(theme, label, false)
                        .font(k.ty.small_medium)
                        .color(c.text_muted)
                        .shrink()
                        .min_w(0.0)
                        .wrap_anywhere(),
                )
                .child(
                    exact_text(theme, file, false)
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .shrink()
                        .min_w(0.0)
                        .wrap_anywhere(),
                ),
        )
        .child(
            exact_text(theme, command, false)
                .font(k.ty.mono)
                .color(c.text_base)
                .wrap_anywhere(),
        )
}

/// A file's text, its first [`RAW_LINES`] lines.
fn raw_text(theme: &EditorTheme, raw: &str, key: &str) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let lines: Vec<&str> = raw.lines().collect();
    let shown = lines[..lines.len().min(RAW_LINES)].join("\n");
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
    if lines.len() > RAW_LINES {
        out = out.child(faint(
            theme,
            &format!("… {} more lines", lines.len() - RAW_LINES),
        ));
    }
    out
}

/// What changed since the config was trusted, file by file.
fn changes(s: &AppState, theme: &EditorTheme, p: &ConfigTrustPrompt) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let mut sec = section(theme, "WHAT CHANGED");
    let mut budget = if p.show_all { usize::MAX } else { DIFF_ROWS };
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
            Some(rows) => {
                let shown = rows.items.len().min(budget);
                budget -= shown;
                hidden += rows.items.len() - shown;
                if shown > 0 {
                    let lines = DiffLines {
                        id: format!("agent-config:{}", change.rel),
                        full: &s.review.full_lines,
                    };
                    file = file.child(diff_rows(
                        theme,
                        &lines,
                        &rows.diff,
                        &rows.items[..shown],
                        None,
                        &|_| false,
                        &format!("agent-config-diff-{i}"),
                    ));
                }
            }
            None => {
                let why = match change.kind {
                    ChangeKind::Removed => "Its earlier text wasn't kept.",
                    _ => {
                        "Its lines can't be shown (the earlier text wasn't kept, or it isn't text); its new content is listed above."
                    }
                };
                file = file.child(
                    text(why)
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .wrap()
                        .px(theme.sp(Space::S4)),
                );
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

fn buttons(theme: &EditorTheme, p: &ConfigTrustPrompt, family: AgentFamily) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut buttons = row().w_full().gap(theme.sp(Space::S3)).flex_wrap().child(
        Button::new("Trust and start")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut AppState| s.agent_trust_config_and_start())
            .build(k)
            .key("agent-config-trust-start"),
    );
    if p.skip.is_some() {
        buttons = buttons.child(
            Button::new("Start without project settings")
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
            .on_press(|s: &mut AppState| s.agent_cancel_config_trust())
            .build(k)
            .key("agent-config-cancel"),
    );
    let mut out = col().w_full().gap(theme.t.agent.choices_gap).child(buttons);
    let note = match &p.skip {
        Some(how) => how.caveat.to_owned(),
        None => format!(
            "{} has no way that Doc Editor knows of to start without these settings. Review or \
             remove the files, or trust them.",
            family_title(family)
        ),
    };
    out = out.child(
        text(note)
            .font(k.ty.small)
            .color(c.text_faint)
            .wrap()
            .key("agent-config-skip-note"),
    );
    if family == AgentFamily::Gemini {
        out = out.child(faint(
            theme,
            "Gemini CLI's own trusted-folders setting still applies on top of this.",
        ));
    }
    if p.new {
        out = out.child(faint(
            theme,
            "What you trust is remembered for this vault and agent, outside the vault, until \
             these files change.",
        ));
    }
    out
}
