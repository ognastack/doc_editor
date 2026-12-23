#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod menus;
mod pdf_helper;
mod scenes;

use std::path::PathBuf;

use doc_kernel::core_commands;
use doc_plugin_host::{PluginManager, ThreadedPluginRuntime};
use doc_ui::{
    AppState, app_view, main_window_focus, main_window_poll, on_key_capture, on_open_files,
};
use rune::{App, AppSpec, Chrome, Tx, Waker};

/// Close button's top-left in window points: vertically centred in the 42 pt top bar
/// ((42 − 14) / 2 = 14) with a matching left margin.
const TRAFFIC_LIGHTS: (f32, f32) = (16.0, 14.0);

fn init() -> AppState {
    let runtime = ThreadedPluginRuntime::new(PluginManager::new());
    let mut s = AppState::with_plugin_runtime(Box::new(runtime));
    s.pdf_text = pdf_helper::read_pdf_text;
    // Folders or Markdown files passed on the command line (e.g. Linux `Exec=doc-editor %F`).
    let paths: Vec<PathBuf> = rune::extra_args()
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect();
    if !paths.is_empty() {
        s.open_paths(&paths);
    }
    s
}

fn setup(s: &mut AppState, wake: Waker) {
    s.attach_waker(wake);
    menus::sync(s);
}

fn poll(s: &mut AppState, _t: f64, tx: &mut Tx) -> bool {
    let changed = s.poll() | s.poll_graph_in(doc_ui::state::graph::GraphWhich::Local, tx);
    main_window_poll(s, tx);
    menus::sync(s);
    changed
}

fn quick_capture(s: &mut AppState, tx: &mut Tx) {
    s.execute_command(core_commands::QUICK_CAPTURE, tx);
}

/// How far one mouse-wheel notch scrolls on macOS, in points (about five editor lines).
const MAC_WHEEL_LINE_POINTS: f32 = 100.0;

fn main() {
    // Run as a PDF text helper (see `pdf_helper`) before anything else starts.
    pdf_helper::run_if_helper();
    rune::prewarm_gpu();

    let spec = AppSpec {
        min_size: Some((760.0, 520.0)),
        scenes: scenes::SCENES,
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Doc Editor", (1340.0, 860.0), init, app_view)
    };

    let app = App::new(spec);
    menus::install(app.handle());
    let app = if cfg!(target_os = "macos") {
        // macOS mouse wheels scroll 40 pt a notch by default (about two editor lines), which
        // reads as slow in long notes; Linux already scrolls 120 pt and Windows follows the
        // system setting. Touchpads keep their own speed either way.
        app.wheel_line(MAC_WHEEL_LINE_POINTS)
    } else {
        app
    };
    app
        // macOS: content runs under a transparent titlebar; centre the window buttons in the
        // 42 pt top bar (the bar leaves `Cx::titlebar_inset` points free for them).
        .chrome(Chrome {
            full_size_content: true,
            traffic_lights: Some(TRAFFIC_LIGHTS),
            drag_regions: false,
        })
        // System-wide quick capture, so a thought can be noted from any app. Where the desktop
        // refuses it (taken by another app, or no global shortcuts), rune reports the error to
        // stderr and the in-app shortcut still works.
        .global_shortcut_named(
            "mod+shift+space",
            "quick-capture",
            "Quick capture to Doc Editor",
            quick_capture,
        )
        .on_key_capture(on_key_capture)
        .on_focus(main_window_focus)
        .on_open_files(on_open_files)
        .run();
}
