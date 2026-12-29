//! The view and hooks shared by every extra window.
//!
//! Rune takes views and hooks as `fn` pointers, so all extra windows use the functions here;
//! each looks its window up by key (`Cx::window_key` / `Tx::window_key`) and draws or handles
//! whatever [`WindowContent`] the registry holds for it.

use std::path::Path;

use doc_storage::config::ViewMode;
use rune::{
    CloseResponse, Cx, El, Key, KeyEvent, ScrollSpec, SharedWindowSpec, Tx, WindowPlacement, col,
    row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, SegmentedControl, SplitPane, TextArea, glyphs};

use crate::plugin_ui;
use crate::shortcuts::{self, primary};
use crate::state::AppState;
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use crate::views::file_view::FileViewPlace;
use crate::views::overlays::push_overlays;
use crate::views::preview_pane::{PreviewHost, note_preview_view};
use crate::windows::{MAIN_WINDOW, WindowContent, WindowEntry};
use doc_theme::Space;

/// Smallest content size of an extra window.
const MIN_WINDOW_SIZE: (f32, f32) = (320.0, 240.0); // style-ok: how small a window may get, not a look

/// The native window spec for `entry`, with every shared hook attached.
pub fn window_spec(entry: &WindowEntry, title: &str) -> SharedWindowSpec<AppState> {
    let mut spec = SharedWindowSpec::new(
        entry.key.clone(),
        title.to_owned(),
        entry.content.default_size(),
        secondary_window_view,
    )
    .min_size(MIN_WINDOW_SIZE)
    .poll(secondary_poll)
    .on_key_capture(shortcuts::on_key_capture)
    .on_focus(secondary_focus)
    .on_close_request(secondary_close_request)
    .on_close(secondary_close)
    .on_open_failed(secondary_open_failed)
    .on_placement(secondary_placement);
    if let Some(placement) = entry.placement {
        spec = spec.window_placement(placement.into());
    }
    if entry.open_inactive {
        spec = spec.open_inactive();
    }
    spec
}

/// Draws an extra window: its content, plus the app's overlays while it has focus.
pub fn secondary_window_view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let key = cx.window_key().unwrap_or(MAIN_WINDOW).to_owned();
    // Customize keeps the look it opened with while the theme is edited (its own controls
    // stay readable whatever is typed); every other window follows the theme.
    let customizing = s
        .windows
        .registry
        .get(&key)
        .is_some_and(|e| e.content == WindowContent::Customize);
    let theme = if customizing {
        s.customize_chrome_theme()
    } else {
        s.theme()
    };
    let theme: &EditorTheme = theme.for_transparency(cx.system_reduced_transparency());
    theme.apply_to_window(cx);

    let (body, card) = match s.windows.registry.get(&key) {
        Some(entry) => (
            content_view(s, cx, &key, &entry.content.clone(), &theme),
            is_card_window(&entry.content),
        ),
        // Closing: the registry forgot the window before Rune dropped it.
        None => (col(), false),
    };
    // A window of panes (a note, a diagram, a drawing, a review…) is one card on the page
    // under card panes.
    let (body, fill) = if card {
        (theme.card_window(body), theme.backdrop(theme.chrome_bg))
    } else {
        (body, theme.chrome_bg)
    };

    let mut root = theme
        .page(
            col()
                .key(format!("window-root-{key}"))
                .w_full()
                .h_full()
                .fill(fill),
            cx.window_size(),
        )
        .child(body);
    if let Some(menu) =
        crate::views::slash_menu::slash_menu_view(s, &theme, Some(&key), cx.window_size())
    {
        root = root.child(menu);
    }

    if s.shows_overlays_in(&key) {
        let mut layer = Vec::new();
        push_overlays(s, &theme, cx.window_size(), &mut layer);
        for overlay in layer {
            root = root.child(overlay);
        }
    }
    root
}

