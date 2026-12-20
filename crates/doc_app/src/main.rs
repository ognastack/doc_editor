#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod scenes;

use std::path::PathBuf;

use doc_plugin_host::{PluginManager, ThreadedPluginRuntime};
use doc_ui::{AppState, app_view, on_key_capture, on_open_files};
use rune::{App, AppSpec, Tx, Waker};

fn init() -> AppState {
    let runtime = ThreadedPluginRuntime::new(PluginManager::new());
    let mut s = AppState::with_plugin_runtime(Box::new(runtime));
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
}

fn poll(s: &mut AppState, _t: f64, _tx: &mut Tx) -> bool {
    s.poll()
}

fn main() {
    rune::prewarm_gpu();

    let spec = AppSpec {
        min_size: Some((760.0, 520.0)),
        scenes: scenes::SCENES,
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Doc Editor", (1340.0, 860.0), init, app_view)
    };

    App::new(spec)
        .on_key_capture(on_key_capture)
        .on_open_files(on_open_files)
        .run();
}
