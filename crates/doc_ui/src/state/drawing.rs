//! Drawing windows: a canvas for lines, shapes and colours, saved as an SVG picture in the
//! vault and linked from a note (see [`WindowContent::Drawing`]). Every finished stroke is
//! saved at once, so closing the window never loses anything; Undo and Redo go back and forth
//! over the strokes. The rules (the SVG, hit testing, the link) are `doc_markdown::drawing`;
//! reading and writing the file is the kernel's.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use doc_markdown::drawing::{drawing_link_at, drawing_markdown, insert_drawing_link};
// The model, for the app's scenes (the app reaches Markdown only through the UI).
pub use doc_markdown::drawing::{Drawing, Item, PALETTE, Tool, WIDTHS};
use doc_markdown::editor_ops::Selection;
use rune::LiveRev;

use super::AppState;
use crate::windows::WindowContent;

/// What the pointer does on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadTool {
    Draw(Tool),
    /// Removes the shape under the pointer.
    Eraser,
}

/// The canvas's picture: what the drawing has and the stroke being drawn. Shared with the
/// canvas's paint closure, so a stroke shows as it is drawn without rebuilding the window.
#[derive(Default)]
pub struct PadCanvas {
    pub drawing: Drawing,
    pub current: Option<Item>,
}

/// One drawing window's state.
pub struct DrawingPad {
    /// The drawing's vault path.
    pub file: PathBuf,
    pub canvas: Rc<RefCell<PadCanvas>>,
    /// Bumped when the picture changes: the canvas repaints.
    pub rev: LiveRev,
    /// The canvas's size, as last laid out.
    pub canvas_size: Rc<Cell<[f32; 2]>>,
    /// Earlier shape lists, for Undo, and undone ones, for Redo.
    undo: Vec<Vec<Item>>,
    redo: Vec<Vec<Item>>,
    pub tool: PadTool,
    pub color: String,
    pub width: f32,
    pub fill: bool,
    /// The shapes before an erasing drag began (one undo step for the drag).
    erase_from: Option<Vec<Item>>,
    /// Why the drawing couldn't be opened or saved.
    pub error: Option<String>,
}

pub type DrawingPads = HashMap<String, DrawingPad>;

/// The page's place on a canvas of `size`: its scale and top-left corner. The page fits,
/// centred, with a margin.
pub fn page_fit(size: [f32; 2], page: (f32, f32)) -> (f32, [f32; 2]) {
    let margin = 16.0;
    let (w, h) = (
        (size[0] - 2.0 * margin).max(10.0),
        (size[1] - 2.0 * margin).max(10.0),
    );
    let scale = (w / page.0).min(h / page.1).max(0.01);
    let origin = [
        (size[0] - page.0 * scale) / 2.0,
        (size[1] - page.1 * scale) / 2.0,
    ];
    (scale, origin)
}

impl DrawingPad {
    fn new(file: PathBuf, drawing: Drawing) -> Self {
        Self {
            file,
            canvas: Rc::new(RefCell::new(PadCanvas {
                drawing,
                current: None,
            })),
            rev: LiveRev::new(),
            canvas_size: Rc::new(Cell::new([0.0, 0.0])),
            undo: Vec::new(),
            redo: Vec::new(),
            tool: PadTool::Draw(Tool::Pen),
            color: PALETTE[0].1.to_owned(),
            width: WIDTHS[1].1,
            fill: false,
            erase_from: None,
            error: None,
        }
    }

    /// A canvas point (`at`, on a canvas of `size`) on the page, kept within it.
    fn to_page(&self, at: [f32; 2], size: [f32; 2]) -> [f32; 2] {
        let c = self.canvas.borrow();
        let page = (c.drawing.width, c.drawing.height);
        let (scale, origin) = page_fit(size, page);
        [
            ((at[0] - origin[0]) / scale).clamp(0.0, page.0),
            ((at[1] - origin[1]) / scale).clamp(0.0, page.1),
        ]
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.canvas.borrow().drawing.items.is_empty()
    }

