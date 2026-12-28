pub mod manifest;
pub mod protocol;
pub mod theme;
pub mod ui;

pub const API_VERSION: u32 = 1;

pub use manifest::{
    Capability, PluginCommandContribution, PluginContributions, PluginEventKind, PluginInfo,
    PluginManifest, PluginSlotContribution, PluginStatus, SlotLocation,
};
pub use protocol::{
    BlockRenderOutput, HostRequest, HostResponse, NoteSnapshot, PluginEffect, PluginEvent,
    PluginRequest, PluginResponse,
};
pub use theme::{
    PluginThemeContribution, THEME_TOKENS_SCHEMA, ThemeColors, ThemeFonts, ThemeTokens,
};
pub use ui::{BadgeTone, TextTone, UiNode};
