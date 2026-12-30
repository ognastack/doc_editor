#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod menus;
mod pdf_helper;
mod scenes;

use std::path::{Path, PathBuf};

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
        // The same parts on any machine: no diff settles early because this one is slow.
        doc_ui::run_diffs_in_full();
    }
    // A scene (or any headless run) never writes the user's agent activity log.
    if !scenes::requested() {
        s.use_activity_data_dir();
        s.use_agent_config_data_dir();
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

/// The `doc` command (the editor API's CLI and MCP server) the app ships beside itself
/// ([`doc_command_for`]), found from the app's own file: a link to the app (one on `PATH`)
/// is followed first, so the folder is the app's.
fn doc_command() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    doc_command_for(&real_path(exe), |p| p.is_file())
}

/// `path` with its links followed. Not on Windows, where that gives a `\\?\` path, which
/// some programs can't start, and where the app isn't run through a link anyway.
fn real_path(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        return path;
    }
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// The `doc` command for the app at `exe`, if `is_file` says it is there: in the same folder
/// (the macOS bundle's `Contents/MacOS`, the Windows and Linux archives, a build's
/// `target/<profile>`), or, for an app in a `bin` folder, in `lib/doc-editor` beside that
/// folder (the .deb, which keeps the generic name off `/usr/bin`).
fn doc_command_for(exe: &Path, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let name = if cfg!(windows) { "doc.exe" } else { "doc" };
    let dir = exe.parent()?;
    let mut candidates = vec![dir.join(name)];
    if dir.file_name().is_some_and(|n| n == "bin")
        && let Some(prefix) = dir.parent()
    {
        candidates.push(prefix.join("lib").join("doc-editor").join(name));
    }
    candidates.into_iter().find(|p| is_file(p))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(dir: &str) -> PathBuf {
        Path::new(dir).join(if cfg!(windows) { "doc.exe" } else { "doc" })
    }

    /// Beside the app first; in `lib/doc-editor` only for an app in a `bin` folder.
    #[test]
    fn the_doc_command_is_found_beside_the_app() {
        let there = |files: Vec<PathBuf>| move |p: &Path| files.iter().any(|f| f == p);
        let bundle = Path::new("/Applications/Doc Editor.app/Contents/MacOS/doc-editor");
        let macos = doc("/Applications/Doc Editor.app/Contents/MacOS");
        assert_eq!(
            doc_command_for(bundle, there(vec![macos.clone()])),
            Some(macos)
        );

        let deb = Path::new("/usr/bin/doc-editor");
        let lib = doc("/usr/lib/doc-editor");
        assert_eq!(
            doc_command_for(deb, there(vec![lib.clone()])),
            Some(lib.clone())
        );
        // Beside it wins.
        let bin = doc("/usr/bin");
        assert_eq!(
            doc_command_for(deb, there(vec![bin.clone(), lib])),
            Some(bin)
        );

        // Not in a `bin` folder: only beside it, never `../lib/doc-editor`.
        let archive = Path::new("/opt/doc-editor/doc-editor");
        assert_eq!(
            doc_command_for(archive, there(vec![doc("/opt/lib/doc-editor")])),
            None
        );
        assert_eq!(doc_command_for(archive, there(vec![])), None);
        assert_eq!(
            doc_command_for(Path::new("doc-editor"), there(vec![])),
            None
        );
    }

    /// A link to the app (one on `PATH`) is followed to the app's own folder.
    #[cfg(unix)]
    #[test]
    fn a_link_to_the_app_is_followed_to_its_folder() {
        let root = std::env::temp_dir().join(format!("doc-command-{}", std::process::id()));
        let app = root.join("app");
        let bin = root.join("bin");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(app.join("doc-editor"), "").unwrap();
        std::fs::write(app.join("doc"), "").unwrap();
        let link = bin.join("doc-editor");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(app.join("doc-editor"), &link).unwrap();
        let found = doc_command_for(&real_path(link), |p| p.is_file());
        let expected = std::fs::canonicalize(app.join("doc")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, Some(expected));
    }
}
