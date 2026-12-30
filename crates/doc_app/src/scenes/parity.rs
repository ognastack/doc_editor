//! Render parity for every scene: each scene is drawn headlessly in the dark and the light
//! theme, every window it opens included, and the instance list the renderer would draw
//! (rects, radii, fills, borders, glyph boxes and colours, clips) and every laid-out element's
//! box are reduced to a digest. The digests are kept
//! in `parity_digests.txt`, so a change that moves a single pixel of a built-in theme shows
//! up here.
//!
//! When a look is meant to change, write the digests again with
//! `UPDATE_SCENE_DIGESTS=1 cargo test -p doc_app scene_parity`, and look at the scenes it
//! names. `SCENE_PARITY_DUMP=<dir>` also writes every instance as text, to diff two runs.
//!
//! The scenes run on a fresh copy of the demo vault at [`SCENE_ROOT`], so no path of the
//! checkout (a recent vault, an agent's working folder) reaches the screen.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use doc_plugin_host::{PluginManager, ThreadedPluginRuntime};
use doc_storage::config::{AppConfig, ThemeMode};
use doc_ui::{AppState, app_view};
use rune::render::Kind;
use rune::{App, AppSpec, Env, Runtime};

/// The size scenes are drawn at, the app's default window size.
const SIZE: (f32, f32) = (1340.0, 860.0);
/// Frames are stepped until the picture holds still for this many in a row.
const STABLE_FRAMES: usize = 6;
/// At most this many frames per scene.
const MAX_FRAMES: usize = 400;

fn digests_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/scenes/parity_digests.txt")
}

fn init() -> AppState {
    let runtime = ThreadedPluginRuntime::new(PluginManager::new());
    let mut config = AppConfig::default();
    // Scenes are drawn in Classic unless they pick another theme.
    config.appearance.theme = super::CLASSIC.to_owned();
    // Digests must not depend on the machine's speed: a slow runner would otherwise settle
    // a review diff early and draw different parts.
    doc_ui::run_diffs_in_full();
    AppState::with_config(config, Box::new(runtime))
}

fn headless(scene: fn(&mut AppState), mode: ThemeMode) -> Runtime<AppState> {
    let spec = AppSpec {
        setup: Some(crate::setup),
        poll: Some(crate::poll),
        ..AppSpec::new("Doc Editor", SIZE, init, app_view)
    };
    let mut rt = App::new(spec).headless_runtime(SIZE, Env::new(true, 1.0));
    scene(&mut rt.state);
    rt.state.kernel.config.appearance.mode = mode.into();
    // A diagram window writes its draft into the note 350 ms after the last edit, so whether
    // a scene settles before or after that write would depend on the machine's speed. Make
    // every pending write due now, so it lands on the first frame on every machine.
    let due = std::time::Instant::now()
        .checked_sub(doc_ui::state::diagrams::DIAGRAM_WRITE_DELAY * 2)
        .unwrap_or_else(std::time::Instant::now);
    for draft in rt.state.windows.diagram_drafts.values_mut() {
        if draft.pending_since.is_some() {
            draft.pending_since = Some(due);
        }
    }
    set_autosave(&mut rt.state, true);
    rt
}

/// Notes autosave 500 ms after their last edit, so whether a scene settled before or after a
/// save would depend on the machine's speed: a slow CI runner drew "Saved" where a fast machine
/// drew "Not saved yet". Saving is made the same everywhere: an edit the scene made while it was
/// set up is saved on the first frame, and an edit made while it settles (a diagram window
/// writing its draft into the note, say) stays unsaved.
///
/// It also holds a waiting agent change's short wait before its Apply is enabled.
fn set_autosave(state: &mut AppState, due: bool) {
    let now = std::time::Instant::now();
    let at = if due {
        now.checked_sub(doc_kernel::AUTOSAVE_DEBOUNCE * 2)
            .unwrap_or(now)
    } else {
        now
    };
    for buffer in &mut state.kernel.buffers.buffers {
        if buffer.dirty {
            buffer.last_edit_at = Some(at);
        }
    }
    // An agent's waiting change that was worked out again keeps its Apply disabled for a
    // second; hold that second too, so a slow machine doesn't draw it enabled.
    for proposal in &mut state.proposals.items {
        if proposal.changed_at.is_some() {
            proposal.changed_at = Some(now);
        }
    }
}

