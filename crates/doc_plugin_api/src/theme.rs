//! The app's look, for plugins: the design values a plugin needs to draw SVG blocks and panels
//! that match the theme in use ([`ThemeTokens`], from the `get_theme_tokens` host call), and
//! the themes a plugin can ship ([`PluginThemeContribution`]).
//!
//! # Versioning
//!
//! [`ThemeTokens::schema`] is [`THEME_TOKENS_SCHEMA`]. Within a schema, fields are only ever
//! added (with `#[serde(default)]`, so an older plugin reads a newer host's value); a field
//! that is removed or changes meaning bumps the schema. The SDK asks for the host's own schema
//! (`schema: None`) and reads the tokens only if it knows that schema, so a newer host never
//! refuses an older plugin; a request that names a schema the host can't give is answered
//! with an error.
//!
//! [`ThemeTokens::revision`] changes whenever what the app draws changes (another theme, the
//! mode, an appearance choice, an edited theme file) in a way plugins can see: a change that
//! leaves every value here as it was (an edited comment, a value plugins don't read) keeps the
//! revision. A plugin that subscribes to the `theme_changed` event is told the new revision,
//! and its blocks are drawn again; slots are drawn again whenever plugins are synced. One that
//! doesn't subscribe has its blocks drawn again only when their note changes.
//!
//! # Privacy
//!
//! A built-in or plugin theme is named by its id and name. The user's own themes are named
//! only `user` / "Your theme", and a vault's `vault` / "Vault theme", so neither file names nor
//! the names users give reach a plugin. Font names are text a theme file sets: escape them
//! before putting them in markup.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The schema of [`ThemeTokens`] this API gives.
pub const THEME_TOKENS_SCHEMA: u32 = 1;

/// The resolved design values of the theme the app draws, in the current mode. Read-only: a
/// plugin can't change the theme through it. Colours are sRGB hex, `#rrggbb`, or `#rrggbbaa`
/// when translucent; sizes are in points.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemeTokens {
    /// [`THEME_TOKENS_SCHEMA`].
    pub schema: u32,
    /// Changes whenever the drawn theme changes.
    pub revision: u64,
    /// The theme's id (`builtin:modern`, `plugin:<plugin>/<theme>`, or only `user` or `vault`)
    /// and name ("Your theme" and "Vault theme" for those two).
    pub theme_id: String,
    pub theme_name: String,
    /// `"dark"` or `"light"`.
    pub mode: String,
    /// The named colours every theme has (`accent`, `red`, `green`, `editor`…).
    #[serde(default)]
    pub palette: BTreeMap<String, String>,
    /// What colours mean.
    pub colors: ThemeColors,
    /// Corner radii by step: `none`, `xs`, `sm`, `md`, `lg`, `xl`, `xxl`, `full`.
    pub radius: BTreeMap<String, f32>,
    /// Spacing by step, after density: `hair`, `s1` … `s40`.
    pub space: BTreeMap<String, f32>,
    /// Hairline borders.
    pub border_width: f32,
    pub fonts: ThemeFonts,
    /// Text sizes: `ui`, `small`, `body`, `mono`, `editor`.
    pub font_sizes: BTreeMap<String, f32>,
}

impl ThemeTokens {
    /// Whether the app is drawn in its dark mode.
    pub fn is_dark(&self) -> bool {
        self.mode == "dark"
    }

    /// Palette colour `name`, if the theme has it.
    pub fn palette_color(&self, name: &str) -> Option<&str> {
        self.palette.get(name).map(String::as_str)
    }
}

/// What colours mean, resolved.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemeColors {
    /// The window behind everything, a sunken well, panels, cards and popovers.
    pub page: String,
    pub sunken: String,
    pub base: String,
    pub raised: String,
    pub overlay: String,
    /// The note's own background in the preview, where blocks are drawn.
    pub preview: String,
    /// Text, strongest first, and text on the accent.
    pub text: String,
    pub text_muted: String,
    pub text_faint: String,
    pub on_accent: String,
    /// Borders and rules, faintest first; the keyboard focus ring.
    pub border_muted: String,
    pub border: String,
    pub border_strong: String,
    pub focus: String,
    /// The accent, and accent-filled controls.
    pub accent: String,
    pub accent_solid: String,
    /// The statuses: success, warning, danger, info (their text colour).
    pub success: String,
    pub warning: String,
    pub danger: String,
    pub info: String,
    /// Selected text's background; a link.
    pub selection: String,
    pub link: String,
}

/// The theme's fonts: a family name, or `None` for the platform's default. A name is text a
/// theme file sets (any characters): escape it before putting it in SVG or other markup.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemeFonts {
    pub ui: Option<String>,
    pub mono: Option<String>,
    pub prose: Option<String>,
}

/// A theme a plugin ships: a theme file in its folder, under its own id. The app lists it as
/// `plugin:<plugin id>/<id>`, labelled with the plugin's name, while the plugin is enabled
/// (and, for a vault's plugin, trusted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginThemeContribution {
    /// Letters, digits, `-` and `_`, at most 64 of them.
    pub id: String,
    /// The theme file, relative to the plugin's folder (`themes/dusk.toml`).
    pub path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_round_trip_and_an_older_reader_ignores_new_fields() {
        let t = ThemeTokens {
            schema: THEME_TOKENS_SCHEMA,
            revision: 3,
            theme_id: "builtin:modern".into(),
            theme_name: "Modern".into(),
            mode: "dark".into(),
            palette: [("accent".to_string(), "#818cf8".to_string())].into(),
            colors: ThemeColors {
                accent: "#818cf8".into(),
                ..Default::default()
            },
            radius: [("md".to_string(), 10.0)].into(),
            space: [("s4".to_string(), 8.0)].into(),
            border_width: 1.0,
            fonts: ThemeFonts::default(),
            font_sizes: [("ui".to_string(), 13.0)].into(),
        };
        let json = serde_json::to_string(&t).unwrap();
        let back: ThemeTokens = serde_json::from_str(&json).unwrap();
        assert_eq!(back, t);
        assert!(back.is_dark());
        assert_eq!(back.palette_color("accent"), Some("#818cf8"));
        // A field a later schema adds is ignored by this reader.
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["shadows"] = serde_json::json!({ "raised": "0 1 2 0 #0003" });
        let back: ThemeTokens = serde_json::from_value(v).unwrap();
        assert_eq!(back, t);
    }
}
