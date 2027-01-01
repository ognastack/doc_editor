//! Coding-agent panel (inspector tab): setup, transcript, permission prompts, changes, composer.

use doc_agent::transcript::{PermissionEntry, ToolEntry};
use doc_agent::{AgentCommand, PRESETS, TranscriptItem, acp};
use doc_storage::config::{ApiAccess, WriteScope};
use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, ControlSize, IconButton, IconButtonVariant, Kit, Markdown,
    RadioGroup, RadioItem, TextArea, TextInput,
};

use crate::icons;
use crate::state::agent::{CARD_DIFF_ROWS, is_reject_kind};
use crate::state::agent_access::access_label;
use crate::state::web_exposure::ExposureKey;
use crate::state::{AgentStatus, AppState, CUSTOM_PRESET, NoteJump};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use crate::views::exact_text::{exact_text, markers_in, revealed_text};
use crate::views::review_window::{
    DiffLines, card_shows_whole, changed_notice, diff_rows, expiry_words, proposal_body,
    proposal_buttons, proposal_summary, request_words, stale_notice,
};
use doc_theme::{IconSize, Space};

const MAX_THOUGHT_CHARS: usize = 600;
const MAX_LOG_LINES_SHOWN: usize = 80;

pub fn agent_view(s: &AppState, theme: &EditorTheme) -> El {
    let running = s.agent.handle.is_some();
    let trust = s
        .agent
        .config_trust
        .prompt
        .as_ref()
        .filter(|_| s.has_vault());
    let body = if !s.has_vault() {
        message_body(theme, "Open a vault to use a coding agent.")
    } else if let Some(p) = trust {
        crate::views::agent_config_trust::trust_body(s, theme, p)
    } else if s.agent.settings_open {
        settings_body(s, theme)
    } else if !running && s.agent.transcript.items.is_empty() {
        setup_body(s, theme)
    } else {
        transcript_body(s, theme)
    };

    let mut pane = col()
        .key("agent-pane")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(status_bar(s, theme))
        .children(web_sources_strip(s, theme))
        .child(body);
    if !s.agent.changes.is_empty() {
        pane = pane.child(changes_section(s, theme));
    }
    if (running || !s.agent.transcript.items.is_empty())
        && !s.agent.settings_open
        && trust.is_none()
    {
        pane = pane.child(composer(s, theme));
    }
    pane
}

/// The access settings on their own, from the panel's Access button or the status bar.
fn settings_body(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let content = col()
        .w_full()
        .padding(theme.t.agent.body_padding)
        .gap(theme.t.agent.body_gap)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(format!("What agents can do in “{}”", s.kernel.vault_name()))
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(
                    Button::new("Done")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| s.close_agent_settings())
                        .build(k)
                        .key("agent-settings-done"),
                ),
        )
        .children(vault_settings_line(s, theme))
        .child(access_section(s, theme));
    col()
        .key("agent-settings-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
}

/// What agents may do in this vault: the access level, and where they may change notes. Both
/// cover the agent panel's agent and terminal tools (`doc`, its MCP server) alike.
fn access_section(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let access = s.api_access();
    let item = |level: ApiAccess, key: &'static str, detail: &'static str| {
        RadioItem::new(access_label(level), access == level)
            .key(key)
            .description(detail)
            .on_select(move |s: &mut AppState| s.set_api_access(level))
    };
    let levels = RadioGroup::new()
        .key("agent-access-level")
        .label("Agents can")
        .hide_label()
        .gap(theme.sp(Space::S4))
        .item(item(
            ApiAccess::Off,
            "agent-access-off",
            "Nothing: every request is refused.",
        ))
        .item(item(
            ApiAccess::ReadOnly,
            "agent-access-read",
            "Read, search and follow links, and show you a note. No changes.",
        ))
        .item(item(
            ApiAccess::ReadWrite,
            "agent-access-write",
            "Also create, edit and rename notes. You can review, undo and revert each change.",
        ))
        .build(k);
    let small = |t: &str| {
        text(t.to_owned())
            .font(k.ty.text_small)
            .color(c.text_muted)
            .wrap()
    };

    let mut section = col()
        .key("agent-access")
        .w_full()
        .gap(theme.sp(Space::S5))
        .child(
            text("AGENTS CAN")
                .font(k.ty.small_medium)
                .color(c.text_faint),
        )
        .child(small(
            "Covers changes made through the editor: this panel's agent and terminal tools (the \
             doc command and its MCP server).",
        ))
        .child(levels)
        .child(
            described_checkbox(
                Checkbox::new(s.asks_before_changes())
                    .label("Ask before each change")
                    .description(
                        "Each change an agent asks the editor for waits for you to apply or \
                         reject it (it expires after 10 minutes).",
                    )
                    .wrap()
                    .on_toggle(|s: &mut AppState| {
                        let ask = !s.asks_before_changes();
                        s.set_asks_before_changes(ask)
                    }),
                k,
            )
            .key("agent-ask-before-changes"),
        )
        .child(
            described_checkbox(
                Checkbox::new(s.asks_after_web())
                    .label("Ask once an agent has read web content")
                    .description(
                        "When an agent reads a note clipped from the web (in Sources, or saved \
                         by Clip), its later changes wait for you: the panel's agent until you \
                         start a new conversation, terminal tools until you start them afresh \
                         in the activity log or close the vault. On by default.",
                    )
                    .wrap()
                    .on_toggle(|s: &mut AppState| {
                        let ask = !s.asks_after_web();
                        s.set_asks_after_web(ask)
                    }),
                k,
            )
            .key("agent-ask-after-web"),
        )
        .child(
            col()
                .key("agent-access-not-a-sandbox")
                .w_full()
                .boxed(&t.agent.note)
                .px(t.agent.note.padding_x)
                .py(t.agent.note.padding_y)
                .child(small(
                    "Agents that run their own commands or file tools aren't limited by these \
                     settings: use the agent's own permission settings for those. These settings \
                     are kept out of the vault, so writing notes can't change them.",
                )),
        )
        .child(
            text("WHERE AGENTS CAN CHANGE NOTES")
                .font(k.ty.small_medium)
                .color(c.text_faint),
        );

    let scope = s.agent_write_scope();
    let scope_item = |value: WriteScope, label: &'static str, key: &'static str, detail| {
        RadioItem::new(label, scope == value)
            .key(key)
            .description(detail)
            .on_select(move |s: &mut AppState| s.set_agent_write_scope(value))
    };
    section = section.child(
        RadioGroup::new()
            .key("agent-write-scope")
            .label("Where agents can change notes")
            .hide_label()
            .gap(theme.sp(Space::S4))
            .item(scope_item(
                WriteScope::Anywhere,
                "Anywhere in this vault",
                "agent-scope-anywhere",
                "Any note, in any folder.",
            ))
            .item(scope_item(
                WriteScope::OnlyFolders,
                "Only in these folders",
                "agent-scope-folders",
                "Notes inside the folders listed below. With none listed, nowhere.",
            ))
            .build(k),
    );
    section = section.child(
        row()
            .key("agent-reading-not-limited")
            .w_full()
            .gap(theme.sp(Space::S3))
            .center_y()
            .child(rune::icon(&crate::icons::FOLDER, theme.icon(IconSize::Sm)).color(c.icon_muted))
            .child(
                text("Reading isn't limited by folders: agents can read the whole vault.")
                    .font(k.ty.small_medium)
                    .color(c.text_base)
                    .wrap(),
            ),
    );
    if scope == WriteScope::Anywhere {
        return section;
    }

    let rows = s.agent_folder_rows();
    if rows.is_empty() {
        section = section.child(
            row()
                .key("agent-folders-empty")
                .w_full()
                .boxed(&t.agent.note)
                .px(t.agent.note.padding_x)
                .py(t.agent.note.padding_y)
                .child(
                    text("No folders yet: agents can't change any note")
                        .font(k.ty.text_small)
                        .color(c.text_faint),
                ),
        );
    }
    for folder in rows {
        let remove = folder.name.clone();
        let mut name = row()
            .gap(theme.sp(Space::S3))
            .center_y()
            .shrink()
            .min_w(0.0)
            .child(
                rune::icon(&crate::icons::FOLDER, theme.icon(IconSize::Sm)).color(
                    if folder.missing {
                        c.icon_faint
                    } else {
                        c.icon_muted
                    },
                ),
            );
        name = name.child(
            text(format!("{}/", folder.name))
                .font(k.ty.mono)
                .color(if folder.missing {
                    c.text_faint
                } else {
                    c.text_base
                })
                .truncate(),
        );
        if folder.missing {
            name = name.child(
                text("(not found)")
                    .font(k.ty.small)
                    .color(c.warning.fg)
                    .help("This folder isn't in the vault now (renamed or deleted)"),
            );
        }
        section = section.child(
            row()
                .key(format!("agent-folder-{}", folder.name))
                .w_full()
                .boxed(&t.agent.folder_row)
                .pl(t.agent.folder_row.padding_x)
                .pr(t.agent.folder_row_padding_right)
                .py(t.agent.folder_row.padding_y)
                .gap(t.agent.folder_row.gap)
                .center_y()
                .justify_between()
                .child(name)
                .child(
                    Button::new("Remove")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut AppState| s.agent_remove_write_folder(&remove))
                        .build(k)
                        .key(format!("agent-folder-remove-{}", folder.name)),
                ),
        );
    }

    section = section.child(
        row()
            .w_full()
            .gap(theme.sp(Space::S3))
            .center_y()
            .child(
                row().grow(1.0).min_w(0.0).child(
                    TextInput::new(&s.agent.folder_input)
                        .placeholder("Folder, e.g. Research")
                        .width(None)
                        .on_edit(|s: &mut AppState| {
                            s.agent.folder_error = None;
                            &mut s.agent.folder_input
                        })
                        .on_submit(|s: &mut AppState, _| s.agent_add_typed_folder())
                        .build(k)
                        .key("agent-folder-input"),
                ),
            )
            .child(
                Button::new("Add")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .disabled(s.agent.folder_input.text.trim().is_empty())
                    .on_press(|s: &mut AppState| s.agent_add_typed_folder())
                    .build(k)
                    .key("agent-folder-add"),
            ),
    );
    if let Some(err) = &s.agent.folder_error {
        section = section.child(
            text(err.clone())
                .font(k.ty.text_small)
                .color(c.danger.fg)
                .wrap(),
        );
    }
    let suggestions = s.agent_folder_suggestions();
    if !suggestions.is_empty() {
        let mut chips = row()
            .key("agent-folder-suggestions")
            .w_full()
            .gap(theme.sp(Space::S3))
            .flex_wrap();
        for folder in suggestions {
            let add = folder.clone();
            chips = chips.child(
                k.interactive(
                    row()
                        .key(format!("agent-folder-suggest-{folder}"))
                        .surface(&t.agent.suggestion)
                        .center_y()
                        .child(text("+").font(k.ty.small_medium).color(c.text_faint))
                        .child(text(folder).font(k.ty.small).color(c.text_muted))
                        .on_press(move |s: &mut AppState| {
                            s.agent_add_write_folder(&add);
                        }),
                ),
            );
        }
        section = section.child(chips);
    }
    section
}

