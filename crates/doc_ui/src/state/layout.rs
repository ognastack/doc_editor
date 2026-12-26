//! How the main window is laid out: the sidebar, the editor and preview split, and the
//! inspector.

use super::{InspectorTab, SidebarMode};

/// How the main window is laid out: sidebar, split and inspector.
pub struct Layout {
    pub sidebar_open: bool,
    pub sidebar_ratio: f32,
    pub sidebar_mode: SidebarMode,
    pub split_ratio: f32,
    pub backlinks_open: bool,
    pub backlinks_ratio: f32,
    pub inspector_tab: InspectorTab,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar_open: true,
            sidebar_ratio: 0.21,
            sidebar_mode: SidebarMode::Files,
            split_ratio: 0.50,
            backlinks_open: false,
            backlinks_ratio: 0.78,
            inspector_tab: InspectorTab::Backlinks,
        }
    }
}
