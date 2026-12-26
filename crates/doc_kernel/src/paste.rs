//! Pasted pictures: saved into the vault so a note can show them. What a paste inserts is
//! `doc_markdown::paste`; this writes the file.

use std::path::PathBuf;

use doc_markdown::paste::pasted_image_name;
use doc_storage::StorageError;

use crate::WorkspaceKernel;

/// Where pasted pictures go, from the vault's top.
pub const PASTED_IMAGES_FOLDER: &str = "Attachments";

impl WorkspaceKernel {
    /// Save a pasted picture's PNG bytes as a new file in [`PASTED_IMAGES_FOLDER`], named by
    /// the time (`Pasted-image-20261226-143210.png`, then `-2`, `-3`… if taken). Returns its
    /// vault path. Never overwrites a file.
    pub fn save_pasted_image(&mut self, png: &[u8]) -> Result<PathBuf, String> {
        let store = self
            .store
            .clone()
            .ok_or("Open a vault to paste a picture into.")?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        for n in 1..=100 {
            let rel = PathBuf::from(PASTED_IMAGES_FOLDER).join(pasted_image_name(&stamp, n));
            match store.create_file_bytes(&rel, png) {
                Ok(rel) => {
                    let _ = self.refresh_file_list();
                    return Ok(rel);
                }
                Err(StorageError::AlreadyExists(_)) => continue,
                Err(e) => return Err(format!("Couldn't save the pasted picture: {e}")),
            }
        }
        Err("Couldn't save the pasted picture: too many with the same name.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_pictures_are_saved_under_new_names() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();
        let a = k.save_pasted_image(b"one").unwrap();
        let b = k.save_pasted_image(b"two").unwrap();
        assert!(a.starts_with(PASTED_IMAGES_FOLDER));
        assert_ne!(a, b, "a second paste in the same second gets its own name");
        assert_eq!(std::fs::read(dir.path().join(&a)).unwrap(), b"one");
        assert_eq!(std::fs::read(dir.path().join(&b)).unwrap(), b"two");
        assert!(k.attachment_files.iter().any(|f| *f == a));

        let mut none = WorkspaceKernel::default();
        assert!(none.save_pasted_image(b"x").is_err());
    }
}
