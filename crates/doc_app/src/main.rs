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
    AppState, app_view, main_window_close, main_window_focus, main_window_poll, on_ime,
    on_key_capture, on_open_files, on_quit, on_quit_request,
};
use rune::{App, AppSpec, Chrome, Tx, Waker};

/// Launch flag: draw this run in Classic, without the chosen theme and style snippets (the way
/// out of a theme that makes the app hard to use). Nothing saved changes.
const SAFE_APPEARANCE_FLAG: &str = "--safe-appearance";

/// Close button's top-left in window points: vertically centred in the 42 pt top bar
/// ((42 − 14) / 2 = 14) with a matching left margin.
const TRAFFIC_LIGHTS: (f32, f32) = (16.0, 14.0);

fn init() -> AppState {
    let runtime = ThreadedPluginRuntime::new(PluginManager::new());
    let mut s = AppState::with_plugin_runtime(Box::new(runtime));
    if scenes::requested() {
        // Scenes are drawn in Classic unless they pick another theme.
        s.kernel.config.appearance.theme = scenes::CLASSIC.to_owned();
    }
    // A scene (or any headless run) never writes the user's agent activity log.
    if !scenes::requested() {
        s.use_activity_data_dir();
        // Themes from the user's config folder; a scene draws the built-in ones only.
        s.use_theme_dir(doc_storage::config::AppConfig::default_config_dir().as_deref());
    }
    s.files.pdf_text = pdf_helper::read_pdf_text;
    s.agent.doc_command = doc_command();
    let args = rune::extra_args();
    if args.iter().any(|a| a == SAFE_APPEARANCE_FLAG) {
        s.use_safe_appearance();
    }
    // Folders or Markdown files passed on the command line (e.g. Linux `Exec=doc-editor %F`).
    let paths: Vec<PathBuf> = args
        .iter()
        .filter(|a| *a != SAFE_APPEARANCE_FLAG)
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect();
    if !paths.is_empty() {
        s.open_paths(&paths);
    }
    s
}

/// The `doc` command (the editor API's CLI and MCP server) the app ships beside itself: in
/// the same folder (the macOS bundle's `Contents/MacOS`, the Windows and Linux archives, a
/// build's `target/<profile>`), or in `../lib/doc-editor` from it (the .deb, which keeps the
/// generic name off `/usr/bin`). The Agent panel gives it to the agent as its editor tools.
fn doc_command() -> Option<PathBuf> {
    let name = if cfg!(windows) { "doc.exe" } else { "doc" };
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [dir.join(name), dir.join("../lib/doc-editor").join(name)]
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
}

fn setup(s: &mut AppState, wake: Waker) {
    s.attach_waker(wake);
    menus::sync(s);
    menus::sync_color_scheme(s);
}

fn poll(s: &mut AppState, _t: f64, tx: &mut Tx) -> bool {
    let changed = s.poll() | s.poll_graph_in(doc_ui::state::graph::GraphWhich::Local, tx);
    main_window_poll(s, tx);
    menus::sync(s);
    menus::sync_color_scheme(s);
    changed
}

fn quick_capture(s: &mut AppState, tx: &mut Tx) {
    s.execute_command(core_commands::QUICK_CAPTURE, tx);
}

fn main() {
    // Run as a PDF text helper (see `pdf_helper`) before anything else starts.
    pdf_helper::run_if_helper();
    rune::prewarm_gpu();

    let spec = AppSpec {
        min_size: Some((760.0, 520.0)),
        scenes: scenes::all(),
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Doc Editor", (1340.0, 860.0), init, app_view)
    };

    let app = App::new(spec);
    menus::install(app.handle());
    // Title bars in the saved mode from the first frame, before the state is made (a dark
    // app under light title bars flashes otherwise). A scene sets its own.
    if !scenes::requested()
        && let Some(path) = doc_storage::config::AppConfig::default_config_path()
        && let Ok(config) = doc_storage::config::AppConfig::load_from(&path)
    {
        app.handle()
            .set_color_scheme(doc_ui::state::look::color_scheme_for(
                config.appearance.mode,
            ));
    }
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
        // Text an input method composes, for the terminal panel.
        .on_ime(on_ime)
        .on_focus(main_window_focus)
        .on_open_files(on_open_files)
        // Edits still waiting for autosave, and diagram windows' drafts, are written before
        // the app quits or its window closes; a quit waits while some can't be.
        .on_quit_request_with_reason(on_quit_request)
        .on_quit(on_quit)
        .on_close(main_window_close)
        .run();
}
