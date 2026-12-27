//! A vault file that isn't a note, shown read-only: an image, a table, text or code, a PDF's
//! pages or text, or a card with the file's details. Shown in the main area in place of the
//! editor, or in a window of its own.

use std::path::{Path, PathBuf};

use doc_kernel::files::{FileKind, FilePreview, TablePreview, TextPreview, human_size};
use rune::{El, Icon, ScrollSpec, SurfaceFit, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Markdown};

use crate::icons;
use crate::state::AppState;
use crate::state::files::{FileLoad, FileView};
use crate::style::{Styled, edges};
use crate::theme::EditorTheme;
use doc_theme::{IconSize, Space};

/// Where the viewer is drawn, which decides its buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileViewPlace {
    /// The main area, in place of the editor: it can be closed or moved to a window.
    Main,
    Window,
}

pub fn file_view(s: &AppState, path: &Path, place: FileViewPlace, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let Some(view) = s.files.views.get(path) else {
        return col()
            .key("file-view")
            .w_full()
            .h_full()
            .padding(theme.sp(Space::S12))
            .child(
                text("This file is no longer in the vault.")
                    .font(k.ty.text_small)
                    .color(c.text_faint),
            );
    };
    let body = match &view.load {
        FileLoad::Loading => message(view, "Reading…", theme),
        FileLoad::Failed(reason) => details_view(s, view, Some(reason), theme),
        FileLoad::Ready(FilePreview::Image) => image_view(s, view, theme),
        FileLoad::Ready(FilePreview::Text { text, language }) => {
            text_view(view, text, *language, theme)
        }
        FileLoad::Ready(FilePreview::Table { table, raw }) => {
            if view.raw {
                text_view(view, raw, None, theme)
            } else {
                table_view(view, table, theme)
            }
        }
        FileLoad::Ready(FilePreview::Pdf { pages, more_pages }) => {
            if !view.pages.is_empty() && !view.raw {
                pdf_pages_view(view, pages.len(), theme)
            } else {
                pdf_text_view(view, pages, *more_pages, theme)
            }
        }
        FileLoad::Ready(FilePreview::Details { reason }) => {
            details_view(s, view, reason.as_deref(), theme)
        }
    };
    col()
        .key("file-view")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(c.bg_base)
        .child(header(view, place, theme))
        .child(body)
}

fn kind_icon(view: &FileView) -> &'static Icon {
    match view.kind {
        FileKind::Image => &icons::IMAGE,
        FileKind::Table { .. } => &icons::TABLE,
        FileKind::Text { language: Some(_) } => &icons::CODE,
        FileKind::Text { language: None } | FileKind::Pdf => &icons::FILE_TEXT,
        _ => &icons::FILE,
    }
}

/// "CSV table · 14.2 KB · changed 3 Mar 2026, 09:12"
fn subtitle(view: &FileView) -> String {
    let mut parts = vec![view.kind.label().to_owned()];
    if let Some(info) = view.info {
        parts.push(human_size(info.size));
        if let Some(modified) = info.modified {
            let local: chrono::DateTime<chrono::Local> = modified.into();
            parts.push(format!("changed {}", local.format("%-d %b %Y, %H:%M")));
        }
    }
    parts.join(" · ")
}

