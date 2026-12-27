//! Render parity for every scene: each scene is drawn headlessly in the dark and the light
//! theme, every window it opens included, and the instance list the renderer would draw
//! (rects, radii, fills, borders, glyph boxes and colours, clips) is reduced to a digest. The digests are kept
//! in `parity_digests.txt`, so a change that moves a single pixel of a built-in theme shows
//! up here.
//!
//! When a look is meant to change, write the digests again with
//! `UPDATE_SCENE_DIGESTS=1 cargo test -p doc_app scene_parity`, and look at the scenes it
//! names. `SCENE_PARITY_DUMP=<dir>` also writes every instance as text, to diff two runs.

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
    AppState::with_config(AppConfig::default(), Box::new(runtime))
}

fn headless(scene: fn(&mut AppState), mode: ThemeMode) -> Runtime<AppState> {
    let spec = AppSpec {
        setup: Some(crate::setup),
        poll: Some(crate::poll),
        ..AppSpec::new("Doc Editor", SIZE, init, app_view)
    };
    let mut rt = App::new(spec).headless_runtime(SIZE, Env::new(true, 1.0));
    scene(&mut rt.state);
    rt.state.kernel.config.theme = mode;
    rt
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
        // So is a glyph's left edge and width, which move by a pixel with the cache's
        // subpixel bins; its line, colour and clip still count.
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
                i.rect, i.radii, i.fill, i.border, i.params, i.clip, i.fade
            );
        }
    }
    (instances.len(), h.0)
}

/// Steps `rt` until its instances stop changing, then digests them.
fn settle(rt: &mut Runtime<AppState>) -> u64 {
    let mut last = None;
    let mut same = 0;
    rt.frame(0.0);
    for _ in 0..MAX_FRAMES {
        rt.frame(1.0 / 60.0);
        let d = digest(&rt.instances, None).1;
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
    settle(&mut rt);
    let mut windows = vec![("main".to_owned(), rt.instances.clone())];
    // Windows the scene opened.
    let keys: Vec<String> = rt
        .shared_window_keys()
        .iter()
        .map(|k| k.to_string())
        .collect();
    for key in keys {
        if let Some(instances) = rt.with_window(&key, |w| {
            settle_window(w);
            w.instances.clone()
        }) {
            windows.push((key, instances));
        }
    }
    let mut out = Vec::new();
    for (key, instances) in windows {
        let mut text = dump_dir.map(|_| String::new());
        let (count, d) = digest(&instances, text.as_mut());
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
        w.frame(1.0 / 60.0);
        let d = digest(&w.instances, None).1;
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

/// How many times a scene is drawn before a difference counts: a few scenes race a timer
/// (a draft written "Saved" a frame later) or the glyph cache, whatever the theme.
const ATTEMPTS: usize = 3;

/// Scenes left out: they start a real process (the fake agent, when it has been built), so
/// what they show depends on the build directory rather than on the code.
const SKIPPED: &[&str] = &["agent-header-working"];

/// The scenes compared.
fn scenes() -> impl Iterator<Item = &'static super::Scene> {
    super::all()
        .iter()
        .filter(|(name, _)| !SKIPPED.contains(name))
}

#[test]
fn scene_parity() {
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
}
