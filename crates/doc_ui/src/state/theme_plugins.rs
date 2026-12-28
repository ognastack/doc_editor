//! The look and plugins: themes plugins ship are listed with the others while their plugin
//! runs, and plugins read the drawn theme's values ([`doc_plugin_api::ThemeTokens`]), told
//! when they change.

use std::sync::Arc;

use doc_kernel::themes::plugin_theme_tokens;
use doc_plugin_api::{PluginEvent, PluginEventKind, PluginStatus};
use doc_theme::{CLASSIC_ID, MODERN_ID};

use super::AppState;

impl AppState {
    /// Take the plugins' themes as the plugin host has them now. A theme in use whose plugin
    /// stopped (disabled, removed, its vault no longer trusted) gives way to the built-in
    /// theme it builds on (Modern, else Classic), and the status bar says so. Returns whether
    /// the themes listed changed.
    pub fn sync_plugin_themes(&mut self) -> bool {
        let revision = self.kernel.plugin_look.themes_revision;
        if revision == self.look.plugin_themes_seen {
            return false;
        }
        self.look.plugin_themes_seen = revision;
        let chosen = self.kernel.config.appearance.theme.clone();
        let before = self
            .look
            .registry
            .get(&chosen)
            .map(|e| (e.name(), e.doc.extends.clone(), e.source.label()));
        if !self
            .look
            .registry
            .sync_plugin_themes(self.kernel.plugin_look.themes())
        {
            return false;
        }
        self.theme_changed();
        self.sync_theme_picker();
        if self.look.registry.get(&chosen).is_none()
            && let Some((name, extends, plugin)) = before
        {
            let (fallback, fallback_name) = if extends.as_deref() == Some(MODERN_ID) {
                (MODERN_ID, "Modern")
            } else {
                (CLASSIC_ID, "Classic")
            };
            self.change_appearance(|a| a.theme = fallback.to_owned());
            self.set_status(format!(
                "The theme {name} came from {plugin}, which is off now: using {fallback_name}"
            ));
        }
        true
    }

    /// Work out the values plugins read for the theme drawn now, if it changed since they
    /// were last worked out, and tell plugins that listen. Returns whether they changed.
    pub(crate) fn publish_theme_tokens(&mut self) -> bool {
        let key = self.theme_key();
        let id = self.active_theme_id();
        if self
            .look
            .tokens_published
            .as_ref()
            .is_some_and(|(k, i)| *k == key && *i == id)
        {
            return false;
        }
        let theme = self.theme();
        let first = self.look.tokens_published.is_none();
        self.look.tokens_revision += 1;
        let revision = self.look.tokens_revision;
        let tokens = plugin_theme_tokens(&theme.tokens, &id, revision);
        let dark = tokens.is_dark();
        self.kernel.plugin_look.tokens = Some(Arc::new(tokens));
        self.look.tokens_published = Some((key, id));
        if !first {
            self.kernel
                .events
                .emit(PluginEvent::ThemeChanged { revision, dark });
        }
        true
    }

    /// Whether a running plugin listens for theme changes.
    fn a_plugin_follows_the_theme(&self) -> bool {
        self.plugins.list_plugins().iter().any(|p| {
            p.status == PluginStatus::Active
                && p.manifest
                    .contributes
                    .events
                    .contains(&PluginEventKind::ThemeChanged)
        })
    }

    /// The drawn theme changed: plugins that listen draw their blocks and panels again in it.
    /// Returns whether anything shown changed.
    pub(crate) fn follow_theme_in_plugins(&mut self) -> bool {
        if !self.publish_theme_tokens() || !self.a_plugin_follows_the_theme() {
            return false;
        }
        self.refresh_all_previews();
        self.schedule_plugins_after_edit();
        true
    }
}

#[cfg(test)]
mod tests {
    use doc_kernel::themes::PluginThemes;
    use doc_storage::config::AppearanceMode;

    use crate::state::AppState;

    fn state() -> AppState {
        let mut config = crate::state::classic_config();
        config.appearance.mode = AppearanceMode::Dark;
        let mut s = AppState::with_config(config, Box::new(doc_kernel::NoopPluginRuntime));
        s.persist_enabled = false;
        s
    }

    fn dusk() -> PluginThemes {
        PluginThemes {
            plugin_id: "looks".into(),
            plugin_name: "Looks Pack".into(),
            themes: vec![(
                "dusk".into(),
                "name = \"Dusk\"\nextends = \"builtin:modern\"\n[row]\nradius = 11\n".into(),
            )],
        }
    }

    #[test]
    fn a_plugins_theme_is_listed_used_and_given_up_when_the_plugin_stops() {
        let mut s = state();
        s.kernel.plugin_look.set_themes(vec![dusk()]);
        assert!(s.sync_plugin_themes());
        let choice = s
            .theme_choices()
            .into_iter()
            .find(|c| c.id == "plugin:looks/dusk")
            .expect("listed");
        assert_eq!(choice.source, "Looks Pack");
        assert_eq!(choice.name, "Dusk");
        s.select_theme("plugin:looks/dusk");
        assert_eq!(s.theme().t.row.radius, 11.0);

        // The plugin stops: Modern (what it builds on), and the status bar says why.
        s.kernel.plugin_look.drop_themes_of(&["looks".into()]);
        assert!(s.sync_plugin_themes());
        assert_eq!(s.kernel.config.appearance.theme, doc_theme::MODERN_ID);
        let status = s.status_message.as_ref().map(|(m, _)| m.clone()).unwrap();
        assert!(status.contains("Looks Pack"), "{status}");
        assert!(!s.sync_plugin_themes(), "nothing new");
    }

    #[test]
    fn plugins_read_the_drawn_themes_values_with_a_new_revision_on_each_change() {
        let mut s = state();
        assert!(s.kernel.plugin_look.tokens.is_none());
        assert!(s.publish_theme_tokens());
        let first = s.kernel.plugin_look.tokens.clone().unwrap();
        assert_eq!(first.theme_id, doc_theme::CLASSIC_ID);
        assert!(first.is_dark());
        assert!(!s.publish_theme_tokens(), "the same theme: nothing to do");
        s.set_appearance_mode(AppearanceMode::Light);
        assert!(s.publish_theme_tokens());
        let second = s.kernel.plugin_look.tokens.clone().unwrap();
        assert!(second.revision > first.revision);
        assert_eq!(second.mode, "light");
        assert_ne!(second.colors.page, first.colors.page);
        let events = s.kernel.events.drain();
        assert!(events.iter().any(|e| matches!(
            e,
            doc_plugin_api::PluginEvent::ThemeChanged { dark: false, .. }
        )));
    }
}
