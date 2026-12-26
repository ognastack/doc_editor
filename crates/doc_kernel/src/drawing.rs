//! Drawings in the vault: new ones get a fresh name under [`DRAWINGS_FOLDER`], and saving
//! replaces only a file that is already one of the editor's drawings (any other picture is
//! left alone). The SVG itself is `doc_markdown::drawing`'s.

use std::path::{Path, PathBuf};

use doc_markdown::drawing::{DRAWINGS_FOLDER, Drawing, drawing_file_name, from_svg, to_svg};
use doc_storage::StorageError;

use crate::workspace::WorkspaceKernel;

/// The largest drawing file read or written.
pub const MAX_DRAWING_BYTES: u64 = 16 * 1024 * 1024;

impl WorkspaceKernel {
    /// Save `drawing` as a new file under [`DRAWINGS_FOLDER`]; returns its vault path.
    pub fn create_drawing(&mut self, drawing: &Drawing) -> Result<PathBuf, String> {
        let store = self.store.clone().ok_or("No vault is open")?;
        let svg = to_svg(drawing);
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        for n in 1..=100 {
            let rel = Path::new(DRAWINGS_FOLDER).join(drawing_file_name(&stamp, n));
            match store.write_file_bytes(&rel, svg.as_bytes(), true) {
                Ok(rel) => {
                    let _ = self.refresh_file_list();
                    return Ok(rel);
                }
                Err(StorageError::AlreadyExists(_)) => continue,
                Err(e) => return Err(format!("Could not save the drawing: {e}")),
            }
        }
        Err("Could not find a free name for the drawing".to_owned())
    }

    /// The drawing saved at vault path `rel`. An error for a file that isn't one of the
    /// editor's drawings.
    pub fn read_drawing(&self, rel: &Path) -> Result<Drawing, String> {
        let store = self.store.as_ref().ok_or("No vault is open")?;
        let (bytes, size) = store
            .read_file_bytes(rel, MAX_DRAWING_BYTES)
            .map_err(|e| format!("Could not open {}: {e}", rel.display()))?;
        if size > MAX_DRAWING_BYTES {
            return Err(format!("{} is too large to draw in", rel.display()));
        }
        let text = String::from_utf8_lossy(&bytes);
        from_svg(&text).ok_or_else(|| {
            format!(
                "{} wasn't made with the drawing tool, so it can't be edited here",
                rel.display()
            )
        })
    }

    /// Replace the drawing at `rel`. Refused when the file there is some other picture.
    pub fn save_drawing(&mut self, rel: &Path, drawing: &Drawing) -> Result<(), String> {
        let store = self.store.clone().ok_or("No vault is open")?;
        if store.file_info(rel).is_some() {
            self.read_drawing(rel)?;
        }
        let svg = to_svg(drawing);
        if svg.len() as u64 > MAX_DRAWING_BYTES {
            return Err("The drawing is too large to save".to_owned());
        }
        store
            .write_file_bytes(rel, svg.as_bytes(), false)
            .map_err(|e| format!("Could not save {}: {e}", rel.display()))?;
        let _ = self.refresh_file_list();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use doc_markdown::drawing::{Item, Tool};
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn drawings_are_created_read_and_saved_but_other_pictures_are_left_alone() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("Note.md"), "x").unwrap();
        fs::write(dir.path().join("logo.svg"), "<svg/>").unwrap();
        let mut k = WorkspaceKernel::default();
        k.open_local_vault(dir.path(), None).unwrap();

        let mut d = Drawing::default();
        let a = k.create_drawing(&d).unwrap();
        let b = k.create_drawing(&d).unwrap();
        assert!(a.starts_with("Drawings") && a != b, "{a:?} {b:?}");
        assert!(
            k.attachment_files.contains(&a),
            "listed with the vault's files"
        );

        let mut item = Item::new(Tool::Line, [1.0, 2.0], "#e5484d", 4.0, false);
        item.extend([50.0, 60.0]);
        d.items.push(item);
        k.save_drawing(&a, &d).unwrap();
        assert_eq!(k.read_drawing(&a).unwrap(), d);

        let logo = Path::new("logo.svg");
        assert!(k.read_drawing(logo).is_err());
        assert!(k.save_drawing(logo, &d).is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("logo.svg")).unwrap(),
            "<svg/>"
        );
        assert!(k.save_drawing(Path::new("Note.md"), &d).is_err());
    }
}
