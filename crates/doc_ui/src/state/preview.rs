//! What the preview keeps between frames: the math renderer, decoded images, and the callouts
//! and embeds the reader folded or opened.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use rune::ImageCache;
use rune_kit::math;

use super::images;

/// What the preview keeps between frames.
pub struct PreviewState {
    pub math: math::Client,
    pub images: Option<Arc<ImageCache>>,
    pub retained_images: Rc<RefCell<images::RetainedImages>>,
    /// Folding callouts (`[!kind]-` / `+`) the reader opened or closed, as their
    /// [`crate::views::preview_pane::callout_fold_key`]:
    /// each is the other way from how its note writes it.
    pub callout_folds: HashSet<String>,
    /// Long embeds the reader opened in full ("Show all"), as their
    /// [`crate::views::preview_pane::embed_fold_key`].
    pub expanded_embeds: HashSet<String>,
}

impl Default for PreviewState {
    fn default() -> Self {
        Self {
            math: math::Client::default(),
            images: None,
            retained_images: Rc::new(RefCell::new(images::RetainedImages::default())),
            callout_folds: HashSet::new(),
            expanded_embeds: HashSet::new(),
        }
    }
}
