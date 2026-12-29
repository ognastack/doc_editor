//! The look and plugins: themes plugins ship are listed with the others while their plugin
//! runs, and plugins read the drawn theme's values ([`doc_plugin_api::ThemeTokens`]), told
//! when they change.

use std::collections::HashSet;
use std::sync::Arc;

use doc_kernel::themes::{PLUGIN_THEME_FALLBACK, ThemeSource, plugin_theme_tokens};
use doc_plugin_api::{PluginEvent, PluginEventKind, PluginStatus, ThemeTokens};

use super::AppState;

impl AppState {
    /// Take the plugins' themes as the plugin host has them now. A theme in use whose plugin
    /// stopped (disabled, removed, its vault no longer trusted) is drawn as
    /// [`PLUGIN_THEME_FALLBACK`] while it is away, and the status bar says so; the choice
    /// stays saved, so the theme comes back with its plugin (and at the next launch the same
    /// happens until the plugin loads). Returns whether the themes listed changed.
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
            .and_then(|e| match &e.source {
                ThemeSource::Plugin { name, .. } => Some((e.name(), name.clone())),
                _ => None,
            });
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
            && let Some((name, plugin)) = before
        {
            let fallback = self
                .look
                .registry
                .get(PLUGIN_THEME_FALLBACK)
                .map(|e| e.name())
                .unwrap_or_default();
            self.set_status(format!(
                "The theme {name} comes from {plugin}, which is off now: drawing {fallback} \
                 until it is back"
            ));
        }
        true
    }

    /// Work out the values plugins read for the theme drawn now, if what they depend on
    /// changed since. Only a change plugins can see (not an edited comment, not a value they
    /// don't read) gives a new revision, tells plugins that listen, and marks the plugins'
    /// drawing out of date ([`super::look::LookState::tokens_dirty`]) until
    /// [`Self::follow_theme_in_plugins`] draws it again: whoever calls this first, nothing
    /// is missed.
    pub(crate) fn publish_theme_tokens(&mut self) {
        let key = self.theme_key();
        let id = self.active_theme_id();
        if self
            .look
            .tokens_published
            .as_ref()
            .is_some_and(|(k, i)| *k == key && *i == id)
        {
            return;
        }
        self.look.tokens_published = Some((key, id.clone()));
        let theme = self.theme();
        let mut next = plugin_theme_tokens(&theme.tokens, &id, 0);
        let first = match &self.kernel.plugin_look.tokens {
            Some(old) => {
                // Compared without the revision, which is all that differs between two
                // publishes of the same values.
                let same = ThemeTokens {
                    revision: old.revision,
                    ..next.clone()
                };
                if same == **old {
                    return;
                }
                false
            }
            None => true,
        };
        self.look.tokens_revision += 1;
        next.revision = self.look.tokens_revision;
        let (revision, dark) = (next.revision, next.is_dark());
        self.kernel.plugin_look.tokens = Some(Arc::new(next));
        if !first {
            self.look.tokens_dirty = true;
            self.kernel
                .events
                .emit(PluginEvent::ThemeChanged { revision, dark });
        }
    }

    /// The block languages of running plugins that listen for theme changes.
    fn theme_following_block_langs(&self) -> HashSet<String> {
        self.plugins
            .list_plugins()
            .iter()
            .filter(|p| {
                p.status == PluginStatus::Active
                    && p.manifest
                        .contributes
                        .events
                        .contains(&PluginEventKind::ThemeChanged)
            })
            .flat_map(|p| p.manifest.contributes.markdown_blocks.iter())
            .map(|l| l.to_ascii_lowercase())
            .collect()
    }

    /// The drawn theme changed in a way plugins see: the notes holding blocks of plugins that
    /// listen are drawn again (only those), and plugins are synced (the event, and slots).
    /// Returns whether anything shown changed.
    pub(crate) fn follow_theme_in_plugins(&mut self) -> bool {
        self.publish_theme_tokens();
        if !std::mem::take(&mut self.look.tokens_dirty) {
            return false;
        }
        let langs = self.theme_following_block_langs();
        let has_block = |content: &str| {
            !langs.is_empty()
                && doc_markdown::pipeline::parse_fenced_blocks(content)
                    .iter()
                    .any(|b| langs.contains(&b.lang.to_ascii_lowercase()))
        };
        let buffers: Vec<usize> = (0..self.kernel.buffers.buffers.len())
            .filter(|&i| has_block(&self.kernel.buffers.buffers[i].content))
            .collect();
        for idx in &buffers {
            self.prepare_buffer_at(*idx);
        }
        let viewed = self.reprepare_viewer_docs_where(has_block);
        self.schedule_plugins_after_edit();
        !buffers.is_empty() || viewed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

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
                Arc::from("name = \"Dusk\"\nextends = \"builtin:modern\"\n[row]\nradius = 11\n"),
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
        assert_eq!(choice.source, "From Looks Pack");
        assert_eq!(choice.name, "Dusk");
        // Listed after the three built in, Prism last of those.
        let ids: Vec<String> = s.theme_choices().into_iter().map(|c| c.id).collect();
        assert_eq!(
            ids[..4],
            [
                doc_theme::CLASSIC_ID,
                doc_theme::MODERN_ID,
                doc_theme::PRISM_ID,
                "plugin:looks/dusk"
            ]
        );
        s.select_theme("plugin:looks/dusk");
        assert_eq!(s.theme().t.row.radius, 11.0);

        // The plugin stops: Modern is drawn, the status bar says why, and the choice stays.
        s.kernel.plugin_look.drop_themes_of(&["looks".into()]);
        assert!(s.sync_plugin_themes());
        assert_eq!(s.kernel.config.appearance.theme, "plugin:looks/dusk");
        assert_eq!(s.active_theme_id(), doc_theme::MODERN_ID);
        assert_eq!(
            s.theme().t.row.radius,
            s.theme_preview(doc_theme::MODERN_ID, true).t.row.radius
        );
        let status = s.status_message.as_ref().map(|(m, _)| m.clone()).unwrap();
        assert!(status.contains("Looks Pack"), "{status}");
        assert!(!s.sync_plugin_themes(), "nothing new");

        // It comes back: so does its theme, without choosing it again.
        s.kernel.plugin_look.set_themes(vec![dusk()]);
        assert!(s.sync_plugin_themes());
        assert_eq!(s.active_theme_id(), "plugin:looks/dusk");
        assert_eq!(s.theme().t.row.radius, 11.0);
    }

    #[test]
    fn plugins_read_the_drawn_themes_values_with_a_new_revision_on_each_change() {
        let mut s = state();
        assert!(s.kernel.plugin_look.tokens.is_none());
        s.publish_theme_tokens();
        let first = s.kernel.plugin_look.tokens.clone().unwrap();
        assert_eq!(first.theme_id, doc_theme::CLASSIC_ID);
        assert!(first.is_dark());
        assert!(!s.look.tokens_dirty, "the first values aren't a change");
        s.publish_theme_tokens();
        assert!(Arc::ptr_eq(
            &first,
            s.kernel.plugin_look.tokens.as_ref().unwrap()
        ));
        s.set_appearance_mode(AppearanceMode::Light);
        s.publish_theme_tokens();
        assert!(s.look.tokens_dirty, "kept until the plugins draw again");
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

    #[test]
    fn a_change_plugins_cant_see_is_no_change_and_no_caller_swallows_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("themes")).unwrap();
        std::fs::write(
            dir.path().join("themes/mine.toml"),
            "# a comment\nname = \"Mine\"\n[row]\nradius = 9\n",
        )
        .unwrap();
        let mut s = state();
        s.use_theme_dir(Some(dir.path()));
        s.select_theme("user:mine");
        assert!(!s.follow_theme_in_plugins(), "the first values");
        let rev = s.kernel.plugin_look.tokens.as_ref().unwrap().revision;
        assert_eq!(
            s.kernel.plugin_look.tokens.as_ref().unwrap().theme_id,
            "user"
        );

        // A comment and a value plugins don't read: a new generation, but no change for them.
        s.open_customize();
        s.customize_set("row.radius", "3").unwrap();
        assert!(!s.follow_theme_in_plugins());
        assert_eq!(s.kernel.plugin_look.tokens.as_ref().unwrap().revision, rev);
        s.kernel.events.drain();

        // The accent, which they read: a new revision, once, whoever publishes first.
        s.customize_set("accent.base", "#ff0000").unwrap();
        s.publish_theme_tokens(); // e.g. a preview being prepared first
        s.publish_theme_tokens();
        assert!(s.look.tokens_dirty);
        let events = s.kernel.events.drain();
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, doc_plugin_api::PluginEvent::ThemeChanged { .. }))
                .count(),
            1
        );
        s.follow_theme_in_plugins();
        assert!(!s.look.tokens_dirty);
        assert_eq!(
            s.kernel.plugin_look.tokens.as_ref().unwrap().revision,
            rev + 1
        );
    }
}