/// Whether a window's content is panes, drawn as a card under card panes (settings and small
/// tool windows stay as they are; Customize lays out cards of its own).
fn is_card_window(content: &WindowContent) -> bool {
    matches!(
        content,
        WindowContent::NoteViewer { .. }
            | WindowContent::Diagram { .. }
            | WindowContent::Drawing { .. }
            | WindowContent::AgentReview
            | WindowContent::AgentActivity
            | WindowContent::FileViewer { .. }
            | WindowContent::VaultGraph
            | WindowContent::Appearance
    )
}

fn content_view(
    s: &AppState,
    cx: &mut Cx<AppState>,
    key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    (crate::window_kinds::kind_of(content).view)(s, cx, key, content, theme)
}

// Each kind's view, as its `WindowKind` table names it. A view is only ever given its own
// kind's content; anything else draws nothing.

pub(crate) fn note_content(
    s: &AppState,
    cx: &mut Cx<AppState>,
    key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    match content {
        WindowContent::NoteViewer { note } => note_window_view(s, cx, key, note, theme),
        _ => col(),
    }
}

pub(crate) fn diagram_content(
    s: &AppState,
    cx: &mut Cx<AppState>,
    key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    match content {
        WindowContent::Diagram { note, .. } => crate::views::diagram_window::diagram_window_view(
            s,
            key,
            note,
            cx.window_size().0,
            theme,
        ),
        _ => col(),
    }
}

pub(crate) fn drawing_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    match content {
        WindowContent::Drawing { file } => {
            crate::views::drawing_window::drawing_window_view(s, key, file, theme)
        }
        _ => col(),
    }
}

pub(crate) fn file_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    _key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    match content {
        WindowContent::FileViewer { path } => {
            crate::views::file_view::file_view(s, path, FileViewPlace::Window, theme)
        }
        _ => col(),
    }
}

pub(crate) fn plugin_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    match content {
        WindowContent::PluginSlot { plugin_id, slot_id } => {
            plugin_window_view(s, key, plugin_id, slot_id, theme)
        }
        _ => col(),
    }
}

pub(crate) fn capture_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    key: &str,
    _content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    quick_capture_view(s, key, theme)
}

pub(crate) fn appearance_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    _key: &str,
    _content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    crate::views::appearance::appearance_view(s, theme)
}

pub(crate) fn customize_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    _key: &str,
    _content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    crate::views::customize::customize_view(s, theme)
}

pub(crate) fn graph_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    _key: &str,
    _content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    crate::views::graph_pane::vault_graph_view(s, theme)
}

pub(crate) fn activity_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    _key: &str,
    _content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    crate::views::activity_window::activity_window_view(s, theme)
}

pub(crate) fn review_content(
    s: &AppState,
    cx: &mut Cx<AppState>,
    _key: &str,
    _content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    crate::views::review_window::review_window_view(s, theme, cx.window_size().0)
}

pub(crate) fn probe_content(
    s: &AppState,
    _cx: &mut Cx<AppState>,
    _key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    match content {
        WindowContent::Probe { label, note } => probe_view(s, label, note.as_deref(), theme),
        _ => col(),
    }
}

/// Key of the capture window's text field.
pub const CAPTURE_INPUT_KEY: &str = "capture-input";