fn message_body(theme: &EditorTheme, message: &str) -> El {
    let k = &theme.kit;
    col()
        .key("agent-message")
        .w_full()
        .grow(1.0)
        .padding(theme.sp(Space::S8))
        .child(
            text(message)
                .font(k.ty.text_small)
                .color(k.c.text_faint)
                .wrap(),
        )
}

fn status_bar(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let status = &s.agent.status;
    let dot_color = match status {
        AgentStatus::Ready => c.success.fg,
        AgentStatus::Working | AgentStatus::Starting => theme.accent,
        AgentStatus::NeedsSignIn { .. } => c.warning.fg,
        AgentStatus::Failed(_) => c.danger.fg,
        AgentStatus::Off | AgentStatus::Exited(_) => c.icon_muted,
    };
    let name = s
        .agent
        .agent_name
        .clone()
        .or_else(|| selected_name(s))
        .unwrap_or_else(|| "Coding agent".into());

    let mut actions = row().gap(theme.sp(Space::S2)).center_y();
    let running = s.agent.handle.is_some();
    if matches!(status, AgentStatus::Working) {
        actions = actions.child(
            Button::new("Stop")
                .variant(ButtonVariant::Danger)
                .control_size(ControlSize::Small)
                .help("Stop the current turn")
                .on_press(|s: &mut AppState| s.agent_cancel())
                .build(k)
                .key("agent-cancel"),
        );
    }
    if running {
        actions = actions.child(
            Button::new("Quit")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .help("Stop the agent process")
                .on_press(|s: &mut AppState| s.agent_stop())
                .build(k)
                .key("agent-stop"),
        );
    } else if s.has_vault() && !s.agent.transcript.items.is_empty() {
        actions = actions
            .child(
                Button::new("Start")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .disabled(!can_start(s))
                    .on_press(|s: &mut AppState, tx: &mut Tx| {
                        crate::views::agent_config_trust::start_agent(s, tx)
                    })
                    .build(k)
                    .key("agent-start"),
            )
            .child(
                Button::new("Setup")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .help("Clear the conversation and pick an agent")
                    .on_press(|s: &mut AppState| s.agent_reset())
                    .build(k)
                    .key("agent-setup"),
            );
    }
    // Access, Activity and Log are icons, so the header fits the panel at its narrowest
    // with a busy agent (Stop and Quit beside them).
    if s.has_vault() {
        actions = actions.child(
            IconButton::new(&icons::SHIELD)
                .variant(if s.agent.settings_open {
                    IconButtonVariant::Neutral
                } else {
                    IconButtonVariant::GhostMuted
                })
                .control_size(ControlSize::Small)
                .label("Access")
                .help("Access: what agents can do in this vault")
                .on_press(|s: &mut AppState, _tx: &mut Tx| {
                    if s.agent.settings_open {
                        s.close_agent_settings();
                    } else {
                        s.open_agent_settings();
                    }
                })
                .build(k)
                .key("agent-access-toggle"),
        );
        actions = actions.child(
            IconButton::new(&icons::ACTIVITY)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Activity")
                .help("Agent activity: what agents changed in this vault, and what was refused")
                .on_press(|s: &mut AppState, _tx: &mut Tx| s.open_agent_activity())
                .build(k)
                .key("agent-activity-open"),
        );
    }
    if running || !s.agent.log.is_empty() {
        actions = actions.child(
            IconButton::new(&icons::LIST_BULLET)
                .variant(if s.agent.show_log {
                    IconButtonVariant::Neutral
                } else {
                    IconButtonVariant::GhostMuted
                })
                .control_size(ControlSize::Small)
                .label("Log")
                .help("Show the agent's diagnostic output")
                .on_press(|s: &mut AppState, _tx: &mut Tx| s.agent.show_log = !s.agent.show_log)
                .build(k)
                .key("agent-log-toggle"),
        );
    }

    row()
        .key("agent-status-bar")
        .w_full()
        .h(theme.t.panel.header_height)
        .px(theme.sp(Space::S6))
        .gap(theme.sp(Space::S4))
        .center_y()
        .justify_between()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(
            row()
                .gap(theme.t.agent.status_gap)
                .center_y()
                .shrink()
                .min_w(0.0)
                .child(
                    row()
                        .w(t.agent.status_dot)
                        .h(t.agent.status_dot)
                        .radius(t.agent.status_dot_radius)
                        .fill(dot_color),
                )
                .child(
                    text(name)
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate(),
                )
                .child(
                    text(status.label().to_string())
                        .font(k.ty.small)
                        .color(c.text_faint),
                )
                .children((running && s.agent.editor_tools).then(|| editor_tools_chip(theme))),
        )
        .child(actions)
}