    /// Record the shapes as they are before a change.
    fn checkpoint(&mut self, before: Vec<Item>) {
        self.undo.push(before);
        // A long session keeps the most recent steps.
        if self.undo.len() > 500 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Erase the shape under page point `p`. True if one went.
    fn erase_at(&mut self, p: [f32; 2]) -> bool {
        let mut c = self.canvas.borrow_mut();
        let slop = 6.0;
        let Some(i) = c.drawing.item_at(p, slop) else {
            return false;
        };
        if self.erase_from.is_none() {
            self.erase_from = Some(c.drawing.items.clone());
        }
        c.drawing.items.remove(i);
        true
    }
}

impl AppState {
    /// Open the drawing at vault path `file` in its window, or focus the window showing it.
    pub fn open_drawing_window(&mut self, file: &Path) -> Option<String> {
        if let Err(e) = self.kernel.read_drawing(file) {
            self.set_status(e);
            return None;
        }
        let key = self.open_window(WindowContent::Drawing {
            file: file.to_path_buf(),
        });
        self.sync_drawing_windows();
        Some(key)
    }

    /// Show `drawing` in a drawing window for `file` without reading or writing the disk (the
    /// headless screenshot scenes, which run on the demo vault in place).
    #[doc(hidden)]
    pub fn show_drawing_unsaved(&mut self, file: &Path, drawing: Drawing) -> String {
        let key = self.open_window(WindowContent::Drawing {
            file: file.to_path_buf(),
        });
        self.drawing_pads
            .insert(key.clone(), DrawingPad::new(file.to_path_buf(), drawing));
        key
    }

    /// The command: open the drawing on the cursor's line, or make a new one, link it below
    /// the cursor's line (one undo step) and open it. Runs on the main window's tab or, within
    /// `in_window_editor`, on an editor window's note.
    pub fn edit_or_insert_drawing(&mut self) {
        let Some(note) = self.editing_note() else {
            self.set_status("Open a note to add a drawing");
            return;
        };
        let preview = match self.editing_window.clone() {
            Some(key) => self.window_mode(&key),
            None => self.view_mode(),
        } == doc_storage::config::ViewMode::Preview;
        let Some(edit) = self.active_edit() else {
            return;
        };
        let at = edit.focus.min(edit.text.len());
        if let Some(link) = drawing_link_at(&edit.text, at) {
            match self.drawing_link_target(&note, &link) {
                Some(file) => {
                    self.open_drawing_window(&file);
                }
                None => self.set_status(format!("{link} isn't a file in this vault")),
            }
            return;
        }
        if preview {
            self.set_status("Switch to Editor or Split to insert a drawing at the cursor");
            return;
        }
        let sel = Selection {
            start: edit.anchor,
            end: edit.focus,
        };
        if insert_drawing_link(&edit.text, sel, "x").is_none() {
            self.set_status("A drawing can't go inside a code block: move the cursor out of it");
            return;
        }
        let file = match self.kernel.create_drawing(&Drawing::default()) {
            Ok(file) => file,
            Err(e) => {
                self.set_status(e);
                return;
            }
        };
        let link = drawing_markdown(&file.to_string_lossy());
        let mut inserted = false;
        self.apply_block_edit(|t, s| match insert_drawing_link(t, s, &link) {
            Some(r) => {
                inserted = true;
                r
            }
            None => doc_markdown::editor_ops::EditResult {
                text: t.to_owned(),
                selection: s,
            },
        });
        if !inserted {
            return;
        }
        // Editor windows read their note's buffer on the next sync; make it now.
        self.sync_window_editors();
        self.open_drawing_window(&file);
    }

    /// The vault path of the note being edited.
    fn editing_note(&self) -> Option<PathBuf> {
        match &self.editing_window {
            Some(key) => self.window_editors.get(key).map(|w| w.note.clone()),
            None => self.active_buffer().map(|b| b.rel_path.clone()),
        }
    }