/// The quick-capture window: a draft, where it will go, and Capture.
fn quick_capture_view(s: &AppState, key: &str, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let prefs = &s.kernel.config.notes;
    let target = match prefs.capture_target {
        doc_storage::config::CaptureTarget::Inbox => prefs.inbox_note.display().to_string(),
        doc_storage::config::CaptureTarget::DailyNote => "today's note".to_owned(),
    };
    let vault = if s.has_vault() {
        Some(s.kernel.vault_name())
    } else {
        s.capture_fallback_vault_cached()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    };
    let destination = match vault {
        Some(vault) => format!("Adds to {target} in {vault}"),
        None => "Open or create a vault to capture into".to_owned(),
    };

    let input = TextArea::new(&s.capture.draft)
        .placeholder("A thought, a quote, a link…")
        .auto_grow(3, 8)
        .width(None)
        .return_inserts_newline(true)
        .on_edit(|s: &mut AppState| &mut s.capture.draft)
        .on_key_preview(move |s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Enter && ev.mods.cmd {
                s.submit_capture(tx);
                return true;
            }
            if ev.key == Key::Escape && ev.mods.is_empty() {
                let key = tx.window_key().unwrap_or_default().to_owned();
                s.close_window(&key);
                return true;
            }
            false
        })
        .build(k)
        .key(CAPTURE_INPUT_KEY);

    let mut body = col()
        .w_full()
        .padding(theme.t.panel.window_padding)
        .gap(theme.t.panel.capture_gap)
        .child(
            text(destination)
                .font(k.ty.small)
                .color(c.text_muted)
                .truncate(),
        )
        .child(input);
    if let Some(error) = &s.capture.error {
        body = body.child(text(error.clone()).font(k.ty.small).color(c.danger.fg));
    }
    body = body.child(
        row()
            .w_full()
            .center_y()
            .justify_between()
            .gap(theme.sp(Space::S4))
            .child(
                text(primary!("", "Return", " to capture, Esc to close"))
                    .font(k.ty.small)
                    .color(c.text_faint)
                    .truncate(),
            )
            .child(
                Button::new("Capture")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Regular)
                    .disabled(s.capture.draft.text.trim().is_empty())
                    .on_press(|s: &mut AppState, tx: &mut Tx| s.submit_capture(tx))
                    .build(k)
                    .key("capture-submit"),
            ),
    );
    col()
        .key(format!("capture-{key}"))
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(body)
}

/// A plugin's window slot, drawn with the same renderer as sidebar and inspector slots.
fn plugin_window_view(
    s: &AppState,
    key: &str,
    plugin_id: &str,
    slot_id: &str,
    theme: &EditorTheme,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut inner = col()
        .w_full()
        .padding(theme.t.panel.window_padding)
        .gap(theme.t.panel.window_gap);
    inner = match s.kernel.slots.find(plugin_id, slot_id) {
        Some(slot) => match &slot.rendered {
            Some(node) => inner.child(plugin_ui::render_ui_node(
                node,
                plugin_id,
                slot_id,
                &format!("win-{key}-{plugin_id}-{slot_id}"),
                theme,
            )),
            None => inner.child(
                text("No content from the plugin yet.")
                    .font(k.ty.text_small)
                    .color(c.text_faint),
            ),
        },
        // Closed on the next plugin sync; shown for at most a frame.
        None => inner.child(
            text("This plugin window is no longer available.")
                .font(k.ty.text_small)
                .color(c.text_faint),
        ),
    };
    col()
        .key(format!("plugin-window-{key}"))
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme.sidebar_bg)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(inner)
}

