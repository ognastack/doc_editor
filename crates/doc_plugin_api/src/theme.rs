//! The app's look, for plugins: the design values a plugin needs to draw SVG blocks and panels
//! that match the theme in use ([`ThemeTokens`], from the `get_theme_tokens` host call), and
//! the themes a plugin can ship ([`PluginThemeContribution`]).
//!
//! # Versioning
//!
//! [`ThemeTokens::schema`] is [`THEME_TOKENS_SCHEMA`]. Within a schema, fields are only ever
//! added (with `#[serde(default)]`, so an older plugin reads a newer host's value); a field
//! that is removed or changes meaning bumps the schema. A plugin may ask for the schema it was
//! written against; a host that can't give it says so with an error.
//!
//! [`ThemeTokens::revision`] changes whenever what the app draws changes (another theme, the
//! mode, an appearance choice, an edited theme file). A plugin that subscribes to the
//! `theme_changed` event is told the new revision, and its blocks and slots are drawn again;
//! one that doesn't can compare revisions itself.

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
    /// The theme's id (`builtin:modern`, `user:harbour`, `plugin:<plugin>/<theme>`) and name.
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

/// The theme's fonts: a family name, or `None` for the platform's default.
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