/// What a permission card adds once the panel's agent read web content in its session, by
/// the tool's kind: what allowing it could do with text a page planted. `None` for tools
/// that only read or think.
pub(crate) fn web_permission_warning(kind: Option<acp::ToolKind>) -> Option<&'static str> {
    Some(match kind {
        Some(acp::ToolKind::Execute) => {
            "This agent read a web source in this session: a command could send your notes \
             elsewhere."
        }
        Some(acp::ToolKind::Fetch) => {
            "This agent read a web source in this session: a web request could send your notes \
             elsewhere."
        }
        Some(acp::ToolKind::Edit | acp::ToolKind::Delete | acp::ToolKind::Move) => {
            "This agent read a web source in this session: check that this change is one you \
             asked for."
        }
        Some(acp::ToolKind::Read | acp::ToolKind::Search | acp::ToolKind::Think) => return None,
        _ => {
            "This agent read a web source in this session: check that this doesn't send your \
             notes elsewhere."
        }
    })
}

/// The header's "Editor tools" chip: the agent's session has the editor's own tools.
fn editor_tools_chip(theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    row()
        .key("agent-editor-tools")
        .chip(&t.chip)
        .fill(t.chip.fill)
        .center_y()
        .shrink()
        .min_w(0.0)
        .child(
            text("Editor tools")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .truncate(),
        )
        .help(
            "Editor tools: the agent can search notes, follow links and make edits through the \
             editor's own tools (doc mcp). They follow the agent's access settings for this \
             vault, like everything else it asks the editor for.",
        )
}

/// "Read N web sources" under the panel's header: the session read notes clipped from the
/// web, with "Asks first" when that makes its changes wait (only while the agent runs and
/// may change notes). Its tooltip lists them; pressing it shows the activity log's web
/// reads. A strip of its own, so the header's name and chips keep their room; when narrow
/// the count is cut short first and "Asks first" stays.
fn web_sources_strip(s: &AppState, theme: &EditorTheme) -> Option<El> {
    let reads = s.web_reads(ExposureKey::Panel);
    if reads.is_empty() {
        return None;
    }
    let k = &theme.kit;
    let c = &k.c;
    let n = reads.len();
    let count = format!("Read {n} web source{}", if n == 1 { "" } else { "s" });
    let asks = s.agent.handle.is_some() && s.asks_because_web(ExposureKey::Panel);
    let mut label = format!("{n} web source{} read", if n == 1 { "" } else { "s" });
    if asks {
        label.push_str(", changes ask first");
    }
    label.push_str(": show activity");
    let mut strip = row()
        .key("agent-web-sources")
        .w_full()
        .px(theme.sp(Space::S6))
        .py(theme.sp(Space::S2))
        .gap(theme.sp(Space::S3))
        .center_y()
        .fill(c.warning.bg)
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(
            text(count)
                .font(k.ty.small_medium)
                .color(c.warning.fg)
                .shrink()
                .min_w(0.0)
                .truncate()
                .key("agent-web-sources-count"),
        );
    if asks {
        strip = strip.child(
            text("· Asks first")
                .font(k.ty.small_medium)
                .color(c.warning.fg)
                .key("agent-web-sources-asks"),
        );
    }
    let strip = strip
        .child(row().grow(1.0).min_w(0.0))
        .child(
            text("Activity")
                .font(k.ty.small)
                .color(c.text_muted)
                .shrink()
                .min_w(0.0)
                .truncate(),
        )
        .role("button")
        .label(label)
        .help(web_reads_help(
            "This conversation's agent read notes clipped from the web",
            reads,
            "It starts afresh with a new conversation.",
        ))
        .on_press(|s: &mut AppState| s.open_agent_activity_web());
    Some(k.interactive(strip))
}

/// A tooltip listing web notes read: `intro`, then up to 8 as "path (site, date)", then
/// "+N more".
pub(crate) fn web_reads_help(
    intro: &str,
    reads: &[crate::state::web_exposure::WebRead],
    resets: &str,
) -> String {
    let mut out = format!("{intro}:");
    for r in reads.iter().take(8) {
        let about: Vec<&str> = [r.site.as_deref(), r.clipped.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let path = doc_api::untrusted::clean_text(&doc_storage::normalize_slash_path(&r.path), 80);
        if about.is_empty() {
            out.push_str(&format!("\n{path}"));
        } else {
            out.push_str(&format!("\n{path} ({})", about.join(", ")));
        }
    }
    if reads.len() > 8 {
        out.push_str(&format!("\n+{} more", reads.len() - 8));
    }
    out.push_str(&format!(
        "\nText from web pages can try to steer an agent. {resets} Show the web reads in the \
         activity log."
    ));
    out
}

/// "Editor tools for the agent": whether the agent gets the editor's own tools when it
/// starts.
fn editor_tools_setting(s: &AppState, theme: &EditorTheme) -> El {
    let checkbox = Checkbox::new(s.agent_editor_tools_enabled())
        .label("Editor tools for the agent")
        .description(
            "Lets the agent search notes, follow links and make edits through the editor's own \
             tools. They follow the access settings below. On from the agent's next start; off \
             at once.",
        )
        .wrap()
        .on_toggle(|s: &mut AppState| {
            let on = !s.agent_editor_tools_enabled();
            s.agent_set_editor_tools(on)
        });
    described_checkbox(checkbox, &theme.kit).key("agent-editor-tools-setting")
}

/// A checkbox with a description below its label, its box beside the label's line rather
/// than centred on all the text: the label's line is the box's height, at the top.
fn described_checkbox(checkbox: Checkbox, k: &Kit) -> El {
    let size = k.metrics.checkbox.map_or(16.0, |c| c.size);
    checkbox
        .line_height(size / k.text_scale())
        .build(k)
        .items_start()
}

fn selected_name(s: &AppState) -> Option<String> {
    match s.kernel.config.agent.preset.as_deref()? {
        CUSTOM_PRESET => Some("Custom agent".into()),
        id => PRESETS
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.to_string()),
    }
}

/// Selected command is configured, installed, and allowed in this vault.
fn can_start(s: &AppState) -> bool {
    s.agent_enabled_for_vault() && selected_found(s) && s.agent_command().is_some()
}

fn selected_found(s: &AppState) -> bool {
    match s.kernel.config.agent.preset.as_deref() {
        Some(CUSTOM_PRESET) => s.agent.custom_detected.is_some(),
        Some(id) => PRESETS
            .iter()
            .position(|p| p.id == id)
            .and_then(|i| s.agent.detected.get(i))
            .is_some_and(Option::is_some),
        None => false,
    }
}

