//! The bundled faces join the toolkit's fallback only once a theme names their family, so
//! Classic, which names none, draws with the fallback it always had. A process of its own: the
//! faces are registered once per process.

use doc_storage::config::AppConfig;
use doc_ui::AppState;

#[test]
fn the_bundled_mono_is_registered_when_a_theme_names_it_and_not_before() {
    let mut config = AppConfig::default();
    config.appearance.theme = doc_theme::CLASSIC_ID.to_owned();
    let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
    s.persist_enabled = false;
    s.use_theme_dir(None);
    let _ = s.theme();
    assert!(
        !doc_ui::fonts::registered(),
        "Classic names no bundled face"
    );

    s.select_theme(doc_theme::MODERN_ID);
    let theme = s.theme();
    assert!(doc_ui::fonts::registered(), "Modern names JetBrains Mono");
    let mono = theme.t.typography.fonts.mono.as_deref().unwrap_or_default();
    assert!(mono.eq_ignore_ascii_case("JetBrains Mono"), "{mono}");
}