    /// A picture link's file as a vault path: from the vault's top, or else beside the note.
    fn drawing_link_target(&self, note: &Path, link: &str) -> Option<PathBuf> {
        let link = urlencoding::decode(link)
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| link.to_owned());
        let normalize = |p: PathBuf| -> Option<PathBuf> {
            let mut out = PathBuf::new();
            for c in p.components() {
                match c {
                    std::path::Component::Normal(n) => out.push(n),
                    std::path::Component::CurDir => {}
                    std::path::Component::ParentDir => {
                        if !out.pop() {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            Some(out)
        };
        let beside = note.parent().map(|d| d.join(&link));
        let candidates = [beside, Some(PathBuf::from(&link))];
        candidates
            .into_iter()
            .flatten()
            .filter_map(normalize)
            .find(|p| self.kernel.attachment_files.iter().any(|f| f == p))
    }

    /// Keep drawing windows' pads in step with their windows: open the pads of new windows
    /// (restored ones too), follow renames, and drop the pads of closed windows. Returns
    /// whether anything shown changed.
    pub fn sync_drawing_windows(&mut self) -> bool {
        let mut changed = false;
        let windows: Vec<(String, PathBuf)> = self
            .windows
            .entries()
            .iter()
            .filter_map(|e| match &e.content {
                WindowContent::Drawing { file } => Some((e.key.clone(), file.clone())),
                _ => None,
            })
            .collect();
        let before = self.drawing_pads.len();
        self.drawing_pads
            .retain(|key, _| windows.iter().any(|(k, _)| k == key));
        changed |= self.drawing_pads.len() != before;
        for (key, file) in windows {
            match self.drawing_pads.get_mut(&key) {
                Some(pad) if pad.file == file => {}
                // Renamed or moved: the same drawing, at its new path.
                Some(pad) => {
                    pad.file = file;
                    changed = true;
                }
                None => {
                    let pad = match self.kernel.read_drawing(&file) {
                        Ok(d) => DrawingPad::new(file, d),
                        Err(e) => {
                            let mut pad = DrawingPad::new(file, Drawing::default());
                            pad.error = Some(e);
                            pad
                        }
                    };
                    self.drawing_pads.insert(key, pad);
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn set_drawing_tool(&mut self, key: &str, tool: PadTool) {
        if let Some(pad) = self.drawing_pads.get_mut(key) {
            pad.tool = tool;
        }
    }

    pub fn set_drawing_color(&mut self, key: &str, color: &str) {
        if let Some(pad) = self.drawing_pads.get_mut(key) {
            pad.color = color.to_owned();
            // Picking a colour means drawing with it.
            if pad.tool == PadTool::Eraser {
                pad.tool = PadTool::Draw(Tool::Pen);
            }
        }
    }

    pub fn set_drawing_width(&mut self, key: &str, width: f32) {
        if let Some(pad) = self.drawing_pads.get_mut(key) {
            pad.width = width;
        }
    }

    pub fn toggle_drawing_fill(&mut self, key: &str) {
        if let Some(pad) = self.drawing_pads.get_mut(key) {
            pad.fill = !pad.fill;
        }
    }

    /// The pointer went down on the canvas at `at` (canvas coordinates, size `size`).
    pub fn drawing_press(&mut self, key: &str, at: [f32; 2], size: [f32; 2]) {
        let Some(pad) = self.drawing_pads.get_mut(key) else {
            return;
        };
        if pad.error.is_some() {
            return;
        }
        pad.canvas_size.set(size);
        let p = pad.to_page(at, size);
        match pad.tool {
            PadTool::Draw(tool) => {
                let item = Item::new(tool, p, &pad.color, pad.width, pad.fill);
                pad.canvas.borrow_mut().current = Some(item);
            }
            PadTool::Eraser => {
                pad.erase_at(p);
            }
        }
        pad.rev.bump();
    }

    /// The pointer moved, pressed, to `at`.
    pub fn drawing_drag(&mut self, key: &str, at: [f32; 2], size: [f32; 2]) {
        let Some(pad) = self.drawing_pads.get_mut(key) else {
            return;
        };
        let p = pad.to_page(at, size);
        match pad.tool {
            PadTool::Draw(_) => {
                if let Some(item) = pad.canvas.borrow_mut().current.as_mut() {
                    item.extend(p);
                }
            }
            PadTool::Eraser => {
                pad.erase_at(p);
            }
        }
        pad.rev.bump();
    }

    /// The pointer came up (or the drag was cancelled): the stroke joins the drawing, which
    /// is saved.
    pub fn drawing_release(&mut self, key: &str, cancelled: bool) {
        let Some(pad) = self.drawing_pads.get_mut(key) else {
            return;
        };
        let mut changed = false;
        if let Some(before) = pad.erase_from.take() {
            pad.checkpoint(before);
            changed = true;
        }
        let current = pad.canvas.borrow_mut().current.take();
        if let Some(item) = current
            && !cancelled
            && item.is_visible()
        {
            let before = pad.canvas.borrow().drawing.items.clone();
            pad.checkpoint(before);
            pad.canvas.borrow_mut().drawing.items.push(item);
            changed = true;
        }
        pad.rev.bump();
        if changed {
            self.save_drawing_pad(key);
        }
    }

    pub fn drawing_undo(&mut self, key: &str) {
        let Some(pad) = self.drawing_pads.get_mut(key) else {
            return;
        };
        let Some(items) = pad.undo.pop() else {
            return;
        };
        let now = std::mem::replace(&mut pad.canvas.borrow_mut().drawing.items, items);
        pad.redo.push(now);
        pad.rev.bump();
        self.save_drawing_pad(key);
    }

    pub fn drawing_redo(&mut self, key: &str) {
        let Some(pad) = self.drawing_pads.get_mut(key) else {
            return;
        };
        let Some(items) = pad.redo.pop() else {
            return;
        };
        let now = std::mem::replace(&mut pad.canvas.borrow_mut().drawing.items, items);
        pad.undo.push(now);
        pad.rev.bump();
        self.save_drawing_pad(key);
    }

    /// Clear the page (one undo step).
    pub fn drawing_clear(&mut self, key: &str) {
        let Some(pad) = self.drawing_pads.get_mut(key) else {
            return;
        };
        if pad.is_empty() {
            return;
        }
        let before = std::mem::take(&mut pad.canvas.borrow_mut().drawing.items);
        pad.checkpoint(before);
        pad.rev.bump();
        self.save_drawing_pad(key);
    }

    /// Write window `key`'s drawing to its file, and show the new picture wherever it's in a
    /// preview.
    fn save_drawing_pad(&mut self, key: &str) {
        let Some(pad) = self.drawing_pads.get(key) else {
            return;
        };
        let file = pad.file.clone();
        let drawing = pad.canvas.borrow().drawing.clone();
        if let Err(e) = self.kernel.save_drawing(&file, &drawing) {
            self.set_status(e.clone());
            if let Some(pad) = self.drawing_pads.get_mut(key) {
                pad.error = Some(e);
            }
            return;
        }
        self.forget_preview_image(&file);
    }

    /// The preview decoded vault file `rel` before it changed: decode it again.
    pub(crate) fn forget_preview_image(&mut self, rel: &Path) {
        let Some(root) = self.kernel.vault_root().map(Path::to_path_buf) else {
            return;
        };
        let abs = root.join(rel);
        let mut retained = self.retained_images.borrow_mut();
        // The preview keys pictures by the path it resolved, which may spell it differently
        // (`Notes/../Drawings/…`): drop every handle that names the same file.
        let target = abs.canonicalize().unwrap_or(abs);
        let gone = retained.remove_matching(|src| {
            let p = Path::new(src);
            p.canonicalize().map(|c| c == target).unwrap_or(false)
        });
        drop(retained);
        if let Some(cache) = &self.images {
            for img in gone {
                cache.evict(img.id());
            }
        }
        // A file window showing it reads it again too.
        self.reload_changed_files(&[rel.to_path_buf()]);
        self.refresh_all_previews();
    }

    /// Commands run in drawing window `key`. Returns whether it handled `command_id`.
    pub(crate) fn drawing_window_command(&mut self, key: &str, command_id: &str) -> bool {
        use doc_kernel::core_commands::*;
        match command_id {
            // Every stroke is saved already.
            SAVE_ACTIVE_NOTE => {
                if let Some(pad) = self.drawing_pads.get(key) {
                    let name = pad.file.display().to_string();
                    self.set_status(format!("{name} is saved"));
                }
            }
            id if super::formatting::is_format_command(id) => {}
            OPEN_FIND | OPEN_FIND_REPLACE => {}
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doc_kernel::core_commands;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use crate::views::drawing_window::{drawing_canvas_key, drawing_control_key};
    use crate::views::shell::app_view;
    use crate::views::window::secondary_window_view;

    fn frames(rt: &mut Runtime<AppState>, t: &mut f64) {
        for _ in 0..3 {
            *t += 0.016;
            rt.frame(*t);
        }
    }

    fn vault(files: &[(&str, &str)], open: &str) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::TempDir::new().unwrap();
        for (rel, text) in files {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let mut s = AppState::with_config(
            doc_storage::config::AppConfig::default(),
            Box::new(doc_kernel::NoopPluginRuntime),
        );
        s.persist_enabled = false;
        s.open_vault_path(dir.path().to_path_buf());
        s.kernel.config.view_mode = doc_storage::config::ViewMode::Split;
        s.open_note(Path::new(open), None);
        (dir, s)
    }

    /// The canvas point of page point `p`, in window points.
    fn page_point(rt: &Runtime<AppState>, key: &str, p: [f32; 2]) -> (f32, f32) {
        let canvas = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(drawing_canvas_key(key).as_str()))
            .expect("the canvas is drawn");
        let [x, y, w, h] = canvas.rect;
        let d = &rt.state.drawing_pads[key].canvas.borrow().drawing;
        let (scale, origin) = page_fit([w, h], (d.width, d.height));
        (x + origin[0] + p[0] * scale, y + origin[1] + p[1] * scale)
    }

    fn drag(rt: &mut Runtime<AppState>, key: &str, path: &[[f32; 2]], t: &mut f64) {
        let (x, y) = page_point(rt, key, path[0]);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        for p in &path[1..] {
            let (x, y) = page_point(rt, key, *p);
            rt.pointer_move(x, y);
            *t += 0.016;
            rt.frame(*t);
        }
        let (x, y) = page_point(rt, key, *path.last().unwrap());
        rt.pointer_up(x, y);
        frames(rt, t);
    }

    fn on_disk(dir: &tempfile::TempDir, rel: &Path) -> Drawing {
        let svg = std::fs::read_to_string(dir.path().join(rel)).unwrap();
        doc_markdown::drawing::from_svg(&svg).expect("a drawing")
    }

    /// The whole flow, through the real views: the toolbar's Drawing button links a new
    /// drawing in the note and opens its window; strokes drawn with the pointer, in the
    /// colours and tools picked on the toolbar, are saved at once; Undo, Redo and the eraser
    /// change the file; the note's preview shows the picture.
    #[test]
    fn a_drawing_is_made_drawn_on_saved_and_shown_in_the_note() {
        let (dir, mut s) = vault(&[("Plan.md", "# Plan\n\nintro\n")], "Plan.md");
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 3;
        edit.focus = 3;
        let mut t = 0.0;
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        frames(&mut rt, &mut t);
        rt.click(&format!("fmt-main-{}", core_commands::EDIT_DRAWING));
        frames(&mut rt, &mut t);

        let note = rt.state.active_buffer().unwrap().content.clone();
        let file = rt
            .state
            .drawing_pads
            .values()
            .next()
            .expect("a window")
            .file
            .clone();
        assert!(file.starts_with("Drawings"), "{file:?}");
        assert_eq!(
            note,
            format!("# Plan\n\n![Drawing]({})\n\nintro\n", file.display()),
            "linked under the heading"
        );
        assert!(on_disk(&dir, &file).items.is_empty(), "saved, empty");
        let key = rt.state.drawing_pads.keys().next().unwrap().clone();

        // The drawing window, as its own window draws it.
        let s = rt.state;
        let mut rt = Runtime::new(s, secondary_window_view, (1080.0, 780.0), Env::default());
        rt.set_window_key(Some(&key));
        frames(&mut rt, &mut t);

        // A pen stroke.
        drag(
            &mut rt,
            &key,
            &[
                [100.0, 100.0],
                [150.0, 120.0],
                [200.0, 180.0],
                [260.0, 200.0],
            ],
            &mut t,
        );
        let d = on_disk(&dir, &file);
        assert_eq!(d.items.len(), 1);
        assert_eq!(d.items[0].tool, Tool::Pen);
        assert!(d.items[0].points.len() >= 3, "{:?}", d.items[0].points);
        let first = d.items[0].points[0];
        assert!(
            (first[0] - 100.0).abs() < 2.0 && (first[1] - 100.0).abs() < 2.0,
            "{first:?}"
        );

        // Red, Rectangle, Fill: a filled red box.
        rt.click(&drawing_control_key(&key, "color-2"));
        rt.click(&drawing_control_key(&key, "tool-rect"));
        rt.click(&drawing_control_key(&key, "fill"));
        rt.click(&drawing_control_key(&key, "width-2"));
        frames(&mut rt, &mut t);
        drag(
            &mut rt,
            &key,
            &[[400.0, 300.0], [500.0, 350.0], [600.0, 420.0]],
            &mut t,
        );
        let d = on_disk(&dir, &file);
        assert_eq!(d.items.len(), 2);
        let rect = &d.items[1];
        assert_eq!(
            (rect.tool, rect.color.as_str(), rect.fill, rect.width),
            (Tool::Rect, PALETTE[2].1, true, WIDTHS[2].1)
        );
        assert_eq!(rect.points.len(), 2, "a box keeps its corners");

        // A click with the line tool draws nothing.
        rt.click(&drawing_control_key(&key, "tool-line"));
        drag(&mut rt, &key, &[[700.0, 100.0], [700.0, 100.0]], &mut t);
        assert_eq!(on_disk(&dir, &file).items.len(), 2);

        // Undo (the key) and Redo (the button).
        let undo = KeyEvent {
            key: Key::Command('z'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        let mut taken = false;
        rt.update(|s, tx| taken = crate::shortcuts::on_key_capture(s, &undo, tx));
        assert!(taken, "the window's Undo");
        frames(&mut rt, &mut t);
        assert_eq!(on_disk(&dir, &file).items.len(), 1);
        rt.click(&drawing_control_key(&key, "redo"));
        frames(&mut rt, &mut t);
        assert_eq!(on_disk(&dir, &file).items.len(), 2);

        // The eraser takes the pen stroke out.
        rt.click(&drawing_control_key(&key, "tool-eraser"));
        frames(&mut rt, &mut t);
        drag(&mut rt, &key, &[[150.0, 120.0], [151.0, 121.0]], &mut t);
        let d = on_disk(&dir, &file);
        assert_eq!(d.items.len(), 1);
        assert_eq!(d.items[0].tool, Tool::Rect);

        // Back in the main window, the note's preview shows the picture.
        let s = rt.state;
        let mut rt = Runtime::new(s, app_view, (1200.0, 800.0), Env::default());
        frames(&mut rt, &mut t);
        frames(&mut rt, &mut t);
        // (Tests have no image cache; the picture it would load is the drawing's file.)
        let abs = dir.path().join(&file).canonicalize().unwrap();
        let prepared = &rt.state.active_buffer().unwrap().prepared;
        let resolved: Vec<String> = prepared
            .segments
            .iter()
            .filter_map(|seg| match seg {
                doc_markdown::PreviewSegment::MarkdownChunk { markdown, .. } => Some(markdown),
                _ => None,
            })
            .flat_map(|md| {
                md.match_indices("](")
                    .map(|(i, _)| {
                        let rest = &md[i + 2..];
                        let rest = rest.strip_prefix('<').unwrap_or(rest);
                        rest[..rest.find(['>', ')']).unwrap_or(rest.len())].to_owned()
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let shown = resolved.iter().any(|p| {
            let p = urlencoding::decode(p)
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| p.clone());
            Path::new(&p)
                .canonicalize()
                .map(|c| c == abs)
                .unwrap_or(false)
        });
        assert!(shown, "the preview shows {abs:?}: {resolved:?}");
        assert_eq!(
            rt.state.active_buffer().unwrap().content,
            note,
            "drawing never edits the note again"
        );
    }

    #[test]
    fn the_cursor_on_a_drawing_opens_it_and_other_pictures_are_left_alone() {
        let (dir, mut s) = vault(
            &[("Notes/Plan.md", "x\n"), ("logo.svg", "<svg/>")],
            "Notes/Plan.md",
        );
        let mut d = Drawing::default();
        let mut line = Item::new(Tool::Line, [1.0, 1.0], PALETTE[6].1, 4.0, false);
        line.extend([90.0, 90.0]);
        d.items.push(line);
        let file = s.kernel.create_drawing(&d).unwrap();
        let text = format!(
            "Intro\n\n![Drawing](../{})\n\n![Logo](../logo.svg)\n",
            file.display()
        );
        {
            let edit = s.active_edit_mut().unwrap();
            edit.replace_text_recorded(&text);
            edit.anchor = 10;
            edit.focus = 10;
        }
        s.on_active_buffer_changed();

        // On the drawing's line, the command opens it, with its shapes.
        s.run_format_command(core_commands::EDIT_DRAWING);
        assert_eq!(s.drawing_pads.len(), 1);
        let pad = s.drawing_pads.values().next().unwrap();
        assert_eq!(pad.file, file);
        assert_eq!(pad.canvas.borrow().drawing, d);
        assert_eq!(s.active_edit().unwrap().text, text, "nothing inserted");
        // Again: the same window.
        s.run_format_command(core_commands::EDIT_DRAWING);
        assert_eq!(s.windows.entries().len(), 1);

        // On another SVG: not opened, and nothing is made.
        let at = text.find("![Logo]").unwrap();
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = at;
        edit.focus = at;
        s.run_format_command(core_commands::EDIT_DRAWING);
        assert_eq!(s.windows.entries().len(), 1);
        assert!(
            s.status_message
                .as_ref()
                .unwrap()
                .0
                .contains("wasn't made with the drawing tool")
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("logo.svg")).unwrap(),
            "<svg/>"
        );
        assert_eq!(
            std::fs::read_dir(dir.path().join("Drawings"))
                .unwrap()
                .count(),
            1
        );

        // In a code block, nothing.
        let (_d2, mut s) = vault(&[("P.md", "```\n\n```\n")], "P.md");
        let edit = s.active_edit_mut().unwrap();
        edit.anchor = 4;
        edit.focus = 4;
        s.run_format_command(core_commands::EDIT_DRAWING);
        assert!(s.drawing_pads.is_empty());
        assert!(s.kernel.attachment_files.is_empty(), "no file made");
    }

    #[test]
    fn the_slash_menu_offers_drawing() {
        let names: Vec<&str> = super::super::slash::slash_matches("draw")
            .iter()
            .map(|i| i.name)
            .collect();
        assert_eq!(names, ["Drawing"]);
    }

    #[test]
    fn the_page_fits_the_canvas_centred() {
        let (scale, origin) = page_fit([1000.0, 632.0], (960.0, 600.0));
        assert!((scale - 1.0).abs() < 0.001);
        assert!((origin[0] - 20.0).abs() < 0.01 && (origin[1] - 16.0).abs() < 0.01);
        let (scale, origin) = page_fit([500.0, 1000.0], (960.0, 600.0));
        assert!((scale - 468.0 / 960.0).abs() < 0.001);
        assert!(origin[1] > 300.0, "centred top to bottom");
    }
}