fn setup_body(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let selected = s.kernel.config.agent.preset.clone();

    let mut content = col()
        .w_full()
        .padding(theme.t.agent.body_padding)
        .gap(theme.t.agent.body_gap)
        .child(
            text("Work on notes with an AI agent")
                .font(k.ty.ui_medium)
                .color(c.text_base),
        )
        .child(
            text(
                "Doc Editor runs an agent CLI you already use (it keeps its own sign-in and plan). \
                 Its edits to notes go through the editor, so you can review them part by part, \
                 undo any part, or have each one wait for you (Access: Ask before each change). \
                 Its own shell commands and file tools aren't covered.",
            )
            .font(k.ty.text_small)
            .color(c.text_muted)
            .wrap(),
        )
        .child(text("AGENT").font(k.ty.small_medium).color(c.text_faint));

    for (i, preset) in PRESETS.iter().enumerate() {
        let found = s.agent.detected.get(i).is_some_and(Option::is_some);
        let is_selected = selected.as_deref() == Some(preset.id);
        let id = preset.id;
        content = content.child(choice_card(
            theme,
            &format!("agent-preset-{id}"),
            preset.name,
            &preset.command().display(),
            found,
            is_selected,
            move |s: &mut AppState| s.agent_select_preset(id),
        ));
    }
    let custom_selected = selected.as_deref() == Some(CUSTOM_PRESET);
    let custom_cmd = {
        let prefs = &s.kernel.config.agent;
        if prefs.custom_program.is_empty() {
            "Any ACP agent command".to_string()
        } else {
            AgentCommand::new(prefs.custom_program.clone(), prefs.custom_args.clone()).display()
        }
    };
    content = content.child(choice_card(
        theme,
        "agent-preset-custom",
        "Custom command",
        &custom_cmd,
        s.agent.custom_detected.is_some(),
        custom_selected,
        |s: &mut AppState| s.agent_select_preset(CUSTOM_PRESET),
    ));
    if custom_selected {
        content = content.child(
            TextInput::new(&s.agent.custom_command)
                .placeholder("e.g. my-agent --acp")
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.agent.custom_command)
                .on_submit(|s: &mut AppState, _| s.agent_commit_custom_command())
                .on_blur(|s: &mut AppState, _| s.agent_commit_custom_command())
                .build(k)
                .key("agent-custom-command"),
        );
    }

    if let Some(id) = selected.as_deref()
        && !selected_found(s)
    {
        let hint = match PRESETS.iter().find(|p| p.id == id) {
            Some(p) => p.install_hint.to_string(),
            None => "Enter a command and press Return. The program must be on your PATH.".into(),
        };
        content = content.child(text(hint).font(k.ty.text_small).color(c.warning.fg).wrap());
    }

    content = content.child(editor_tools_setting(s, theme));

    let vault_name = s.kernel.vault_name();
    let enabled = s.agent_enabled_for_vault();
    content = content.child(
        text("THIS VAULT")
            .font(k.ty.small_medium)
            .color(c.text_faint),
    );
    if enabled {
        content = content.child(
            row()
                .w_full()
                .gap(theme.sp(Space::S4))
                .center_y()
                .justify_between()
                .child(
                    text(format!("Allowed in “{vault_name}”"))
                        .font(k.ty.text_small)
                        .color(c.text_muted)
                        .truncate(),
                )
                .child(
                    Button::new("Disallow")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| s.agent_set_enabled_for_vault(false))
                        .build(k)
                        .key("agent-vault-disable"),
                ),
        );
    } else {
        content = content
            .child(
                text(format!(
                    "The agent will run in “{vault_name}”. What it can do through the editor \
                     (reading and changing notes) is set below. Its own tools, such as a shell, \
                     follow its own permission settings."
                ))
                .font(k.ty.text_small)
                .color(c.text_muted)
                .wrap(),
            )
            .child(
                Button::new("Allow in this vault")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| s.agent_set_enabled_for_vault(true))
                    .build(k)
                    .key("agent-vault-enable"),
            );
    }

    if enabled && let Some(line) = vault_settings_line(s, theme) {
        content = content.child(line);
    }

    content = content.child(access_section(s, theme));

    content = content.child(
        Button::new("Start agent")
            .variant(ButtonVariant::Contrast)
            .disabled(!can_start(s))
            .on_press(|s: &mut AppState, tx: &mut Tx| {
                crate::views::agent_config_trust::start_agent(s, tx)
            })
            .build(k)
            .key("agent-start-setup"),
    );

    col()
        .key("agent-setup-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
}

/// Where this vault's agent settings stand for the selected agent, with what can be done
/// about it: stop trusting them, or review them after starting without them. Nothing when
/// there is nothing to say (no settings, or never trusted: starting asks).
fn vault_settings_line(s: &AppState, theme: &EditorTheme) -> Option<El> {
    use crate::state::agent_config_trust::VaultSettingsStatus;
    let k = &theme.kit;
    let c = &k.c;
    let status = s.agent_config_status()?;
    let (words, button) = match status {
        VaultSettingsStatus::Trusted => (
            "Agent settings in this vault: trusted",
            Button::new("Stop trusting")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .help("Show this vault's agent settings again before the next start")
                .on_press(|s: &mut AppState| s.agent_forget_config_trust())
                .build(k)
                .key("agent-config-forget"),
        ),
        VaultSettingsStatus::Changed => (
            "Agent settings in this vault: changed since you trusted them; you'll be asked \
             before the next start",
            Button::new("Stop trusting")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.agent_forget_config_trust())
                .build(k)
                .key("agent-config-forget"),
        ),
        VaultSettingsStatus::NotUsed => (
            "Agent settings in this vault: not used (for this run of Doc Editor)",
            Button::new("Review")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .help("Show this vault's agent settings, to trust them or not")
                .on_press(|s: &mut AppState, tx: &mut Tx| {
                    s.agent_review_config_settings();
                    tx.focus_when_shown(crate::views::agent_config_trust::PROMPT_KEY, false);
                })
                .build(k)
                .key("agent-config-review"),
        ),
    };
    Some(
        row()
            .key("agent-config-status")
            .w_full()
            .gap(theme.sp(Space::S4))
            .center_y()
            .flex_wrap()
            .child(
                text(words)
                    .font(k.ty.text_small)
                    .color(c.text_muted)
                    .wrap()
                    .shrink()
                    .min_w(0.0),
            )
            .child(button),
    )
}

fn choice_card(
    theme: &EditorTheme,
    key: &str,
    title: &str,
    detail: &str,
    found: bool,
    selected: bool,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let badge = if found {
        row().pill_box(&t.pill).fill(c.success.bg).child(
            text("Installed")
                .font(k.ty.small_medium)
                .color(c.success.fg),
        )
    } else {
        row().pill_box(&t.pill).fill(c.layer_02).child(
            text("Not found")
                .font(k.ty.small_medium)
                .color(c.text_faint),
        )
    };
    k.interactive(
        row()
            .key(key.to_string())
            .w_full()
            .surface(&t.agent.choice)
            .center_y()
            .justify_between()
            .fill(if selected {
                t.card.selected_fill
            } else {
                t.agent.choice.fill
            })
            .border(
                t.agent.choice.border_width,
                if selected {
                    t.card.selected_border
                } else {
                    t.agent.choice.border
                },
            )
            .child(
                col()
                    .gap(theme.sp(Space::S1))
                    .shrink()
                    .min_w(0.0)
                    .child(
                        text(title.to_string())
                            .font(k.ty.ui_medium)
                            .color(c.text_base),
                    )
                    .child(
                        text(detail.to_string())
                            .font(k.ty.mono)
                            .color(c.text_faint)
                            .truncate(),
                    ),
            )
            .child(badge)
            .on_press(on_press),
    )
}