fn header(view: &FileView, place: FileViewPlace, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let path = view.rel_path.clone();
    let button = |label: &'static str, _key: &'static str| {
        Button::new(label)
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
    };
    let mut actions = row().gap(theme.sp(Space::S1)).center_y().shrink();

    let ready = |p: fn(&FilePreview) -> bool| matches!(&view.load, FileLoad::Ready(x) if p(x));
    if ready(|p| matches!(p, FilePreview::Table { .. })) {
        actions = actions.child(
            button(if view.raw { "Table" } else { "Raw" }, "file-raw")
                .on_press(press_path(&path, |s, p| s.toggle_file_raw(p)))
                .build(k)
                .key("file-raw"),
        );
    }
    if view.has_raw_toggle() && view.kind == FileKind::Pdf {
        actions = actions.child(
            button(if view.raw { "Pages" } else { "Text" }, "file-raw")
                .on_press(press_path(&path, |s, p| s.toggle_file_raw(p)))
                .build(k)
                .key("file-raw"),
        );
    }
    if ready(|p| matches!(p, FilePreview::Image)) {
        actions = actions.child(
            button(
                if view.actual_size {
                    "Fit"
                } else {
                    "Actual Size"
                },
                "file-zoom",
            )
            .on_press(press_path(&path, |s, p| s.toggle_file_actual_size(p)))
            .build(k)
            .key("file-zoom"),
        );
    }
    let p = path.clone();
    actions = actions.child(
        button("Copy Link", "file-copy-link")
            .on_press(move |s: &mut AppState, tx: &mut Tx| s.copy_file_link(&p, tx))
            .build(k)
            .key("file-copy-link"),
    );
    let p = path.clone();
    actions = actions.child(
        button("Show in Folder", "file-reveal")
            .on_press(move |s: &mut AppState, tx: &mut Tx| s.reveal_file(&p, tx))
            .build(k)
            .key("file-reveal"),
    );
    let p = path.clone();
    actions = actions.child(
        Button::new("Open in Default App")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut AppState, tx: &mut Tx| s.open_file_externally(&p, tx))
            .build(k)
            .key("file-open-external"),
    );
    if place == FileViewPlace::Main {
        let p = path.clone();
        actions = actions
            .child(
                button("Open in Window", "file-open-window")
                    .on_press(move |s: &mut AppState| {
                        s.close_main_file();
                        s.open_file_window(&p);
                    })
                    .build(k)
                    .key("file-open-window"),
            )
            .child(
                button("Close", "file-close")
                    .on_press(|s: &mut AppState| s.close_main_file())
                    .build(k)
                    .key("file-close"),
            );
    }

    row()
        .key("file-view-header")
        .w_full()
        .px(theme.t.panel.toolbar_padding_x)
        .py(theme.t.panel.toolbar_padding_y)
        .gap(theme.sp(Space::S5))
        .center_y()
        .rule(edges::BOTTOM, theme.hairline(), c.border_muted)
        .child(icon(kind_icon(view), theme.icon(IconSize::Lg)).color(c.icon_muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(theme.sp(Space::Hair))
                .child(
                    text(view.title())
                        .font(k.ty.ui_medium)
                        .color(c.text_base)
                        .truncate(),
                )
                .child(
                    text(subtitle(view))
                        .font(k.ty.small)
                        .color(c.text_faint)
                        .truncate(),
                ),
        )
        .child(actions)
}

/// A press handler acting on the file at `path`.
fn press_path(path: &Path, f: fn(&mut AppState, &Path)) -> impl Fn(&mut AppState) + 'static {
    let path = path.to_path_buf();
    move |s: &mut AppState| f(s, &path)
}

