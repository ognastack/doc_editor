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

mod classic;
mod color;
mod contrast;
mod group;
pub use group::Dense;
mod scale;
mod tokens;

pub use classic::classic;
pub use color::{Rgba, Source, contrast, luminance, srgb_decode, srgb_encode};
pub use contrast::{ContrastCheck, Shortfall, check_contrast};
pub use scale::{
    Density, Elevation, Fonts, IconScale, IconSize, Motion, R, RadiusScale, Shadow, Space,
    SpaceScale, Spring, TextStyle, Typography,
};
pub use tokens::*;