fn transcript_body(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut items = col()
        .w_full()
        .padding(theme.t.agent.transcript_padding)
        .gap(theme.t.agent.transcript_gap);

    for (idx, item) in s.agent.transcript.items.iter().enumerate() {
        items = items.child(item_view(s, theme, idx, item));
    }
    // The agent's writes waiting for the user, at the end of the conversation.
    for p in s.proposals.panel() {
        items = items.child(proposal_card(s, theme, p));
    }

    match &s.agent.status {
        AgentStatus::NeedsSignIn { methods, message } => {
            let mut card = card(theme, "agent-signin", c.warning.fg).child(
                text("Sign in to the agent")
                    .font(k.ty.ui_medium)
                    .color(c.text_base),
            );
            if !message.is_empty() {
                card = card.child(
                    text(message.clone())
                        .font(k.ty.text_small)
                        .color(c.text_muted)
                        .wrap(),
                );
            }
            for (i, m) in methods.iter().enumerate() {
                if let Some(cmd) = &m.terminal_command {
                    card = card.child(
                        text(format!(
                            "{}: run `{cmd}` in a terminal, then press Start.",
                            m.name
                        ))
                        .font(k.ty.text_small)
                        .color(c.text_muted)
                        .wrap(),
                    );
                } else {
                    let id = m.id.clone();
                    card = card.child(
                        Button::new(m.name.as_str())
                            .variant(ButtonVariant::Contrast)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut AppState| s.agent_authenticate(&id))
                            .build(k)
                            .key(format!("agent-auth-{i}")),
                    );
                }
            }
            if methods.is_empty() {
                card = card.child(
                    text("Sign in by running the agent once in a terminal, then press Restart.")
                        .font(k.ty.text_small)
                        .color(c.text_muted)
                        .wrap(),
                );
            }
            card = card.child(
                Button::new("Restart")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .help("Restart the agent after signing in elsewhere")
                    .on_press(|s: &mut AppState| s.agent_restart())
                    .build(k)
                    .key("agent-auth-restart"),
            );
            items = items.child(card);
        }
        AgentStatus::Starting => {
            items = items.child(
                text("Connecting…")
                    .font(k.ty.text_small)
                    .color(c.text_faint),
            );
        }
        AgentStatus::Working => {
            items = items.child(text("Working…").font(k.ty.text_small).color(theme.accent));
        }
        _ => {}
    }

    if s.agent.show_log {
        let start = s.agent.log.len().saturating_sub(MAX_LOG_LINES_SHOWN);
        let mut log = card(theme, "agent-log", c.border_muted).child(
            text("AGENT LOG")
                .font(k.ty.small_medium)
                .color(c.text_faint),
        );
        if s.agent.log.is_empty() {
            log = log.child(text("No output yet.").font(k.ty.small).color(c.text_faint));
        }
        for line in s.agent.log.iter().skip(start) {
            log = log.child(
                text(line.clone())
                    .font(k.ty.mono)
                    .color(c.text_muted)
                    .wrap(),
            );
        }
        items = items.child(log);
    }

    col()
        .key("agent-transcript")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .child(items)
}

fn card(theme: &EditorTheme, key: &str, accent: rune::Color) -> El {
    let t = &theme.t;
    col()
        .key(key.to_string())
        .w_full()
        .surface(&t.agent.card)
        .border(
            t.agent.card.border_width,
            accent.alpha(t.agent.card_border_alpha),
        )
}

fn item_view(s: &AppState, theme: &EditorTheme, idx: usize, item: &TranscriptItem) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    match item {
        TranscriptItem::User { text: msg, context } => {
            let mut bubble = col()
                .key(format!("agent-item-{idx}"))
                .w_full()
                .surface(&t.agent.bubble)
                .child(
                    text(msg.clone())
                        .font(k.ty.text_small)
                        .color(c.text_base)
                        .wrap(),
                );
            if !context.is_empty() {
                bubble = bubble.child(
                    text(format!("Context: {}", context.join(" · ")))
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .wrap(),
                );
            }
            bubble
        }
        TranscriptItem::Agent { text: md } => {
            let style = theme.markdown_style(2.0, None).prose_center(false);
            col().key(format!("agent-item-{idx}")).w_full().child(
                Markdown::new(md.clone())
                    .key(format!("agent-md-{idx}"))
                    .style(style)
                    // An agent's raw HTML and comments are shown as written, never dropped.
                    .html_as_text(true)
                    .selectable(true)
                    .on_link_tx(|s: &mut AppState, url, tx| s.agent_open_link(url, tx))
                    .build(k),
            )
        }
        TranscriptItem::Thought { text: thought } => {
            let mut shown: String = thought.chars().take(MAX_THOUGHT_CHARS).collect();
            if thought.chars().count() > MAX_THOUGHT_CHARS {
                shown.push('…');
            }
            col()
                .key(format!("agent-item-{idx}"))
                .w_full()
                .px(theme.sp(Space::S5))
                // The rule is along the top, as the app has always drawn it (the old code passed
                // `[2, 0, 0, 0]`, which is the top edge, though a left bar was likely meant). Kept
                // for Classic; a new theme may want it on the left.
                .rule(edges::TOP, theme.t.agent.thought_rule, c.border_muted)
                .child(text(shown).font(k.ty.small).color(c.text_faint).wrap())
        }
        TranscriptItem::Tool(tool) => tool_view(s, theme, idx, tool),
        TranscriptItem::Plan(entries) => {
            let mut plan = card(theme, &format!("agent-item-{idx}"), c.border_muted)
                .child(text("PLAN").font(k.ty.small_medium).color(c.text_faint));
            for (i, e) in entries.iter().enumerate() {
                let color = match e.status {
                    acp::PlanEntryStatus::Completed => c.success.fg,
                    acp::PlanEntryStatus::InProgress => theme.accent,
                    _ => c.text_muted,
                };
                plan = plan.child(
                    row()
                        .key(format!("agent-plan-{idx}-{i}"))
                        .w_full()
                        .gap(theme.sp(Space::S3))
                        .child(text("•").font(k.ty.text_small).color(color))
                        .child(
                            text(e.content.clone())
                                .font(k.ty.text_small)
                                .color(c.text_base)
                                .wrap(),
                        ),
                );
            }
            plan
        }
        TranscriptItem::Permission(p) => permission_view(s, theme, idx, p),
        TranscriptItem::Notice { text: note, .. }
            if note == crate::state::agent_config_trust::STARTED_WITHOUT_SETTINGS =>
        {
            // Started without the vault's settings: a way back to them.
            row()
                .key(format!("agent-item-{idx}"))
                .w_full()
                .gap(theme.sp(Space::S3))
                .center_y()
                .flex_wrap()
                .child(
                    text(note.clone())
                        .font(k.ty.small)
                        .color(c.text_muted)
                        .wrap()
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    Button::new("Review")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .help("Stop the agent and show this vault's settings, to trust them or not")
                        .on_press(|s: &mut AppState, tx: &mut Tx| {
                            s.agent_review_config_settings();
                            tx.focus_when_shown(
                                crate::views::agent_config_trust::PROMPT_KEY,
                                false,
                            );
                        })
                        .build(k)
                        .key(format!("agent-config-review-{idx}")),
                )
        }
        TranscriptItem::Notice {
            text: note,
            is_error,
        } => col().key(format!("agent-item-{idx}")).w_full().child(
            text(note.clone())
                .font(k.ty.small)
                .color(if *is_error { c.danger.fg } else { c.text_faint })
                .wrap(),
        ),
    }
}

fn tool_view(s: &AppState, theme: &EditorTheme, idx: usize, tool: &ToolEntry) -> El {
    let vault_root = s.kernel.agent_vault_root();
    let k = &theme.kit;
    let c = &k.c;
    let (status, color) = match tool.status {
        acp::ToolCallStatus::Completed => ("Done", c.success.fg),
        acp::ToolCallStatus::Failed => ("Failed", c.danger.fg),
        acp::ToolCallStatus::InProgress => ("Running", theme.accent),
        _ => ("Pending", c.text_faint),
    };
    let kind = match tool.kind {
        acp::ToolKind::Read => "Read",
        acp::ToolKind::Edit => "Edit",
        acp::ToolKind::Delete => "Delete",
        acp::ToolKind::Move => "Move",
        acp::ToolKind::Search => "Search",
        acp::ToolKind::Execute => "Run",
        acp::ToolKind::Think => "Think",
        acp::ToolKind::Fetch => "Fetch",
        _ => "Tool",
    };
    let mut entry = card(theme, &format!("agent-item-{idx}"), c.border_muted).child(
        row()
            .w_full()
            .gap(theme.sp(Space::S3))
            .center_y()
            .justify_between()
            .child(
                row()
                    .gap(theme.sp(Space::S3))
                    .center_y()
                    .shrink()
                    .min_w(0.0)
                    .child(text(kind).font(k.ty.small_medium).color(c.text_faint))
                    .child(
                        text(tool.title.clone())
                            .font(k.ty.text_small)
                            .color(c.text_base)
                            .truncate(),
                    ),
            )
            .child(text(status).font(k.ty.small_medium).color(color)),
    );
    for (i, diff) in tool.diffs.iter().enumerate() {
        // Lexical only: this runs every frame, so no filesystem calls here.
        let rel = vault_root
            .as_ref()
            .and_then(|root| diff.path.strip_prefix(root).ok())
            .map(std::path::Path::to_path_buf);
        let label = rel
            .as_ref()
            .map(|r| r.display().to_string())
            .unwrap_or_else(|| diff.path.display().to_string());
        let line = row()
            .key(format!("agent-diff-{idx}-{i}"))
            .w_full()
            .gap(theme.sp(Space::S4))
            .justify_between()
            .child(text(label).font(k.ty.mono).color(c.text_muted).truncate())
            .child(
                text(format!("+{} −{}", diff.stats.added, diff.stats.removed))
                    .font(k.ty.mono)
                    .color(c.text_faint),
            );
        entry = entry.child(match rel {
            Some(rel) => k.interactive(line.on_press(move |s: &mut AppState, tx: &mut Tx| {
                s.open_note_and_scroll(&rel, None, tx)
            })),
            None => line,
        });
    }
    if let Some(output) = &tool.output {
        let shown: String = output.chars().take(600).collect();
        entry = entry.child(text(shown).font(k.ty.mono).color(c.text_faint).wrap());
    }
    entry
}