fn scroll_area(key: String) -> El {
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

fn message(view: &FileView, msg: &str, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    col()
        .key(format!("file-message-{}", view.rel_path.display()))
        .w_full()
        .grow(1.0)
        .center()
        .child(
            text(msg.to_owned())
                .font(k.ty.text_small)
                .color(k.c.text_faint),
        )
}

/// A note under the content when only part of the file is shown.
fn cut_note(msg: String, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    text(msg).font(k.ty.small).color(k.c.text_faint).wrap()
}

fn image_view(s: &AppState, view: &FileView, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let abs = s.kernel.visible_file(&view.rel_path);
    let (Some(cache), Some(abs)) = (s.preview.images.as_ref(), abs) else {
        return details_view(s, view, Some("Images can't be shown here."), theme);
    };
    // Kept across frames, as the preview keeps its images, so it doesn't reload each draw.
    let key = format!("file-view:{}:{}", view.version, abs.display());
    let retained = s.preview.retained_images.borrow_mut().get(&key);
    let image = retained.unwrap_or_else(|| {
        let image = cache.file(&abs, 2048.0, 2.0);
        s.preview.retained_images.borrow_mut().insert(
            key,
            image.clone(),
            crate::state::images::ImageSource::File,
        );
        image
    });
    if let Some(err) = image.error() {
        return details_view(
            s,
            view,
            Some(&format!("This image couldn't be decoded ({err})")),
            theme,
        );
    }
    let checker = c.layer_01;
    let path = view.rel_path.display();
    // Until its size is known (still decoding), the picture is shown fitted.
    if view.actual_size
        && let Some([w, h]) = image.intrinsic_size()
    {
        return col()
            .key(format!("file-image-{path}"))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll_xy()
            .child(
                col()
                    .padding(theme.sp(Space::S8))
                    .child(col().w(w).h(h).fill(checker).pixels(image.pixels())),
            );
    }
    col()
        .key(format!("file-image-{path}"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(theme.sp(Space::S8))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .pixels_fit(image.pixels(), SurfaceFit::Fit),
        )
}

/// The longest run of backticks in `text`, so a code fence around it can be longer.
fn fence_for(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

fn text_view(
    view: &FileView,
    preview: &TextPreview,
    language: Option<&str>,
    theme: &EditorTheme,
) -> El {
    let fence = fence_for(&preview.text);
    let markdown = format!(
        "{fence}{}\n{}\n{fence}\n",
        language.unwrap_or("text"),
        preview.text.trim_end_matches('\n')
    );
    let style = theme.markdown_style(2.0, None).prose_width(f32::MAX);
    let mut content = col()
        .w_full()
        .px(theme.sp(Space::S10))
        .py(theme.sp(Space::S8))
        .gap(theme.sp(Space::S5))
        .child(
            Markdown::new(markdown)
                .key(format!("file-text-md-{}", view.rel_path.display()))
                .style(style)
                .selectable(true)
                .scroll_wide(true)
                .windowed(true)
                .build(&theme.kit),
        );
    if preview.truncated {
        content = content.child(cut_note(
            format!(
                "Showing the first {} lines. Open it in its app to see the rest.",
                preview.lines
            ),
            theme,
        ));
    }
    scroll_area(format!("file-text-{}", view.rel_path.display())).child(content)
}

/// Each column's width: enough for its longest cell among the first rows, within bounds.
fn column_widths(table: &TablePreview) -> Vec<f32> {
    (0..table.columns)
        .map(|c| {
            let chars = table
                .rows
                .iter()
                .take(200)
                .map(|r| r.get(c).map_or(0, |t| t.chars().count()))
                .max()
                .unwrap_or(0);
            (chars as f32 * 7.4 + 24.0).clamp(64.0, 320.0)
        })
        .collect()
}

/// The table as a grid of plain text cells: nothing in a cell is read as formatting, links
/// or math. Rows are windowed, so a long table only lays out what is in view.
fn table_view(view: &FileView, table: &TablePreview, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    if table.rows.is_empty() {
        return message(view, "This table is empty.", theme);
    }
    let widths = std::rc::Rc::new(column_widths(table));
    let total: f32 = widths.iter().sum::<f32>() + 2.0;
    let path = view.rel_path.clone();
    let shown = path.display().to_string();
    // Rows are built as they scroll into view, from the table kept in the state.
    let fonts = (k.ty.small, k.ty.small_medium);
    let colors = (
        c.text_base,
        c.text_muted,
        c.border_muted,
        c.layer_01,
        theme.t.file_view.table_stripe,
    );
    let count = table.rows.len();
    let cell_pad = (theme.sp(Space::S5), theme.sp(Space::S3));
    let hairline = theme.hairline();
    let build = move |s: &AppState, i: usize| {
        let (border, head_fill, stripe) = (colors.2, colors.3, colors.4);
        let cells: &[String] = match s.files.views.get(&path).map(|v| &v.load) {
            Some(FileLoad::Ready(FilePreview::Table { table, .. })) => {
                table.rows.get(i).map(Vec::as_slice).unwrap_or(&[])
            }
            _ => &[],
        };
        let header = i == 0;
        let mut r = row()
            .w(total)
            .min_h(30.0)
            .center_y()
            .rule(edges::BOTTOM, hairline, border);
        if header {
            r = r.fill(head_fill);
        } else if i.is_multiple_of(2) {
            r = r.fill(stripe);
        }
        let (font, color) = if header {
            (fonts.1, colors.0)
        } else {
            (fonts.0, colors.1)
        };
        for (col_idx, w) in widths.iter().enumerate() {
            let t = cells.get(col_idx).map(String::as_str).unwrap_or("");
            r = r.child(
                col().w(*w).px(cell_pad.0).py(cell_pad.1).child(
                    text(t.to_owned())
                        .font(font)
                        .color(color)
                        .truncate()
                        .selectable(true),
                ),
            );
        }
        r
    };
    let grid = col()
        .key(format!("file-table-{shown}"))
        .w(total)
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key("file-table-rows")
                .w(total)
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    count,
                    30.0,
                    |_: &AppState, i| std::borrow::Cow::Owned(format!("file-table-row-{i}")),
                    build,
                ),
        );

    let mut content = col()
        .key("file-table")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(theme.sp(Space::S10))
        .py(theme.sp(Space::S8))
        .gap(theme.sp(Space::S5))
        .child(
            col()
                .key(format!("file-table-x-{shown}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll_x()
                .child(grid),
        );
    let shown = table.rows.len().saturating_sub(1);
    let mut notes = Vec::new();
    if table.more_rows {
        notes.push(format!("the first {shown} rows"));
    }
    if table.more_columns {
        notes.push(format!("the first {} columns", table.columns));
    }
    if !notes.is_empty() {
        content = content.child(cut_note(
            format!(
                "Showing {}. Open it in its app to see the rest.",
                notes.join(" and ")
            ),
            theme,
        ));
    }
    content
}

fn pdf_pages_view(view: &FileView, page_count: usize, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let mut content = col()
        .w_full()
        .px(theme.sp(Space::S12))
        .py(theme.sp(Space::S10))
        .gap(theme.sp(Space::S8))
        .items_center();
    for (i, page) in view.pages.iter().enumerate() {
        let (w, h) = page.size();
        let ratio = if h > 0 { w as f32 / h as f32 } else { 0.77 };
        content = content.child(
            col()
                .key(format!("file-pdf-page-{i}"))
                .w_full()
                .max_w(theme.t.file_view.page_max_width)
                .aspect_ratio(ratio)
                .radius(theme.t.file_view.page_radius)
                .border(theme.t.border_width, k.c.border_muted)
                .pixels_fit(page, SurfaceFit::Fit),
        );
    }
    if page_count > view.pages.len() {
        content = content.child(cut_note(
            format!(
                "Showing {} of {page_count} pages. Use Text for every page's text, or open it in its app.",
                view.pages.len()
            ),
            theme,
        ));
    }
    scroll_area(format!("file-pdf-{}", view.rel_path.display())).child(content)
}

fn pdf_text_view(view: &FileView, pages: &[String], more: bool, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let c = &k.c;
    let mut content = col()
        .w_full()
        .max_w(780.0)
        .self_center()
        .px(theme.sp(Space::S14))
        .py(theme.sp(Space::S10))
        .gap(theme.sp(Space::S7))
        .child(cut_note(
            "The text of each page. Layout, pictures and tables need the PDF's own app.".into(),
            theme,
        ));
    let mut any = false;
    for (i, page) in pages.iter().enumerate() {
        content = content.child(
            text(format!("Page {}", i + 1))
                .font(k.ty.small_medium)
                .color(c.text_muted),
        );
        if page.trim().is_empty() {
            content = content.child(
                text("(No text on this page: it may be a picture.)")
                    .font(k.ty.small)
                    .color(c.text_faint),
            );
        } else {
            any = true;
            content = content.child(
                text(page.clone())
                    .key(format!("file-pdf-text-{i}"))
                    .font(k.ty.text_small)
                    .color(c.text_base)
                    .wrap()
                    .selectable(true),
            );
        }
    }
    if !any && !pages.is_empty() {
        content = content.child(cut_note(
            "No text was found: this PDF is probably scanned pages. Open it in its app.".into(),
            theme,
        ));
    }
    if more {
        content = content.child(cut_note(
            format!("Showing the first {} pages.", pages.len()),
            theme,
        ));
    }
    let _ = view;
    scroll_area(format!("file-pdf-{}", view.rel_path.display())).child(content)
}

fn details_view(s: &AppState, view: &FileView, reason: Option<&str>, theme: &EditorTheme) -> El {
    let k = &theme.kit;
    let t = &theme.t;
    let c = &k.c;
    let abs: Option<PathBuf> = s
        .kernel
        .store
        .as_ref()
        .and_then(|st| st.resolve_safe(&view.rel_path).ok());
    let mut card = col()
        .key("file-details")
        .w(t.file_view.details_width)
        .surface(&t.file_view.details)
        .child(icon(kind_icon(view), t.file_view.details_icon).color(c.icon_muted))
        .child(
            text(view.title())
                .font(k.ty.ui_medium)
                .color(c.text_base)
                .wrap(),
        )
        .child(
            text(subtitle(view))
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap(),
        );
    let explain = reason.map(str::to_owned).unwrap_or_else(|| {
        match view.kind {
            FileKind::Audio | FileKind::Video => "Play it in its own app.",
            FileKind::Archive => "Open it in its own app to see what's inside.",
            FileKind::Office => "Open it in its own app to read or edit it.",
            _ => "There's no preview for this kind of file.",
        }
        .to_owned()
    });
    card = card.child(text(explain).font(k.ty.small).color(c.text_muted).wrap());
    if let Some(abs) = abs {
        card = card.child(
            text(abs.display().to_string())
                .font(k.ty.small)
                .color(c.text_faint)
                .wrap_anywhere()
                .selectable(true),
        );
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .padding(theme.sp(Space::S12))
        .child(card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_their_text_within_bounds() {
        let table = TablePreview {
            rows: vec![
                vec!["a".into(), "a much longer heading".into()],
                vec![String::new(), "x".repeat(400)],
            ],
            columns: 2,
            more_rows: false,
            more_columns: false,
        };
        let w = column_widths(&table);
        assert_eq!(w[0], 64.0);
        assert_eq!(w[1], 320.0);
    }

    #[test]
    fn code_fences_outlast_the_code() {
        assert_eq!(fence_for("no ticks"), "```");
        assert_eq!(fence_for("a ```` b"), "`````");
    }
}
