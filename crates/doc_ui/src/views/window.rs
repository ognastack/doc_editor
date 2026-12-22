//! The view and hooks shared by every extra window.
//!
//! Rune takes views and hooks as `fn` pointers, so all extra windows use the functions here;
//! each looks its window up by key (`Cx::window_key` / `Tx::window_key`) and draws or handles
//! whatever [`WindowContent`] the registry holds for it.

use std::path::Path;

use rune::{
    CloseResponse, Cx, El, Key, KeyEvent, ScrollSpec, SharedWindowSpec, Tx, WindowPlacement, col,
    row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, TextArea};

use crate::plugin_ui;
use crate::shortcuts::{self, primary};
use crate::state::AppState;
use crate::theme::EditorTheme;
use crate::views::file_view::FileViewPlace;
use crate::views::overlays::push_overlays;
use crate::views::preview_pane::{PreviewHost, note_preview_view};
use crate::windows::{MAIN_WINDOW, WindowContent, WindowEntry};

/// Smallest content size of an extra window.
const MIN_WINDOW_SIZE: (f32, f32) = (320.0, 240.0);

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
    let theme = EditorTheme::build(s.theme_mode());
    let key = cx.window_key().unwrap_or(MAIN_WINDOW).to_owned();

    let body = match s.windows.get(&key) {
        Some(entry) => content_view(s, cx, &key, &entry.content.clone(), &theme),
        // Closing: the registry forgot the window before Rune dropped it.
        None => col(),
    };

    let mut root = col()
        .key(format!("window-root-{key}"))
        .w_full()
        .h_full()
        .fill(theme.chrome_bg)
        .child(body);

    if s.shows_overlays_in(&key) {
        let mut layer = Vec::new();
        push_overlays(s, &theme, cx.window_size(), &mut layer);
        for overlay in layer {
            root = root.child(overlay);
        }
    }
    root
}

fn content_view(
    s: &AppState,
    cx: &mut Cx<AppState>,
    key: &str,
    content: &WindowContent,
    theme: &EditorTheme,
) -> El {
    match content {
        WindowContent::NoteViewer { note } => note_viewer_view(s, cx, key, note, theme),
        WindowContent::Probe { label, note } => probe_view(s, label, note.as_deref(), theme),
        WindowContent::PluginSlot { plugin_id, slot_id } => {
            plugin_window_view(s, key, plugin_id, slot_id, theme)
        }
        WindowContent::QuickCapture => quick_capture_view(s, key, theme),
        WindowContent::FileViewer { path } => {
            crate::views::file_view::file_view(s, path, FileViewPlace::Window, theme)
        }
        WindowContent::VaultGraph => crate::views::graph_pane::vault_graph_view(s, theme),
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
        s.capture_fallback_vault()
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    };
    let destination = match vault {
        Some(vault) => format!("Adds to {target} in {vault}"),
        None => "Open or create a vault to capture into".to_owned(),
    };

    let input = TextArea::new(&s.capture_text)
        .placeholder("A thought, a quote, a link…")
        .auto_grow(3, 8)
        .width(None)
        .return_inserts_newline(true)
        .on_edit(|s: &mut AppState| &mut s.capture_text)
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
        .padding(16.0)
        .gap(10.0)
        .child(
            text(destination)
                .font(k.ty.small)
                .color(c.text_muted)
                .truncate(),
        )
        .child(input);
    if let Some(error) = &s.capture_error {
        body = body.child(text(error.clone()).font(k.ty.small).color(c.danger.fg));
    }
    body = body.child(
        row()
            .w_full()
            .center_y()
            .justify_between()
            .gap(8.0)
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
                    .disabled(s.capture_text.text.trim().is_empty())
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
    let mut inner = col().w_full().padding(16.0).gap(12.0);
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
        .padding(24.0)
        .gap(8.0)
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
    // The vault graph moves and rebuilds from its own window's poll, so its wakes reach the
    // window that draws it.
    let graph = s
        .windows
        .get(crate::state::tx_window(tx))
        .is_some_and(|e| e.content == WindowContent::VaultGraph)
        && s.poll_graph_in(crate::state::graph::GraphWhich::Vault, tx);
    s.poll_window_save() | graph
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

/// Work the main window's `poll` does for windows: open and focus the windows asked for.
pub fn main_window_poll(s: &mut AppState, tx: &mut Tx) {
    s.flush_window_requests(tx);
}