fn permission_view(s: &AppState, theme: &EditorTheme, idx: usize, p: &PermissionEntry) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let mut heading = row().w_full().gap(theme.sp(Space::S3)).center_y().child(
        text("Permission needed")
            .font(k.ty.small_medium)
            .color(c.warning.fg),
    );
    if let Some(kind) = p.kind {
        heading = heading.child(
            text(tool_kind_label(kind))
                .font(k.ty.small)
                .color(c.text_faint)
                .px(t.agent.kind_tag_padding_x)
                .radius(t.agent.kind_tag_radius)
                .fill(c.layer_02),
        );
    }
    // Agent text is drawn plain, never as markup, with what would hide in it shown.
    let mut entry = card(theme, &format!("agent-item-{idx}"), c.warning.fg)
        .child(heading)
        .child(
            revealed_text(theme, markers_in(&p.title))
                .font(k.ty.text_small)
                .color(c.text_base)
                .wrap_anywhere(),
        );
    if p.kind.is_some_and(bypasses_settings) && p.resolved.is_none() {
        entry = entry.child(
            text(
                "If you allow it, the agent does this with its own tools: the vault's access \
                 settings and Ask first don't apply, and it isn't listed for review.",
            )
            .font(k.ty.small)
            .color(c.text_muted)
            .wrap()
            .key(format!("agent-perm-{idx}-bypass")),
        );
    }
    if p.resolved.is_none()
        && !s.web_reads(ExposureKey::Panel).is_empty()
        && let Some(warning) = web_permission_warning(p.kind)
    {
        entry = entry.child(
            text(warning)
                .font(k.ty.small)
                .color(c.warning.fg)
                .wrap()
                .key(format!("agent-perm-{idx}-web")),
        );
    }
    if !p.locations.is_empty() {
        let mut where_ = col().w_full().gap(theme.sp(Space::Hair));
        for loc in &p.locations {
            where_ = where_.child(
                exact_text(theme, &s.agent_display_path(loc), true)
                    .font(k.ty.mono)
                    .color(c.text_muted)
                    .wrap_anywhere()
                    .min_w(0.0),
            );
        }
        entry = entry.child(where_.key(format!("agent-perm-{idx}-locations")));
    }
    for (d, diff) in p.diffs.iter().enumerate() {
        entry = entry.child(permission_diff(s, theme, idx, p, d, diff));
    }
    if let Some(raw) = &p.raw_input {
        let open = s.agent.raw_input_open.contains(&p.request_id);
        let request_id = p.request_id.clone();
        entry = entry.child(
            row().w_full().child(
                Button::new(if open { "Hide details" } else { "Show details" })
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .help("What the agent sent for this tool, as it sent it")
                    .on_press(move |s: &mut AppState| s.agent_toggle_raw_input(&request_id))
                    .build(k)
                    .key(format!("agent-perm-{idx}-details")),
            ),
        );
        if open {
            entry = entry.child(
                col()
                    .key(format!("agent-perm-{idx}-raw"))
                    .w_full()
                    .max_h(t.agent.raw_max_height)
                    .surface(&t.agent.raw)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        revealed_text(theme, markers_in(raw))
                            .font(k.ty.mono)
                            .color(c.text_muted)
                            .wrap_anywhere(),
                    ),
            );
        }
    }
    let collapsed = s.permission_diff_collapsed(&p.request_id);
    let cut_line = s.permission_has_cut_line(&p.request_id);
    let hidden = s.permission_diff_hidden(&p.request_id);
    match &p.resolved {
        Some(label) => {
            entry = entry.child(text(label.clone()).font(k.ty.small).color(c.text_faint));
        }
        None => {
            entry = entry.child(permission_choices(
                theme, idx, p, collapsed, cut_line, hidden,
            ))
        }
    }
    entry
}

/// Tools that act on files or run commands themselves when allowed.
fn bypasses_settings(kind: acp::ToolKind) -> bool {
    matches!(
        kind,
        acp::ToolKind::Edit | acp::ToolKind::Delete | acp::ToolKind::Move | acp::ToolKind::Execute
    )
}

/// What a permission answer does, in the editor's words (the agent's own name for it is
/// shown only as secondary text), and how its button looks.
pub(crate) fn choice_label(kind: acp::PermissionOptionKind) -> (&'static str, ButtonVariant) {
    match kind {
        acp::PermissionOptionKind::AllowOnce => ("Allow once", ButtonVariant::Contrast),
        acp::PermissionOptionKind::AllowAlways => {
            ("Always allow this tool", ButtonVariant::Warning)
        }
        acp::PermissionOptionKind::RejectAlways => ("Always reject", ButtonVariant::Ghost),
        _ => ("Reject", ButtonVariant::Neutral),
    }
}

/// What the card says once answered.
pub(crate) fn choice_resolved(kind: acp::PermissionOptionKind) -> &'static str {
    match kind {
        acp::PermissionOptionKind::AllowOnce => "Allowed once",
        acp::PermissionOptionKind::AllowAlways => "Always allowed",
        acp::PermissionOptionKind::RejectAlways => "Always rejected",
        _ => "Rejected",
    }
}

/// The answers to a permission request: labelled by what they do, Always allow marked as
/// lasting, and the agent's names for them below. While any diff content is hidden (`hidden`),
/// only explicit Reject choices stay enabled; collapsed diffs offer **Review…**, and cut lines
/// prompt the user to click **Show full line** (#119).
fn permission_choices(
    theme: &EditorTheme,
    idx: usize,
    p: &PermissionEntry,
    collapsed: bool,
    cut_line: bool,
    hidden: bool,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut buttons = row().w_full().gap(theme.sp(Space::S3)).flex_wrap();
    let mut always = false;
    if collapsed {
        let request_id = p.request_id.clone();
        buttons = buttons.child(
            Button::new("Review…")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .help("Show the full diff before allowing this")
                .on_press(move |s: &mut AppState| s.agent_toggle_permission_diff(&request_id))
                .build(k)
                .key(format!("agent-perm-{idx}-review")),
        );
    } else if hidden {
        let msg = if cut_line {
            "Show every line to allow"
        } else {
            "Diff unavailable"
        };
        buttons = buttons.child(
            text(msg)
                .font(k.ty.small)
                .color(c.warning.fg)
                .key(format!("agent-perm-{idx}-hidden")),
        );
    }
    for (i, choice) in p.choices.iter().enumerate() {
        if hidden && !is_reject_kind(choice.kind) {
            continue;
        }
        let (label, variant) = choice_label(choice.kind);
        always |= choice.kind == acp::PermissionOptionKind::AllowAlways;
        let request_id = p.request_id.clone();
        let option_id = choice.id.clone();
        let resolved = choice_resolved(choice.kind);
        buttons = buttons.child(
            Button::new(label)
                .variant(variant)
                .control_size(ControlSize::Small)
                .help(format!("The agent calls this “{}”", choice.name))
                .on_press(move |s: &mut AppState| {
                    s.agent_answer_permission(&request_id, &option_id, resolved)
                })
                .build(k)
                .key(format!("agent-perm-{idx}-{i}")),
        );
    }
    let names: Vec<String> = p
        .choices
        .iter()
        .filter(|ch| !(hidden && !is_reject_kind(ch.kind)))
        .filter(|ch| !ch.name.eq_ignore_ascii_case(choice_label(ch.kind).0))
        .map(|ch| format!("“{}”", ch.name))
        .collect();
    let mut out = col().w_full().gap(theme.t.agent.choices_gap).child(buttons);
    if always {
        out = out.child(
            text("Always allow: the agent may use this tool again without asking you (for how long is up to the agent).")
                .font(k.ty.small)
                .color(c.warning.fg)
                .wrap(),
        );
    }
    if !names.is_empty() {
        out = out.child(
            revealed_text(
                theme,
                markers_in(&format!("The agent's words: {}", names.join(", "))),
            )
            .font(k.ty.small)
            .color(c.text_faint)
            .wrap(),
        );
    }
    out
}