/// A viewer window: the note's preview, or a notice while it can't be read.
/// An editor window: its note's title, Editor / Split / Preview and Open in Main Window, over
/// the note's editor, preview, or both.
fn note_window_view(
    s: &AppState,
    cx: &mut Cx<AppState>,
    key: &str,
    note: &Path,
    theme: &EditorTheme,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let (Some(w), Some(idx)) = (
        s.windows.editors.get(key),
        s.kernel.buffers.position_by_path(note),
    ) else {
        // Not loaded yet (the next poll opens it), or it can't be read.
        return note_viewer_view(s, cx, key, note, theme);
    };
    let buf = &s.kernel.buffers.buffers[idx];

    let mode_idx = match w.mode {
        ViewMode::Editor => 0,
        ViewMode::Split => 1,
        ViewMode::Preview => 2,
    };
    let pick_key = key.to_owned();
    let switch = SegmentedControl::new(&["Editor", "Split", "Preview"], Some(mode_idx))
        .key(format!("window-mode-{key}"))
        .icon(0, &crate::icons::CODE)
        .icon(1, &crate::icons::SPLIT)
        .icon(2, &glyphs::EYE)
        .fit()
        .on_pick(move |s: &mut AppState, idx, _tx| {
            let mode = match idx {
                0 => ViewMode::Editor,
                1 => ViewMode::Split,
                _ => ViewMode::Preview,
            };
            s.set_window_mode(&pick_key, mode);
        })
        .build(k);
    let main_key = key.to_owned();
    let to_main = Button::new("Open in Main Window")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .help("Edit this note in a tab of the main window, and close this window")
        .on_press(move |s: &mut AppState, tx: &mut Tx| s.open_window_note_in_main(&main_key, tx))
        .build(k)
        .key(format!("window-to-main-{key}"));

    let mut title = row()
        .items_center()
        .gap(theme.sp(Space::S3))
        .min_w(0.0)
        .child(
            text(buf.title.clone())
                .font(k.ty.body_medium)
                .color(c.text_base),
        );
    if buf.conflict_on_disk {
        title = title.child(
            text("Changed on disk")
                .font(k.ty.text_small)
                .color(c.text_muted),
        );
    } else if buf.dirty {
        title = title.child(text("●").font(k.ty.text_small).color(c.text_faint));
    }
    let header = row()
        .key(format!("window-editor-header-{key}"))
        .w_full()
        .items_center()
        .gap(theme.t.toolbar.window_header.gap)
        .px(theme.t.toolbar.window_header.padding_x)
        .py(theme.t.toolbar.window_header.padding_y)
        .fill(theme.t.toolbar.window_header.fill)
        .child(title)
        .child(col().grow(1.0))
        .child(switch)
        .child(to_main);

    let toolbar = (w.mode != ViewMode::Preview).then(|| {
        row()
            .key(format!("window-format-bar-{key}"))
            .w_full()
            .bar(&theme.t.toolbar.format)
            .center_y()
            .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
            .child(crate::views::format_toolbar::format_toolbar(
                theme,
                &w.view.edit.text,
                w.view.edit.focus,
                key,
                &format!("window-editor-{key}"),
            ))
    });
    let table_bar = (w.mode != ViewMode::Preview)
        .then(|| {
            crate::views::format_toolbar::table_bar(
                theme,
                &w.view.edit.text,
                w.view.edit.focus,
                key,
                &format!("window-editor-{key}"),
            )
        })
        .flatten();

    let editor = || {
        col()
            .key(format!("window-editor-pane-{key}"))
            .w_full()
            .h_full()
            .min_h(0.0)
            .fill(theme.editor_bg)
            .child(crate::views::editor_pane::note_code_editor(
                s,
                theme,
                buf,
                &w.view,
                Vec::new(),
                Some(key),
            ))
    };
    let body = match w.mode {
        ViewMode::Editor => editor(),
        ViewMode::Preview => note_viewer_view(s, cx, key, note, theme),
        ViewMode::Split => {
            let ratio_key = key.to_owned();
            let reset_key = key.to_owned();
            theme
                .inner_split(SplitPane::horizontal(
                    w.split_ratio,
                    editor(),
                    note_viewer_view(s, cx, key, note, theme),
                ))
                .key(format!("window-split-{key}"))
                .min_sizes(200.0, 200.0)
                .label("Resize editor and preview")
                .on_change(move |s: &mut AppState, r| s.set_window_split(&ratio_key, r))
                .on_double_press(move |s: &mut AppState| s.set_window_split(&reset_key, 0.5))
                .build(k)
        }
    };
    let mut root = col()
        .key(format!("window-editor-{key}-root"))
        .w_full()
        .h_full()
        .child(header);
    if let Some(toolbar) = toolbar {
        root = root.child(toolbar);
    }
    if let Some(bar) = table_bar {
        root = root.child(bar);
    }
    root.child(col().w_full().grow(1.0).min_h(0.0).child(body))
}

fn note_viewer_view(
    s: &AppState,
    cx: &mut Cx<AppState>,
    key: &str,
    note: &Path,
    theme: &EditorTheme,
) -> El {
    let host = PreviewHost::Viewer {
        window: key.to_owned(),
        note: note.to_path_buf(),
    };
    match s.viewer_source(note) {
        Some(src) => note_preview_view(
            s,
            cx,
            theme,
            &src.id,
            src.prepared,
            src.conflict_on_disk,
            host,
        ),
        None => {
            let k = &theme.kit;
            col()
                .key("viewer-unavailable")
                .w_full()
                .h_full()
                .center()
                .fill(theme.preview_bg)
                .child(
                    text(format!("{} can't be read", note.display()))
                        .font(k.ty.ui)
                        .color(k.c.text_faint),
                )
        }
    }
}

