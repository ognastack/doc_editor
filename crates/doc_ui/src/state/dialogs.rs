//! The dialogs and confirmations the main window can show, one at a time.

use std::cell::RefCell;
use std::path::PathBuf;

use super::{VaultChange, clip, new_vault::NewVaultDialog};

/// The dialogs and confirmations the main window can show.
pub struct Dialogs {
    /// The "New Vault…" dialog, while open (`state::new_vault`).
    pub new_vault: Option<NewVaultDialog>,
    /// "Clip Web Page…" or "Paste as Clipping", while open (`state::clip`).
    pub clip: Option<clip::ClipDialog>,
    pub delete: Option<PathBuf>,
    pub vault_change: Option<VaultChange>,
    /// The source notes, read once while the Cite Source picker is open.
    pub sources: RefCell<Option<Vec<doc_kernel::SourceEntry>>>,
    /// The source picker open now puts its pick in a footnote (Cite Source as Footnote…).
    pub cite_as_footnote: bool,
}

impl Default for Dialogs {
    fn default() -> Self {
        Self {
            new_vault: None,
            clip: None,
            delete: None,
            vault_change: None,
            sources: RefCell::new(None),
            cite_as_footnote: false,
        }
    }
}