/// What kind of tool asks, in plain words.
fn tool_kind_label(kind: acp::ToolKind) -> &'static str {
    match kind {
        acp::ToolKind::Read => "Reads files",
        acp::ToolKind::Edit => "Edits files",
        acp::ToolKind::Delete => "Deletes files",
        acp::ToolKind::Move => "Moves files",
        acp::ToolKind::Search => "Searches",
        acp::ToolKind::Execute => "Runs a command",
        acp::ToolKind::Think => "Thinks",
        acp::ToolKind::Fetch => "Fetches from the web",
        acp::ToolKind::SwitchMode => "Switches mode",
        _ => "Other tool",
    }
}

/// A permission's proposed edit, as a small diff (or in full once the user chooses Review…).
fn permission_diff(
    s: &AppState,
    theme: &EditorTheme,
    idx: usize,
    p: &PermissionEntry,
    d: usize,
    diff: &doc_agent::transcript::PermissionDiff,
) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let stats = if diff.replaces {
        format!("+{} −{}", diff.stats.added, diff.stats.removed)
    } else {
        format!("new · +{}", diff.stats.added)
    };
    let mut out = col()
        .key(format!("agent-perm-{idx}-diff-{d}"))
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
                    exact_text(theme, &s.agent_display_path(&diff.path), true)
                        .font(k.ty.mono)
                        .color(c.text_base)
                        .shrink()
                        .min_w(0.0)
                        .wrap_anywhere(),
                )
                .child(row().grow(1.0).min_w(0.0))
                .child(text(stats).font(k.ty.mono).color(c.text_faint)),
        );
    match s.agent_permission_diff(&p.request_id, d) {
        Some(rows) => {
            let expanded = s.agent.permission_diff_expanded.contains(&p.request_id);
            let total = rows.items.len();
            let shown = if expanded {
                total
            } else {
                total.min(CARD_DIFF_ROWS)
            };
            let lines = DiffLines {
                id: format!("perm:{}:{d}", p.request_id),
                full: &s.review.full_lines,
            };
            out = out.child(diff_rows(
                theme,
                &lines,
                &rows.diff,
                &rows.items[..shown],
                None,
                &|_| false,
                &format!("agent-perm-{idx}-diff-{d}"),
            ));
            if shown < total {
                let request_id = p.request_id.clone();
                if p.resolved.is_none() {
                    out = out.child(
                        text(format!(
                            "Showing {shown} of {total} rows: Review… shows the full diff"
                        ))
                        .wrap()
                        .font(k.ty.small)
                        .color(c.warning.fg)
                        .px(theme.sp(Space::S4))
                        .pt(theme.sp(Space::S2))
                        .key(format!("agent-perm-{idx}-diff-{d}-showing")),
                    );
                } else {
                    out = out.child(
                        row()
                            .w_full()
                            .px(theme.sp(Space::S4))
                            .pt(theme.sp(Space::S2))
                            .gap(theme.sp(Space::S3))
                            .flex_wrap()
                            .center_y()
                            .child(
                                text(format!("Showing {shown} of {total} rows"))
                                    .font(k.ty.small)
                                    .color(c.text_faint)
                                    .key(format!("agent-perm-{idx}-diff-{d}-showing")),
                            )
                            .child(
                                Button::new("Show all")
                                    .variant(ButtonVariant::GhostMuted)
                                    .control_size(ControlSize::Small)
                                    .on_press(move |s: &mut AppState| {
                                        s.agent_toggle_permission_diff(&request_id)
                                    })
                                    .build(k)
                                    .key(format!("agent-perm-{idx}-diff-{d}-toggle")),
                            ),
                    );
                }
            } else if expanded && total > CARD_DIFF_ROWS {
                let request_id = p.request_id.clone();
                out = out.child(
                    row()
                        .w_full()
                        .px(theme.sp(Space::S4))
                        .pt(theme.sp(Space::S2))
                        .child(
                            Button::new("Show less")
                                .variant(ButtonVariant::GhostMuted)
                                .control_size(ControlSize::Small)
                                .help(format!("Show only the first {CARD_DIFF_ROWS} rows"))
                                .on_press(move |s: &mut AppState| {
                                    s.agent_toggle_permission_diff(&request_id)
                                })
                                .build(k)
                                .key(format!("agent-perm-{idx}-diff-{d}-toggle")),
                        ),
                );
            }
        }
        None => {
            let what = if diff.replaces {
                format!(
                    "Too large to show here: replaces {} {} with {}.",
                    diff.stats.removed,
                    if diff.stats.removed == 1 {
                        "line"
                    } else {
                        "lines"
                    },
                    diff.stats.added
                )
            } else {
                format!(
                    "Too large to show here: a new file of {} lines.",
                    diff.stats.added
                )
            };
            out = out.child(
                text(what)
                    .font(k.ty.small)
                    .color(c.warning.fg)
                    .px(theme.sp(Space::S4))
                    .key(format!("agent-perm-{idx}-diff-{d}-too-large")),
            );
        }
    }
    out
}