/// The probe window: its label and the note it follows (with whether the vault still has it).
fn probe_view(
    s: &AppState,
    label: &str,
    note: Option<&std::path::Path>,
    theme: &EditorTheme,
) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let detail = match note {
        Some(note) if s.kernel.index.contains_note(note) => {
            format!("Following {}", note.display())
        }
        Some(note) => format!("{} is not in this vault", note.display()),
        None => "Not following a note".to_owned(),
    };
    col()
        .key("probe-window")
        .w_full()
        .h_full()
        .padding(theme.sp(Space::S12))
        .gap(theme.sp(Space::S4))
        .child(
            text(label.to_owned())
                .font(k.ty.body_medium)
                .color(c.text_base),
        )
        .child(text(detail).font(k.ty.text_small).color(c.text_muted))
}

fn secondary_poll(s: &mut AppState, _t: f64, tx: &mut Tx) -> bool {
    s.flush_window_requests(tx);
    s.sync_window_title(tx);
    // A kind's own poll (the vault graph moves and rebuilds there, so its wakes reach the
    // window that draws it).
    let graph = s.window_kind_poll(tx);
    // Typing in one place reaches the others at once; this catches any other change.
    let editors = s.sync_window_editors();
    // Typing in this window wakes this window after its pause: the note's preview, index and
    // plugins catch up here, not only when the main window next polls.
    let typed = s.poll_note_updates(false);
    s.poll_window_save() | graph | editors | typed
}

fn secondary_focus(s: &mut AppState, focused: bool, tx: &mut Tx) {
    s.window_focus_changed(focused, tx);
}

fn secondary_close_request(s: &mut AppState, tx: &mut Tx) -> CloseResponse {
    s.window_close_requested(tx);
    CloseResponse::Close
}

fn secondary_close(s: &mut AppState, tx: &mut Tx) {
    s.window_closed(tx);
}

fn secondary_open_failed(s: &mut AppState, reason: &str, tx: &mut Tx) {
    s.window_open_failed(reason, tx);
}

fn secondary_placement(s: &mut AppState, placement: WindowPlacement, tx: &mut Tx) -> bool {
    s.window_placement_changed(placement, tx);
    false
}

/// Main-window focus hook (`App::on_focus`).
pub fn main_window_focus(s: &mut AppState, focused: bool, tx: &mut Tx) {
    s.window_focus_changed(focused, tx);
}

/// App quit hook (`App::on_quit_request_with_reason`): saves everything it can, and holds the
/// first quit while edits can't be saved (see `state::quit`).
pub fn on_quit_request(
    s: &mut AppState,
    reason: rune::QuitReason,
    tx: &mut Tx,
) -> rune::QuitResponse {
    if s.quit_requested(reason.is_session_end()) {
        rune::QuitResponse::Quit
    } else {
        // The status bar saying why is in the main window.
        tx.focus_window(MAIN_WINDOW);
        rune::QuitResponse::Defer
    }
}

/// App quit hook (`App::on_quit`), run before any window closes for the quit: the last
/// chance to write edits still waiting for autosave, and diagram windows' drafts.
pub fn on_quit(s: &mut AppState, _tx: &mut Tx) {
    // The agent's editor tools stop working now, before the agent itself is stopped.
    s.end_agent_editor_tools();
    s.flush_before_quit();
    // Edits that still can't be saved are kept as copies (once: the quit request may have).
    s.save_unsaved_as_copies();
}

/// Main-window close hook (`App::on_close`). Autosave runs in the main window's poll, so the
/// notes' edits are written now. Only the notes: on a quit the extra windows may already be
/// gone, and the session saved by [`on_quit`] keeps them for next time.
pub fn main_window_close(s: &mut AppState, _tx: &mut Tx) {
    s.flush_notes_on_close();
}

/// Work the main window's `poll` does for windows: open and focus the windows asked for.
pub fn main_window_poll(s: &mut AppState, tx: &mut Tx) {
    s.flush_window_requests(tx);
}
