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
//! and [`Motion`]. [`classic`] is the app's original look.
//!
//! Themes are TOML files ([`parse`]) that build on one another and on Classic, worked out by
//! [`resolve`] with the user's [`Prefs`] on top. Every value has a key ([`keys`]) taken from
//! the token structs themselves.

mod builtin;
mod color;
mod contrast;
mod expr;
mod file;
mod group;
pub use group::Dense;
mod resolve;
mod scale;
mod tokens;
pub mod visit;
mod write;

pub use builtin::{CLASSIC_ID, CLASSIC_TOML, classic, classic_doc};
pub use color::{Rgba, Source, contrast, luminance, srgb_decode, srgb_encode};
pub use contrast::{ContrastCheck, Shortfall, check_contrast};
pub use expr::{ColorExpr, Expr, parse_color};
pub use file::{Diagnostic, Entry, Severity, ThemeDoc, parse, suggest};
pub use resolve::{Corners, MAX_DEPTH, PREFS_FILE, Prefs, chain, resolve};
pub use scale::{
    Density, Elevation, Fonts, IconScale, IconSize, Motion, R, RadiusScale, Shadow, Space,
    SpaceScale, Spring, TextStyle, Typography,
};
pub use tokens::*;
pub use visit::{Kind, Slot, Visit, keys, kind_of};
pub use write::{color_literal, write_theme};