/// FNV-1a, so digests stay the same across Rust versions and machines.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn words(&mut self, words: &[u32]) {
        for w in words {
            for b in w.to_le_bytes() {
                self.0 ^= u64::from(b);
                self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
}

fn bits(v: &[f32; 4]) -> [u32; 4] {
    v.map(|x| if x == 0.0 { 0 } else { x.to_bits() })
}

/// What one window draws: its instance count and their digest.
fn digest(instances: &[rune::render::Instance], dump: Option<&mut String>) -> (usize, u64) {
    let mut h = Fnv::new();
    let mut dump = dump;
    for i in instances {
        // `uv` is left out: where a glyph lands in the atlas depends on what was drawn first.
        // So are a glyph's left edge and width: the glyph cache's subpixel bins move them by
        // up to a point from run to run (rounding them still flips at the half point). Its
        // line, colour and clip count exactly, and where its text sits horizontally is in
        // the layout digest, as the text element's box.
        let rect = if i.kind() == Some(Kind::Glyph) {
            [0.0, i.rect[1], 0.0, i.rect[3]]
        } else {
            i.rect
        };
        for part in [rect, i.radii, i.fill, i.border, i.params, i.clip] {
            h.words(&bits(&part));
        }
        h.words(&i.fade);
        if let Some(out) = dump.as_deref_mut() {
            let _ = writeln!(
                out,
                "rect={:?} radii={:?} fill={:?} border={:?} params={:?} clip={:?} fade={:?}",
                rect, i.radii, i.fill, i.border, i.params, i.clip, i.fade
            );
        }
    }
    (instances.len(), h.0)
}

/// Every on-screen element's visible box, corner radius and role, in tree order: a change
/// of padding, gap or size moves these even where nothing is painted (text-only rows,
/// transparent boxes). Only what is on screen counts: how tall a scrolled pane's content
/// runs below the window depends on what has loaded off screen.
fn layout_digest(rt: &Runtime<AppState>, dump: Option<&mut String>) -> (usize, u64) {
    let mut h = Fnv::new();
    let mut n = 0;
    let mut dump = dump;
    rt.visit_layout(|node| {
        if node.visible[2] <= 0.0 || node.visible[3] <= 0.0 {
            return;
        }
        n += 1;
        // A box wholly on screen counts as laid out; a clipped one by what shows of it.
        let whole = node.rect == node.visible;
        h.words(&[u32::from(whole)]);
        h.words(&bits(&node.visible));
        h.words(&[node.radius.to_bits(), node.role.len() as u32]);
        for b in node.role.bytes() {
            h.words(&[u32::from(b)]);
        }
        if let Some(out) = dump.as_deref_mut() {
            let _ = writeln!(
                out,
                "layout role={} visible={:?} whole={} radius={}",
                node.role, node.visible, whole, node.radius
            );
        }
    });
    (n, h.0)
}

/// A window's whole digest: what it paints, then how it is laid out.
fn window_digest(rt: &Runtime<AppState>, mut dump: Option<&mut String>) -> (usize, u64) {
    let (count, paint) = digest(&rt.instances, dump.as_deref_mut());
    let (nodes, layout) = layout_digest(rt, dump);
    let mut h = Fnv::new();
    h.words(&[
        paint as u32,
        (paint >> 32) as u32,
        layout as u32,
        (layout >> 32) as u32,
        nodes as u32,
    ]);
    (count, h.0)
}

/// Steps `rt` until its instances stop changing, then digests them.
fn settle(rt: &mut Runtime<AppState>) -> u64 {
    let mut last = None;
    let mut same = 0;
    rt.frame(0.0);
    for _ in 0..MAX_FRAMES {
        set_autosave(&mut rt.state, false);
        rt.frame(1.0 / 60.0);
        let d = window_digest(rt, None).1;
        if Some(d) == last && !rt.animating {
            same += 1;
            if same >= STABLE_FRAMES {
                break;
            }
        } else {
            same = 0;
        }
        last = Some(d);
        // Background work (indexing, layout, diagrams) lands through `poll`.
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    last.unwrap_or(0)
}

/// One scene's digest lines in one mode, `scene mode window` to `count digest`.
fn render_one(
    name: &str,
    scene: fn(&mut AppState),
    mode: ThemeMode,
    dump_dir: Option<&Path>,
) -> Vec<(String, String)> {
    let label = if mode.is_dark() { "dark" } else { "light" };
    let mut rt = headless(scene, mode);
    if super::prism::REDUCED_TRANSPARENCY.contains(&name) {
        rt.set_system_reduced_transparency(true);
    }
    settle(&mut rt);
    let mut digests = Vec::new();
    let mut text = dump_dir.map(|_| String::new());
    digests.push(("main".to_owned(), window_digest(&rt, text.as_mut()), text));
    // Windows the scene opened.
    let keys: Vec<String> = rt
        .shared_window_keys()
        .iter()
        .map(|k| k.to_string())
        .collect();
    for key in keys {
        let mut text = dump_dir.map(|_| String::new());
        if let Some(d) = rt.with_window(&key, |w| {
            settle_window(w);
            window_digest(w, text.as_mut())
        }) {
            digests.push((key, d, text));
        }
    }
    let mut out = Vec::new();
    for (key, (count, d), text) in digests {
        if let (Some(dir), Some(text)) = (dump_dir, text) {
            let _ = std::fs::write(dir.join(format!("{name}.{label}.{key}.txt")), text);
        }
        out.push((format!("{name} {label} {key}"), format!("{count} {d:016x}")));
    }
    out
}

const MODES: [ThemeMode; 2] = [ThemeMode::Dark, ThemeMode::Light];

fn settle_window(w: &mut Runtime<AppState>) {
    let mut last = None;
    let mut same = 0;
    for _ in 0..MAX_FRAMES {
        set_autosave(&mut w.state, false);
        w.frame(1.0 / 60.0);
        let d = window_digest(w, None).1;
        if Some(d) == last && !w.animating {
            same += 1;
            if same >= STABLE_FRAMES {
                break;
            }
        } else {
            same = 0;
        }
        last = Some(d);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn format(map: &BTreeMap<String, String>) -> String {
    let mut s = String::from(
        "# Scene render digests (scene mode window: instances digest). See scenes/parity.rs.\n",
    );
    for (k, v) in map {
        let _ = writeln!(s, "{k}: {v}");
    }
    s
}

/// Where the scenes run: a fixed folder, the same on every machine and checkout.
const SCENE_ROOT: &str = "/tmp/doc-editor-parity-scenes";

/// How many times a scene is drawn before a difference counts: a few scenes race a timer
/// (a draft written "Saved" a frame later) or the glyph cache, whatever the theme.
const ATTEMPTS: usize = 3;

/// The scenes compared.
fn scenes() -> impl Iterator<Item = &'static super::Scene> {
    super::all().iter()
}

/// The baseline is Linux's rendering, and only Linux compares against it: other platforms
/// draw different text by design (shortcut labels such as ⌘ for Ctrl, path separators,
/// font fallback and metrics), so their digests differ without anything having regressed.
#[cfg(target_os = "linux")]
#[test]
fn scene_parity() {
    super::run_scenes_at(Path::new(SCENE_ROOT)).expect("scene folder set up");
    let dump = std::env::var_os("SCENE_PARITY_DUMP").map(PathBuf::from);
    if let Some(dir) = &dump {
        std::fs::create_dir_all(dir).unwrap();
    }
    let path = digests_path();
    if std::env::var_os("UPDATE_SCENE_DIGESTS").is_some() {
        let mut got = BTreeMap::new();
        for (name, scene) in scenes() {
            for mode in MODES {
                got.extend(render_one(name, *scene, mode, dump.as_deref()));
            }
        }
        std::fs::write(&path, format(&got)).unwrap();
        flat_panes_leave_classic_windows_as_they_are();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    let want: BTreeMap<String, String> = want
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(": "))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut diffs = Vec::new();
    for (name, scene) in scenes() {
        for mode in MODES {
            let mut last = Vec::new();
            for _ in 0..ATTEMPTS {
                last = render_one(name, *scene, mode, dump.as_deref());
                if last.iter().all(|(k, v)| want.get(k) == Some(v)) {
                    break;
                }
            }
            for (k, v) in last {
                match want.get(&k) {
                    Some(w) if *w == v => {}
                    Some(w) => diffs.push(format!("{k}: was {w}, now {v}")),
                    None => diffs.push(format!("{k}: new scene ({v})")),
                }
                seen.insert(k);
            }
        }
    }
    for k in want.keys() {
        if !seen.contains(k) {
            diffs.push(format!("{k}: no longer drawn"));
        }
    }
    assert!(
        diffs.is_empty(),
        "{} scene renders changed:\n{}\n(UPDATE_SCENE_DIGESTS=1 writes them again)",
        diffs.len(),
        diffs.join("\n")
    );
    flat_panes_leave_classic_windows_as_they_are();
}

#[cfg(target_os = "linux")]
/// A window of `scene`'s, with Panes set to Flat: Classic's own look, so it draws as the scene
/// does with the Panes choice left to the theme.
fn flat(s: &mut AppState, scene: fn(&mut AppState)) {
    scene(s);
    s.set_panes(doc_storage::config::PaneChoice::Flat);
}

#[cfg(target_os = "linux")]
fn file_window(s: &mut AppState) {
    super::load_demo_vault(s);
    s.windows.registry = doc_ui::windows::WindowRegistry::default();
    s.open_note(Path::new("Welcome.md"), None);
    s.open_file_window(Path::new("Research/editors.csv"));
}

#[cfg(target_os = "linux")]
fn flat_file_window(s: &mut AppState) {
    flat(s, file_window);
}

#[cfg(target_os = "linux")]
fn flat_vault_graph(s: &mut AppState) {
    flat(s, super::graph::scene_graph_vault);
}

#[cfg(target_os = "linux")]
fn flat_agent_activity(s: &mut AppState) {
    flat(s, super::agent::scene_agent_activity);
}

#[cfg(target_os = "linux")]
/// The window kinds drawn as cards under card panes draw, under Classic with Panes set to
/// Flat, exactly as Classic draws them: the file viewer, the vault graph and agent activity.
/// Run by [`scene_parity`], after the scenes: the two share the scenes' folder.
fn flat_panes_leave_classic_windows_as_they_are() {
    let cases: [(&str, fn(&mut AppState), fn(&mut AppState)); 3] = [
        ("file window", file_window, flat_file_window),
        (
            "vault graph",
            super::graph::scene_graph_vault,
            flat_vault_graph,
        ),
        (
            "agent activity",
            super::agent::scene_agent_activity,
            flat_agent_activity,
        ),
    ];
    for (name, classic, flat) in cases {
        for mode in MODES {
            let want: Vec<String> = render_one(name, classic, mode, None)
                .into_iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            let got: Vec<String> = render_one(name, flat, mode, None)
                .into_iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            assert!(want.len() >= 2, "{name} opens its window: {want:?}");
            assert_eq!(got, want, "{name}");
        }
    }
}
