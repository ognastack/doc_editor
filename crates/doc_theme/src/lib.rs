//! Doc Editor's design values ("tokens"): every colour, radius, spacing, type style and motion
//! the UI draws with, for one theme in one mode.
//!
//! Pure data and functions, with no I/O and no UI toolkit, so themes can be built, checked
//! and (later) read from files anywhere. The UI layer maps a [`Tokens`] onto its toolkit.
//!
//! Values come in three tiers:
//! - the [`Palette`]: named colours;
//! - meaning: surfaces, text, borders, the accent, states, selection, find, wikilinks;
//! - parts: buttons, fields, cards, list rows, chips, panels, popovers, dialogs, toolbars,
//!   the status bar, the editor and preview, syntax, the terminal, the graph, callouts…
//!
//! plus shape ([`RadiusScale`], [`SpaceScale`], [`Density`], [`Elevation`]), [`Typography`]
//! and [`Motion`]. [`classic`] is the app's original look;
//! [`modern`] builds on it with card panes, softer shapes and a dashboard; [`prism`] builds on
//! Modern with frosted glass ([`GlassTokens`]) over a gradient page.
//!
//! Themes are TOML files ([`parse`]) that build on one another and on Classic, worked out by
//! [`resolve`] with the user's [`Prefs`] on top. Every value has a key ([`keys`]) taken from
//! the token structs themselves.

mod builtin;
mod color;
mod contrast;
mod edit;
mod expr;
mod file;
mod glass;
pub use glass::PageRange;
mod group;
pub use group::Dense;
mod resolve;
mod sanitize;
mod scale;
mod tokens;
pub mod visit;
mod write;

pub use builtin::{
    CLASSIC_ID, CLASSIC_TOML, MODERN_ID, MODERN_TOML, PRISM_ID, PRISM_TOML, classic, classic_doc,
    modern, modern_doc, prism, prism_doc,
};
pub use color::{Rgba, Source, contrast, luminance, srgb_decode, srgb_encode};
pub use contrast::{
    ContrastCheck, Shortfall, TEXT_FLOOR, check_contrast, contrast_in, keep_text_readable,
};
pub use edit::{
    Scale, Scope, density_name, expr_text, is_set, panel_style_name, parse_input, remove_value,
    scale_of, set_value,
};
pub use expr::{ColorExpr, Expr, MAX_EXPR_DEPTH, parse_color, shown};
pub use file::{
    Diagnostic, Entry, MAX_DIAGNOSTICS, MAX_ENTRIES, MAX_PALETTE, Severity, ThemeDoc, clean_name,
    parse, suggest,
};
pub use resolve::{
    Corners, MAX_DEPTH, MAX_REF_DEPTH, Origin, PREFS_FILE, Prefs, Provenance, chain, provenance,
    resolve, resolve_raw, sort_problems,
};
pub use sanitize::number_range;
pub use scale::{
    Density, Elevation, Fonts, Gradient, GradientShape, IconScale, IconSize, MAX_GRADIENT_LAYERS,
    MAX_GRADIENT_STOPS, Motion, R, RadiusScale, Shadow, Space, SpaceScale, Spring, TextStyle,
    Typography,
};
pub use tokens::*;
pub use visit::{Kind, Slot, Visit, doc_of, docs, keys, kind_of};
pub use write::{color_literal, toml_string, write_theme};