/// The agent's write waiting for the user, in the conversation. Apply is offered here only
/// when the whole change shows on the card; otherwise Review shows all of it.
fn proposal_card(s: &AppState, theme: &EditorTheme, p: &crate::state::proposals::Proposal) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let (what, lines) = proposal_summary(p);
    let mut card = card(theme, &format!("agent-proposal-{}", p.id), theme.accent)
        .child(
            row()
                .w_full()
                .gap(theme.sp(Space::S3))
                .center_y()
                .child(
                    text("Waiting for you")
                        .font(k.ty.small_medium)
                        .color(theme.accent),
                )
                .child(row().grow(1.0).min_w(0.0))
                .child(text(expiry_words(p)).font(k.ty.small).color(c.text_faint)),
        )
        .child(
            row()
                .w_full()
                .gap(theme.sp(Space::S3))
                .center_y()
                .child(
                    exact_text(
                        theme,
                        &format!("The agent wants to {}: {what}", request_words(&p.request)),
                        true,
                    )
                    .font(k.ty.text_small)
                    .color(c.text_base)
                    .shrink()
                    .min_w(0.0)
                    .wrap_anywhere(),
                )
                .child(row().grow(1.0).min_w(0.0))
                .child(text(lines).font(k.ty.mono).color(c.text_faint)),
        );
    if p.because_instructions {
        card = card.child(
            text(crate::state::proposals::BECAUSE_INSTRUCTIONS)
                .font(k.ty.small)
                .color(c.warning.fg)
                .wrap()
                .key(format!("agent-proposal-{}-instructions", p.id)),
        );
    }
    if p.because_web {
        card = card.child(
            text(crate::state::proposals::BECAUSE_WEB)
                .font(k.ty.small)
                .color(c.warning.fg)
                .wrap()
                .key(format!("agent-proposal-{}-web", p.id)),
        );
    }
    if let Some(why) = &p.stale {
        card = card.child(stale_notice(theme, why));
    } else if p.changed_at.is_some() {
        card = card.child(changed_notice(theme));
    }
    let shown = 0..p.items.len().min(CARD_DIFF_ROWS);
    let whole = card_shows_whole(s, p, CARD_DIFF_ROWS);
    let mut diff = col()
        .w_full()
        .boxed(&t.agent.diff)
        .pb(t.agent.diff.padding_y)
        .child(proposal_body(
            s,
            theme,
            p,
            shown.clone(),
            &format!("agent-proposal-{}", p.id),
        ));
    if shown.end < p.items.len() {
        diff = diff.child(
            text(format!(
                "Showing {} of {} rows: Review to apply shows the whole change",
                shown.end,
                p.items.len()
            ))
            .wrap()
            .font(k.ty.small)
            .color(c.warning.fg)
            .px(theme.sp(Space::S7))
            .py(theme.sp(Space::S2)),
        );
    }
    card.child(diff).child(
        row()
            .w_full()
            .gap(theme.sp(Space::S3))
            .flex_wrap()
            .center_y()
            .child(proposal_buttons(s, theme, p, "agent-proposal", whole))
            .child(
                Button::new(if whole { "Review" } else { "Review to apply" })
                    .variant(if whole {
                        ButtonVariant::GhostMuted
                    } else {
                        ButtonVariant::Neutral
                    })
                    .control_size(ControlSize::Small)
                    .on_press({
                        let id = p.id;
                        move |s: &mut AppState| {
                            s.select_proposal(id);
                            s.review_waiting_changes();
                        }
                    })
                    .build(k)
                    .key(format!("agent-proposal-review-{}", p.id)),
            ),
    )
}

fn changes_section(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let changes = s.agent.changes.changes();
    let mut list = col().w_full().gap(theme.sp(Space::S2));
    for (i, change) in changes.iter().enumerate() {
        let stats = s.change_stats(change);
        let summary = if change.is_new_file() {
            format!("new · +{}", stats.added)
        } else {
            format!("+{} −{}", stats.added, stats.removed)
        };
        let rel_open = change.rel_path.clone();
        let rel_revert = change.rel_path.clone();
        let mut actions = row().gap(theme.sp(Space::S1)).center_y();
        if change.reverted {
            actions = actions.child(text("Reverted").font(k.ty.small).color(c.text_faint));
        } else {
            let rel_review = change.rel_path.clone();
            actions = actions
                .child(
                    Button::new("Review")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .help("See this change part by part, to keep or undo each part")
                        .on_press(move |s: &mut AppState| s.open_review_window(Some(&rel_review)))
                        .build(k)
                        .key(format!("agent-change-review-{i}")),
                )
                .child(
                    Button::new("Open")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut AppState, tx: &mut Tx| {
                            s.open_note_and_scroll(&rel_open, None::<NoteJump>, tx)
                        })
                        .build(k)
                        .key(format!("agent-change-open-{i}")),
                )
                .child(
                    Button::new("Revert")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .help(if change.is_new_file() {
                            "Move this new file to the Trash"
                        } else {
                            "Restore the content from before the agent's changes"
                        })
                        .on_press(move |s: &mut AppState| s.agent_revert_change(&rel_revert))
                        .build(k)
                        .key(format!("agent-change-revert-{i}")),
                );
        }
        list = list.child(
            row()
                .key(format!("agent-change-{i}"))
                .w_full()
                .gap(theme.sp(Space::S3))
                .center_y()
                .justify_between()
                .child(
                    col()
                        .shrink()
                        .min_w(0.0)
                        .child(
                            text(change.rel_path.display().to_string())
                                .font(k.ty.text_small)
                                .color(if change.reverted {
                                    c.text_faint
                                } else {
                                    c.text_base
                                })
                                .truncate(),
                        )
                        .child(text(summary).font(k.ty.mono).color(c.text_faint)),
                )
                .child(actions),
        );
    }
    col()
        .key("agent-changes")
        .w_full()
        .px(theme.sp(Space::S6))
        .py(theme.sp(Space::S4))
        .gap(theme.sp(Space::S3))
        .rule(edges::TOP, theme.hairline(), c.border_muted)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(
                    text(format!("CHANGES ({})", s.agent.changes.active_count()))
                        .font(k.ty.small_medium)
                        .color(c.text_faint),
                )
                .child(
                    row()
                        .gap(theme.sp(Space::S1))
                        .center_y()
                        .child(
                            Button::new("Review all")
                                .variant(ButtonVariant::GhostMuted)
                                .control_size(ControlSize::Small)
                                .help("See every change part by part, to keep or undo each part")
                                .on_press(|s: &mut AppState| s.open_review_window(None))
                                .build(k)
                                .key("agent-changes-review"),
                        )
                        .child(
                            Button::new("Keep all")
                                .variant(ButtonVariant::GhostMuted)
                                .control_size(ControlSize::Small)
                                .help("Done reviewing: keep these changes and clear the list")
                                .on_press(|s: &mut AppState| s.agent_keep_changes())
                                .build(k)
                                .key("agent-changes-keep"),
                        ),
                ),
        )
        .child(
            col()
                .key("agent-changes-scroll")
                .w_full()
                .max_h(theme.t.agent.changes_max_height)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

fn composer(s: &AppState, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let can_send = s.agent_can_send();
    let working = matches!(s.agent.status, AgentStatus::Working);
    let chip = |label: &'static str, on: bool, key: &'static str, f: fn(&mut AppState)| {
        Button::new(label)
            .variant(if on {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::GhostFaint
            })
            .control_size(ControlSize::Small)
            .help(if on {
                "Included with your message (click to leave out)"
            } else {
                "Not included (click to include)"
            })
            .on_press(move |s: &mut AppState| f(s))
            .build(k)
            .key(key)
    };
    let placeholder = if s.agent.handle.is_none() {
        "Start the agent to send a message"
    } else if can_send || working {
        "Ask the agent about your notes…"
    } else {
        "Waiting for the agent…"
    };

    let send = if working {
        Button::new("Stop")
            .variant(ButtonVariant::Danger)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut AppState| s.agent_cancel())
            .build(k)
            .key("agent-composer-stop")
    } else {
        Button::new("Send")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Small)
            .disabled(!can_send || s.agent.input.text.trim().is_empty())
            .on_press(|s: &mut AppState| s.agent_send())
            .build(k)
            .key("agent-send")
    };

    col()
        .key("agent-composer")
        .w_full()
        .padding(theme.t.agent.composer_padding)
        .gap(theme.sp(Space::S3))
        .rule(edges::TOP, theme.hairline(), c.border_muted)
        .child(
            row()
                .gap(theme.sp(Space::S2))
                .center_y()
                .child(text("Include").font(k.ty.small).color(c.text_faint))
                .child(chip("Note", s.agent.include_note, "agent-chip-note", |s| {
                    s.agent.include_note = !s.agent.include_note
                }))
                .child(chip(
                    "Selection",
                    s.agent.include_selection,
                    "agent-chip-selection",
                    |s| s.agent.include_selection = !s.agent.include_selection,
                )),
        )
        .child(
            TextArea::new(&s.agent.input)
                .placeholder(placeholder)
                .auto_grow(2, 8)
                .width(None)
                .on_edit(|s: &mut AppState| &mut s.agent.input)
                .on_submit(|s: &mut AppState, _| s.agent_send())
                .build(k)
                .key("agent-input"),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(text("Return to send").font(k.ty.small).color(c.text_faint))
                .child(send),
        )
}
